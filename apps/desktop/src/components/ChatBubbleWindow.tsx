import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface ChatBubbleWindowProps {
  sessionId: string;
  localDeviceId: string;
  remoteDeviceId: string;
}

export const ChatBubbleWindow: React.FC<ChatBubbleWindowProps> = ({
  sessionId,
  localDeviceId,
  remoteDeviceId,
}) => {
  const [unread, setUnread] = useState(1);

  useEffect(() => {
    let unlistenCount: (() => void) | undefined;
    let unlistenRead: (() => void) | undefined;

    listen<{ unreadCount?: number }>("deskstream://unread-count", (event) => {
      if (typeof event.payload?.unreadCount === "number") {
        setUnread(event.payload.unreadCount);
      }
    }).then((fn) => {
      unlistenCount = fn;
    });

    listen("deskstream://chat-read", () => {
      setUnread(0);
    }).then((fn) => {
      unlistenRead = fn;
    });

    return () => {
      unlistenCount?.();
      unlistenRead?.();
    };
  }, []);

  const handleMouseDown = async (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    try {
      await getCurrentWindow().startDragging();
    } catch {
      // ignore
    }
  };

  const badge = unread > 99 ? "99+" : String(unread);

  return (
    <div
      data-tauri-drag-region
      onMouseDown={handleMouseDown}
      style={{
        width: "100vw",
        height: "100vh",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "transparent",
        userSelect: "none",
      }}
    >
      <button
        type="button"
        aria-label="Open Chat"
        title="Open Chat"
        onClick={() =>
          invoke("open_chat_window_cmd", {
            sessionId,
            localId: localDeviceId,
            remoteId: remoteDeviceId,
          }).catch(() => {})
        }
        style={{
          position: "relative",
          width: 42,
          height: 42,
          borderRadius: "50%",
          background: "#2563EB",
          color: "#FFFFFF",
          border: "2px solid #FFFFFF",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          cursor: "pointer",
          boxShadow: "0 4px 12px rgba(0,0,0,0.4)",
        }}
      >
        <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor">
          <path d="M20 2H4c-1.1 0-2 .9-2 2v18l4-4h14c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2z" />
        </svg>
        {unread > 0 && (
          <span
            style={{
              position: "absolute",
              top: -4,
              right: -4,
              minWidth: 18,
              height: 18,
              padding: "0 4px",
              borderRadius: 999,
              background: "#DC2626",
              color: "#FFFFFF",
              fontSize: 10,
              fontWeight: 700,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              boxSizing: "border-box",
            }}
          >
            {badge}
          </span>
        )}
      </button>
    </div>
  );
};
