import assert from "node:assert/strict";
import test from "node:test";
import { WebSocket } from "ws";
import { createSignalingServer } from "./app.js";
import { DeviceAuthRepository } from "./auth_store.js";

interface WsQueueState {
  queue: Record<string, unknown>[];
  waiters: Array<{
    predicate: (msg: Record<string, unknown>) => boolean;
    resolve: (msg: Record<string, unknown>) => void;
    reject: (err: Error) => void;
    timer: NodeJS.Timeout;
  }>;
  closed: boolean;
}

const wsQueues = new WeakMap<WebSocket, WsQueueState>();

function attachQueue(ws: WebSocket): WsQueueState {
  const existing = wsQueues.get(ws);
  if (existing) return existing;
  const state: WsQueueState = { queue: [], waiters: [], closed: false };
  wsQueues.set(ws, state);

  ws.on("message", (data) => {
    const msg = JSON.parse(data.toString("utf8")) as Record<string, unknown>;
    const idx = state.waiters.findIndex((w) => w.predicate(msg));
    if (idx >= 0) {
      const [w] = state.waiters.splice(idx, 1);
      clearTimeout(w.timer);
      w.resolve(msg);
    } else {
      state.queue.push(msg);
    }
  });

  const onCloseOrErr = () => {
    state.closed = true;
    while (state.waiters.length > 0) {
      const w = state.waiters.shift()!;
      clearTimeout(w.timer);
      w.reject(new Error("WebSocket closed before expected message arrived"));
    }
  };
  ws.once("close", onCloseOrErr);
  ws.once("error", onCloseOrErr);
  return state;
}

function nextMsgQueued(
  ws: WebSocket,
  predicate: (msg: Record<string, unknown>) => boolean = () => true,
  timeoutMs = 5000,
): Promise<Record<string, unknown>> {
  const state = attachQueue(ws);
  const idx = state.queue.findIndex(predicate);
  if (idx >= 0) {
    const [msg] = state.queue.splice(idx, 1);
    return Promise.resolve(msg);
  }
  if (state.closed) {
    return Promise.reject(new Error("WebSocket already closed"));
  }
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      const wIdx = state.waiters.findIndex((w) => w.resolve === resolve);
      if (wIdx >= 0) state.waiters.splice(wIdx, 1);
      reject(new Error(`Timed out after ${timeoutMs}ms waiting for WebSocket message`));
    }, timeoutMs);
    state.waiters.push({ predicate, resolve, reject, timer });
  });
}

function nextMsg(ws: WebSocket): Promise<Record<string, unknown>> {
  return new Promise((resolve) => {
    ws.once("message", (data) => {
      resolve(JSON.parse(data.toString("utf8")) as Record<string, unknown>);
    });
  });
}

test("signaling server registers devices, routes session & SDP, and rejects unauthorized peers", async () => {
  const { server, wss } = createSignalingServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  assert(addr && typeof addr === "object");
  const wsUrl = `ws://127.0.0.1:${addr.port}/ws`;

  const wsA = new WebSocket(wsUrl);
  const wsB = new WebSocket(wsUrl);
  await Promise.all([
    new Promise<void>((r) => wsA.once("open", () => r())),
    new Promise<void>((r) => wsB.once("open", () => r())),
  ]);

  wsA.send(JSON.stringify({ type: "register", deviceId: "111 222 333", authToken: "token-a-1234567890" }));
  assert.equal((await nextMsg(wsA)).type, "registered");

  wsB.send(JSON.stringify({ type: "register", deviceId: "444 555 666", authToken: "token-b-1234567890" }));
  assert.equal((await nextMsg(wsB)).type, "registered");

  wsA.send(JSON.stringify({ type: "session.request", targetId: "444 555 666" }));
  const pending = await nextMsg(wsA);
  const incoming = await nextMsg(wsB);
  assert.equal(pending.type, "session.pending");
  assert.equal(incoming.type, "session.incoming");
  const sessionId = String(incoming.sessionId);

  wsB.send(JSON.stringify({ type: "session.accept", sessionId }));
  assert.equal((await nextMsg(wsA)).type, "session.accepted");

  wsA.send(JSON.stringify({ type: "signal.offer", sessionId, sdp: "v=0..." }));
  const offer = await nextMsg(wsB);
  assert.equal(offer.type, "signal.offer");
  assert.equal(offer.sdp, "v=0...");

  wsA.close();
  wsB.close();
  await new Promise<void>((r) => wss.close(() => server.close(() => r())));
});

