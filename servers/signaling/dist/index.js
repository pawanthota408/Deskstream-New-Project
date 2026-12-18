import { createSignalingServer } from "./app.js";
import { loadConfig } from "./config.js";
import { logError, logInfo } from "./logger.js";
const config = loadConfig();
const { server, closeAll } = createSignalingServer(undefined, {
    maxDevices: config.maxDevices,
    maxAuthFailuresPerMinute: config.maxAuthFailuresPerMinute,
    maxRegPerMinute: config.maxRegPerMinute,
    maxBufferedBytes: config.maxBufferedBytes,
    maxAggregateBufferedBytes: config.maxAggregateBufferedBytes,
    pendingSessionTtlMs: config.pendingSessionTtlMs,
});
server.listen(config.port, config.host, () => {
    logInfo("Signaling server listening", {
        host: config.host,
        port: config.port,
        env: config.nodeEnv,
    });
});
let shuttingDown = false;
function shutdown(signal) {
    if (shuttingDown)
        return;
    shuttingDown = true;
    logInfo("Shutting down signaling server", { signal });
    closeAll(config.shutdownTimeoutMs)
        .then(() => process.exit(0))
        .catch((err) => {
        logError("Error during server shutdown", { error: String(err) });
        process.exit(1);
    });
}
process.on("SIGINT", () => shutdown("SIGINT"));
process.on("SIGTERM", () => shutdown("SIGTERM"));
