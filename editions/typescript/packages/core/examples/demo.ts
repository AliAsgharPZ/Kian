import { createApp, jsonResponse } from "../src/index.ts";

const app = createApp({ name: "demo" });
app.router.get("/users/:id", (req) => jsonResponse(200, { id: req.params.id }));
app.start();
const res = await app.dispatch({ method: "GET", path: "/users/42" });
console.log(res.status, res.body);
app.stop();
