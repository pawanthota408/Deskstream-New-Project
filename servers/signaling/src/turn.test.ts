import assert from "node:assert/strict";
import test from "node:test";
import { generateTurnCredentials } from "./turn.js";

test("generateTurnCredentials produces time-limited HMAC-SHA1 credentials", () => {
  const creds = generateTurnCredentials(
    "123 456 789",
    "super-secret-key",
    ["turn:turn.example.com:3478?transport=udp"],
    300,
  );
  assert.equal(creds.ttlSeconds, 300);
  assert.match(creds.username, /^\d+:123456789$/);
  assert.ok(creds.credential.length > 10);
  assert.deepEqual(creds.urls, ["turn:turn.example.com:3478?transport=udp"]);
});
