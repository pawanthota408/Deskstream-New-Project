import assert from "node:assert/strict";
import test from "node:test";
import { createSignalingServer } from "./app.js";
import { loadConfig } from "./config.js";

test("loadConfig returns defaults and validates port", () => {
  const cfg = loadConfig({});
  assert.equal(cfg.port, 8080);
  assert.equal(cfg.host, "127.0.0.1");
  assert.throws(() => loadConfig({ SIGNALING_PORT: "invalid" }));
});

test("GET /health returns 200 ok", async () => {
  const { server } = createSignalingServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));

  const address = server.address();
  assert.ok(address && typeof address !== "string");

  const res = await fetch(`http://127.0.0.1:${address.port}/health`);
  assert.equal(res.status, 200);
  const body = (await res.json()) as { status: string; service: string };
  assert.equal(body.status, "ok");
  assert.equal(body.service, "signaling");

  await new Promise<void>((resolve) => server.close(() => resolve()));
});
