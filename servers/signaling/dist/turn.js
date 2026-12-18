import crypto from "node:crypto";
export function generateTurnCredentials(deviceId, sharedSecret, urls, ttlSeconds = 300) {
    const expiry = Math.floor(Date.now() / 1000) + ttlSeconds;
    const username = `${expiry}:${deviceId.replace(/\s+/g, "")}`;
    const credential = crypto
        .createHmac("sha1", sharedSecret)
        .update(username)
        .digest("base64");
    return { urls, username, credential, ttlSeconds };
}