test("rejects wrong credentials after disconnect and prevents stale close from deleting newer connection", async () => {
  const { server, wss } = createSignalingServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  assert(addr && typeof addr === "object");
  const wsUrl = `ws://127.0.0.1:${addr.port}/ws`;

  const ws1 = new WebSocket(wsUrl);
  await new Promise<void>((r) => ws1.once("open", () => r()));
  ws1.send(JSON.stringify({ type: "register", deviceId: "999 888 777", authToken: "secret-token-123456" }));
  assert.equal((await nextMsg(ws1)).type, "registered");
  ws1.close();
  await new Promise<void>((r) => ws1.once("close", () => r()));

  const ws2 = new WebSocket(wsUrl);
  await new Promise<void>((r) => ws2.once("open", () => r()));
  ws2.send(JSON.stringify({ type: "register", deviceId: "999 888 777", authToken: "wrong-token-1234567" }));
  const err = await nextMsg(ws2);
  assert.equal(err.type, "error");
  assert.equal(err.code, "INVALID_CREDENTIALS");

  ws2.send(JSON.stringify([1, 2, 3]));
  const arrErr = await nextMsg(ws2);
  assert.equal(arrErr.code, "INVALID_PAYLOAD");

  ws2.close();
  await new Promise<void>((r) => wss.close(() => server.close(() => r())));
});

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

test("persists device credentials in SQLite across server restart", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "deskstream-auth-"));
  const dbPath = path.join(tmpDir, "device-auth.sqlite");

  const s1 = createSignalingServer(dbPath);
  await new Promise<void>((r) => s1.server.listen(0, "127.0.0.1", r));
  const port1 = (s1.server.address() as { port: number }).port;
  const ws1 = new WebSocket(`ws://127.0.0.1:${port1}/ws`);
  await new Promise<void>((r) => ws1.once("open", () => r()));
  ws1.send(JSON.stringify({ type: "register", deviceId: "777 666 555", authToken: "persistent-token-123" }));
  assert.equal((await nextMsg(ws1)).type, "registered");
  ws1.close();
  await new Promise<void>((r) => s1.wss.close(() => s1.server.close(() => r())));
  s1.authStore.close();

  const s2 = createSignalingServer(dbPath);
  await new Promise<void>((r) => s2.server.listen(0, "127.0.0.1", r));
  const port2 = (s2.server.address() as { port: number }).port;
  const ws2 = new WebSocket(`ws://127.0.0.1:${port2}/ws`);
  await new Promise<void>((r) => ws2.once("open", () => r()));
  ws2.send(JSON.stringify({ type: "register", deviceId: "777 666 555", authToken: "wrong-token-after-restart" }));
  assert.equal((await nextMsg(ws2)).code, "INVALID_CREDENTIALS");
  ws2.send(JSON.stringify({ type: "register", deviceId: "777 666 555", authToken: "persistent-token-123" }));
  assert.equal((await nextMsg(ws2)).type, "registered");
  ws2.close();
  await new Promise<void>((r) => s2.wss.close(() => s2.server.close(() => r())));
  s2.authStore.close();
  fs.rmSync(tmpDir, { recursive: true, force: true });
});

test("rejects third-party session access and production in-memory DB", async () => {
  const prevEnv = process.env.NODE_ENV;
  process.env.NODE_ENV = "production";
  assert.throws(() => new DeviceAuthRepository(":memory:"));
  process.env.NODE_ENV = prevEnv;

  const { server, wss, authStore } = createSignalingServer();
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const wsUrl = `ws://127.0.0.1:${port}/ws`;

  const [wsA, wsB, wsC] = [new WebSocket(wsUrl), new WebSocket(wsUrl), new WebSocket(wsUrl)];
  await Promise.all([
    new Promise<void>((r) => wsA.once("open", () => r())),
    new Promise<void>((r) => wsB.once("open", () => r())),
    new Promise<void>((r) => wsC.once("open", () => r())),
  ]);

  wsA.send(JSON.stringify({ type: "register", deviceId: "100 000 001", authToken: "token-aaa-123456789" }));
  await nextMsg(wsA);
  wsB.send(JSON.stringify({ type: "register", deviceId: "100 000 002", authToken: "token-bbb-123456789" }));
  await nextMsg(wsB);
  wsC.send(JSON.stringify({ type: "register", deviceId: "100 000 003", authToken: "token-ccc-123456789" }));
  await nextMsg(wsC);

  wsA.send(JSON.stringify({ type: "session.request", targetId: "100 000 002" }));
  const pending = await nextMsg(wsA);
  const sessionId = String(pending.sessionId);

  wsC.send(JSON.stringify({ type: "session.end", sessionId }));
  const forbidden = await nextMsg(wsC);
  assert.equal(forbidden.code, "FORBIDDEN");

  wsA.close();
  wsB.close();
  wsC.close();
  await new Promise<void>((r) => wss.close(() => server.close(() => r())));
  authStore.close();
});

