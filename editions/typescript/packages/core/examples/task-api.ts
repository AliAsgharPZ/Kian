// Practical example: a tiny in-memory task API.
//
// Shows, in one runnable file: validated config + profile, capability
// check, onion middleware, routing with params, JSON body extraction
// against a schema (defaults applied, no coercion), RFC 9457 problem
// responses for failures, and a background job with retry.
//
// Run from editions/typescript/packages/core:
//   node examples/task-api.ts

import {
  createApp,
  extractJsonBody,
  JobQueue,
  jsonResponse,
  KianError,
  problemResponse,
  s,
  type Infer,
  type KianResponse,
} from "../src/index.ts";

const createTaskSchema = s.object({
  title: s.string({ minLength: 1, maxLength: 80 }),
  priority: s.enum(["low", "normal", "high"]).default("normal"),
  done: s.boolean().default(false),
});

type CreateTask = Infer<typeof createTaskSchema>;
type Task = CreateTask & { id: number };

const tasks = new Map<number, Task>();
let nextId = 1;

const app = createApp({ name: "task-api", profile: "test" });
app.requireCapability("jobs.queue");

// Middleware runs around matched routes only; first registered is outermost.
app.router.use(async (req, next) => {
  req.context["requestId"] = req.requestId;
  const res = await next();
  res.headers["x-task-api"] = "1";
  return res;
});

app.router.post("/tasks", (req) => {
  const input = extractJsonBody(req, createTaskSchema);
  const task: Task = { id: nextId++, ...input };
  tasks.set(task.id, task);
  return jsonResponse(201, task);
});

app.router.get("/tasks/:id", (req) => {
  const task = tasks.get(Number(req.params.id));
  if (task === undefined) {
    throw new KianError("route.not_found", `No task ${req.params.id}.`);
  }
  return jsonResponse(200, task);
});

app.start();

// Dispatch in-process; swap this for serve(app, { port: 3000 }) to
// answer real HTTP requests with the same handlers.
async function call(
  method: string,
  path: string,
  body?: string,
): Promise<KianResponse> {
  try {
    return await app.dispatch({ method, path, body, requestId: "example-1" });
  } catch (err) {
    return problemResponse(err, "example-1");
  }
}

const created = await call(
  "POST",
  "/tasks",
  JSON.stringify({ title: "Write the quickstart", priority: "high" }),
);
console.log(created.status, created.body);

const fetched = await call("GET", "/tasks/1");
console.log(fetched.status, fetched.body);

// Invalid input: empty title and an unknown field. Validation collects
// every error; the wire answer is a problem response, details stay local.
const invalid = await call(
  "POST",
  "/tasks",
  JSON.stringify({ title: "", surprise: true }),
);
console.log(invalid.status, invalid.body);

const missing = await call("GET", "/tasks/99");
console.log(missing.status, missing.body);

app.stop();

// Background job with retry: first attempt fails, second succeeds.
const queue = new JobQueue({ concurrency: 1 });
queue.register("notify", (payload, ctx) => {
  if (ctx.attempt === 1) throw new Error("mailbox busy");
  console.log("notified", JSON.stringify(payload), "attempt", ctx.attempt);
});

const jobId = queue.enqueue(
  "notify",
  { taskId: 1 },
  { maxAttempts: 2, retryDelayMs: 1 },
);
const job = await queue.wait(jobId);
console.log("job", job.id, job.state, "attempts", job.attempts);
await queue.close();
