import React from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import "./styles/deskstream-ui.css";
import { RemoteSessionWindow } from "./components/RemoteSessionWindow";
import { ChatWindow } from "./components/ChatWindow";
import { ChatBubbleWindow } from "./components/ChatBubbleWindow";
import { FileTransferWindow } from "./components/FileTransferWindow";

class SessionErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: string | null }
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(err: unknown) {
    return { error: String(err) };
  }
  render() {
    if (this.state.error) {
      return (
        <div style={{ padding: 24, background: "#132238", color: "#fecaca", height: "100vh" }}>
          <h2>Session Window Error</h2>
          <pre style={{ whiteSpace: "pre-wrap" }}>{this.state.error}</pre>
          <button
            type="button"
            onClick={() => {
              invoke("stop_webrtc_session_cmd").catch(() => { });
              invoke("close_session_window_cmd").catch(() => { });
            }}
            style={{
              marginTop: 12,
              padding: "8px 16px",
              background: "#dc2626",
              color: "#fff",
              border: "none",
              borderRadius: 6,
            }}
          >
            Disconnect
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

const injected = (
  window as unknown as {
    __DESKSTREAM_SESSION__?: {
      mode?: string;
      sessionId?: string;
      role?: string;
      localId?: string;
      remoteId?: string;
    };
  }
).__DESKSTREAM_SESSION__;
const params = new URLSearchParams(window.location.search);
const sessionId = injected?.sessionId || params.get("sessionId") || "";
const rawRole = injected?.role || params.get("role") || "viewer";
const role = (rawRole === "host" ? "host" : "viewer") as "host" | "viewer";

const mode = injected?.mode || params.get("mode") || "session";
const resolvedRemoteId = injected?.remoteId || params.get("remoteId") || "";
const resolvedLocalId = injected?.localId || params.get("localId") || "";
const resolvedRemoteName =
  resolvedRemoteId || (sessionId ? "Connected Peer" : "Pending Peer");

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <SessionErrorBoundary>
      {mode === "chat" ? (
        <ChatWindow
          sessionId={sessionId}
          localDeviceId={resolvedLocalId}
          remoteDeviceId={resolvedRemoteId}
          remoteDeviceName={resolvedRemoteName}
        />
      ) : mode === "bubble" ? (
        <ChatBubbleWindow
          sessionId={sessionId}
          localDeviceId={resolvedLocalId}
          remoteDeviceId={resolvedRemoteId}
        />
      ) : mode === "file-transfer" ? (
        <FileTransferWindow remoteDeviceId={resolvedRemoteId} />
      ) : (
        <RemoteSessionWindow
          sessionId={sessionId}
          role={role}
          remoteDeviceName={resolvedRemoteName}
          remoteDeviceId={resolvedRemoteId}
          localDeviceName={resolvedLocalId || "Local Device"}
        onDisconnect={async () => {
          try {
            await emit("deskstream://session-disconnect-requested", { sessionId });
          } catch {
            // ignore
          }
          const timeout = new Promise<void>((resolve) => setTimeout(resolve, 1500));
          await Promise.race([
            invoke("stop_webrtc_session_cmd").catch(() => { }),
            timeout,
          ]);
          try {
            await invoke("close_session_window_cmd");
          } catch {
            // ignore
          }
        }}
        />
      )}
    </SessionErrorBoundary>
  </React.StrictMode>,
);