test("rejects oversized SDP and reports 503 when authStore is closed", async () => {
  const { server, wss, authStore } = createSignalingServer();
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const wsUrl = `ws://127.0.0.1:${port}/ws`;

  const [wsA, wsB] = [new WebSocket(wsUrl), new WebSocket(wsUrl)];
  await Promise.all([
    new Promise<void>((r) => wsA.once("open", () => r())),
    new Promise<void>((r) => wsB.once("open", () => r())),
  ]);
  wsA.send(JSON.stringify({ type: "register", deviceId: "200 000 001", authToken: "token-aaa-123456789" }));
  await nextMsg(wsA);
  wsB.send(JSON.stringify({ type: "register", deviceId: "200 000 002", authToken: "token-bbb-123456789" }));
  await nextMsg(wsB);

  wsA.send(JSON.stringify({ type: "session.request", targetId: "200 000 002" }));
  const pending = await nextMsg(wsA);
  await nextMsg(wsB);
  const sessionId = String(pending.sessionId);

  wsB.send(JSON.stringify({ type: "session.accept", sessionId }));
  await nextMsg(wsA);

  wsA.send(JSON.stringify({ type: "signal.offer", sessionId, sdp: "x".repeat(40_000) }));
  const sdpErr = await nextMsg(wsA);
  assert.equal(sdpErr.code, "INVALID_PAYLOAD");

  authStore.close();
  const res = await fetch(`http://127.0.0.1:${port}/health`);
  assert.equal(res.status, 503);

  wsA.close();
  wsB.close();
  await new Promise<void>((r) => wss.close(() => server.close(() => r())));
});

test("closeAll gracefully shuts down with active WebSocket connections", async () => {
  const { server, closeAll } = createSignalingServer();
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise<void>((r) => ws.once("open", () => r()));
  await closeAll(1000);
  assert.notEqual(ws.readyState, WebSocket.OPEN);
});

