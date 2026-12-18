import crypto from "node:crypto";

export interface TurnCredentials {
  urls: string[];
  username: string;
  credential: string;
  ttlSeconds: number;
}

export function generateTurnCredentials(
  deviceId: string,
  sharedSecret: string,
  urls: string[],
  ttlSeconds = 300,
): TurnCredentials {
  const expiry = Math.floor(Date.now() / 1000) + ttlSeconds;
  const username = `${expiry}:${deviceId.replace(/\s+/g, "")}`;
  const credential = crypto
    .createHmac("sha1", sharedSecret)
    .update(username)
    .digest("base64");
  return { urls, username, credential, ttlSeconds };
}
