import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  builtinRegistry,
  createApp,
  errorStatus,
  JobQueue,
  KianError,
  type JobContext,
} from "../src/index.ts";

function codeOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

function deferred<T = void>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const sleep = (ms: number): Promise<void> =>
  new Promise((resolve) => setTimeout(resolve, ms));

test("jobs 1. register/enqueue success, payload+context, status transitions", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  const seen: Array<{ payload: unknown; ctx: JobContext }> = [];
  queue.register("email", async (payload, ctx) => {
    seen.push({ payload, ctx });
    await gate.promise;
  });
  const id = queue.enqueue("email", { to: "a@example.com" });
  assert.equal(id, "job-1");
  assert.deepEqual(queue.status(id), {
    id: "job-1",
    name: "email",
    state: "running",
    attempts: 1,
    maxAttempts: 1,
  });
  gate.resolve();
  const done = await queue.wait(id);
  assert.deepEqual(done, {
    id: "job-1",
    name: "email",
    state: "succeeded",
    attempts: 1,
    maxAttempts: 1,
  });
  assert.deepEqual(queue.status(id), done);
  assert.equal(seen.length, 1);
  assert.deepEqual(seen[0]!.payload, { to: "a@example.com" });
  assert.equal(seen[0]!.ctx.id, "job-1");
  assert.equal(seen[0]!.ctx.name, "email");
  assert.equal(seen[0]!.ctx.attempt, 1);
  assert.equal(seen[0]!.ctx.isCancelled(), false);
  // wait on a terminal job resolves immediately with the same snapshot.
  assert.deepEqual(await queue.wait(id), done);
  await queue.drain();
});

test("jobs 2. FIFO order at concurrency 1", async () => {
  const queue = new JobQueue({ concurrency: 1 });
  const gate = deferred();
  const order: string[] = [];
  queue.register("work", async (payload) => {
    order.push(`start:${String(payload)}`);
    if (payload === "a") await gate.promise;
    order.push(`end:${String(payload)}`);
  });
  const a = queue.enqueue("work", "a");
  const b = queue.enqueue("work", "b");
  const c = queue.enqueue("work", "c");
  assert.equal(queue.status(b).state, "queued");
  assert.equal(queue.status(b).attempts, 0);
  assert.deepEqual(order, ["start:a"]);
  gate.resolve();
  await queue.drain();
  assert.deepEqual(order, [
    "start:a",
    "end:a",
    "start:b",
    "end:b",
    "start:c",
    "end:c",
  ]);
  for (const id of [a, b, c]) assert.equal(queue.status(id).state, "succeeded");
});

test("jobs 3. concurrency 2 runs two in parallel, third waits", async () => {
  const queue = new JobQueue({ concurrency: 2 });
  const gates = [deferred(), deferred(), deferred()];
  const started: number[] = [];
  queue.register("work", async (payload) => {
    const n = payload as number;
    started.push(n);
    await gates[n]!.promise;
  });
  const ids = [0, 1, 2].map((n) => queue.enqueue("work", n));
  assert.deepEqual(started, [0, 1]);
  assert.equal(queue.status(ids[2]!).state, "queued");
  gates[1]!.resolve();
  await queue.wait(ids[1]!);
  assert.deepEqual(started, [0, 1, 2]);
  gates[0]!.resolve();
  gates[2]!.resolve();
  await queue.drain();
  for (const id of ids) assert.equal(queue.status(id).state, "succeeded");
});

test("jobs 4. retry succeeds on the third attempt", async () => {
  const queue = new JobQueue();
  const attemptsSeen: number[] = [];
  queue.register("flaky", (_payload, ctx) => {
    attemptsSeen.push(ctx.attempt);
    if (ctx.attempt < 3) throw new Error(`boom ${ctx.attempt}`);
  });
  const id = queue.enqueue("flaky", undefined, { maxAttempts: 3, retryDelayMs: 5 });
  const done = await queue.wait(id);
  assert.deepEqual(attemptsSeen, [1, 2, 3]);
  assert.deepEqual(done, {
    id,
    name: "flaky",
    state: "succeeded",
    attempts: 3,
    maxAttempts: 3,
  });
});

