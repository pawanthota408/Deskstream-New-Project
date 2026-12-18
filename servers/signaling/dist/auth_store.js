import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
function validateSafePathComponent(targetPath, allowMissing, expectDir) {
    let stat = null;
    try {
        stat = fs.lstatSync(targetPath);
    }
    catch (err) {
        const code = err.code;
        if (code === "ENOENT" && allowMissing)
            return;
        throw new Error(`Unsafe or inaccessible SQLite path: ${targetPath}`);
    }
    if (stat.isSymbolicLink()) {
        throw new Error(`Refusing symbolic link in SQLite path: ${targetPath}`);
    }
    if (expectDir && !stat.isDirectory()) {
        throw new Error(`Expected directory in SQLite path: ${targetPath}`);
    }
    if (!expectDir && !stat.isFile()) {
        throw new Error(`Unexpected file type for SQLite path: ${targetPath}`);
    }
}
function validateDatabasePath(dbPath) {
    const resolved = path.resolve(dbPath);
    const root = path.parse(resolved).root;
    const rel = path.relative(root, resolved);
    const parts = rel.split(path.sep).filter(Boolean);
    let current = root;
    for (let i = 0; i < parts.length; i += 1) {
        current = path.join(current, parts[i]);
        const isLast = i === parts.length - 1;
        validateSafePathComponent(current, true, !isLast);
    }
    for (const suffix of ["-wal", "-shm"]) {
        validateSafePathComponent(`${resolved}${suffix}`, true, false);
    }
}
export class DeviceAuthRepository {
    db;
    closed = false;
    maxDevices;
    constructor(dbPath = process.env.DESKSTREAM_AUTH_DB ?? ":memory:", maxDevices = Number(process.env.DESKSTREAM_MAX_DEVICES ?? 10000)) {
        if (process.env.NODE_ENV === "production" && (!dbPath || dbPath === ":memory:")) {
            throw new Error("Production requires DESKSTREAM_AUTH_DB to be a persistent file path (not :memory:)");
        }
        if (!Number.isSafeInteger(maxDevices) || maxDevices < 1) {
            throw new Error("DESKSTREAM_MAX_DEVICES must be a positive safe integer");
        }
        this.maxDevices = maxDevices;
        if (process.platform !== "win32") {
            process.umask(0o077);
        }
        if (dbPath !== ":memory:") {
            validateDatabasePath(dbPath);
            const dir = path.dirname(dbPath);
            fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
            validateDatabasePath(dbPath);
            if (process.platform !== "win32") {
                fs.chmodSync(dir, 0o700);
            }
        }
        this.db = new DatabaseSync(dbPath);
        this.db.exec(`
      PRAGMA busy_timeout = 100;
      PRAGMA journal_mode = WAL;
      CREATE TABLE IF NOT EXISTS device_auth (
        device_id TEXT PRIMARY KEY,
        token_hash TEXT NOT NULL,
        created_at INTEGER NOT NULL
      );
    `);
        try {
            this.migrateLegacyDeviceIds();
        }
        catch (err) {
            this.db.close();
            throw err;
        }
        if (dbPath !== ":memory:" && process.platform !== "win32") {
            for (const suffix of ["", "-wal", "-shm"]) {
                const target = `${dbPath}${suffix}`;
                if (fs.existsSync(target)) {
                    fs.chmodSync(target, 0o600);
                }
            }
        }
    }
    migrateLegacyDeviceIds() {
        const rows = this.db
            .prepare("SELECT device_id FROM device_auth")
            .all();
        const toMigrate = [];
        const seenCanonical = new Set();
        for (const r of rows) {
            const compact = r.device_id.replace(/\s+/g, "");
            const canonical = /^\d{9}$/.test(compact) ? compact : r.device_id.trim();
            if (seenCanonical.has(canonical)) {
                throw new Error(`Canonical device_id collision detected during migration: ${canonical}`);
            }
            seenCanonical.add(canonical);
            if (canonical !== r.device_id) {
                toMigrate.push({ oldId: r.device_id, newId: canonical });
            }
        }
        if (toMigrate.length === 0)
            return;
        this.db.exec("BEGIN IMMEDIATE");
        try {
            const stmt = this.db.prepare("UPDATE device_auth SET device_id = ? WHERE device_id = ?");
            for (const item of toMigrate) {
                stmt.run(item.newId, item.oldId);
            }
            this.db.exec("COMMIT");
        }
        catch (err) {
            try {
                this.db.exec("ROLLBACK");
            }
            catch {
                // ignore
            }
            throw err;
        }
    }
    isReady() {
        if (this.closed)
            return false;
        try {
            this.db.prepare("SELECT 1").get();
            return true;
        }
        catch {
            return false;
        }
    }
    verifyOrRegister(deviceId, tokenHash, allowEnroll = true) {
        if (this.closed)
            return "db_error";
        if (!/^[0-9a-f]{64}$/i.test(tokenHash))
            return "invalid_credentials";
        try {
            const select = this.db.prepare("SELECT token_hash FROM device_auth WHERE device_id = ?");
            const existing = select.get(deviceId);
            if (existing) {
                if (!/^[0-9a-f]{64}$/i.test(existing.token_hash)) {
                    return "db_error";
                }
                const a = Buffer.from(existing.token_hash, "hex");
                const b = Buffer.from(tokenHash, "hex");
                return a.length === b.length && crypto.timingSafeEqual(a, b)
                    ? "authenticated"
                    : "invalid_credentials";
            }
            if (!allowEnroll) {
                return "rate_limited";
            }
            this.db.exec("BEGIN IMMEDIATE");
            try {
                const recheck = this.db
                    .prepare("SELECT token_hash FROM device_auth WHERE device_id = ?")
                    .get(deviceId);
                if (recheck) {
                    this.db.exec("ROLLBACK");
                    const a = Buffer.from(recheck.token_hash, "hex");
                    const b = Buffer.from(tokenHash, "hex");
                    return a.length === b.length && crypto.timingSafeEqual(a, b)
                        ? "authenticated"
                        : "invalid_credentials";
                }
                const countRow = this.db.prepare("SELECT COUNT(*) AS cnt FROM device_auth").get();
                if (countRow.cnt >= this.maxDevices) {
                    this.db.exec("ROLLBACK");
                    return "capacity_reached";
                }
                this.db
                    .prepare("INSERT INTO device_auth (device_id, token_hash, created_at) VALUES (?, ?, ?)")
                    .run(deviceId, tokenHash, Date.now());
                this.db.exec("COMMIT");
                return "enrolled";
            }
            catch {
                try {
                    this.db.exec("ROLLBACK");
                }
                catch {
                    // ignore rollback error
                }
                return "db_error";
            }
        }
        catch {
            return "db_error";
        }
    }
    recoverDeviceCredential(deviceId, newTokenHash) {
        if (this.closed)
            return "db_error";
        if (!/^[0-9a-f]{64}$/i.test(newTokenHash))
            return "invalid_credentials";
        try {
            this.db.exec("BEGIN IMMEDIATE");
            try {
                const existing = this.db
                    .prepare("SELECT device_id FROM device_auth WHERE device_id = ?")
                    .get(deviceId);
                if (!existing) {
                    this.db.exec("ROLLBACK");
                    return "not_found";
                }
                this.db
                    .prepare("UPDATE device_auth SET token_hash = ? WHERE device_id = ?")
                    .run(newTokenHash, deviceId);
                this.db.exec("COMMIT");
                return "recovered";
            }
            catch {
                try {
                    this.db.exec("ROLLBACK");
                }
                catch {
                    // ignore
                }
                return "db_error";
            }
        }
        catch {
            return "db_error";
        }
    }
    close() {
        if (!this.closed) {
            this.closed = true;
            this.db.close();
        }
    }
}
