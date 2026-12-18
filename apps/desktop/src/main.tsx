import React from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import "./styles/deskstream-ui.css";
import App from "./App";
import { RemoteSessionWindow } from "./components/RemoteSessionWindow";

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
              invoke("stop_webrtc_session_cmd").catch(() => {});
              invoke("close_session_window_cmd").catch(() => {});
            }}
            style={{ marginTop: 12, padding: "8px 16px", background: "#dc2626", color: "#fff", border: "none", borderRadius: 6 }}
          >
            Disconnect
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

const params = new URLSearchParams(window.location.search);
const isSessionWindow = params.get("window") === "session";
const sessionId = params.get("sessionId") || "";
const role = (params.get("role") === "host" ? "host" : "viewer") as "host" | "viewer";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {isSessionWindow ? (
      <SessionErrorBoundary>
        <RemoteSessionWindow
          sessionId={sessionId}
          role={role}
          remoteDeviceName="Remote Device"
          remoteDeviceId={sessionId}
          localDeviceName="This PC"
          onDisconnect={async () => {
            try {
              await invoke("stop_webrtc_session_cmd");
            } catch {
              // ignore
            }
            try {
              await invoke("close_session_window_cmd");
            } catch {
              // ignore
            }
          }}
        />
      </SessionErrorBoundary>
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