test("jobs 5. retry exhausted: failed, KianError code/message preserved", async () => {
  const queue = new JobQueue();
  queue.register("bad", () => {
    throw new KianError("validation.failed", "Nope.");
  });
  const id = queue.enqueue("bad", undefined, { maxAttempts: 2, retryDelayMs: 1 });
  const done = await queue.wait(id);
  assert.deepEqual(done, {
    id,
    name: "bad",
    state: "failed",
    attempts: 2,
    maxAttempts: 2,
    error: { code: "validation.failed", message: "Nope." },
  });
  assert.equal(queue.cancel(id), false); // terminal
});

test("jobs 6. plain and non-Error failures map to job.failed", async () => {
  const queue = new JobQueue();
  queue.register("plain", () => {
    throw new Error("kaput");
  });
  queue.register("stringy", () => {
    // eslint-disable-next-line no-throw-literal
    throw "just a string";
  });
  const a = await queue.wait(queue.enqueue("plain"));
  assert.deepEqual(a.error, { code: "job.failed", message: "kaput" });
  const b = await queue.wait(queue.enqueue("stringy"));
  assert.deepEqual(b.error, { code: "job.failed", message: "just a string" });
});

test("jobs 7. cancel queued: never runs, returns true once", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  const ran: string[] = [];
  queue.register("work", async (payload) => {
    ran.push(String(payload));
    if (payload === "blocker") await gate.promise;
  });
  const blocker = queue.enqueue("work", "blocker");
  const victim = queue.enqueue("work", "victim");
  assert.equal(queue.cancel(victim), true);
  assert.deepEqual(queue.status(victim), {
    id: victim,
    name: "work",
    state: "cancelled",
    attempts: 0,
    maxAttempts: 1,
  });
  assert.equal(queue.cancel(victim), false);
  gate.resolve();
  await queue.drain();
  assert.deepEqual(ran, ["blocker"]);
  assert.equal(queue.status(blocker).state, "succeeded");
  assert.deepEqual(await queue.wait(victim), queue.status(victim));
});

test("jobs 8. cancel running: cooperative isCancelled, state cancelled", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  let observed: boolean | undefined;
  queue.register("work", async (_payload, ctx) => {
    await gate.promise;
    observed = ctx.isCancelled();
    return "result discarded";
  });
  const id = queue.enqueue("work");
  assert.equal(queue.cancel(id), true);
  assert.equal(queue.status(id).state, "running"); // until handler settles
  gate.resolve();
  const done = await queue.wait(id);
  assert.equal(observed, true);
  assert.equal(done.state, "cancelled");
  assert.equal(done.error, undefined);
  assert.equal(queue.cancel(id), false);
});

test("jobs 9. cancel running then handler throws: still cancelled, no retry", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  let runs = 0;
  queue.register("work", async () => {
    runs++;
    await gate.promise;
    throw new Error("after cancel");
  });
  const id = queue.enqueue("work", undefined, { maxAttempts: 3 });
  assert.equal(queue.cancel(id), true);
  gate.resolve();
  const done = await queue.wait(id);
  assert.equal(done.state, "cancelled");
  assert.equal(done.attempts, 1);
  assert.equal(runs, 1);
});

test("jobs 10. delayed job does not start before delayMs", async () => {
  const queue = new JobQueue();
  let ranAt: number | undefined;
  const enqueuedAt = Date.now();
  queue.register("later", () => {
    ranAt = Date.now();
  });
  const id = queue.enqueue("later", undefined, { delayMs: 40 });
  assert.equal(queue.status(id).state, "queued");
  await sleep(10);
  assert.equal(ranAt, undefined);
  const done = await queue.wait(id);
  assert.equal(done.state, "succeeded");
  assert.ok(ranAt !== undefined && ranAt - enqueuedAt >= 35, `ranAt delta ${ranAt! - enqueuedAt}`);
});

test("jobs 11. cancel delayed and retry-waiting jobs", async () => {
  const queue = new JobQueue();
  let runs = 0;
  queue.register("later", () => {
    runs++;
  });
  const delayed = queue.enqueue("later", undefined, { delayMs: 30 });
  assert.equal(queue.cancel(delayed), true);
  assert.equal((await queue.wait(delayed)).state, "cancelled");

  const failedOnce = deferred();
  queue.register("flaky", () => {
    runs++;
    failedOnce.resolve();
    throw new Error("no");
  });
  const retrying = queue.enqueue("flaky", undefined, {
    maxAttempts: 5,
    retryDelayMs: 30,
  });
  await failedOnce.promise;
  await sleep(5); // settle into retry-waiting (state queued)
  assert.equal(queue.status(retrying).state, "queued");
  assert.equal(queue.status(retrying).attempts, 1);
  assert.equal(queue.cancel(retrying), true);
  assert.equal((await queue.wait(retrying)).state, "cancelled");
  await queue.drain();
  await sleep(40); // past both timers: neither may fire
  assert.equal(runs, 1);
});