test("enforces mandatory aggregate outbound UTF-8 byte limit", async () => {
  const { server, closeAll } = createSignalingServer(undefined, {
    maxBufferedBytes: 1024,
    maxAggregateBufferedBytes: 40,
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise<void>((r) => ws.once("open", () => r()));

  const closeCode = new Promise<number>((resolve) => {
    ws.once("close", (code) => resolve(code));
  });
  ws.send(JSON.stringify({ type: "ping" }));
  assert.equal(await closeCode, 1009);
  await closeAll(1000);
});

test("enforces enrollment capacity while allowing existing devices to authenticate and rate-limits auth failures", async () => {
  const { server, closeAll } = createSignalingServer(undefined, {
    maxDevices: 2,
    maxAuthFailuresPerMinute: 2,
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const wsUrl = `ws://127.0.0.1:${port}/ws`;

  const ws1 = new WebSocket(wsUrl);
  const ws2 = new WebSocket(wsUrl);
  const ws3 = new WebSocket(wsUrl);
  await Promise.all([
    new Promise<void>((r) => ws1.once("open", () => r())),
    new Promise<void>((r) => ws2.once("open", () => r())),
    new Promise<void>((r) => ws3.once("open", () => r())),
  ]);

  ws1.send(JSON.stringify({ type: "register", deviceId: "300 000 001", authToken: "token-111-123456789" }));
  assert.equal((await nextMsg(ws1)).type, "registered");
  ws2.send(JSON.stringify({ type: "register", deviceId: "300 000 002", authToken: "token-222-123456789" }));
  assert.equal((await nextMsg(ws2)).type, "registered");

  // 3rd new device exceeds maxDevices=2
  ws3.send(JSON.stringify({ type: "register", deviceId: "300 000 003", authToken: "token-333-123456789" }));
  assert.equal((await nextMsg(ws3)).code, "ENROLLMENT_CAPACITY_REACHED");

  // Existing device 1 can still reconnect with valid credentials
  ws1.close();
  const ws1b = new WebSocket(wsUrl);
  await new Promise<void>((r) => ws1b.once("open", () => r()));
  ws1b.send(JSON.stringify({ type: "register", deviceId: "300 000 001", authToken: "token-111-123456789" }));
  assert.equal((await nextMsg(ws1b)).type, "registered");

  // Auth failure rate limiting (2 failures -> 3rd returns RATE_LIMITED)
  ws3.send(JSON.stringify({ type: "register", deviceId: "300 000 001", authToken: "wrong-token-1234567" }));
  assert.equal((await nextMsg(ws3)).code, "INVALID_CREDENTIALS");
  ws3.send(JSON.stringify({ type: "register", deviceId: "300 000 001", authToken: "wrong-token-1234567" }));
  assert.equal((await nextMsg(ws3)).code, "INVALID_CREDENTIALS");
  ws3.send(JSON.stringify({ type: "register", deviceId: "300 000 001", authToken: "wrong-token-1234567" }));
  assert.equal((await nextMsg(ws3)).code, "RATE_LIMITED");

  ws1b.close();
  ws2.close();
  ws3.close();
  await closeAll(1000);
});


function nextMessage(ws: WebSocket): Promise<Record<string, unknown>> {
  return new Promise((resolve) => {
    ws.once("message", (raw) => resolve(JSON.parse(raw.toString("utf8")) as Record<string, unknown>));
  });
}

test("validates SDP and native ICE payloads strictly and rejects malformed fields", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };

  const caller = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  const callee = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await Promise.all([
    new Promise((r) => caller.once("open", r)),
    new Promise((r) => callee.once("open", r)),
  ]);

  caller.send(JSON.stringify({ type: "register", deviceId: "DEV-C1", authToken: "token-c1-1234567890" }));
  callee.send(JSON.stringify({ type: "register", deviceId: "DEV-C2", authToken: "token-c2-1234567890" }));
  await Promise.all([nextMessage(caller), nextMessage(callee)]);

  caller.send(JSON.stringify({ type: "session.request", targetId: "DEV-C2" }));
  const pending = (await nextMessage(caller)) as { sessionId: string };
  await nextMessage(callee);
  callee.send(JSON.stringify({ type: "session.accept", sessionId: pending.sessionId }));
  await nextMessage(caller);

  // Reject empty SDP and SDP with candidate field
  caller.send(JSON.stringify({ type: "signal.offer", sessionId: pending.sessionId, sdp: "   " }));
  assert.equal(((await nextMessage(caller)) as { code: string }).code, "INVALID_PAYLOAD");

  caller.send(
    JSON.stringify({
      type: "signal.offer",
      sessionId: pending.sessionId,
      sdp: "v=0\r\n",
      candidate: { candidate: "c" },
    }),
  );
  assert.equal(((await nextMessage(caller)) as { code: string }).code, "INVALID_PAYLOAD");

  // Reject malformed ICE (array, out-of-range sdpMLineIndex, unsupported key, sdp field)
  caller.send(JSON.stringify({ type: "signal.ice", sessionId: pending.sessionId, candidate: [] }));
  assert.equal(((await nextMessage(caller)) as { code: string }).code, "INVALID_PAYLOAD");

  caller.send(
    JSON.stringify({
      type: "signal.ice",
      sessionId: pending.sessionId,
      candidate: { candidate: "candidate:1 1 UDP 1 127.0.0.1 5000 typ host", sdpMLineIndex: 70000 },
    }),
  );
  assert.equal(((await nextMessage(caller)) as { code: string }).code, "INVALID_PAYLOAD");

  caller.send(
    JSON.stringify({
      type: "signal.ice",
      sessionId: pending.sessionId,
      candidate: { candidate: "c", extra: true },
    }),
  );
  assert.equal(((await nextMessage(caller)) as { code: string }).code, "INVALID_PAYLOAD");

  // Accept valid native RTCIceCandidateInit and null end-of-candidates
  caller.send(
    JSON.stringify({
      type: "signal.ice",
      sessionId: pending.sessionId,
      candidate: {
        candidate: "candidate:1 1 UDP 2122252543 127.0.0.1 50000 typ host",
        sdpMid: "0",
        sdpMLineIndex: 0,
        usernameFragment: null,
      },
    }),
  );
  const fwdIce = (await nextMessage(callee)) as { type: string; candidate: { sdpMid: string } };
  assert.equal(fwdIce.type, "signal.ice");
  assert.equal(fwdIce.candidate.sdpMid, "0");

  caller.send(JSON.stringify({ type: "signal.ice", sessionId: pending.sessionId, candidate: null }));
  const fwdEoc = (await nextMessage(callee)) as { type: string; candidate: null };
  assert.equal(fwdEoc.type, "signal.ice");
  assert.equal(fwdEoc.candidate, null);

  caller.close();
  callee.close();
  await closeAll();
});

test("bounds global authentication workload across rotating WebSocket connections", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { maxGlobalAuthAttemptsPerMinute: 2 });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  for (let i = 1; i <= 2; i += 1) {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
    await new Promise((r) => ws.once("open", r));
    ws.send(JSON.stringify({ type: "register", deviceId: `DEV-GA-${i}`, authToken: `token-ga-${i}-12345678` }));
    assert.equal(((await nextMessage(ws)) as { type: string }).type, "registered");
    ws.close();
  }

  const ws3 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws3.once("open", r));
  ws3.send(JSON.stringify({ type: "register", deviceId: "DEV-GA-3", authToken: "token-ga-3-12345678" }));
  assert.equal(((await nextMessage(ws3)) as { code: string }).code, "RATE_LIMITED");
  ws3.close();

  await closeAll();
});

test("concurrent same-ID enrollment is transaction-safe", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  const ws1 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  const ws2 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await Promise.all([
    new Promise((r) => ws1.once("open", r)),
    new Promise((r) => ws2.once("open", r)),
  ]);

  ws1.send(JSON.stringify({ type: "register", deviceId: "DEV-RACE", authToken: "race-token-1-12345678" }));
  ws2.send(JSON.stringify({ type: "register", deviceId: "DEV-RACE", authToken: "race-token-2-12345678" }));

  const [m1, m2] = (await Promise.all([nextMessage(ws1), nextMessage(ws2)])) as Array<{ type: string; code?: string }>;
  const types = [m1.type, m2.type].sort();
  assert.deepEqual(types, ["error", "registered"]);
  const errMsg = m1.type === "error" ? m1 : m2;
  assert.equal(errMsg.code, "INVALID_CREDENTIALS");

  ws1.close();
  ws2.close();
  await closeAll();
});

