export function logInfo(message: string, meta?: Record<string, unknown>): void {
  console.log(
    JSON.stringify({
      level: "info",
      timestamp: new Date().toISOString(),
      message,
      ...meta,
    }),
  );
}

export function logError(message: string, meta?: Record<string, unknown>): void {
  console.error(
    JSON.stringify({
      level: "error",
      timestamp: new Date().toISOString(),
      message,
      ...meta,
    }),
  );
}
