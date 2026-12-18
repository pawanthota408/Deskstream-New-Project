import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;

function validateProductionSignalingEndpoint(): Plugin {
  return {
    name: "deskstream-validate-signaling-endpoint",
    configResolved(config) {
      if (config.command !== "build") return;
      const raw = (process.env.VITE_DESKSTREAM_SIGNALING_URL ?? "").trim();
      if (!raw) {
        throw new Error(
          "Production build requires VITE_DESKSTREAM_SIGNALING_URL (e.g. wss://signal.example.com/ws).",
        );
      }
      let parsed: URL;
      try {
        parsed = new URL(raw);
      } catch {
        throw new Error(`Malformed VITE_DESKSTREAM_SIGNALING_URL: ${raw}`);
      }
      if (parsed.protocol !== "wss:") {
        throw new Error(`Production VITE_DESKSTREAM_SIGNALING_URL must use wss: (got: ${parsed.protocol})`);
      }
      if (parsed.username || parsed.password) {
        throw new Error("Production VITE_DESKSTREAM_SIGNALING_URL must not contain embedded credentials.");
      }
      const h = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "");
      if (
        h === "localhost" ||
        h === "::1" ||
        h === "::" ||
        h === "0.0.0.0" ||
        h.startsWith("127.") ||
        h.startsWith("169.254.") ||
        h.startsWith("10.") ||
        h.startsWith("192.168.") ||
        /^172\.(1[6-9]|2\d|3[01])\./.test(h) ||
        h.startsWith("fe80:") ||
        h.startsWith("fc") ||
        h.startsWith("fd")
      ) {
        throw new Error(`Production VITE_DESKSTREAM_SIGNALING_URL cannot use loopback, link-local, or private IP: ${h}`);
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), validateProductionSignalingEndpoint()],
  build: {
    rollupOptions: {
      input: {
        main: "index.html",
        session: "session.html",
      },
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