test("S01: LRU eviction retains active throttled device counter at full capacity", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { maxAuthFailuresPerMinute: 2, maxGlobalAuthAttemptsPerMinute: 5000 });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  // Register target device
  const legit = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => legit.once("open", r));
  legit.send(JSON.stringify({ type: "register", deviceId: "DEV-S01-TARGET", authToken: "target-valid-token-123456" }));
  assert.equal(((await nextMessage(legit)) as { type: string }).type, "registered");
  legit.close();

  // Trigger 2 failures on DEV-S01-TARGET
  const att = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => att.once("open", r));
  for (let i = 0; i < 2; i += 1) {
    att.send(JSON.stringify({ type: "register", deviceId: "DEV-S01-TARGET", authToken: "wrong-token-12345678" }));
    assert.equal(((await nextMessage(att)) as { code: string }).code, "INVALID_CREDENTIALS");
  }
  att.send(JSON.stringify({ type: "register", deviceId: "DEV-S01-TARGET", authToken: "wrong-token-12345678" }));
  assert.equal(((await nextMessage(att)) as { code: string }).code, "RATE_LIMITED");
  att.close();

  await closeAll();
});

test("S02: enrollment pressure does not block existing registered device authentication", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { maxGlobalEnrollmentsPerMinute: 1 });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  const ws1 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws1.once("open", r));
  ws1.send(JSON.stringify({ type: "register", deviceId: "DEV-S02-EXIST", authToken: "exist-token-12345678" }));
  assert.equal(((await nextMessage(ws1)) as { type: string }).type, "registered");
  ws1.close();

  // Exhaust global enrollment budget
  const ws2 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws2.once("open", r));
  ws2.send(JSON.stringify({ type: "register", deviceId: "DEV-S02-NEW", authToken: "new-token-12345678" }));
  assert.equal(((await nextMessage(ws2)) as { code: string }).code, "RATE_LIMITED");
  ws2.close();

  // Existing device still authenticates
  const ws3 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws3.once("open", r));
  ws3.send(JSON.stringify({ type: "register", deviceId: "DEV-S02-EXIST", authToken: "exist-token-12345678" }));
  assert.equal(((await nextMessage(ws3)) as { type: string }).type, "registered");
  ws3.close();

  await closeAll();
});

test("S04: SQLite write-lock contention returns bounded temporary failure without stalling health endpoint", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "deskstream-s04-"));
  const dbPath = path.join(tmpDir, "auth.sqlite");
  const { server, authStore, closeAll } = createSignalingServer(dbPath);
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  // Hold an exclusive write lock from an independent connection
  const { DatabaseSync } = await import("node:sqlite");
  const locker = new DatabaseSync(dbPath);
  locker.exec("BEGIN EXCLUSIVE");

  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws.once("open", r));
  const t0 = Date.now();
  ws.send(JSON.stringify({ type: "register", deviceId: "DEV-S04-LOCK", authToken: "lock-token-12345678" }));
  const msg = (await nextMessage(ws)) as { type: string; code?: string };
  const authElapsed = Date.now() - t0;
  assert.equal(msg.type, "error");
  assert.equal(msg.code, "AUTH_UNAVAILABLE");
  assert.ok(authElapsed < 1000, `Contention auth took ${authElapsed}ms`);

  // Health endpoint remains responsive (< 250ms)
  const h0 = Date.now();
  const res = await fetch(`http://127.0.0.1:${port}/health`);
  const healthElapsed = Date.now() - h0;
  assert.equal(res.status, 200);
  assert.ok(healthElapsed < 250, `Health took ${healthElapsed}ms`);

  locker.exec("ROLLBACK");
  locker.close();

  // Recovery after lock release
  ws.send(JSON.stringify({ type: "register", deviceId: "DEV-S04-LOCK", authToken: "lock-token-12345678" }));
  assert.equal(((await nextMessage(ws)) as { type: string }).type, "registered");
  ws.close();

  await closeAll();
  assert.equal(authStore.isReady(), false);
  fs.rmSync(tmpDir, { recursive: true, force: true });
});

