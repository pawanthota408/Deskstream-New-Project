import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface ChatMessage {
  id: string;
  sender_id?: string;
  sender?: string;
  text: string;
  status: string;
  timestamp_ms?: number;
  direction?: "outgoing" | "incoming";
}

interface ChatWindowProps {
  sessionId: string;
  localDeviceId: string;
  remoteDeviceId: string;
  remoteDeviceName: string;
}

export const ChatWindow: React.FC<ChatWindowProps> = ({
  sessionId,
  localDeviceId,
  remoteDeviceId,
  remoteDeviceName,
}) => {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const seenIdsRef = useRef<Set<string>>(new Set());
  const fetchSeqRef = useRef(0);

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  useEffect(() => {
    emit("deskstream://chat-read", { sessionId }).catch(() => {});
    const loadHistory = () => {
      const seq = ++fetchSeqRef.current;
      invoke<ChatMessage[]>("get_chat_messages_cmd")
        .then((hist) => {
          if (seq !== fetchSeqRef.current) return;
          if (Array.isArray(hist)) {
            hist.forEach((m) => seenIdsRef.current.add(m.id));
            setMessages(hist);
          }
        })
        .catch((err) => setError(`History load failed: ${String(err)}`));
    };
    loadHistory();
    const timer = window.setInterval(loadHistory, 1500);

    let unlistenIncoming: (() => void) | undefined;
    listen<ChatMessage>("chat-message", (event) => {
      const msg = event.payload;
      if (!msg?.id || seenIdsRef.current.has(msg.id)) return;
      seenIdsRef.current.add(msg.id);
      setMessages((prev) => [...prev, msg]);
      emit("deskstream://chat-read", { sessionId }).catch(() => {});
    }).then((fn) => {
      unlistenIncoming = fn;
    });

    return () => {
      window.clearInterval(timer);
      unlistenIncoming?.();
    };
  }, [sessionId]);

  const handleDragMouseDown = async (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, input, textarea")) return;
    try {
      await getCurrentWindow().startDragging();
    } catch {
      // ignore
    }
  };

  const handleSend = async () => {
    const trimmed = input.trim();
    if (!trimmed || sending) return;
    setSending(true);
    setError(null);
    try {
      if (!localDeviceId) {
        setError("Send failed: local device identity unavailable");
        setSending(false);
        return;
      }
      const sent = await invoke<ChatMessage>("send_chat_message_cmd", {
        senderId: localDeviceId,
        text: trimmed,
        authorized: true,
      });
      if (sent?.id && !seenIdsRef.current.has(sent.id)) {
        seenIdsRef.current.add(sent.id);
        setMessages((prev) => [...prev, { ...sent, direction: "outgoing" }]);
      }
      setInput("");
    } catch (err) {
      setError(`Send failed: ${String(err)}`);
    } finally {
      setSending(false);
    }
  };

  const displayPeer =
    remoteDeviceName && remoteDeviceName !== "Pending Peer"
      ? remoteDeviceName
      : remoteDeviceId || "Remote Device";

  return (
    <div
      style={{
        width: "100vw",
        height: "100vh",
        background: "#111827",
        color: "#F8FAFC",
        display: "flex",
        flexDirection: "column",
        border: "1px solid rgba(148,163,184,0.28)",
        borderRadius: 10,
        overflow: "hidden",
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
          padding: "10px 12px",
          background: "#1E293B",
          borderBottom: "1px solid rgba(148,163,184,0.2)",
          cursor: "grab",
          userSelect: "none",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ fontWeight: 600, fontSize: 13, color: "#FFFFFF" }}>
            {displayPeer}
          </span>
          <span style={{ fontSize: 11, color: "#4ADE80" }}>
            ● Connected {remoteDeviceId ? `· ${remoteDeviceId}` : ""}
          </span>
        </div>
        <div style={{ display: "flex", gap: 6 }}>
          <button
            type="button"
            aria-label="Minimize Chat"
            title="Minimize"
            onClick={() => getCurrentWindow().minimize().catch(() => {})}
            style={{
              background: "#243044",
              color: "#FFFFFF",
              border: "1px solid rgba(148,163,184,0.25)",
              borderRadius: 6,
              width: 26,
              height: 26,
              cursor: "pointer",
            }}
          >
            _
          </button>
          <button
            type="button"
            aria-label="Close Chat"
            title="Hide Chat"
            onClick={() => invoke("close_chat_window_cmd").catch(() => {})}
            style={{
              background: "#243044",
              color: "#FFFFFF",
              border: "1px solid rgba(148,163,184,0.25)",
              borderRadius: 6,
              width: 26,
              height: 26,
              cursor: "pointer",
            }}
          >
            ×
          </button>
        </div>
      </div>

      <div
        style={{
          flex: 1,
          overflowY: "auto",
          padding: 12,
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        {messages.length === 0 ? (
          <div style={{ color: "#94A3B8", fontSize: 12, textAlign: "center", marginTop: 24 }}>
            No messages yet. Say hello!
          </div>
        ) : (
          messages.map((m) => {
            const isOut =
              m.direction === "outgoing" ||
              (Boolean(localDeviceId) && m.sender_id === localDeviceId);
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
                  alignSelf: isOut ? "flex-end" : "flex-start",
                  maxWidth: "80%",
                  background: isOut ? "#2563EB" : "#243044",
                  color: "#FFFFFF",
                  padding: "8px 10px",
                  borderRadius: 10,
                  fontSize: 13,
                  lineHeight: 1.4,
                  wordBreak: "break-word",
                }}
              >
                <div>{m.text}</div>
                <div
                  style={{
                    fontSize: 10,
                    color: isOut ? "rgba(255,255,255,0.75)" : "#94A3B8",
                    marginTop: 4,
                    textAlign: "right",
                  }}
                >
                  {timeStr} {isOut && m.status ? `· ${m.status}` : ""}
                </div>
              </div>
            );
          })
        )}
        <div ref={endRef} />
      </div>

      {error && (
        <div style={{ padding: "4px 12px", fontSize: 11, color: "#FCA5A5", background: "#7F1D1D" }}>
          {error}
        </div>
      )}

      <div
        style={{
          display: "flex",
          gap: 8,
          padding: 10,
          background: "#1E293B",
          borderTop: "1px solid rgba(148,163,184,0.2)",
        }}
      >
        <textarea
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              handleSend();
            }
          }}
          placeholder="Type a message..."
          rows={1}
          style={{
            flex: 1,
            resize: "none",
            background: "#111827",
            color: "#FFFFFF",
            border: "1px solid rgba(148,163,184,0.3)",
            borderRadius: 6,
            padding: "8px 10px",
            fontSize: 13,
            outline: "none",
          }}
        />
        <button
          type="button"
          disabled={!input.trim() || sending}
          onClick={handleSend}
          style={{
            background: !input.trim() || sending ? "#334155" : "#2563EB",
            color: "#FFFFFF",
            border: "none",
            borderRadius: 6,
            padding: "0 14px",
            fontSize: 13,
            fontWeight: 600,
            cursor: !input.trim() || sending ? "not-allowed" : "pointer",
          }}
        >
          Send
        </button>
      </div>
    </div>
  );
};