test("jobs 12. duplicate register and duplicate id (live and finished)", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  queue.register("work", async () => {
    await gate.promise;
  });
  const dupName = codeOf(() => queue.register("work", () => {}));
  assert.equal(dupName.code, "job.duplicate");
  assert.deepEqual(dupName.details, { job: "work" });

  const id = queue.enqueue("work", undefined, { id: "mine" });
  assert.equal(id, "mine");
  const dupLive = codeOf(() => queue.enqueue("work", undefined, { id: "mine" }));
  assert.equal(dupLive.code, "job.duplicate");
  assert.deepEqual(dupLive.details, { job: "mine" });
  gate.resolve();
  await queue.wait(id);
  const dupFinished = codeOf(() => queue.enqueue("work", undefined, { id: "mine" }));
  assert.equal(dupFinished.code, "job.duplicate");
  assert.deepEqual(dupFinished.details, { job: "mine" });
});

test("jobs 13. auto ids skip explicit collisions and are not burned by rejects", async () => {
  const queue = new JobQueue();
  queue.register("work", () => {});
  assert.equal(queue.enqueue("work", undefined, { id: "job-1" }), "job-1");
  assert.equal(queue.enqueue("work"), "job-2");
  codeOf(() => queue.enqueue("work", undefined, { maxAttempts: 0 }));
  assert.equal(queue.enqueue("work"), "job-3");
  await queue.drain();
});

test("jobs 14. unknown job name and unknown id errors", async () => {
  const queue = new JobQueue();
  queue.register("work", () => {});
  const unknownName = codeOf(() => queue.enqueue("nope"));
  assert.equal(unknownName.code, "job.not_found");
  assert.deepEqual(unknownName.details, { job: "nope" });

  for (const fn of [() => queue.status("ghost"), () => queue.cancel("ghost")]) {
    const err = codeOf(fn);
    assert.equal(err.code, "job.not_found");
    assert.deepEqual(err.details, { job: "ghost" });
  }
  await assert.rejects(queue.wait("ghost"), (err: unknown) => {
    assert.ok(err instanceof KianError);
    assert.equal(err.code, "job.not_found");
    assert.deepEqual(err.details, { job: "ghost" });
    return true;
  });
});

test("jobs 15. invalid options carry job.invalid with the offending key", () => {
  for (const bad of [0, -1, 1.5, Number.NaN, "2", null]) {
    const err = codeOf(() => new JobQueue({ concurrency: bad as never }));
    assert.equal(err.code, "job.invalid", String(bad));
    assert.deepEqual(err.details, { key: "concurrency" });
  }
  const queue = new JobQueue();
  const cases: Array<[() => unknown, string]> = [
    [() => queue.register("", () => {}), "name"],
    [() => queue.register(3 as never, () => {}), "name"],
    [() => queue.register("x", "nope" as never), "handler"],
    [() => queue.register("x", undefined as never), "handler"],
  ];
  queue.register("work", () => {});
  cases.push(
    [() => queue.enqueue("work", undefined, { id: "" }), "id"],
    [() => queue.enqueue("work", undefined, { id: 7 as never }), "id"],
    [() => queue.enqueue("work", undefined, { maxAttempts: 0 }), "maxAttempts"],
    [() => queue.enqueue("work", undefined, { maxAttempts: 2.5 }), "maxAttempts"],
    [() => queue.enqueue("work", undefined, { retryDelayMs: -1 }), "retryDelayMs"],
    [() => queue.enqueue("work", undefined, { retryDelayMs: 0.5 }), "retryDelayMs"],
    [() => queue.enqueue("work", undefined, { delayMs: -5 }), "delayMs"],
    [() => queue.enqueue("work", undefined, { delayMs: Number.NaN }), "delayMs"],
  );
  for (const [fn, key] of cases) {
    const err = codeOf(fn);
    assert.equal(err.code, "job.invalid", key);
    assert.deepEqual(err.details, { key });
  }
});