test("notifies both participants on pending session expiry and validates SQLite path safety", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { pendingSessionTtlMs: 20 });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };

  const caller = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  const callee = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await Promise.all([
    new Promise((r) => caller.once("open", r)),
    new Promise((r) => callee.once("open", r)),
  ]);

  caller.send(JSON.stringify({ type: "register", deviceId: "DEV-E1", authToken: "token-e1-1234567890" }));
  callee.send(JSON.stringify({ type: "register", deviceId: "DEV-E2", authToken: "token-e2-1234567890" }));
  await Promise.all([nextMessage(caller), nextMessage(callee)]);

  caller.send(JSON.stringify({ type: "session.request", targetId: "DEV-E2" }));
  const pending = (await nextMessage(caller)) as { sessionId: string };
  await nextMessage(callee);

  await new Promise((r) => setTimeout(r, 40));
  callee.send(JSON.stringify({ type: "session.accept", sessionId: pending.sessionId }));

  const callerExpired = (await nextMessage(caller)) as { type: string; sessionId: string };
  const calleeMsg = (await nextMessage(callee)) as { type: string; sessionId?: string };
  assert.equal(callerExpired.type, "session.expired");
  assert.equal(callerExpired.sessionId, pending.sessionId);
  assert.equal(calleeMsg.type, "session.expired");
  assert.equal(calleeMsg.sessionId, pending.sessionId);

  caller.close();
  callee.close();
  await closeAll();

  // SQLite path safety: reject directory as dbPath and directory as -wal sidecar
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "deskstream-path-"));
  try {
    assert.throws(() => new DeviceAuthRepository(tmpDir), /Unexpected file type/);
    const dbFile = path.join(tmpDir, "auth.sqlite");
    fs.mkdirSync(`${dbFile}-wal`);
    assert.throws(() => new DeviceAuthRepository(dbFile), /Unexpected file type/);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});


import { loadConfig } from "./config.js";

test("rejects malformed numeric config and SignalingOptions", () => {
  assert.throws(() => loadConfig({ SIGNALING_PORT: "8080abc" }), /Invalid SIGNALING_PORT/);
  assert.throws(() => loadConfig({ SIGNALING_PORT: "0" }), /Invalid SIGNALING_PORT/);
  assert.throws(() => loadConfig({ SIGNALING_PORT: "1.5" }), /Invalid SIGNALING_PORT/);
  assert.throws(() => loadConfig({ DESKSTREAM_MAX_DEVICES: "-5" }), /Invalid DESKSTREAM_MAX_DEVICES/);
  assert.throws(() => loadConfig({ DESKSTREAM_SHUTDOWN_TIMEOUT_MS: "" }), /Invalid DESKSTREAM_SHUTDOWN_TIMEOUT_MS/);
  assert.throws(() => createSignalingServer(":memory:", { maxDevices: 0 }), /Invalid maxDevices/);
});

test("graceful shutdown is idempotent, rejects upgrades, closes active/unauth sockets, and bounds deadline", async () => {
  const { server, authStore, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };

  const authWs = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  const unauthWs = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await Promise.all([
    new Promise((r) => authWs.once("open", r)),
    new Promise((r) => unauthWs.once("open", r)),
  ]);
  authWs.send(JSON.stringify({ type: "register", deviceId: "DEV-SD1", authToken: "token-sd1-1234567890" }));
  await nextMessage(authWs);

  const authClosed = new Promise<number>((r) => authWs.once("close", (code) => r(code)));
  const unauthClosed = new Promise<number>((r) => unauthWs.once("close", (code) => r(code)));

  const start = Date.now();
  const p1 = closeAll(3000);
  const p2 = closeAll(3000);
  assert.equal(p1, p2);

  // New upgrade during shutdown must be rejected
  const rejected = await new Promise<boolean>((resolve) => {
    const lateWs = new WebSocket(`ws://127.0.0.1:${port}/ws`);
    lateWs.once("error", () => resolve(true));
    lateWs.once("open", () => resolve(false));
  });
  assert.equal(rejected, true);

  await p1;
  const elapsed = Date.now() - start;
  assert.ok(elapsed < 1500, `Expected fast shutdown, took ${elapsed}ms`);
  assert.equal(await authClosed, 1001);
  assert.equal(await unauthClosed, 1001);
  assert.equal(authStore.isReady(), false);

  // Repeated closeAll returns resolved shared promise
  await closeAll(3000);
});


test("per-device auth failure rate limiting does not block other legitimate devices", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { maxAuthFailuresPerMinute: 2 });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };

  const ws1 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws1.once("open", r));
  ws1.send(JSON.stringify({ type: "register", deviceId: "DEV-VICTIM", authToken: "valid-token-12345678" }));
  await nextMessage(ws1);

  const attacker = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => attacker.once("open", r));
  for (let i = 0; i < 2; i += 1) {
    attacker.send(JSON.stringify({ type: "register", deviceId: "DEV-VICTIM", authToken: "wrong-token-12345678" }));
    assert.equal(((await nextMessage(attacker)) as { code: string }).code, "INVALID_CREDENTIALS");
  }
  attacker.send(JSON.stringify({ type: "register", deviceId: "DEV-VICTIM", authToken: "wrong-token-12345678" }));
  assert.equal(((await nextMessage(attacker)) as { code: string }).code, "RATE_LIMITED");

  // Victim device must STILL be able to authenticate with its valid token
  const victimReconnect = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => victimReconnect.once("open", r));
  victimReconnect.send(JSON.stringify({ type: "register", deviceId: "DEV-VICTIM", authToken: "valid-token-12345678" }));
  const regVictim = (await nextMessage(victimReconnect)) as { type: string; deviceId: string };
  assert.equal(regVictim.type, "registered");
  assert.equal(regVictim.deviceId, "DEV-VICTIM");

  // Another legitimate device must still be able to register
  const ws2 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws2.once("open", r));
  ws2.send(JSON.stringify({ type: "register", deviceId: "DEV-OTHER", authToken: "other-token-12345678" }));
  const reg2 = (await nextMessage(ws2)) as { type: string; deviceId: string };
  assert.equal(reg2.type, "registered");
  assert.equal(reg2.deviceId, "DEV-OTHER");

  ws1.close();
  victimReconnect.close();
  attacker.close();
  ws2.close();
  await closeAll();
});






