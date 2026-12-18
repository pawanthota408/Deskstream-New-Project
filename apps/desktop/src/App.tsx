import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";
import {
  ArrowRightIcon,
  CheckIcon,
  CopyIcon,
  FolderTransferIcon,
  HelpIcon,
  HomeIcon,
  MonitorIcon,
  SettingsIcon,
  ShieldCheckIcon,
} from "./components/Icons";
import { RemoteCursorState, RemoteViewport } from "./components/RemoteViewport";
import { RemoteSessionWindow } from "./components/RemoteSessionWindow";
import {
  cancelFileTransfer,
  connectSignaling,
  getAudioStatus,
  getChatMessages,
  getDeviceIdentity,
  getMediaDiagnostics,
  getNativeHealthCheck,
  getQualityProfiles,
  getRemoteControlEnabled,
  getSessionPermissions,
  getSharingDirection,
  listFileTransfers,
  listMonitors,
  offerFileTransfer,
  requestReverseShare,
  respondFileTransfer,
  runWebRtcPrototype,
  sendChatMessage,
  sendSignaling,
  setMicMuted,
  setMicPermission,
  setRemoteControlEnabled,
  startWebRtcSession,
  stopWebRtcSession,
  updateSessionPermissions,
  type AudioStatus,
  type ChatMessage,
  type DeviceIdentity,
  type FileTransferInfo,
  type MediaDiagnostics,
  type MonitorInfo,
  type QualityProfile,
  type SessionPermissions,
  type SharingDirection,
} from "./services/ipc";

type NavTab = "home" | "files" | "settings" | "help" | "session";
type SettingsCategory =
  | "general"
  | "display"
  | "connection"
  | "security"
  | "audio"
  | "file_transfer"
  | "appearance"
  | "notifications"
  | "about";
type ConnectionState = "idle" | "connecting" | "waiting" | "error";

interface RecentConnection {
  deviceId: string;
  deviceName: string;
  lastConnectedAt: string;
}

const RECENT_STORAGE_KEY = "deskstream_recent_connections";

function loadRecentConnections(): RecentConnection[] {
  try {
    const raw = localStorage.getItem(RECENT_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed) ? (parsed as RecentConnection[]) : [];
  } catch {
    return [];
  }
}

