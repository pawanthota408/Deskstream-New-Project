import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { RemoteViewport } from "./RemoteViewport";

interface RemoteSessionWindowProps {
  sessionId: string;
  role: "host" | "viewer";
  remoteDeviceName: string;
  remoteDeviceId: string;
  localDeviceName: string;
  onDisconnect: () => Promise<void> | void;
}

export const RemoteSessionWindow: React.FC<RemoteSessionWindowProps> = ({
  role,
  remoteDeviceName,
  remoteDeviceId,
  localDeviceName,
  onDisconnect,
}) => {
  const [panelOpen, setPanelOpen] = useState(true);
  const [micEnabled, setMicEnabled] = useState(false);
  const [speakerMuted, setSpeakerMuted] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const [fitMode, setFitMode] = useState<"fit" | "original">("fit");
  const [qualityMode, setQualityMode] = useState<"speed" | "balanced" | "high" | "auto">("speed");
  const [hostExpanded, setHostExpanded] = useState(false);
  const [chatOpen, setChatOpen] = useState(false);
  const [pendingOffers, setPendingOffers] = useState<
    Array<{
      id: string;
      senderId: string;
      fileName: string;
      fileSize: number;
    }>
  >([]);
  const incomingFileOffer = pendingOffers[0] ?? null;
  const [transfers, setTransfers] = useState<
    Array<{
      transfer_id: string;
      file_name: string;
      total_bytes: number;
      transferred_bytes: number;
      speed_bytes_per_sec?: number;
      direction: "outgoing" | "incoming";
      status: string;
      saved_path?: string | null;
      error?: string | null;
    }>
  >([]);
  const [fileOpen, setFileOpen] = useState(false);
  const [chatInput, setChatInput] = useState("");
  const [chatMessages, setChatMessages] = useState<
    Array<{
      id: string;
      sender_id?: string;
      sender?: string;
      text: string;
      status: string;
      timestamp_ms?: number;
      direction?: "outgoing" | "incoming";
    }>
  >([]);
  const [filePathInput, setFilePathInput] = useState("");
  const [actionError, setActionError] = useState<string | null>(null);

  const closingRef = useRef(false);
  const chatEndRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (chatOpen) {
      chatEndRef.current?.scrollIntoView({ behavior: "smooth" });
    }
  }, [chatMessages, chatOpen]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let unlistenOffer: (() => void) | undefined;
    import("@tauri-apps/api/event").then(({ listen }) => {
      listen<{ mode?: string; id?: string }>("quality-ack", (event) => {
        const mode = event.payload?.mode || event.payload?.id;
        if (
          mode === "speed" ||
          mode === "balanced" ||
          mode === "high" ||
          mode === "auto"
        ) {
          setQualityMode(mode);
        }
      }).then((fn) => {
        unlisten = fn;
      });
      listen<{
        id: string;
        sender_id?: string;
        name?: string;
        file_name?: string;
        size?: number;
        total_bytes?: number;
      }>("file-offer", (event) => {
        const p = event.payload;
        const fileName = p?.name || p?.file_name;
        const fileSize = p?.size ?? p?.total_bytes ?? 0;
        if (p?.id && fileName) {
          setPendingOffers((prev) =>
            prev.some((o) => o.id === p.id)
              ? prev
              : [
                  ...prev,
                  {
                    id: p.id,
                    senderId: p.sender_id || remoteDeviceName,
                    fileName,
                    fileSize,
                  },
                ],
          );
          if (role === "host") {
            toggleHostExpanded(true);
          }
        }
      }).then((fn) => {
        unlistenOffer = fn;
      });
      invoke<typeof transfers>("list_file_transfers_cmd")
        .then((list) => setTransfers(list))
        .catch(() => {});
      listen<(typeof transfers)[number]>("file-transfer-updated", (event) => {
        const item = event.payload;
        if (!item?.transfer_id) return;
        setTransfers((prev) => {
          const idx = prev.findIndex((t) => t.transfer_id === item.transfer_id);
          if (idx >= 0) {
            const next = [...prev];
            next[idx] = item;
            return next;
          }
          return [item, ...prev];
        });
      }).then((fn) => {
        unlistenTransfer = fn;
      });
    });
    let unlistenTransfer: (() => void) | null = null;
    return () => {
      if (unlisten) unlisten();
      if (unlistenOffer) unlistenOffer();
      if (unlistenTransfer) unlistenTransfer();
    };
  }, [remoteDeviceName, role]);

  const handleSendChat = () => {
    const text = chatInput.trim();
    if (!text) return;
    setChatInput("");
    const localName = localDeviceName || "local";
    invoke("send_chat_message_cmd", {
      senderId: localName,
      text,
      authorized: true,
    })
      .then(() =>
        setChatMessages((prev) => [
          ...prev,
          {
            id: String(Date.now()),
            sender_id: localName,
            text,
            status: "Sent",
            timestamp_ms: Date.now(),
            direction: "outgoing",
          },
        ]),
      )
      .catch((e) => {
        setActionError(`Chat send failed: ${String(e)}`);
        setChatMessages((prev) => [
          ...prev,
          {
            id: String(Date.now()),
            sender_id: "System",
            text: `Send failed: ${String(e)}`,
            status: "Failed",
            timestamp_ms: Date.now(),
          },
        ]);
      });
  };

  useEffect(() => {
    const timer = setInterval(() => setElapsedSec((s) => s + 1), 1000);
    return () => clearInterval(timer);
  }, []);

  useEffect(() => {
    const poll = setInterval(() => {
      invoke<Array<{ id: string; sender: string; text: string; status: string }>>(
        "get_chat_messages_cmd",
      )
        .then((msgs) => {
          if (Array.isArray(msgs)) setChatMessages(msgs);
        })
        .catch(() => {});
    }, 500);
    return () => clearInterval(poll);
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    getCurrentWindow()
      .onCloseRequested(async (event) => {
        if (closingRef.current) return;
        closingRef.current = true;
        event.preventDefault();
        await onDisconnect();
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      if (unlisten) unlisten();
    };
  }, [onDisconnect]);

  const formatDuration = (sec: number) => {
    const m = Math.floor(sec / 60)
      .toString()
      .padStart(2, "0");
    const s = (sec % 60).toString().padStart(2, "0");
    return `${m}:${s}`;
  };

  const toggleMic = async () => {
    const next = !micEnabled;
    try {
      const actual = await invoke<boolean>("set_mic_enabled_cmd", { enabled: next });
      setMicEnabled(actual);
      setActionError(null);
    } catch (e) {
      setActionError(`Microphone error: ${String(e)}`);
    }
  };

  const toggleSpeaker = async () => {
    const next = !speakerMuted;
    try {
      const status = await invoke<{ muted: boolean }>("set_speaker_muted_cmd", { muted: next });
      setSpeakerMuted(status.muted);
      setActionError(null);
    } catch (e) {
      setActionError(`Speaker error: ${String(e)}`);
    }
  };

  const toggleFullscreen = async () => {
    const next = !isFullscreen;
    try {
      await getCurrentWindow().setFullscreen(next);
      setIsFullscreen(next);
    } catch {
      // Ignore if unsupported
    }
  };

  const toggleHostExpanded = async (next: boolean) => {
    setHostExpanded(next);
    const targetW = next ? 280 : 38;
    const targetH = next ? 440 : 60;
    try {
      const { getCurrentWebviewWindow } = await import("@tauri-apps/api/webviewWindow");
      const { LogicalSize } = await import("@tauri-apps/api/dpi");
      const win = getCurrentWebviewWindow();
      await win.setSize(new LogicalSize(targetW, targetH));
    } catch (err) {
      setActionError(`Window resize failed: ${String(err)}`);
    }
  };

  const handleDragMouseDown = async (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, input, textarea, select, a")) {
      return;
    }
    try {
      await getCurrentWindow().startDragging();
    } catch (err) {
      setActionError(`Window drag failed: ${String(err)}`);
    }
  };

  if (role === "host") {
    if (!hostExpanded) {
      return (
        <div
          data-tauri-drag-region
          onMouseDown={handleDragMouseDown}
          style={{
            width: "100vw",
            height: "100vh",
            background: "rgba(15, 23, 42, 0.94)",
            border: "1px solid rgba(148, 163, 184, 0.35)",
            borderRadius: 10,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            gap: 4,
            cursor: "grab",
            userSelect: "none",
          }}
        >
          <span
            title="Active Screen Sharing"
            style={{
              width: 7,
              height: 7,
              borderRadius: "50%",
              background: "#22c55e",
            }}
          />
          <button
            type="button"
            aria-label="Open Host Controls"
            title="Open Host Controls"
            onClick={() => toggleHostExpanded(true)}
            style={{
              background: "transparent",
              border: "none",
              color: "#f8fafc",
              cursor: "pointer",
              padding: 2,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor">
              <circle cx="12" cy="5" r="2" />
              <circle cx="12" cy="12" r="2" />
              <circle cx="12" cy="19" r="2" />
            </svg>
          </button>
        </div>
      );
    }
    return (
      <div
        style={{
          width: "100vw",
          height: "100vh",
          background: "#0f172a",
          color: "#f8fafc",
          border: "1px solid rgba(148, 163, 184, 0.3)",
          borderRadius: 10,
          display: "flex",
          flexDirection: "column",
          padding: 12,
          gap: 8,
          fontSize: 13,
          boxSizing: "border-box",
        }}
      >
        <div
          data-tauri-drag-region
          onMouseDown={handleDragMouseDown}
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            borderBottom: "1px solid rgba(148,163,184,0.2)",
            paddingBottom: 8,
            cursor: "grab",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={{ fontWeight: 600, fontSize: 12 }}>
              {remoteDeviceName && remoteDeviceName !== "Pending Peer"
                ? remoteDeviceName
                : remoteDeviceId || "Connected Peer"}
            </span>
            <span style={{ fontSize: 10, color: "#4ade80" }}>
              ● Connected · Sharing Screen
            </span>
          </div>
          <button
            type="button"
            aria-label="Collapse Host Controls"
            onClick={() => toggleHostExpanded(false)}
            style={{
              background: "transparent",
              border: "none",
              color: "#94a3b8",
              cursor: "pointer",
              fontSize: 16,
            }}
          >
            ×
          </button>
        </div>
        <button
          type="button"
          className="ds-btn-outline"
          onClick={toggleMic}
          style={{ textAlign: "left", color: "#f8fafc", borderColor: "rgba(148,163,184,0.3)" }}
        >
          {micEnabled ? "Mic On (Mute)" : "Mic Off (Unmute)"}
        </button>
        <button
          type="button"
          disabled
          title="Camera streaming not yet implemented"
          className="ds-btn-outline"
          style={{ textAlign: "left", color: "#64748b", borderColor: "rgba(148,163,184,0.15)", cursor: "not-allowed" }}
        >
          Camera (Coming Soon)
        </button>
        <button
          type="button"
          className="ds-btn-outline"
          onClick={() => invoke("request_reverse_share_cmd").catch(() => {})}
          style={{ textAlign: "left", color: "#f8fafc", borderColor: "rgba(148,163,184,0.3)" }}
        >
          Reverse Screen Sharing
        </button>
        <button
          type="button"
          className="ds-btn-outline"
          onClick={async () => {
            try {
              const { open } = await import("@tauri-apps/plugin-dialog");
              const selected = await open({ multiple: true, directory: false, title: "Select file(s) to send" });
              if (!selected) return;
              const paths = Array.isArray(selected) ? selected : [selected];
              for (const filePath of paths) {
                await invoke("offer_file_transfer_cmd", { filePath });
              }
            } catch (err) {
              setActionError(`File transfer failed: ${String(err)}`);
            }
          }}
          style={{ textAlign: "left", color: "#f8fafc", borderColor: "rgba(148,163,184,0.3)" }}
        >
          File Sharing
        </button>
        <button
          type="button"
          className="ds-btn-outline"
          onClick={() => setChatOpen((v) => !v)}
          style={{ textAlign: "left", color: "#f8fafc", borderColor: "rgba(148,163,184,0.3)" }}
        >
          Chat ({chatMessages.length})
        </button>
        {chatOpen && (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 6,
              background: "rgba(15,23,42,0.85)",
              border: "1px solid rgba(148,163,184,0.25)",
              borderRadius: 6,
              padding: 6,
              maxHeight: 140,
            }}
          >
            <div style={{ overflowY: "auto", flex: 1, fontSize: 11, display: "flex", flexDirection: "column", gap: 4 }}>
              {chatMessages.map((m) => (
                <div key={m.id}>
                  <strong>{m.direction === "outgoing" ? localDeviceName : remoteDeviceName}: </strong>
                  <span>{m.text}</span>
                </div>
              ))}
              <div ref={chatEndRef} />
            </div>
            <div style={{ display: "flex", gap: 4 }}>
              <input
                value={chatInput}
                onChange={(e) => setChatInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    handleSendChat();
                  }
                }}
                placeholder="Message..."
                style={{ flex: 1, fontSize: 11, padding: "4px 6px", borderRadius: 4, border: "1px solid #334155", background: "#1e293b", color: "#f8fafc" }}
              />
              <button type="button" onClick={handleSendChat} style={{ fontSize: 11, padding: "4px 8px", borderRadius: 4, background: "#2563eb", color: "#fff", border: "none", cursor: "pointer" }}>
                Send
              </button>
            </div>
          </div>
        )}
        {incomingFileOffer && (
          <div
            style={{
              background: "#1e293b",
              border: "1px solid #3b82f6",
              borderRadius: 6,
              padding: 8,
              fontSize: 11,
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            <div>
              <strong>File from {incomingFileOffer.senderId}:</strong> {incomingFileOffer.fileName} ({Math.round(incomingFileOffer.fileSize / 1024)} KB)
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                onClick={async () => {
                  const offer = incomingFileOffer;
                  try {
                    const { save } = await import("@tauri-apps/plugin-dialog");
                    const savePath = await save({ defaultPath: offer.fileName, title: "Save received file" });
                    if (!savePath) {
                      await invoke("respond_file_transfer_cmd", { transferId: offer.id, accept: false, savePath: null });
                    } else {
                      await invoke("respond_file_transfer_cmd", { transferId: offer.id, accept: true, savePath });
                    }
                  } catch (err) {
                    setActionError(`Save failed: ${String(err)}`);
                  } finally {
                    setPendingOffers((prev) => prev.filter((o) => o.id !== offer.id));
                  }
                }}
                style={{ flex: 1, background: "#16a34a", color: "#fff", border: "none", borderRadius: 4, padding: "4px 6px", cursor: "pointer" }}
              >
                Accept
              </button>
              <button
                type="button"
                onClick={async () => {
                  const offer = incomingFileOffer;
                  setPendingOffers((prev) => prev.filter((o) => o.id !== offer.id));
                  await invoke("respond_file_transfer_cmd", { transferId: offer.id, accept: false, savePath: null }).catch(() => {});
                }}
                style={{ flex: 1, background: "#dc2626", color: "#fff", border: "none", borderRadius: 4, padding: "4px 6px", cursor: "pointer" }}
              >
                Reject
              </button>
            </div>
          </div>
        )}
        <button
          type="button"
          onClick={onDisconnect}
          style={{
            marginTop: "auto",
            background: "#dc2626",
            color: "#ffffff",
            border: "none",
            borderRadius: 6,
            padding: "8px 12px",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Disconnect
        </button>
      </div>
    );
  }

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100vw",
        height: "100vh",
        background: "#132238",
        color: "#f8fafc",
        overflow: "hidden",
      }}
    >
      {/* Compact Top Connection Bar */}
      <div
        style={{
          height: 44,
          minHeight: 44,
          background: "#0f1c2e",
          borderBottom: "1px solid rgba(255,255,255,0.08)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 16px",
          fontSize: 13,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <span style={{ fontWeight: 700, color: "#ef4444" }}>Deskstream</span>
          <span style={{ color: "#94a3b8" }}>|</span>
          <span style={{ fontWeight: 600 }}>{remoteDeviceName || "Remote Device"}</span>
          <span style={{ color: "#94a3b8" }}>({remoteDeviceId})</span>
          <span
            style={{
              background: "rgba(22, 163, 74, 0.2)",
              color: "#4ade80",
              padding: "2px 8px",
              borderRadius: 999,
              fontSize: 11,
              fontWeight: 600,
            }}
          >
            Connected · {formatDuration(elapsedSec)}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            onClick={() => setFitMode((m) => (m === "fit" ? "original" : "fit"))}
            style={{
              background: "rgba(255,255,255,0.08)",
              color: "#e2e8f0",
              border: "1px solid rgba(255,255,255,0.12)",
              borderRadius: 6,
              padding: "4px 10px",
              fontSize: 12,
              cursor: "pointer",
            }}
          >
            {fitMode === "fit" ? "Fit to Window" : "Actual Size"}
          </button>
          <button
            type="button"
            onClick={() => setPanelOpen((o) => !o)}
            style={{
              background: "rgba(255,255,255,0.08)",
              color: "#e2e8f0",
              border: "1px solid rgba(255,255,255,0.12)",
              borderRadius: 6,
              padding: "4px 10px",
              fontSize: 12,
              cursor: "pointer",
            }}
          >
            {panelOpen ? "Hide Participants" : "Participants"}
          </button>
        </div>
      </div>

      {/* Main Content: Viewport + Right Participant Panel */}
      {actionError && (
        <div
          style={{
            background: "#7f1d1d",
            color: "#fecaca",
            padding: "6px 16px",
            fontSize: 12,
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <span>{actionError}</span>
          <button
            type="button"
            onClick={() => setActionError(null)}
            style={{ background: "transparent", border: "none", color: "#fecaca", cursor: "pointer" }}
          >
            ×
          </button>
        </div>
      )}
      <div style={{ flex: 1, minHeight: 0, display: "flex", position: "relative", padding: 12, gap: 12 }}>
        <div
          style={{
            flex: 1,
            minWidth: 0,
            minHeight: 0,
            background: "#05070b",
            borderRadius: 10,
            overflow: fitMode === "original" ? "auto" : "hidden",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            border: "1px solid rgba(255,255,255,0.08)",
          }}
        >
          {(role as string) === "host" ? (
            <div style={{ textAlign: "center", padding: 32, color: "#cbd5e1" }}>
              <div style={{ fontSize: 18, fontWeight: 700, color: "#4ade80", marginBottom: 8 }}>
                Sharing Your Screen
              </div>
              <div style={{ fontSize: 13, color: "#94a3b8" }}>
                Your desktop is being streamed to {remoteDeviceName || "the remote viewer"}.
              </div>
            </div>
          ) : (
            <RemoteViewport active={true} paused={false} fitMode={fitMode} />
          )}
        </div>

        {panelOpen && (
          <div
            style={{
              width: 240,
              minWidth: 240,
              display: "flex",
              flexDirection: "column",
              gap: 12,
            }}
          >
            <div
              style={{
                background: "#1b2e47",
                border: "1px solid rgba(255,255,255,0.1)",
                borderRadius: 10,
                padding: 14,
              }}
            >
              <div style={{ fontSize: 11, color: "#94a3b8", marginBottom: 6 }}>HOST</div>
              <div style={{ fontWeight: 600, fontSize: 14 }}>
                {(role as string) === "host" ? localDeviceName : remoteDeviceName || "Host PC"}
              </div>
              <div style={{ fontSize: 12, color: "#4ade80", marginTop: 4 }}>Sharing Screen</div>
            </div>
            <div
              style={{
                background: "#1b2e47",
                border: "1px solid rgba(255,255,255,0.1)",
                borderRadius: 10,
                padding: 14,
              }}
            >
              <div style={{ fontSize: 11, color: "#94a3b8", marginBottom: 6 }}>VIEWER</div>
              <div style={{ fontWeight: 600, fontSize: 14 }}>
                {role === "viewer" ? localDeviceName : remoteDeviceName || "Viewer"}
              </div>
              <div style={{ fontSize: 12, color: "#cbd5e1", marginTop: 4 }}>
                Mic: {micEnabled ? "On" : "Muted"}
              </div>
            </div>
          </div>
        )}

        {/* Floating Chat Overlay */}
        {chatOpen && (
          <div className="ds-chat-overlay" style={{ color: "#111827" }}>
            <div
              style={{
                padding: "10px 14px",
                borderBottom: "1px solid #e5e7eb",
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                fontWeight: 600,
                fontSize: 13,
              }}
            >
              <span>Session Chat</span>
              <button
                type="button"
                onClick={() => setChatOpen(false)}
                style={{ border: "none", background: "transparent", cursor: "pointer", fontSize: 16 }}
              >
                ×
              </button>
            </div>
            <div style={{ flex: 1, overflowY: "auto", padding: 12, fontSize: 13, display: "flex", flexDirection: "column", gap: 8 }}>
              {chatMessages.length === 0 ? (
                <div style={{ color: "#6b7280" }}>No messages yet.</div>
              ) : (
                chatMessages.map((m) => {
                  const senderName = m.sender_id || m.sender || "Remote";
                  const isLocal = m.direction === "outgoing";
                  const timeStr = m.timestamp_ms
                    ? new Date(m.timestamp_ms).toLocaleTimeString([], {
                        hour: "2-digit",
                        minute: "2-digit",
                      })
                    : "";
                  return (
                    <div
                      key={m.id}
                      style={{
                        alignSelf: isLocal ? "flex-end" : "flex-start",
                        maxWidth: "82%",
                        background: isLocal ? "#2563eb" : "#f3f4f6",
                        color: isLocal ? "#ffffff" : "#111827",
                        padding: "6px 10px",
                        borderRadius: 10,
                      }}
                    >
                      <div
                        style={{
                          fontSize: 11,
                          fontWeight: 600,
                          opacity: 0.85,
                          marginBottom: 2,
                        }}
                      >
                        {isLocal ? (localDeviceName || senderName) : (remoteDeviceName || senderName)}
                      </div>
                      <div style={{ wordBreak: "break-word", whiteSpace: "pre-wrap" }}>{m.text}</div>
                      <div
                        style={{
                          fontSize: 10,
                          opacity: 0.75,
                          marginTop: 3,
                          textAlign: "right",
                        }}
                      >
                        {timeStr}
                        {isLocal && m.status ? ` · ${m.status}` : ""}
                      </div>
                    </div>
                  );
                })
              )}
              <div ref={chatEndRef} />
            </div>
            <div style={{ padding: 10, borderTop: "1px solid #e5e7eb", display: "flex", gap: 6 }}>
              <textarea
                className="ds-input"
                rows={1}
                value={chatInput}
                onChange={(e) => setChatInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    handleSendChat();
                  }
                }}
                placeholder="Type a message..."
                style={{ height: 34, minHeight: 34, maxHeight: 84, resize: "none", paddingTop: 7, fontFamily: "inherit" }}
              />
              <button
                type="button"
                className="ds-btn-primary"
                style={{ height: 34, padding: "0 12px" }}
                onClick={handleSendChat}
              >
                Send
              </button>
            </div>
          </div>
        )}

        {/* File Transfer Modal */}
        {fileOpen && (
          <div className="ds-modal-backdrop">
            <div className="ds-modal-card" style={{ color: "#111827" }}>
              <h3 style={{ margin: "0 0 12px" }}>Send File</h3>
              <input
                className="ds-input"
                value={filePathInput}
                onChange={(e) => setFilePathInput(e.target.value)}
                placeholder="Enter full file path..."
                style={{ width: "100%", marginBottom: 12 }}
              />
              <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                <button type="button" className="ds-btn-outline" onClick={() => setFileOpen(false)}>
                  Cancel
                </button>
                <button
                  type="button"
                  className="ds-btn-primary"
                  onClick={() => {
                    const p = filePathInput.trim();
                    if (!p) return;
                    invoke("offer_file_transfer_cmd", { filePath: p })
                      .then(() => {
                        setFilePathInput("");
                      })
                      .catch((e) => setActionError(`Send failed: ${String(e)}`));
                  }}
                >
                  Send File
                </button>
              </div>
              {transfers.length > 0 && (
                <div style={{ marginTop: 14, borderTop: "1px solid #e5e7eb", paddingTop: 10, maxHeight: 220, overflowY: "auto" }}>
                  <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 6 }}>Session Transfers ({transfers.length})</div>
                  {transfers.map((t) => {
                    const pct = t.total_bytes > 0 ? Math.min(100, Math.round((t.transferred_bytes / t.total_bytes) * 100)) : 0;
                    const kbps = Math.round((t.speed_bytes_per_sec || 0) / 1024);
                    const isActive = t.status === "waiting_for_acceptance" || t.status === "transferring" || t.status === "accepted" || t.status === "verifying";
                    return (
                      <div key={t.transfer_id} style={{ fontSize: 11, padding: "6px 0", borderBottom: "1px solid #f3f4f6" }}>
                        <div style={{ display: "flex", justifyContent: "space-between", fontWeight: 600 }}>
                          <span>{t.file_name} ({t.direction})</span>
                          <span>{t.status.toUpperCase()}</span>
                        </div>
                        <div style={{ color: "#4b5563" }}>
                          {t.direction === "outgoing" ? `${localDeviceName} → ${remoteDeviceName}` : `${remoteDeviceName} → ${localDeviceName}`} · {t.transferred_bytes}/{t.total_bytes} B ({pct}%) · {kbps} KB/s
                        </div>
                        {t.direction === "incoming" && t.status === "completed" && t.saved_path && (
                          <div style={{ marginTop: 4, display: "flex", gap: 6, alignItems: "center", flexWrap: "wrap" }}>
                            <span style={{ color: "#047857", wordBreak: "break-all" }}>Saved: {t.saved_path}</span>
                            <button type="button" onClick={() => invoke("open_received_file_cmd", { transferId: t.transfer_id }).catch(() => {})}>Open File</button>
                            <button type="button" onClick={() => invoke("open_received_folder_cmd", { transferId: t.transfer_id }).catch(() => {})}>Open Folder</button>
                          </div>
                        )}
                        {isActive && (
                          <button type="button" style={{ marginTop: 4 }} onClick={() => invoke("cancel_file_transfer_cmd", { transferId: t.transfer_id }).catch(() => {})}>Cancel</button>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        )}

        {/* Bottom Floating Icon Toolbar */}
        <div
          style={{
            position: "absolute",
            bottom: 24,
            left: "50%",
            transform: "translateX(-50%)",
            background: "rgba(15, 23, 42, 0.94)",
            border: "1px solid rgba(255,255,255,0.14)",
            borderRadius: 999,
            padding: "8px 16px",
            display: "flex",
            alignItems: "center",
            gap: 12,
            zIndex: 20,
          }}
        >
          <button
            type="button"
            onClick={toggleMic}
            title={micEnabled ? "Mute Microphone" : "Unmute Microphone"}
            aria-label={micEnabled ? "Mute Microphone" : "Unmute Microphone"}
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: micEnabled ? "#2563eb" : "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z" />
              <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
              <line x1="12" y1="19" x2="12" y2="23" />
            </svg>
          </button>
          <button
            type="button"
            disabled
            title="Camera (not yet enabled)"
            aria-label="Camera (not yet enabled)"
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: "rgba(255,255,255,0.06)",
              color: "#64748b",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "not-allowed",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <polygon points="23 7 16 12 23 17 23 7" />
              <rect x="1" y="5" width="15" height="14" rx="2" ry="2" />
            </svg>
          </button>
          <select
            aria-label="Video Quality Mode"
            title="Video Quality Mode"
            value={qualityMode}
            onChange={(e) => {
              const mode = e.target.value as "speed" | "balanced" | "high" | "auto";
              setQualityMode(mode);
              invoke("set_video_quality_cmd", { mode }).catch((err) =>
                setActionError(`Quality change failed: ${String(err)}`),
              );
            }}
            style={{
              height: 34,
              borderRadius: 17,
              background: "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "1px solid rgba(255,255,255,0.2)",
              padding: "0 10px",
              fontSize: 12,
              cursor: "pointer",
            }}
          >
            <option value="speed" style={{ color: "#111827" }}>Speed (720p30)</option>
            <option value="balanced" style={{ color: "#111827" }}>Balanced (1080p30)</option>
            <option value="high" style={{ color: "#111827" }}>High (Native)</option>
            <option value="auto" style={{ color: "#111827" }}>Automatic</option>
          </select>
          <button
            type="button"
            onClick={toggleSpeaker}
            title={speakerMuted ? "Unmute Speaker" : "Mute Speaker"}
            aria-label={speakerMuted ? "Unmute Speaker" : "Mute Speaker"}
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: speakerMuted ? "rgba(255,255,255,0.12)" : "#2563eb",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
              <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
            </svg>
          </button>
          <button
            type="button"
            onClick={async () => {
              try {
                const { open } = await import("@tauri-apps/plugin-dialog");
                const selected = await open({
                  multiple: true,
                  directory: false,
                  title: "Select file(s) to send",
                });
                if (!selected) return;
                const paths = Array.isArray(selected) ? selected : [selected];
                for (const filePath of paths) {
                  await invoke("offer_file_transfer_cmd", { filePath });
                }
              } catch (err) {
                setActionError(`File transfer failed: ${String(err)}`);
              }
            }}
            title="File Transfer"
            aria-label="File Transfer"
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: fileOpen ? "#2563eb" : "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => setChatOpen((v) => !v)}
            title="Session Chat"
            aria-label="Session Chat"
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: chatOpen ? "#2563eb" : "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => {
              invoke("request_reverse_share_cmd").catch(() => {});
            }}
            title="Reverse Screen Sharing"
            aria-label="Reverse Screen Sharing"
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <polyline points="17 1 21 5 17 9" />
              <path d="M3 11V9a4 4 0 0 1 4-4h14" />
              <polyline points="7 23 3 19 7 15" />
              <path d="M21 13v2a4 4 0 0 1-4 4H3" />
            </svg>
          </button>
          <button
            type="button"
            onClick={toggleFullscreen}
            title={isFullscreen ? "Exit Fullscreen" : "Fullscreen"}
            aria-label={isFullscreen ? "Exit Fullscreen" : "Fullscreen"}
            style={{
              width: 40,
              height: 40,
              borderRadius: "50%",
              background: "rgba(255,255,255,0.12)",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <polyline points="15 3 21 3 21 9" />
              <polyline points="9 21 3 21 3 15" />
              <line x1="21" y1="3" x2="14" y2="10" />
              <line x1="3" y1="21" x2="10" y2="14" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => void onDisconnect()}
            title="Disconnect Session"
            aria-label="Disconnect Session"
            style={{
              width: 44,
              height: 44,
              borderRadius: "50%",
              background: "#dc2626",
              color: "#ffffff",
              border: "none",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              cursor: "pointer",
            }}
          >
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2">
              <path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  );
};