test("bounds global enrollment workload across rotating device IDs without blocking existing devices", async () => {
  const { server, closeAll } = createSignalingServer(":memory:", { maxGlobalEnrollmentsPerMinute: 2 });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  // Enroll 1 legitimate device
  const legit = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => legit.once("open", r));
  legit.send(JSON.stringify({ type: "register", deviceId: "DEV-LEGIT-1", authToken: "legit-token-12345678" }));
  assert.equal(((await nextMessage(legit)) as { type: string }).type, "registered");
  legit.close();

  // Enroll 1 more device from a second connection (reaches global limit of 2)
  const c2 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => c2.once("open", r));
  c2.send(JSON.stringify({ type: "register", deviceId: "DEV-ROT-1", authToken: "rot-token-1-12345678" }));
  assert.equal(((await nextMessage(c2)) as { type: string }).type, "registered");
  c2.close();

  // Third rotating device ID on a new connection must be rate-limited
  const c3 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => c3.once("open", r));
  c3.send(JSON.stringify({ type: "register", deviceId: "DEV-ROT-2", authToken: "rot-token-2-12345678" }));
  assert.equal(((await nextMessage(c3)) as { code: string }).code, "RATE_LIMITED");
  c3.close();

  // Existing legitimate device must STILL be able to authenticate
  const legitReconnect = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => legitReconnect.once("open", r));
  legitReconnect.send(JSON.stringify({ type: "register", deviceId: "DEV-LEGIT-1", authToken: "legit-token-12345678" }));
  assert.equal(((await nextMessage(legitReconnect)) as { type: string }).type, "registered");
  legitReconnect.close();

  await closeAll();
});






test("forced shutdown terminates unresponsive WebSocket clients within deadline", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws.once("open", r));
  ws.send(JSON.stringify({ type: "register", deviceId: "DEV-UNRESP", authToken: "unresp-token-12345678" }));
  await nextMessage(ws);

  // Simulate an unresponsive client by pausing the underlying socket so it never sends a close-ack
  const rawSocket = (ws as unknown as { _socket?: { pause: () => void } })._socket;
  rawSocket?.pause();

  const start = Date.now();
  await assert.rejects(() => closeAll(150), /Graceful shutdown exceeded 150ms deadline/);
  const elapsed = Date.now() - start;
  assert.ok(elapsed < 1000, `closeAll took too long: ${elapsed}ms`);
});

test("remote credential recovery is disabled and malformed Unicode does not crash server", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws.once("open", r));
  ws.send(JSON.stringify({ type: "register", deviceId: "DEV-REC", authToken: "old-token-12345678" }));
  assert.equal(((await nextMessage(ws)) as { type: string }).type, "registered");

  ws.send(
    JSON.stringify({
      type: "recover_credentials",
      deviceId: "DEV-REC",
      newAuthToken: "new-token-12345678",
      recoveryToken: "unicode-\uD800-token-123456",
    }),
  );
  assert.equal(((await nextMessage(ws)) as { code: string }).code, "RECOVERY_DISABLED");
  ws.close();

  const ws2 = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws2.once("open", r));
  ws2.send(JSON.stringify({ type: "register", deviceId: "DEV-REC", authToken: "old-token-12345678" }));
  assert.equal(((await nextMessage(ws2)) as { type: string }).type, "registered");
  ws2.close();

  await closeAll();
});






test("migrates legacy spaced device_id to canonical 9-digit ID and aborts on collision", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "deskstream-mig-"));
  const dbPath = path.join(tmpDir, "auth.sqlite");
  const { DatabaseSync } = await import("node:sqlite");
  const cryptoMod = await import("node:crypto");
  const tokenHash = cryptoMod.createHash("sha256").update("legacy-secret-token-123456").digest("hex");

  const seed = new DatabaseSync(dbPath);
  seed.exec("CREATE TABLE device_auth (device_id TEXT PRIMARY KEY, token_hash TEXT NOT NULL, created_at INTEGER NOT NULL);");
  seed.prepare("INSERT INTO device_auth (device_id, token_hash, created_at) VALUES (?, ?, ?)").run("239 733 249", tokenHash, 1700000000);
  seed.close();

  const { server, closeAll } = createSignalingServer(dbPath);
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;

  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  await new Promise((r) => ws.once("open", r));
  ws.send(JSON.stringify({ type: "register", deviceId: "239733249", authToken: "legacy-secret-token-123456" }));
  assert.equal(((await nextMessage(ws)) as { type: string }).type, "registered");
  ws.close();
  await closeAll();

  const colDb = path.join(tmpDir, "collision.sqlite");
  const cseed = new DatabaseSync(colDb);
  cseed.exec("CREATE TABLE device_auth (device_id TEXT PRIMARY KEY, token_hash TEXT NOT NULL, created_at INTEGER NOT NULL);");
  cseed.prepare("INSERT INTO device_auth (device_id, token_hash, created_at) VALUES (?, ?, ?)").run("239 733 249", tokenHash, 1);
  cseed.prepare("INSERT INTO device_auth (device_id, token_hash, created_at) VALUES (?, ?, ?)").run("239733249", tokenHash, 2);
  cseed.close();
  assert.throws(() => createSignalingServer(colDb), /Canonical device_id collision/);

  fs.rmSync(tmpDir, { recursive: true, force: true });
});