export function App() {
  const [tab, setTab] = useState<NavTab>("home");
  const [identity, setIdentity] = useState<DeviceIdentity | null>(null);
  const [perms, setPerms] = useState<SessionPermissions | null>(null);
  const [remoteId, setRemoteId] = useState("");
  const lastRequestedTargetRef = useRef("");
  const pendingAcceptSessionIdRef = useRef<string | null>(null);
  const signalingUrl =
    import.meta.env.VITE_DESKSTREAM_SIGNALING_URL ??
    (import.meta.env.DEV ? "ws://127.0.0.1:8080/ws" : "");
  const [signalingStatus, setSignalingStatus] = useState<"connecting" | "online" | "offline">("connecting");
  const signalingOnline = signalingStatus === "online";
  const [connState, setConnState] = useState<ConnectionState>("idle");
  const [copiedId, setCopiedId] = useState(false);
  const [incomingSession, setIncomingSession] = useState<{ sessionId: string; callerId: string } | null>(null);
  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [sessionRole, setSessionRole] = useState<"host" | "viewer" | null>(null);
  const [recentConnections, setRecentConnections] = useState<RecentConnection[]>(loadRecentConnections);
  const [monitors, setMonitors] = useState<MonitorInfo[]>([]);
  const [profiles, setProfiles] = useState<QualityProfile[]>([]);
  const [selectedMonitor, setSelectedMonitor] = useState<number>(0);
  const [selectedProfile, setSelectedProfile] = useState<string>("balanced");
  const [fitMode, setFitMode] = useState<"fit" | "original">("fit");
  const [sharingPaused, setSharingPaused] = useState(false);
  const [webrtcReport, setWebrtcReport] = useState<Record<string, unknown> | null>(null);
  const [webrtcRunning, setWebrtcRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [settingsCat, setSettingsCat] = useState<SettingsCategory>("general");
  const [audioStatus, setAudioStatus] = useState<AudioStatus | null>(null);
  const [transfers, setTransfers] = useState<FileTransferInfo[]>([]);
  const [filePathInput, setFilePathInput] = useState("");
  const [fileError, setFileError] = useState<string | null>(null);
  const [themePref, setThemePref] = useState<"light" | "dark" | "system">(
    () => (localStorage.getItem("deskstream_theme") as "light" | "dark" | "system") || "light",
  );
  const [autoReconnect, setAutoReconnect] = useState<boolean>(
    () => localStorage.getItem("deskstream_auto_reconnect") !== "false",
  );
  const [chatMessages, setChatMessages] = useState<ChatMessage[]>([]);
  const [chatInput, setChatInput] = useState("");
  const [remoteControlOn, setRemoteControlOn] = useState(false);
  const [micEnabled, setMicEnabled] = useState(false);
  const [remoteCursor, setRemoteCursor] = useState<RemoteCursorState | null>(null);
  const [sharingDir, setSharingDir] = useState<SharingDirection>("idle");
  const [mediaDiag, setMediaDiag] = useState<MediaDiagnostics | null>(null);

  const identityRef = useRef(identity);
  identityRef.current = identity;
  const remoteIdRef = useRef(remoteId);
  remoteIdRef.current = remoteId;
  const incomingSessionRef = useRef(incomingSession);
  incomingSessionRef.current = incomingSession;

  useEffect(() => {
    Promise.all([
      getNativeHealthCheck(),
      getDeviceIdentity().then(setIdentity),
      getSessionPermissions().then(setPerms),
      listMonitors().then(setMonitors),
      getQualityProfiles().then(setProfiles),
      getAudioStatus().then(setAudioStatus).catch(() => { }),
      listFileTransfers().then(setTransfers).catch(() => { }),
      getChatMessages().then(setChatMessages).catch(() => { }),
      getRemoteControlEnabled().then(setRemoteControlOn).catch(() => { }),
      getSharingDirection().then(setSharingDir).catch(() => { }),
    ])
      .then(() => {
        if (!signalingUrl) {
          setSignalingStatus("offline");
          return;
        }
        setSignalingStatus("connecting");
        return connectSignaling(signalingUrl);
      })
      .catch(() => {
        setSignalingStatus("offline");
      });

    const unlistenPromise = listen<string>("signaling-event", (event) => {
      try {
        const msg = JSON.parse(event.payload) as Record<string, unknown>;
        if (msg.type === "registered") setSignalingStatus("online");
        if (msg.type === "session.incoming") {
          setIncomingSession({ sessionId: String(msg.sessionId), callerId: String(msg.callerId) });
        }
        if (msg.type === "session.accepted") {
          const sid = String(msg.sessionId);
          setActiveSessionId(sid);
          const isHostAccept = pendingAcceptSessionIdRef.current === sid;
          if (isHostAccept) {
            pendingAcceptSessionIdRef.current = null;
          }
          const role = isHostAccept ? "host" : "viewer";
          setSessionRole(role);
          startWebRtcSession(sid, role)
            .then(setMediaDiag)
            .catch((e) => setError(`WebRTC init failed: ${String(e)}`));
          setConnState("idle");
          setError(null);
          if (!isHostAccept && lastRequestedTargetRef.current) {
            recordRecentConnection(lastRequestedTargetRef.current);
          }
          const resolvedRemoteId = isHostAccept
            ? String(
              incomingSessionRef.current?.callerId ||
              msg.from_device_id ||
              remoteIdRef.current ||
              "",
            )
            : String(
              lastRequestedTargetRef.current ||
              msg.to_device_id ||
              remoteIdRef.current ||
              "",
            );
          invoke("open_session_window_cmd", {
            sessionId: sid,
            role,
            localId: identityRef.current?.device_id || "",
            remoteId: resolvedRemoteId,
          }).catch((e) =>
            setError(`Failed to open session window: ${String(e)}`),
          );
          setTab("home");
        }
        if (msg.type === "session.rejected") {
          setActiveSessionId(null);
          setIncomingSession(null);
          setConnState("error");
          setError("Connection request was declined by the remote device.");
        }
        if (msg.type === "session.ended") {
          const reason = typeof msg.reason === "string" && msg.reason.trim() ? msg.reason : "Remote peer or signaling ended the session.";
          invoke("diag_log_event_cmd", {
            sessionId: String(msg.sessionId || ""),
            role: "client",
            component: "signaling",
            event: "session.ended",
            detail: reason,
          }).catch(() => {});
          setActiveSessionId(null);
          setIncomingSession(null);
          setConnState("error");
          setError(`Session ended: ${reason}`);
          setTab("home");
          stopWebRtcSession().catch(() => { });
          invoke("close_session_window_cmd").catch(() => { });
        }
        if (msg.type === "error") {
          setConnState("error");
          setError(String(msg.message ?? "Signaling error"));
        }
      } catch {
        // ignore malformed event
      }
    });

    const unlistenDisconnectPromise = listen<{ sessionId?: string }>(
      "deskstream://session-disconnect-requested",
      (ev) => {
        const sid = ev.payload?.sessionId || "";
        if (sid) {
          sendSignaling({ type: "session.end", sessionId: sid }).catch(() => { });
        }
        setActiveSessionId(null);
        setIncomingSession(null);
        setConnState("idle");
        setTab("home");
        stopWebRtcSession().catch(() => { });
      },
    );

    return () => {
      unlistenDisconnectPromise.then((fn) => fn()).catch(() => { });
      unlistenPromise.then((fn) => fn()).catch(() => { });
    };
  }, [signalingUrl]);

  const identityRef = useRef(identity);
  identityRef.current = identity;
  const remoteIdRef = useRef(remoteId);
  remoteIdRef.current = remoteId;
  const incomingSessionRef = useRef(incomingSession);
  incomingSessionRef.current = incomingSession;

  useEffect(() => {
    const unlistenPerm = listen<boolean>("control-permission", (event) => {
      setRemoteControlOn(Boolean(event.payload));
    });
    const unlistenCursor = listen<RemoteCursorState>("remote-cursor", (event) => {
      setRemoteCursor(event.payload);
    });
    const unlistenChat = listen<{ id?: string; sender?: string; text?: string }>("chat-message", (event) => {
      const p = event.payload;
      if (p?.text) {
        setChatMessages((prev) => [
          ...prev,
          {
            id: p.id ?? String(Date.now()),
            sender_id: p.sender ?? "remote",
            text: p.text ?? "",
            timestamp_ms: Date.now(),
            status: "delivered",
          },
        ]);
      }
    });
    return () => {
      unlistenPerm.then((fn) => fn()).catch(() => { });
      unlistenCursor.then((fn) => fn()).catch(() => { });
      unlistenChat.then((fn) => fn()).catch(() => { });
    };
  }, []);

  const identityRef = useRef(identity);
  identityRef.current = identity;
  const remoteIdRef = useRef(remoteId);
  remoteIdRef.current = remoteId;
  const incomingSessionRef = useRef(incomingSession);
  incomingSessionRef.current = incomingSession;

  useEffect(() => {
    setChatMessages([]);
    if (!activeSessionId) return;
    const timer = setInterval(() => {
      getMediaDiagnostics().then(setMediaDiag).catch(() => { });
    }, 1000);
    return () => clearInterval(timer);
  }, [activeSessionId]);

  const recordRecentConnection = (targetId: string) => {
    setRecentConnections((prev) => {
      const next: RecentConnection[] = [
        {
          deviceId: targetId,
          deviceName: `Device ${targetId}`,
          lastConnectedAt: new Date().toLocaleString(),
        },
        ...prev.filter((item) => item.deviceId !== targetId),
      ].slice(0, 8);
      try {
        localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(next));
      } catch {
        // ignore storage quota errors
      }
      return next;
    });
  };

  const removeRecentConnection = (deviceId: string) => {
    setRecentConnections((prev) => {
      const next = prev.filter((item) => item.deviceId !== deviceId);
      try {
        localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(next));
      } catch {
        // ignore
      }
      return next;
    });
  };

  const handleConnect = (targetInput?: string) => {
    const target = (targetInput ?? remoteId).trim();
    if (!target) {
      setConnState("error");
      setError("Please enter a remote Device ID.");
      return;
    }
    if (identity && target === identity.device_id) {
      setConnState("error");
      setError("You cannot connect to your own Device ID.");
      return;
    }
    if (!signalingOnline) {
      setConnState("error");
      setError("Signaling server is offline. Unable to initiate connection.");
      return;
    }
    setError(null);
    setConnState("connecting");
    lastRequestedTargetRef.current = target.replace(/\s+/g, "");
    sendSignaling({ type: "session.request", targetId: lastRequestedTargetRef.current })
      .then(() => {
        setConnState("waiting");
      })
      .catch((e: unknown) => {
        setConnState("error");
        setError(String(e));
      });
  };

  const handleCopyId = () => {
    if (!identity) return;
    navigator.clipboard.writeText(identity.device_id).catch(() => { });
    setCopiedId(true);
    setTimeout(() => setCopiedId(false), 1800);
  };

  const handleWindowAction = (action: "minimize" | "maximize" | "close") => {
    try {
      const win = getCurrentWindow();
      if (action === "minimize") void win.minimize();
      if (action === "maximize") void win.toggleMaximize();
      if (action === "close") void win.close();
    } catch {
      // ignore in non-Tauri preview
    }
  };

  const togglePerm = (key: keyof SessionPermissions) => {
    if (!perms) return;
    const next = { ...perms, [key]: !perms[key] };
    updateSessionPermissions(next).then(setPerms).catch((e: unknown) => setError(String(e)));
  };

  // Design tokens
  const bg = "#F1F5F9";
  const cardBg = "#FFFFFF";
  const headingColor = "#1E293B";
  const textColor = "#334155";
  const mutedColor = "#64748B";
  const borderColor = "#E2E8F0";
  const accentRed = "#DC2626";
  const accentRedSoft = "rgba(220, 38, 38, 0.08)";
  const cardShadow = "0 1px 3px rgba(15, 23, 42, 0.06), 0 1px 2px rgba(15, 23, 42, 0.04)";
  const fontFamily = '"Segoe UI", "Inter", system-ui, -apple-system, sans-serif';

  const navItems: Array<{ id: NavTab; label: string; icon: JSX.Element }> = [
    { id: "home", label: "Home", icon: <HomeIcon /> },
    { id: "files", label: "File Transfer", icon: <FolderTransferIcon /> },
    { id: "settings", label: "Settings", icon: <SettingsIcon /> },
    { id: "help", label: "Help & Support", icon: <HelpIcon /> },
  ];

  const statusBadge = {
    online: { label: "Online", dot: "#16A34A", bg: "#F0FDF4", text: "#166534", border: "#BBF7D0" },
    connecting: { label: "Connecting...", dot: "#D97706", bg: "#FFFBEB", text: "#92400E", border: "#FDE68A" },
    offline: { label: "Offline", dot: "#DC2626", bg: "#FEF2F2", text: "#991B1B", border: "#FECACA" },
  }[signalingStatus];

  const urlParams = new URLSearchParams(window.location.search);
  if (urlParams.get("window") === "session") {
    const winSessionId = urlParams.get("sessionId") || "";
    const winRole = (urlParams.get("role") === "host" ? "host" : "viewer") as "host" | "viewer";
    return (
      <RemoteSessionWindow
        sessionId={winSessionId}
        role={winRole}
        remoteDeviceName={remoteId || "Remote Device"}
        remoteDeviceId={remoteId || winSessionId}
        localDeviceName={identity?.device_name || "This PC"}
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
    );
  }

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: "100vh",
        background: bg,
        color: textColor,
        fontFamily,
        userSelect: "none",
      }}
    >
      {/* Top Title Bar */}
      <header
        data-tauri-drag-region
        style={{
          height: 44,
          background: cardBg,
          borderBottom: `1px solid ${borderColor}`,
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 12px 0 16px",
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div
            style={{
              width: 26,
              height: 26,
              borderRadius: 6,
              background: accentRed,
              color: "#FFFFFF",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              fontWeight: 700,
              fontSize: 14,
            }}
          >
            D
          </div>
          <span style={{ fontWeight: 600, fontSize: 14, color: headingColor, letterSpacing: "-0.01em" }}>
            Deskstream
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 2 }}>
          <button
            type="button"
            aria-label="Minimize"
            onClick={() => handleWindowAction("minimize")}
            style={{
              width: 34,
              height: 28,
              border: "none",
              background: "transparent",
              color: mutedColor,
              borderRadius: 6,
              cursor: "pointer",
              fontSize: 14,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            ─
          </button>
          <button
            type="button"
            aria-label="Maximize"
            onClick={() => handleWindowAction("maximize")}
            style={{
              width: 34,
              height: 28,
              border: "none",
              background: "transparent",
              color: mutedColor,
              borderRadius: 6,
              cursor: "pointer",
              fontSize: 12,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            ☐
          </button>
          <button
            type="button"
            aria-label="Close"
            onClick={() => handleWindowAction("close")}
            style={{
              width: 34,
              height: 28,
              border: "none",
              background: "transparent",
              color: mutedColor,
              borderRadius: 6,
              cursor: "pointer",
              fontSize: 13,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            ✕
          </button>
        </div>
      </header>

      {/* Main Body: Sidebar + Content */}
      <div style={{ display: "flex", flex: 1, minHeight: 0 }}>
        {/* Left Sidebar */}
        <aside
          style={{
            width: 224,
            background: cardBg,
            borderRight: `1px solid ${borderColor}`,
            padding: "16px 12px",
            display: "flex",
            flexDirection: "column",
            gap: 4,
            flexShrink: 0,
          }}
        >
          {navItems.map((item) => {
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 10,
                  width: "100%",
                  padding: "10px 12px",
                  borderRadius: 8,
                  border: "none",
                  cursor: "pointer",
                  textAlign: "left",
                  fontSize: 14,
                  fontWeight: active ? 600 : 500,
                  background: active ? accentRedSoft : "transparent",
                  color: active ? accentRed : textColor,
                  transition: "background 0.15s ease",
                }}
              >
                {item.icon}
                <span>{item.label}</span>
              </button>
            );
          })}

          {activeSessionId && (
            <button
              type="button"
              onClick={() => setTab("session")}
              style={{
                marginTop: 8,
                display: "flex",
                alignItems: "center",
                gap: 10,
                width: "100%",
                padding: "10px 12px",
                borderRadius: 8,
                border: `1px solid ${borderColor}`,
                cursor: "pointer",
                textAlign: "left",
                fontSize: 13,
                fontWeight: 600,
                background: tab === "session" ? accentRedSoft : "#F8FAFC",
                color: tab === "session" ? accentRed : headingColor,
              }}
            >
              <MonitorIcon />
              <span>Active Session</span>
            </button>
          )}
        </aside>

        {/* Main Content Area */}
        <main style={{ flex: 1, overflowY: "auto", padding: "28px 32px" }}>
          {incomingSession && (
            <div
              style={{
                background: cardBg,
                border: `1px solid ${accentRed}`,
                borderRadius: 12,
                padding: "14px 18px",
                marginBottom: 20,
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                boxShadow: cardShadow,
              }}
            >
              <div>
                <div style={{ fontWeight: 600, color: headingColor, fontSize: 14 }}>
                  Incoming Connection Request
                </div>
                <div style={{ fontSize: 13, color: mutedColor, marginTop: 2 }}>
                  Device <strong style={{ color: headingColor }}>{incomingSession.callerId}</strong> is requesting access.
                </div>
              </div>
              <div style={{ display: "flex", gap: 8 }}>
                <button
                  type="button"
                  onClick={async () => {
                    const sid = incomingSession.sessionId;
                    try {
                      pendingAcceptSessionIdRef.current = sid;
                      await sendSignaling({ type: "session.accept", sessionId: sid });
                      setActiveSessionId(sid);
                      setSessionRole("host");
                      setIncomingSession(null);
                      setTab("session");
                    } catch (e) {
                      pendingAcceptSessionIdRef.current = null;
                      setError(`Session accept failed: ${String(e)}`);
                    }
                  }}
                  style={{
                    background: "#16A34A",
                    color: "#FFFFFF",
                    border: "none",
                    borderRadius: 8,
                    padding: "8px 14px",
                    fontWeight: 600,
                    fontSize: 13,
                    cursor: "pointer",
                  }}
                >
                  Accept
                </button>
                <button
                  type="button"
                  onClick={() => {
                    sendSignaling({ type: "session.reject", sessionId: incomingSession.sessionId }).catch(() => { });
                    setIncomingSession(null);
                  }}
                  style={{
                    background: "#FFFFFF",
                    color: textColor,
                    border: `1px solid ${borderColor}`,
                    borderRadius: 8,
                    padding: "8px 14px",
                    fontWeight: 500,
                    fontSize: 13,
                    cursor: "pointer",
                  }}
                >
                  Decline
                </button>
              </div>
            </div>
          )}

          {tab === "home" && (
            <div style={{ maxWidth: 960, margin: "0 auto" }}>
              {/* Dashboard Header */}
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "flex-start",
                  gap: 16,
                  marginBottom: 24,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h1
                    style={{
                      margin: 0,
                      fontSize: 28,
                      fontWeight: 700,
                      color: headingColor,
                      letterSpacing: "-0.02em",
                    }}
                  >
                    Connect from anywhere.
                  </h1>
                  <p style={{ margin: "6px 0 0", fontSize: 15, color: mutedColor }}>
                    Secure remote access, made simple.
                  </p>
                </div>

                {/* Signaling Status Pill */}
                <div
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 8,
                    padding: "6px 12px",
                    borderRadius: 999,
                    background: statusBadge.bg,
                    color: statusBadge.text,
                    border: `1px solid ${statusBadge.border}`,
                    fontSize: 13,
                    fontWeight: 600,
                  }}
                >
                  <span
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: "50%",
                      background: statusBadge.dot,
                    }}
                  />
                  <span>{statusBadge.label}</span>
                </div>
              </div>

              {/* Primary Two-Column Cards */}
              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
                  gap: 20,
                  marginBottom: 24,
                }}
              >
                {/* Your Device Card */}
                <section
                  style={{
                    background: cardBg,
                    border: `1px solid ${borderColor}`,
                    borderRadius: 12,
                    padding: 24,
                    boxShadow: cardShadow,
                    display: "flex",
                    flexDirection: "column",
                    justifyContent: "space-between",
                  }}
                >
                  <div>
                    <h2 style={{ margin: 0, fontSize: 17, fontWeight: 600, color: headingColor }}>
                      Your Device
                    </h2>
                    <p style={{ margin: "4px 0 20px", fontSize: 13, color: mutedColor }}>
                      Share this ID to receive a connection.
                    </p>

                    <div
                      style={{
                        background: "#F8FAFC",
                        border: `1px solid ${borderColor}`,
                        borderRadius: 10,
                        padding: "16px 18px",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 12,
                      }}
                    >
                      <span
                        style={{
                          fontSize: 28,
                          fontWeight: 700,
                          letterSpacing: "0.06em",
                          color: headingColor,
                          fontVariantNumeric: "tabular-nums",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {identity?.device_id ?? "Loading..."}
                      </span>

                      <button
                        type="button"
                        onClick={handleCopyId}
                        disabled={!identity}
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                          padding: "8px 12px",
                          borderRadius: 8,
                          border: `1px solid ${borderColor}`,
                          background: "#FFFFFF",
                          color: copiedId ? "#16A34A" : headingColor,
                          fontSize: 13,
                          fontWeight: 600,
                          cursor: identity ? "pointer" : "default",
                        }}
                      >
                        {copiedId ? <CheckIcon /> : <CopyIcon />}
                        <span>{copiedId ? "Copied" : "Copy"}</span>
                      </button>
                    </div>
                  </div>

                  <div
                    style={{
                      marginTop: 18,
                      paddingTop: 14,
                      borderTop: `1px solid ${borderColor}`,
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      fontSize: 13,
                      color: mutedColor,
                    }}
                  >
                    <span>Device Name</span>
                    <span style={{ fontWeight: 600, color: headingColor }}>
                      {identity?.device_name ?? "Loading..."}
                    </span>
                  </div>
                </section>

                {/* Remote Connection Card */}
                <section
                  style={{
                    background: cardBg,
                    border: `1px solid ${borderColor}`,
                    borderRadius: 12,
                    padding: 24,
                    boxShadow: cardShadow,
                    display: "flex",
                    flexDirection: "column",
                    justifyContent: "space-between",
                  }}
                >
                  <div>
                    <h2 style={{ margin: 0, fontSize: 17, fontWeight: 600, color: headingColor }}>
                      Remote Connection
                    </h2>
                    <p style={{ margin: "4px 0 20px", fontSize: 13, color: mutedColor }}>
                      Enter the Device ID you want to access.
                    </p>

                    <div style={{ display: "flex", gap: 10 }}>
                      <input
                        type="text"
                        value={remoteId}
                        onChange={(e) => {
                          setRemoteId(e.target.value);
                          if (connState === "error") {
                            setConnState("idle");
                            setError(null);
                          }
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") handleConnect();
                        }}
                        placeholder="e.g. 482 910 374"
                        aria-label="Remote Device ID"
                        style={{
                          flex: 1,
                          padding: "11px 14px",
                          borderRadius: 8,
                          border: `1px solid ${borderColor}`,
                          fontSize: 15,
                          color: headingColor,
                          background: "#FFFFFF",
                          outline: "none",
                        }}
                      />
                      <button
                        type="button"
                        onClick={() => handleConnect()}
                        disabled={connState === "connecting" || connState === "waiting"}
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 8,
                          padding: "11px 18px",
                          borderRadius: 8,
                          border: "none",
                          background: accentRed,
                          color: "#FFFFFF",
                          fontSize: 14,
                          fontWeight: 600,
                          cursor: connState === "connecting" || connState === "waiting" ? "wait" : "pointer",
                          opacity: connState === "connecting" || connState === "waiting" ? 0.8 : 1,
                        }}
                      >
                        <span>
                          {connState === "connecting"
                            ? "Connecting..."
                            : connState === "waiting"
                              ? "Waiting..."
                              : "Connect"}
                        </span>
                        <ArrowRightIcon />
                      </button>
                    </div>
                  </div>

                  {/* Connection State Feedback */}
                  <div style={{ marginTop: 18, minHeight: 22, fontSize: 13 }}>
                    {connState === "connecting" && (
                      <span style={{ color: "#D97706", fontWeight: 500 }}>
                        Sending connection request...
                      </span>
                    )}
                    {connState === "waiting" && (
                      <span style={{ color: "#2563EB", fontWeight: 500 }}>
                        Waiting for remote device approval...
                      </span>
                    )}
                    {connState === "error" && error && (
                      <span style={{ color: accentRed, fontWeight: 500 }}>{error}</span>
                    )}
                    {connState === "idle" && !signalingOnline && (
                      <span style={{ color: mutedColor }}>
                        Signaling server is currently offline. Local device ready.
                      </span>
                    )}
                    {connState === "idle" && signalingOnline && (
                      <span style={{ color: mutedColor }}>
                        Ready to establish an encrypted peer-to-peer session.
                      </span>
                    )}
                  </div>
                </section>
              </div>

              {/* Recent Connections Section */}
              <section
                style={{
                  background: cardBg,
                  border: `1px solid ${borderColor}`,
                  borderRadius: 12,
                  padding: 24,
                  boxShadow: cardShadow,
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    marginBottom: 16,
                  }}
                >
                  <h2 style={{ margin: 0, fontSize: 17, fontWeight: 600, color: headingColor }}>
                    Recent Connections
                  </h2>
                  {recentConnections.length > 0 && (
                    <span style={{ fontSize: 12, color: mutedColor }}>
                      {recentConnections.length} saved
                    </span>
                  )}
                </div>

                {recentConnections.length === 0 ? (
                  <div
                    style={{
                      padding: "28px 16px",
                      textAlign: "center",
                      background: "#F8FAFC",
                      borderRadius: 10,
                      border: `1px dashed ${borderColor}`,
                    }}
                  >
                    <div style={{ color: mutedColor, marginBottom: 8, display: "flex", justifyContent: "center" }}>
                      <MonitorIcon size={28} />
                    </div>
                    <div style={{ fontSize: 14, fontWeight: 600, color: headingColor }}>
                      No recent connections yet
                    </div>
                    <div style={{ fontSize: 13, color: mutedColor, marginTop: 4 }}>
                      Devices you connect to will appear here for quick access.
                    </div>
                  </div>
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                    {recentConnections.map((item) => (
                      <div
                        key={item.deviceId}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          padding: "12px 14px",
                          borderRadius: 10,
                          border: `1px solid ${borderColor}`,
                          background: "#F8FAFC",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                          <div
                            style={{
                              width: 36,
                              height: 36,
                              borderRadius: 8,
                              background: "#FFFFFF",
                              border: `1px solid ${borderColor}`,
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "center",
                              color: headingColor,
                            }}
                          >
                            <MonitorIcon size={18} />
                          </div>
                          <div>
                            <div style={{ fontSize: 14, fontWeight: 600, color: headingColor }}>
                              {item.deviceName}
                            </div>
                            <div style={{ fontSize: 12, color: mutedColor }}>
                              ID: {item.deviceId} · {item.lastConnectedAt}
                            </div>
                          </div>
                        </div>

                        <div style={{ display: "flex", gap: 8 }}>
                          <button
                            type="button"
                            onClick={() => {
                              setRemoteId(item.deviceId);
                              handleConnect(item.deviceId);
                            }}
                            style={{
                              padding: "7px 14px",
                              borderRadius: 8,
                              border: `1px solid ${borderColor}`,
                              background: "#FFFFFF",
                              color: headingColor,
                              fontSize: 13,
                              fontWeight: 600,
                              cursor: "pointer",
                            }}
                          >
                            Connect
                          </button>
                          <button
                            type="button"
                            aria-label={`Remove ${item.deviceId}`}
                            onClick={() => removeRecentConnection(item.deviceId)}
                            style={{
                              padding: "7px 10px",
                              borderRadius: 8,
                              border: `1px solid ${borderColor}`,
                              background: "#FFFFFF",
                              color: mutedColor,
                              fontSize: 12,
                              cursor: "pointer",
                            }}
                          >
                            Remove
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </section>
            </div>
          )}

          {tab === "files" && (
            <div style={{ maxWidth: 900, margin: "0 auto", background: cardBg, border: `1px solid ${borderColor}`, borderRadius: 12, padding: 24, boxShadow: cardShadow }}>
              <h2 style={{ margin: "0 0 6px", color: headingColor }}>File Transfer</h2>
              <p style={{ margin: "0 0 16px", color: mutedColor, fontSize: 14 }}>
                Stream files over encrypted WebRTC DataChannels with SHA-256 verification.
              </p>
              <div style={{ display: "flex", gap: 10, marginBottom: 14 }}>
                <input
                  type="text"
                  value={filePathInput}
                  onChange={(e) => {
                    setFilePathInput(e.target.value);
                    setFileError(null);
                  }}
                  placeholder="Enter local file path (e.g. C:\Users\dell\Documents\report.pdf)"
                  style={{ flex: 1, padding: "10px 12px", borderRadius: 8, border: `1px solid ${borderColor}`, fontSize: 13 }}
                />
                <button
                  type="button"
                  onClick={() => {
                    if (!filePathInput.trim()) {
                      setFileError("Enter a valid file path.");
                      return;
                    }
                    offerFileTransfer(filePathInput.trim())
                      .then((info) => {
                        setTransfers((prev) => [info, ...prev]);
                        setFilePathInput("");
                      })
                      .catch((e: unknown) => setFileError(String(e)));
                  }}
                  style={{ background: accentRed, color: "#fff", border: "none", borderRadius: 8, padding: "10px 16px", fontWeight: 600, fontSize: 13, cursor: "pointer" }}
                >
                  Send File
                </button>
              </div>
              {fileError && <p style={{ color: accentRed, fontSize: 13, margin: "0 0 12px" }}>{fileError}</p>}
              {transfers.length === 0 ? (
                <div style={{ padding: 24, textAlign: "center", background: "#F8FAFC", borderRadius: 10, border: `1px dashed ${borderColor}`, color: mutedColor, fontSize: 13 }}>
                  No active or recent file transfers.
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  {transfers.map((t) => {
                    const pct = t.total_bytes > 0 ? Math.round((t.transferred_bytes / t.total_bytes) * 100) : 0;
                    return (
                      <div key={t.transfer_id} style={{ padding: 12, borderRadius: 8, border: `1px solid ${borderColor}`, background: "#F8FAFC" }}>
                        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                          <strong style={{ color: headingColor, fontSize: 14 }}>{t.file_name}</strong>
                          <span style={{ fontSize: 12, color: mutedColor }}>{t.status} · {pct}%</span>
                        </div>
                        <div style={{ fontSize: 12, color: mutedColor, marginTop: 4 }}>
                          {t.transferred_bytes} / {t.total_bytes} bytes · SHA-256: {t.sha256_hex.slice(0, 16)}…
                        </div>
                        <div style={{ display: "flex", gap: 8, marginTop: 8 }}>
                          {t.status === "waiting_for_acceptance" && t.direction === "incoming" && (
                            <button type="button" onClick={() => respondFileTransfer(t.transfer_id, true).then(() => listFileTransfers().then(setTransfers))}>
                              Accept
                            </button>
                          )}
                          {(t.status === "waiting_for_acceptance" || t.status === "transferring" || t.status === "accepted") && (
                            <button type="button" onClick={() => cancelFileTransfer(t.transfer_id).then(() => listFileTransfers().then(setTransfers))}>
                              Cancel
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {tab === "settings" && (
            <div style={{ maxWidth: 900, margin: "0 auto", background: cardBg, border: `1px solid ${borderColor}`, borderRadius: 12, padding: 24, boxShadow: cardShadow }}>
              <h2 style={{ margin: "0 0 16px", color: headingColor }}>Settings</h2>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginBottom: 20 }}>
                {(
                  [
                    ["general", "General"],
                    ["display", "Display & Quality"],
                    ["connection", "Connection"],
                    ["security", "Security & Permissions"],
                    ["audio", "Audio"],
                    ["file_transfer", "File Transfer"],
                    ["appearance", "Appearance"],
                    ["notifications", "Notifications"],
                    ["about", "About"],
                  ] as Array<[SettingsCategory, string]>
                ).map(([cat, label]) => (
                  <button
                    key={cat}
                    type="button"
                    onClick={() => setSettingsCat(cat)}
                    style={{
                      padding: "6px 12px",
                      borderRadius: 8,
                      border: `1px solid ${settingsCat === cat ? accentRed : borderColor}`,
                      background: settingsCat === cat ? accentRedSoft : "#FFFFFF",
                      color: settingsCat === cat ? accentRed : textColor,
                      fontSize: 13,
                      fontWeight: 600,
                      cursor: "pointer",
                    }}
                  >
                    {label}
                  </button>
                ))}
              </div>

              {settingsCat === "general" && (
                <div style={{ display: "flex", flexDirection: "column", gap: 12, fontSize: 14 }}>
                  <div><strong>Device Name:</strong> {identity?.device_name ?? "Loading..."}</div>
                  <div><strong>Language:</strong> English (US)</div>
                  <label style={{ color: mutedColor }}>
                    <input type="checkbox" disabled /> Start with Windows (requires installer registry integration — disabled)
                  </label>
                  <label style={{ color: mutedColor }}>
                    <input type="checkbox" disabled /> Minimize to system tray (not yet enabled in this build)
                  </label>
                </div>
              )}

              {settingsCat === "display" && (
                <div style={{ display: "flex", flexDirection: "column", gap: 12, fontSize: 14 }}>
                  <div>
                    <strong>Quality Profile:</strong>{" "}
                    <select value={selectedProfile} onChange={(e) => setSelectedProfile(e.target.value)}>
                      {profiles.map((p) => (
                        <option key={p.id} value={p.id}>{p.label}</option>
                      ))}
                    </select>
                  </div>
                  <div>
                    <strong>Fit Mode:</strong>{" "}
                    <select value={fitMode} onChange={(e) => setFitMode(e.target.value as "fit" | "original")}>
                      <option value="fit">Fit to Window</option>
                      <option value="original">1:1 Original</option>
                    </select>
                  </div>
                </div>
              )}

              {settingsCat === "connection" && (
                <div style={{ display: "flex", flexDirection: "column", gap: 12, fontSize: 14 }}>
                  <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      checked={autoReconnect}
                      onChange={(e) => {
                        setAutoReconnect(e.target.checked);
                        localStorage.setItem("deskstream_auto_reconnect", String(e.target.checked));
                      }}
                    />
                    <span>Automatic reconnection on signaling drop</span>
                  </label>
                  <div style={{ color: mutedColor }}>Mode: P2P-first with TURN relay fallback (automatic)</div>
                </div>
              )}

              {settingsCat === "security" && (
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  {perms ? (
                    (Object.keys(perms) as Array<keyof SessionPermissions>).map((key) => (
                      <label key={key} style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 14, color: headingColor, cursor: "pointer" }}>
                        <input type="checkbox" checked={Boolean(perms[key])} onChange={() => togglePerm(key)} />
                        <span>{String(key).replaceAll("_", " ")}</span>
                      </label>
                    ))
                  ) : (
                    <p style={{ color: mutedColor }}>Loading permissions...</p>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      localStorage.removeItem(RECENT_STORAGE_KEY);
                      setRecentConnections([]);
                    }}
                    style={{ alignSelf: "flex-start", marginTop: 8, padding: "7px 12px", borderRadius: 8, border: `1px solid ${borderColor}`, background: "#FFFFFF", cursor: "pointer", fontSize: 13 }}
                  >
                    Clear Connection History
                  </button>
                </div>
              )}

              {settingsCat === "audio" && (
                <div style={{ display: "flex", flexDirection: "column", gap: 10, fontSize: 14 }}>
                  <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      checked={audioStatus?.permission_granted ?? false}
                      onChange={(e) => setMicPermission(e.target.checked).then(setAudioStatus)}
                    />
                    <span>Allow microphone access</span>
                  </label>
                  <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      checked={audioStatus?.muted ?? true}
                      onChange={(e) => setMicMuted(e.target.checked).then(setAudioStatus)}
                    />
                    <span>Mute microphone</span>
                  </label>
                </div>
              )}

              {settingsCat === "file_transfer" && (
                <div style={{ fontSize: 14, color: textColor }}>
                  Default Download Location: <code>%USERPROFILE%\Downloads\Deskstream</code>
                </div>
              )}

              {settingsCat === "appearance" && (
                <div style={{ fontSize: 14 }}>
                  <strong>Theme:</strong>{" "}
                  <select
                    value={themePref}
                    onChange={(e) => {
                      const v = e.target.value as "light" | "dark" | "system";
                      setThemePref(v);
                      localStorage.setItem("deskstream_theme", v);
                    }}
                  >
                    <option value="light">Light Mode</option>
                    <option value="dark">Dark Mode (coming soon)</option>
                    <option value="system">System</option>
                  </select>
                </div>
              )}

              {settingsCat === "notifications" && (
                <div style={{ fontSize: 14, color: mutedColor }}>
                  Incoming connection and file transfer alerts are enabled by default.
                </div>
              )}

              {settingsCat === "about" && (
                <div style={{ fontSize: 14, display: "flex", flexDirection: "column", gap: 6 }}>
                  <div><strong>Deskstream</strong> v0.7.9</div>
                  <div>Friends Software Solutions · Your Friendly IT Partner</div>
                  <div>Website: https://www.friendssoftwaresolutions.in</div>
                </div>
              )}
            </div>
          )}

          {tab === "help" && (
            <div style={{ maxWidth: 900, margin: "0 auto", background: cardBg, border: `1px solid ${borderColor}`, borderRadius: 12, padding: 24, boxShadow: cardShadow, display: "flex", flexDirection: "column", gap: 18 }}>
              <div>
                <h2 style={{ margin: "0 0 6px", color: headingColor }}>Help & Support</h2>
                <p style={{ margin: 0, color: mutedColor, fontSize: 14 }}>
                  Friends Software Solutions · Your Friendly IT Partner
                </p>
              </div>

              <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))", gap: 12, fontSize: 13 }}>
                <div style={{ padding: 14, borderRadius: 8, background: "#F8FAFC", border: `1px solid ${borderColor}` }}>
                  <strong style={{ color: headingColor }}>Contact Support</strong>
                  <div style={{ marginTop: 6 }}>Phone: +91 99855 17651</div>
                  <div>
                    Email:{" "}
                    <a href="mailto:info@friendssoftwaresolutions.in" style={{ color: accentRed }}>
                      info@friendssoftwaresolutions.in
                    </a>
                  </div>
                  <div>
                    Website:{" "}
                    <a href="https://www.friendssoftwaresolutions.in" target="_blank" rel="noreferrer" style={{ color: accentRed }}>
                      friendssoftwaresolutions.in
                    </a>
                  </div>
                  <div>Location: Ameerpet, Hyderabad, Telangana</div>
                </div>

                <div style={{ padding: 14, borderRadius: 8, background: "#F8FAFC", border: `1px solid ${borderColor}` }}>
                  <strong style={{ color: headingColor }}>Getting Started & Privacy</strong>
                  <p style={{ margin: "6px 0 0", color: mutedColor }}>
                    Share your Device ID from Home to receive a connection. All sessions require explicit approval and use DTLS-SRTP encryption.
                  </p>
                </div>
              </div>

              <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
                <button
                  type="button"
                  onClick={() => {
                    setWebrtcRunning(true);
                    runWebRtcPrototype().then(setWebrtcReport).finally(() => setWebrtcRunning(false));
                  }}
                  disabled={webrtcRunning}
                  style={{ padding: "8px 14px", borderRadius: 8, border: `1px solid ${borderColor}`, background: "#FFFFFF", color: headingColor, fontWeight: 600, fontSize: 13, cursor: "pointer" }}
                >
                  {webrtcRunning ? "Running Diagnostics..." : "Run Connection Diagnostics"}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    const sanitized = {
                      version: "0.6.3",
                      signalingStatus,
                      monitorsCount: monitors.length,
                      recentConnectionsCount: recentConnections.length,
                      timestamp: new Date().toISOString(),
                    };
                    const blob = new Blob([JSON.stringify(sanitized, null, 2)], { type: "application/json" });
                    const url = URL.createObjectURL(blob);
                    const a = document.createElement("a");
                    a.href = url;
                    a.download = "deskstream-diagnostics-sanitized.json";
                    a.click();
                    URL.revokeObjectURL(url);
                  }}
                  style={{ padding: "8px 14px", borderRadius: 8, border: `1px solid ${borderColor}`, background: "#FFFFFF", color: headingColor, fontWeight: 600, fontSize: 13, cursor: "pointer" }}
                >
                  Export Sanitized Diagnostic Log
                </button>
              </div>
              {webrtcReport && (
                <pre style={{ marginTop: 4, padding: 12, background: "#F8FAFC", borderRadius: 8, fontSize: 12, overflow: "auto" }}>
                  {JSON.stringify(webrtcReport, null, 2)}
                </pre>
              )}
            </div>
          )}

          {tab === "session" && (
            <div style={{ maxWidth: 960, margin: "0 auto", background: cardBg, border: `1px solid ${borderColor}`, borderRadius: 12, padding: 20, boxShadow: cardShadow }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 12, flexWrap: "wrap", marginBottom: 12 }}>
                <span style={{ fontWeight: 600, color: headingColor, maxWidth: 260, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>
                  {sessionRole === "host" ? "Sharing Screen" : "Viewing Remote"}: {activeSessionId ?? "None"}
                </span>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
                  <select value={selectedMonitor} onChange={(e) => setSelectedMonitor(Number(e.target.value))}>
                    {monitors.map((m) => (
                      <option key={m.index} value={m.index}>
                        {m.device_name} ({m.width}x{m.height})
                      </option>
                    ))}
                  </select>
                  <select value={selectedProfile} onChange={(e) => setSelectedProfile(e.target.value)}>
                    {profiles.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.label}
                      </option>
                    ))}
                  </select>
                  <button type="button" onClick={() => setFitMode((m) => (m === "fit" ? "original" : "fit"))}>
                    {fitMode === "fit" ? "Fit" : "1:1"}
                  </button>
                  <button type="button" onClick={() => setSharingPaused((p) => !p)}>
                    {sharingPaused ? "Resume" : "Pause"}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      invoke<boolean>("set_mic_enabled_cmd", { enabled: !micEnabled })
                        .then(setMicEnabled)
                        .catch((e) => setError(`Mic toggle failed: ${String(e)}`));
                    }}
                  >
                    {micEnabled ? "Mic On" : "Mic Muted"}
                  </button>
                  {sessionRole === "host" ? (
                    <button
                      type="button"
                      onClick={() => {
                        const next = !remoteControlOn;
                        setRemoteControlEnabled(next).then(setRemoteControlOn).catch(() => { });
                      }}
                    >
                      {remoteControlOn ? "Revoke Control" : "Allow Control"}
                    </button>
                  ) : (
                    <span className="ds-badge">
                      {remoteControlOn ? "Control Allowed" : "View Only"}
                    </span>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      requestReverseShare().then(() => getSharingDirection().then(setSharingDir)).catch(() => { });
                    }}
                  >
                    Reverse Share ({sharingDir})
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      if (activeSessionId) {
                        sendSignaling({ type: "session.end", sessionId: activeSessionId }).catch(() => { });
                      }
                      stopWebRtcSession().catch(() => { });
                      setActiveSessionId(null);
                      setTab("home");
                    }}
                    style={{ background: accentRed, color: "#fff", border: "none", borderRadius: 6, padding: "4px 10px" }}
                  >
                    End Session
                  </button>
                </div>
              </div>
              {sessionRole === "host" ? (
                <div style={{ padding: 28, textAlign: "center", background: "#F8FAFC", borderRadius: 10, border: `1px solid ${borderColor}` }}>
                  <div style={{ fontSize: 16, fontWeight: 600, color: headingColor }}>Sharing Your Screen</div>
                  <div style={{ fontSize: 13, color: mutedColor, marginTop: 6 }}>
                    Monitor {selectedMonitor + 1} · Profile: {selectedProfile} · Session {activeSessionId}
                  </div>
                </div>
              ) : (
                <RemoteViewport active={Boolean(activeSessionId)} paused={sharingPaused} fitMode={fitMode} canControl={sessionRole === "viewer" && remoteControlOn} remoteCursor={remoteCursor} />
              )}
              <div style={{ marginTop: 14, borderTop: `1px solid ${borderColor}`, paddingTop: 12, display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <span style={{ fontSize: 12, color: mutedColor }}>
                  ICE: {mediaDiag?.ice_state ?? "new"} · DTLS: {mediaDiag?.dtls_state ?? "new"} · Codec: {mediaDiag?.negotiated_codec ?? "H264"} · Frames: {mediaDiag?.rendered_frames ?? 0}
                </span>
                <div style={{ display: "flex", gap: 8 }}>
                  <button
                    type="button"
                    onClick={() => getMediaDiagnostics().then(setMediaDiag).catch(() => { })}
                    style={{ fontSize: 12, padding: "4px 10px", borderRadius: 6, border: `1px solid ${borderColor}`, background: "#FFFFFF", cursor: "pointer" }}
                  >
                    Refresh Diagnostics
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      const payload = {
                        version: "0.7.9",
                        signalingStatus,
                        sessionId: activeSessionId,
                        role: sessionRole,
                        diagnostics: mediaDiag,
                      };
                      navigator.clipboard.writeText(JSON.stringify(payload, null, 2)).catch(() => { });
                    }}
                    style={{ fontSize: 12, padding: "4px 10px", borderRadius: 6, border: `1px solid ${borderColor}`, background: "#FFFFFF", cursor: "pointer" }}
                  >
                    Copy Diagnostics
                  </button>
                </div>
              </div>
              <div style={{ marginTop: 14, borderTop: `1px solid ${borderColor}`, paddingTop: 12 }}>
                <div style={{ fontWeight: 600, fontSize: 13, color: headingColor, marginBottom: 6 }}>Session Chat</div>
                <div style={{ maxHeight: 110, overflowY: "auto", fontSize: 12, marginBottom: 8, background: "#F8FAFC", padding: 8, borderRadius: 6 }}>
                  {chatMessages.length === 0 ? (
                    <span style={{ color: mutedColor }}>No messages yet.</span>
                  ) : (
                    chatMessages.map((m) => (
                      <div key={m.id}>
                        <strong>{m.sender_id}:</strong> {m.text} <span style={{ color: mutedColor }}>({m.status})</span>
                      </div>
                    ))
                  )}
                </div>
                <div style={{ display: "flex", gap: 8 }}>
                  <input
                    type="text"
                    value={chatInput}
                    onChange={(e) => setChatInput(e.target.value)}
                    placeholder="Type a message..."
                    style={{ flex: 1, padding: "6px 10px", borderRadius: 6, border: `1px solid ${borderColor}`, fontSize: 13 }}
                  />
                  <button
                    type="button"
                    onClick={() => {
                      if (!chatInput.trim() || !identity) return;
                      sendChatMessage(identity.device_id, chatInput.trim(), Boolean(activeSessionId))
                        .then((msg) => {
                          setChatMessages((prev) => [...prev, msg]);
                          setChatInput("");
                        })
                        .catch(() => { });
                    }}
                    style={{ background: accentRed, color: "#fff", border: "none", borderRadius: 6, padding: "6px 12px", fontSize: 13, fontWeight: 600, cursor: "pointer" }}
                  >
                    Send
                  </button>
                </div>
              </div>
            </div>
          )}
        </main>
      </div>

      {/* Bottom Status Bar */}
      <footer
        style={{
          height: 32,
          background: cardBg,
          borderTop: `1px solid ${borderColor}`,
          padding: "0 16px",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          fontSize: 12,
          color: mutedColor,
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 16 }}>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <span
              style={{
                width: 7,
                height: 7,
                borderRadius: "50%",
                background: statusBadge.dot,
              }}
            />
            <span>Signaling: {statusBadge.label}</span>
          </span>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <ShieldCheckIcon size={13} color="#16A34A" />
            <span>
              {mediaDiag?.dtls_state === "connected"
                ? "DTLS-SRTP Encrypted · Native WebRTC"
                : `DTLS: ${mediaDiag?.dtls_state ?? "idle"} · Native WebRTC`}
            </span>
          </span>
        </div>

        <span>Deskstream V64.12 — Floating Host Controls</span>
      </footer>
    </div>
  );
}
export default App;
