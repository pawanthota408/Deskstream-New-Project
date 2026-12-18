import crypto from "node:crypto";
import http from "node:http";
import { WebSocket, WebSocketServer } from "ws";
import { DeviceAuthRepository } from "./auth_store.js";
import { validatePositiveInt } from "./config.js";
import { generateTurnCredentials } from "./turn.js";
const MAX_CONNECTIONS = 200;
const MAX_UNAUTH_CONNECTIONS = 50;
const MAX_SESSIONS = 100;
const MAX_PENDING_PER_DEVICE = 5;
const MAX_BUFFERED_BYTES = 1024 * 1024;
const MAX_AGGREGATE_BUFFERED_BYTES = 16 * 1024 * 1024;
const MAX_REG_PER_MINUTE = 20;
const PENDING_SESSION_TTL_MS = 60_000;
const REGISTRATION_TIMEOUT_MS = 10_000;
const HEARTBEAT_INTERVAL_MS = 30_000;
function normalizeDeviceId(raw) {
    if (typeof raw !== "string")
        return "";
    const trimmed = raw.trim();
    const compact = trimmed.replace(/\s+/g, "");
    if (/^\d{9}$/.test(compact))
        return compact;
    return trimmed;
}
function hashToken(token) {
    return crypto.createHash("sha256").update(token).digest("hex");
}
const ALLOWED_ICE_KEYS = new Set([
    "candidate",
    "sdpMid",
    "sdpMLineIndex",
    "usernameFragment",
]);
function isValidIceCandidate(cand) {
    if (cand === null)
        return true;
    if (!cand || typeof cand !== "object" || Array.isArray(cand))
        return false;
    const obj = cand;
    for (const key of Object.keys(obj)) {
        if (!ALLOWED_ICE_KEYS.has(key))
            return false;
    }
    if (typeof obj.candidate !== "string")
        return false;
    if (obj.sdpMid !== undefined && obj.sdpMid !== null && typeof obj.sdpMid !== "string") {
        return false;
    }
    if (obj.sdpMLineIndex !== undefined && obj.sdpMLineIndex !== null) {
        if (typeof obj.sdpMLineIndex !== "number" ||
            !Number.isInteger(obj.sdpMLineIndex) ||
            obj.sdpMLineIndex < 0 ||
            obj.sdpMLineIndex > 65535) {
            return false;
        }
    }
    if (obj.usernameFragment !== undefined &&
        obj.usernameFragment !== null &&
        typeof obj.usernameFragment !== "string") {
        return false;
    }
    return Buffer.byteLength(JSON.stringify(obj), "utf8") <= 4096;
}
export function createSignalingServer(dbPath, options = {}) {
    const maxBufferedBytes = validatePositiveInt(options.maxBufferedBytes ?? MAX_BUFFERED_BYTES, "maxBufferedBytes", 1);
    const maxAggregateBufferedBytes = validatePositiveInt(options.maxAggregateBufferedBytes ?? MAX_AGGREGATE_BUFFERED_BYTES, "maxAggregateBufferedBytes", 1);
    if (options.maxDevices !== undefined) {
        validatePositiveInt(options.maxDevices, "maxDevices", 1);
    }
    const maxAuthFailuresPerMinute = validatePositiveInt(options.maxAuthFailuresPerMinute ?? 30, "maxAuthFailuresPerMinute", 1);
    const maxRegPerMinute = validatePositiveInt(options.maxRegPerMinute ?? MAX_REG_PER_MINUTE, "maxRegPerMinute", 1);
    const pendingSessionTtlMs = validatePositiveInt(options.pendingSessionTtlMs ?? PENDING_SESSION_TTL_MS, "pendingSessionTtlMs", 1);
    let shuttingDown = false;
    let shutdownPromise = null;
    const regTimers = new Set();
    let aggregatePendingBytes = 0;
    const socketPending = new Map();
    const socketReleases = new Map();
    const releaseSocketPending = (ws) => {
        const releases = socketReleases.get(ws);
        if (releases) {
            for (const rel of Array.from(releases)) {
                rel();
            }
            socketReleases.delete(ws);
        }
        socketPending.delete(ws);
    };
    const sendJson = (ws, payload) => {
        if (ws.readyState !== WebSocket.OPEN)
            return;
        const serialized = JSON.stringify(payload);
        const byteLen = Buffer.byteLength(serialized, "utf8");
        const curSocketPending = socketPending.get(ws) ?? 0;
        if (ws.bufferedAmount + curSocketPending + byteLen > maxBufferedBytes) {
            ws.close(1009, "Outbound buffer limit exceeded");
            return;
        }
        if (aggregatePendingBytes + byteLen > maxAggregateBufferedBytes) {
            ws.close(1009, "Aggregate outbound buffer limit exceeded");
            return;
        }
        aggregatePendingBytes += byteLen;
        socketPending.set(ws, curSocketPending + byteLen);
        let released = false;
        let relSet = socketReleases.get(ws);
        if (!relSet) {
            relSet = new Set();
            socketReleases.set(ws, relSet);
        }
        const release = () => {
            if (released)
                return;
            released = true;
            relSet?.delete(release);
            aggregatePendingBytes = Math.max(0, aggregatePendingBytes - byteLen);
            const cur = socketPending.get(ws) ?? 0;
            if (cur <= byteLen)
                socketPending.delete(ws);
            else
                socketPending.set(ws, cur - byteLen);
        };
        relSet.add(release);
        try {
            ws.send(serialized, (err) => {
                release();
                if (err && ws.readyState === WebSocket.OPEN) {
                    ws.close(1011, "Outbound send failed");
                }
            });
        }
        catch {
            release();
        }
    };
    const sendError = (ws, code, message) => {
        sendJson(ws, { type: "error", code, message });
    };
    const maxGlobalEnrollmentsPerMinute = validatePositiveInt(options.maxGlobalEnrollmentsPerMinute ?? 120, "maxGlobalEnrollmentsPerMinute");
    const maxGlobalAuthAttemptsPerMinute = validatePositiveInt(options.maxGlobalAuthAttemptsPerMinute ?? 600, "maxGlobalAuthAttemptsPerMinute");
    let globalEnrollWindowStart = Date.now();
    let globalEnrollmentsInWindow = 0;
    let globalAuthWindowStart = Date.now();
    let globalAuthAttemptsInWindow = 0;
    const authStore = new DeviceAuthRepository(dbPath, options.maxDevices);
    const authFailuresByDevice = new Map();
    const connections = new Map();
    const sessions = new Map();
    const endDeviceSessions = (deviceId) => {
        for (const [sid, s] of sessions.entries()) {
            if (s.callerId === deviceId || s.calleeId === deviceId) {
                const otherId = s.callerId === deviceId ? s.calleeId : s.callerId;
                const other = connections.get(otherId);
                if (other)
                    sendJson(other.ws, { type: "session.ended", sessionId: sid });
                sessions.delete(sid);
            }
        }
    };
    const expirePendingSession = (sid, s) => {
        if (!sessions.delete(sid))
            return;
        const caller = connections.get(s.callerId);
        if (caller)
            sendJson(caller.ws, { type: "session.expired", sessionId: sid });
        const callee = connections.get(s.calleeId);
        if (callee && s.calleeId !== s.callerId) {
            sendJson(callee.ws, { type: "session.expired", sessionId: sid });
        }
    };
    const server = http.createServer((req, res) => {
        if (shuttingDown) {
            res.writeHead(503, { "Content-Type": "application/json", Connection: "close" });
            res.end(JSON.stringify({ status: "shutting_down", service: "signaling" }));
            return;
        }
        if (req.method === "GET" && req.url === "/health") {
            if (!authStore.isReady()) {
                res.writeHead(503, { "Content-Type": "application/json" });
                res.end(JSON.stringify({ status: "unavailable", service: "signaling" }));
                return;
            }
            const payload = {
                status: "ok",
                service: "signaling",
                timestamp: new Date().toISOString(),
            };
            res.writeHead(200, { "Content-Type": "application/json" });
            res.end(JSON.stringify(payload));
            return;
        }
        res.writeHead(404, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "Not Found" }));
    });
    const wss = new WebSocketServer({ noServer: true, maxPayload: 64 * 1024 });
    const cleanupTimer = setInterval(() => {
        const now = Date.now();
        for (const [sid, s] of sessions.entries()) {
            if (!s.accepted && now - s.createdAt > pendingSessionTtlMs) {
                expirePendingSession(sid, s);
            }
        }
    }, 15_000);
    cleanupTimer.unref();
    const heartbeatTimer = setInterval(() => {
        for (const client of wss.clients) {
            const c = client;
            if (c.isAlive === false) {
                c.terminate();
                continue;
            }
            c.isAlive = false;
            if (c.readyState === WebSocket.OPEN) {
                c.ping();
            }
        }
    }, HEARTBEAT_INTERVAL_MS);
    heartbeatTimer.unref();
    wss.on("close", () => {
        clearInterval(cleanupTimer);
        clearInterval(heartbeatTimer);
    });
    let regWindowStart = Date.now();
    let regAttemptsInWindow = 0;
    wss.on("connection", (ws) => {
        ws.on("error", () => { });
        const extWs = ws;
        extWs.isAlive = true;
        ws.on("pong", () => {
            extWs.isAlive = true;
        });
        const unauthCount = wss.clients.size - connections.size;
        if (wss.clients.size > MAX_CONNECTIONS || unauthCount > MAX_UNAUTH_CONNECTIONS) {
            sendError(ws, "SERVER_BUSY", "Connection limit reached");
            ws.close(1013, "Server busy");
            return;
        }
        const connId = crypto.randomUUID();
        let boundDeviceId = null;
        let msgCount = 0;
        let windowStart = Date.now();
        let authAttemptsInWindow = 0;
        let authWindowStart = Date.now();
        const regTimer = setTimeout(() => {
            regTimers.delete(regTimer);
            if (!boundDeviceId && ws.readyState === WebSocket.OPEN) {
                sendError(ws, "REGISTRATION_TIMEOUT", "Device registration deadline exceeded");
                ws.close(4002, "Registration timeout");
            }
        }, REGISTRATION_TIMEOUT_MS);
        regTimer.unref();
        regTimers.add(regTimer);
        ws.on("error", () => { });
        ws.on("message", (raw) => {
            if (shuttingDown) {
                sendError(ws, "SERVER_SHUTTING_DOWN", "Server is shutting down");
                return;
            }
            const now = Date.now();
            if (now - windowStart > 10_000) {
                windowStart = now;
                msgCount = 0;
            }
            msgCount += 1;
            if (msgCount > 200) {
                sendError(ws, "RATE_LIMITED", "Too many signaling messages");
                return;
            }
            let parsed;
            try {
                parsed = JSON.parse(raw.toString("utf8"));
            }
            catch {
                sendError(ws, "INVALID_JSON", "Malformed JSON payload");
                return;
            }
            if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                sendError(ws, "INVALID_PAYLOAD", "Payload must be a JSON object");
                return;
            }
            const msg = parsed;
            const type = typeof msg.type === "string" ? msg.type : "";
            if (type === "ping") {
                if (boundDeviceId) {
                    const rec = connections.get(boundDeviceId);
                    if (rec && rec.connId === connId)
                        rec.lastSeen = now;
                }
                sendJson(ws, { type: "pong", timestamp: now });
                return;
            }
            if (type === "register") {
                if (boundDeviceId) {
                    sendError(ws, "ALREADY_REGISTERED", "Socket already registered");
                    return;
                }
                const deviceId = normalizeDeviceId(msg.deviceId);
                const authToken = typeof msg.authToken === "string" ? msg.authToken.trim() : "";
                if (!deviceId || deviceId.length > 64 || authToken.length < 16 || authToken.length > 256) {
                    sendError(ws, "INVALID_CREDENTIALS", "Valid deviceId and authToken (>=16 chars) required");
                    return;
                }
                if (now - authWindowStart > 60_000) {
                    authWindowStart = now;
                    authAttemptsInWindow = 0;
                }
                authAttemptsInWindow += 1;
                if (authAttemptsInWindow > 10) {
                    sendError(ws, "RATE_LIMITED", "Too many authentication attempts on this connection");
                    return;
                }
                if (now - globalAuthWindowStart > 60_000) {
                    globalAuthWindowStart = now;
                    globalAuthAttemptsInWindow = 0;
                }
                globalAuthAttemptsInWindow += 1;
                if (globalAuthAttemptsInWindow > maxGlobalAuthAttemptsPerMinute) {
                    sendError(ws, "RATE_LIMITED", "Global authentication rate limit exceeded");
                    return;
                }
                if (now - regWindowStart > 60_000) {
                    regWindowStart = now;
                    regAttemptsInWindow = 0;
                }
                if (now - globalEnrollWindowStart > 60_000) {
                    globalEnrollWindowStart = now;
                    globalEnrollmentsInWindow = 0;
                }
                const tokenHash = hashToken(authToken);
                const allowEnroll = regAttemptsInWindow < maxRegPerMinute &&
                    globalEnrollmentsInWindow < maxGlobalEnrollmentsPerMinute;
                const authResult = authStore.verifyOrRegister(deviceId, tokenHash, allowEnroll);
                if (authResult === "invalid_credentials") {
                    const existingFail = authFailuresByDevice.get(deviceId);
                    if (existingFail && now - existingFail.windowStart <= 60_000 && existingFail.count >= maxAuthFailuresPerMinute) {
                        // Refresh LRU position so active throttled devices are not evicted
                        authFailuresByDevice.delete(deviceId);
                        authFailuresByDevice.set(deviceId, existingFail);
                        sendError(ws, "RATE_LIMITED", "Too many authentication failures");
                        return;
                    }
                    if (authFailuresByDevice.size >= 1000) {
                        for (const [k, v] of authFailuresByDevice.entries()) {
                            if (now - v.windowStart > 60_000)
                                authFailuresByDevice.delete(k);
                        }
                        if (authFailuresByDevice.size >= 1000) {
                            const oldestKey = authFailuresByDevice.keys().next().value;
                            if (oldestKey !== undefined)
                                authFailuresByDevice.delete(oldestKey);
                        }
                    }
                    const currentFail = authFailuresByDevice.get(deviceId);
                    if (!currentFail || now - currentFail.windowStart > 60_000) {
                        authFailuresByDevice.set(deviceId, { count: 1, windowStart: now });
                    }
                    else {
                        currentFail.count += 1;
                        authFailuresByDevice.delete(deviceId);
                        authFailuresByDevice.set(deviceId, currentFail);
                    }
                    sendError(ws, "INVALID_CREDENTIALS", "Device ID already registered with different credentials");
                    return;
                }
                if (authResult === "rate_limited") {
                    sendError(ws, "RATE_LIMITED", "Too many new device enrollments");
                    return;
                }
                if (authResult === "capacity_reached") {
                    sendError(ws, "ENROLLMENT_CAPACITY_REACHED", "Device enrollment capacity reached");
                    return;
                }
                if (authResult === "db_error") {
                    sendError(ws, "AUTH_UNAVAILABLE", "Authentication store unavailable");
                    return;
                }
                if (authResult === "enrolled") {
                    regAttemptsInWindow += 1;
                    globalEnrollmentsInWindow += 1;
                }
                const prevConn = connections.get(deviceId);
                if (prevConn && prevConn.connId !== connId) {
                    endDeviceSessions(deviceId);
                    prevConn.ws.close(4001, "Replaced by newer connection");
                }
                boundDeviceId = deviceId;
                clearTimeout(regTimer);
                regTimers.delete(regTimer);
                connections.set(deviceId, { connId, ws, lastSeen: now });
                sendJson(ws, { type: "registered", deviceId });
                return;
            }
            if (msg.type === "recover_credentials") {
                sendError(ws, "RECOVERY_DISABLED", "Remote credential recovery is disabled");
                return;
            }
            if (!boundDeviceId) {
                sendError(ws, "UNAUTHORIZED", "Register device before sending signaling messages");
                return;
            }
            const activeConn = connections.get(boundDeviceId);
            if (!activeConn || activeConn.connId !== connId) {
                sendError(ws, "STALE_CONNECTION", "Connection superseded");
                ws.close(4001, "Stale connection");
                return;
            }
            if (type === "presence.lookup") {
                const targetId = normalizeDeviceId(msg.targetId);
                const target = connections.get(targetId);
                const online = Boolean(target && target.ws.readyState === WebSocket.OPEN);
                sendJson(ws, { type: "presence.status", targetId, online });
                return;
            }
            if (type === "turn.credentials") {
                const secret = process.env.TURN_SHARED_SECRET ?? "";
                const urls = (process.env.TURN_URLS ?? "")
                    .split(",")
                    .map((s) => s.trim())
                    .filter(Boolean);
                if (!secret || urls.length === 0) {
                    sendError(ws, "TURN_NOT_CONFIGURED", "TURN relay is not configured on this server");
                    return;
                }
                const creds = generateTurnCredentials(boundDeviceId, secret, urls, 300);
                sendJson(ws, { type: "turn.credentials", ...creds });
                return;
            }
            if (type === "session.request") {
                if (sessions.size >= MAX_SESSIONS) {
                    sendError(ws, "SERVER_BUSY", "Session limit reached");
                    return;
                }
                let pendingForDevice = 0;
                for (const s of sessions.values()) {
                    if (!s.accepted && s.callerId === boundDeviceId)
                        pendingForDevice += 1;
                }
                if (pendingForDevice >= MAX_PENDING_PER_DEVICE) {
                    sendError(ws, "RATE_LIMITED", "Too many pending sessions");
                    return;
                }
                const targetId = normalizeDeviceId(msg.targetId);
                if (!targetId || targetId === boundDeviceId) {
                    sendError(ws, "INVALID_TARGET", "Valid remote targetId required");
                    return;
                }
                const target = connections.get(targetId);
                if (!target || target.ws.readyState !== WebSocket.OPEN) {
                    sendError(ws, "TARGET_OFFLINE", "Target device is offline");
                    return;
                }
                const sessionId = crypto.randomUUID();
                sessions.set(sessionId, {
                    sessionId,
                    callerId: boundDeviceId,
                    calleeId: targetId,
                    accepted: false,
                    createdAt: now,
                });
                sendJson(ws, { type: "session.pending", sessionId, targetId });
                sendJson(target.ws, { type: "session.incoming", sessionId, callerId: boundDeviceId });
                return;
            }
            const sessionId = typeof msg.sessionId === "string" ? msg.sessionId : "";
            const session = sessions.get(sessionId);
            if (!session) {
                sendError(ws, "SESSION_NOT_FOUND", "Unknown sessionId");
                return;
            }
            if (boundDeviceId !== session.callerId && boundDeviceId !== session.calleeId) {
                sendError(ws, "FORBIDDEN", "Not a participant in this session");
                return;
            }
            if (!session.accepted && now - session.createdAt > pendingSessionTtlMs) {
                expirePendingSession(sessionId, session);
                sendError(ws, "SESSION_EXPIRED", "Pending session expired");
                return;
            }
            const peerId = boundDeviceId === session.callerId ? session.calleeId : session.callerId;
            const peer = connections.get(peerId);
            if (type === "session.accept" && boundDeviceId === session.calleeId) {
                if (session.accepted) {
                    sendError(ws, "INVALID_STATE", "Session already accepted");
                    return;
                }
                session.accepted = true;
                sendJson(ws, { type: "session.accepted", sessionId });
                if (peer)
                    sendJson(peer.ws, { type: "session.accepted", sessionId });
                return;
            }
            if (type === "session.reject" && boundDeviceId === session.calleeId) {
                if (session.accepted) {
                    sendError(ws, "INVALID_STATE", "Cannot reject an already accepted session");
                    return;
                }
                sessions.delete(sessionId);
                if (peer)
                    sendJson(peer.ws, { type: "session.rejected", sessionId });
                return;
            }
            if (type === "session.end") {
                sessions.delete(sessionId);
                if (peer)
                    sendJson(peer.ws, { type: "session.ended", sessionId });
                return;
            }
            if (type === "signal.offer" || type === "signal.answer" || type === "signal.ice") {
                if (!session.accepted) {
                    sendError(ws, "SESSION_NOT_ACCEPTED", "Session must be accepted before exchanging SDP/ICE");
                    return;
                }
                if (type === "signal.offer" || type === "signal.answer") {
                    if (msg.candidate !== undefined) {
                        sendError(ws, "INVALID_PAYLOAD", "SDP message must not include candidate");
                        return;
                    }
                    if (typeof msg.sdp !== "string" ||
                        msg.sdp.trim().length === 0 ||
                        Buffer.byteLength(msg.sdp, "utf8") > 32 * 1024) {
                        sendError(ws, "INVALID_PAYLOAD", "Valid nonempty SDP string (<= 32 KiB) required");
                        return;
                    }
                }
                if (type === "signal.ice") {
                    if (msg.sdp !== undefined) {
                        sendError(ws, "INVALID_PAYLOAD", "ICE message must not include sdp");
                        return;
                    }
                    if (msg.candidate === undefined || !isValidIceCandidate(msg.candidate)) {
                        sendError(ws, "INVALID_PAYLOAD", "Valid ICE candidate (<= 4 KiB) required");
                        return;
                    }
                }
                if (peer) {
                    const forwarded = {
                        type,
                        sessionId,
                        fromDeviceId: boundDeviceId,
                    };
                    if (typeof msg.sdp === "string")
                        forwarded.sdp = msg.sdp;
                    if (msg.candidate !== undefined)
                        forwarded.candidate = msg.candidate;
                    sendJson(peer.ws, forwarded);
                }
                return;
            }
            sendError(ws, "UNKNOWN_MESSAGE", `Unsupported message type: ${type}`);
        });
        ws.on("close", () => {
            clearTimeout(regTimer);
            regTimers.delete(regTimer);
            releaseSocketPending(ws);
            if (boundDeviceId) {
                const current = connections.get(boundDeviceId);
                if (current && current.connId === connId) {
                    connections.delete(boundDeviceId);
                    for (const [sid, s] of sessions.entries()) {
                        if (s.callerId === boundDeviceId || s.calleeId === boundDeviceId) {
                            const otherId = s.callerId === boundDeviceId ? s.calleeId : s.callerId;
                            const other = connections.get(otherId);
                            if (other)
                                sendJson(other.ws, { type: "session.ended", sessionId: sid });
                            sessions.delete(sid);
                        }
                    }
                }
            }
        });
    });
    server.on("upgrade", (request, socket, head) => {
        if (shuttingDown || wss.clients.size >= MAX_CONNECTIONS) {
            socket.write("HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n");
            socket.destroy();
            return;
        }
        if (request.url === "/ws") {
            wss.handleUpgrade(request, socket, head, (ws) => {
                wss.emit("connection", ws, request);
            });
        }
        else {
            socket.destroy();
        }
    });
    const closeAll = (timeoutMs = 3000) => {
        if (shutdownPromise)
            return shutdownPromise;
        validatePositiveInt(timeoutMs, "timeoutMs", 1);
        shuttingDown = true;
        clearInterval(cleanupTimer);
        clearInterval(heartbeatTimer);
        for (const t of regTimers) {
            clearTimeout(t);
        }
        regTimers.clear();
        for (const client of wss.clients) {
            if (client.readyState === WebSocket.OPEN) {
                client.close(1001, "Server shutting down");
            }
        }
        shutdownPromise = (async () => {
            let timer;
            let timedOut = false;
            const closeWork = new Promise((resolve) => {
                wss.close(() => {
                    server.closeAllConnections?.();
                    server.close(() => resolve());
                });
            });
            const deadline = new Promise((resolve) => {
                timer = setTimeout(() => {
                    timedOut = true;
                    for (const client of wss.clients) {
                        client.terminate();
                    }
                    server.closeAllConnections?.();
                    resolve();
                }, timeoutMs);
            });
            await Promise.race([closeWork, deadline]);
            if (timer)
                clearTimeout(timer);
            for (const client of wss.clients) {
                releaseSocketPending(client);
            }
            aggregatePendingBytes = 0;
            socketPending.clear();
            authStore.close();
            if (timedOut) {
                throw new Error(`Graceful shutdown exceeded ${timeoutMs}ms deadline`);
            }
        })();
        return shutdownPromise;
    };
    return { server, wss, authStore, closeAll };
}