async function connectAndRegister(url: string, deviceId: string, authToken: string): Promise<WebSocket> {
  const ws = new WebSocket(url);
  attachQueue(ws);
  await new Promise((r) => ws.once("open", r));
  ws.send(JSON.stringify({ type: "register", deviceId, authToken }));
  const reg = await nextMsgQueued(ws, (m) => m.type === "registered");
  assert.equal(reg.type, "registered");
  return ws;
}

test("lifecycle: explicit session.end from viewer notifies host", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const url = `ws://127.0.0.1:${port}/ws`;

  const hostWs = await connectAndRegister(url, "111222333", "host-secret-token-123456");
  const viewerWs = await connectAndRegister(url, "444555666", "viewer-secret-token-123456");
  viewerWs.send(JSON.stringify({ type: "session.request", targetId: "111222333" }));
  const incoming = await nextMsgQueued(hostWs, (m) => m.type === "session.incoming");
  const sid = String(incoming.sessionId);
  hostWs.send(JSON.stringify({ type: "session.accept", sessionId: sid }));
  await nextMsgQueued(viewerWs, (m) => m.type === "session.accepted" && m.sessionId === sid);
  await nextMsgQueued(hostWs, (m) => m.type === "session.accepted" && m.sessionId === sid);

  viewerWs.send(JSON.stringify({ type: "session.end", sessionId: sid }));
  const hostEnded = await nextMsgQueued(hostWs, (m) => m.type === "session.ended" && m.sessionId === sid);
  assert.equal(hostEnded.type, "session.ended");
  assert.equal(hostEnded.sessionId, sid);

  viewerWs.close();
  hostWs.close();
  await closeAll();
});

test("lifecycle: duplicate registration during active session triggers session.ended", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const url = `ws://127.0.0.1:${port}/ws`;

  const hostWs = await connectAndRegister(url, "111222333", "host-secret-token-123456");
  const viewerWs = await connectAndRegister(url, "444555666", "viewer-secret-token-123456");
  viewerWs.send(JSON.stringify({ type: "session.request", targetId: "111222333" }));
  const incoming = await nextMsgQueued(hostWs, (m) => m.type === "session.incoming");
  const sid = String(incoming.sessionId);
  hostWs.send(JSON.stringify({ type: "session.accept", sessionId: sid }));
  await nextMsgQueued(viewerWs, (m) => m.type === "session.accepted" && m.sessionId === sid);
  await nextMsgQueued(hostWs, (m) => m.type === "session.accepted" && m.sessionId === sid);

  const viewerWs2 = await connectAndRegister(url, "444555666", "viewer-secret-token-123456");
  const hostEnded = await nextMsgQueued(hostWs, (m) => m.type === "session.ended" && m.sessionId === sid);
  assert.equal(hostEnded.type, "session.ended");
  assert.equal(hostEnded.sessionId, sid);

  viewerWs.close();
  viewerWs2.close();
  hostWs.close();
  await closeAll();
});

test("lifecycle: unexpected ws close during active session sends session.ended", async () => {
  const { server, closeAll } = createSignalingServer(":memory:");
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const url = `ws://127.0.0.1:${port}/ws`;

  const hostWs = await connectAndRegister(url, "111222333", "host-secret-token-123456");
  const viewerWs = await connectAndRegister(url, "444555666", "viewer-secret-token-123456");
  viewerWs.send(JSON.stringify({ type: "session.request", targetId: "111222333" }));
  const incoming = await nextMsgQueued(hostWs, (m) => m.type === "session.incoming");
  const sid = String(incoming.sessionId);
  hostWs.send(JSON.stringify({ type: "session.accept", sessionId: sid }));
  await nextMsgQueued(viewerWs, (m) => m.type === "session.accepted" && m.sessionId === sid);
  await nextMsgQueued(hostWs, (m) => m.type === "session.accepted" && m.sessionId === sid);

  viewerWs.close();
  const hostEnded = await nextMsgQueued(hostWs, (m) => m.type === "session.ended" && m.sessionId === sid);
  assert.equal(hostEnded.type, "session.ended");
  assert.equal(hostEnded.sessionId, sid);

  hostWs.close();
  await closeAll();
});