test("jobs 16. close rejects enqueue/register, cancels queued, running finishes", async () => {
  const queue = new JobQueue();
  const gate = deferred();
  const ran: string[] = [];
  queue.register("work", async (payload) => {
    ran.push(String(payload));
    if (payload === "running") await gate.promise;
  });
  const running = queue.enqueue("work", "running");
  const queued = queue.enqueue("work", "queued");
  const delayed = queue.enqueue("work", "delayed", { delayMs: 20 });

  let closed = false;
  const closing = queue.close().then(() => {
    closed = true;
  });
  assert.equal(queue.status(queued).state, "cancelled");
  assert.equal(queue.status(delayed).state, "cancelled");
  assert.equal(queue.status(running).state, "running");

  const enqueueErr = codeOf(() => queue.enqueue("work", "late"));
  assert.equal(enqueueErr.code, "job.closed");
  const registerErr = codeOf(() => queue.register("late", () => {}));
  assert.equal(registerErr.code, "job.closed");

  await sleep(10);
  assert.equal(closed, false); // still waiting on the running job
  gate.resolve();
  await closing;
  assert.equal(closed, true);
  assert.equal(queue.status(running).state, "succeeded");
  assert.deepEqual(ran, ["running"]);

  await queue.close(); // idempotent
  await queue.drain();
});

test("jobs 17. drain waits for delayed+running, resolves at once when idle", async () => {
  const queue = new JobQueue();
  await queue.drain(); // idle: immediate
  queue.register("work", () => {});
  queue.enqueue("work", undefined, { delayMs: 25 });
  let drained = false;
  const draining = queue.drain().then(() => {
    drained = true;
  });
  await sleep(5);
  assert.equal(drained, false);
  await draining;
  assert.equal(drained, true);
});

test("jobs 18. capability jobs.queue built in; job error statuses", () => {
  assert.equal(BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.length - 1], "jobs.queue");
  assert.equal(builtinRegistry().has("jobs.queue"), true);
  const app = createApp({ name: "x" });
  app.requireCapability("jobs.queue");
  assert.equal(errorStatus("job.invalid"), 400);
  assert.equal(errorStatus("job.not_found"), 404);
  assert.equal(errorStatus("job.duplicate"), 409);
  assert.equal(errorStatus("job.cancelled"), 409);
  assert.equal(errorStatus("job.failed"), 500);
  assert.equal(errorStatus("job.closed"), 503);
});

test("jobs 19. huge retryDelayMs never retries early (chunked timer)", async () => {
  // Parity with the Rust slice-10 fix: a huge retry delay must not
  // wrap around to due-now. TS chunks setTimeout above 2^31-1 ms.
  const queue = new JobQueue();
  let calls = 0;
  queue.register("flaky", () => {
    calls++;
    throw new Error("boom");
  });
  const id = queue.enqueue("flaky", undefined, {
    maxAttempts: 3,
    retryDelayMs: Number.MAX_SAFE_INTEGER,
  });
  await sleep(50);
  assert.equal(calls, 1, "no hot retry loop");
  assert.equal(queue.status(id).state, "queued");
  assert.equal(queue.status(id).attempts, 1);
  assert.equal(queue.cancel(id), true);
  assert.equal((await queue.wait(id)).state, "cancelled");
  await queue.close();
});

test("jobs 20. huge concurrency is accepted (no worker threads to spawn)", async () => {
  // Unlike Rust (real threads, capped at 1024 with job.failed), TS
  // concurrency is only a dispatch limit: any positive integer is
  // accepted and nothing is pre-allocated.
  const queue = new JobQueue({ concurrency: Number.MAX_SAFE_INTEGER });
  queue.register("work", () => {});
  const id = queue.enqueue("work");
  assert.equal((await queue.wait(id)).state, "succeeded");
  await queue.close();
});

test("jobs 21. handler capturing the queue can enqueue follow-ups", async () => {
  // No drop-to-close in TS and no WeakJobQueue equivalent needed:
  // the capture cycle is garbage-collected, and explicit close()
  // remains the shutdown path.
  const queue = new JobQueue();
  queue.register("second", () => {});
  queue.register("first", () => {
    queue.enqueue("second");
  });
  const id = queue.enqueue("first");
  assert.equal((await queue.wait(id)).state, "succeeded");
  await queue.drain();
  assert.equal(queue.status("job-2").state, "succeeded");
  await queue.close();
});
