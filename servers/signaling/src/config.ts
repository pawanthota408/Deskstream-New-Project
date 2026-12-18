export interface SignalingConfig {
  nodeEnv: string;
  host: string;
  port: number;
  logLevel: string;
  maxDevices: number;
  maxAuthFailuresPerMinute: number;
  maxRegPerMinute: number;
  maxBufferedBytes: number;
  maxAggregateBufferedBytes: number;
  pendingSessionTtlMs: number;
  shutdownTimeoutMs: number;
}

export function parseStrictInt(
  raw: string | undefined,
  defaultValue: number,
  name: string,
  min: number,
  max: number = Number.MAX_SAFE_INTEGER,
): number {
  if (raw === undefined) return defaultValue;
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    throw new Error(`Invalid ${name}: ${raw}`);
  }
  const value = Number(trimmed);
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`Invalid ${name}: ${raw}`);
  }
  return value;
}

export function validatePositiveInt(value: number, name: string, min = 1, max = Number.MAX_SAFE_INTEGER): number {
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`Invalid ${name}: ${value}`);
  }
  return value;
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): SignalingConfig {
  return {
    nodeEnv: env.NODE_ENV ?? "development",
    host: env.SIGNALING_HOST ?? "127.0.0.1",
    port: parseStrictInt(env.SIGNALING_PORT, 8080, "SIGNALING_PORT", 1, 65535),
    logLevel: env.LOG_LEVEL ?? "info",
    maxDevices: parseStrictInt(env.DESKSTREAM_MAX_DEVICES, 10000, "DESKSTREAM_MAX_DEVICES", 1, 10_000_000),
    maxAuthFailuresPerMinute: parseStrictInt(
      env.DESKSTREAM_MAX_AUTH_FAILURES_PER_MINUTE,
      30,
      "DESKSTREAM_MAX_AUTH_FAILURES_PER_MINUTE",
      1,
      10_000,
    ),
    maxRegPerMinute: parseStrictInt(
      env.DESKSTREAM_MAX_REG_PER_MINUTE,
      20,
      "DESKSTREAM_MAX_REG_PER_MINUTE",
      1,
      10_000,
    ),
    maxBufferedBytes: parseStrictInt(
      env.DESKSTREAM_MAX_BUFFERED_BYTES,
      1024 * 1024,
      "DESKSTREAM_MAX_BUFFERED_BYTES",
      1024,
      67_108_864,
    ),
    maxAggregateBufferedBytes: parseStrictInt(
      env.DESKSTREAM_MAX_AGGREGATE_BUFFERED_BYTES,
      16 * 1024 * 1024,
      "DESKSTREAM_MAX_AGGREGATE_BUFFERED_BYTES",
      1024,
      268_435_456,
    ),
    pendingSessionTtlMs: parseStrictInt(
      env.DESKSTREAM_PENDING_SESSION_TTL_MS,
      60_000,
      "DESKSTREAM_PENDING_SESSION_TTL_MS",
      10,
      3_600_000,
    ),
    shutdownTimeoutMs: parseStrictInt(
      env.DESKSTREAM_SHUTDOWN_TIMEOUT_MS,
      3000,
      "DESKSTREAM_SHUTDOWN_TIMEOUT_MS",
      100,
      60_000,
    ),
  };
}
