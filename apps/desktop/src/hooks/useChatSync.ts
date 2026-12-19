import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";

export interface ChatMessageItem {
  id: string;
  sender_id?: string;
  sender?: string;
  text: string;
  status: string;
  timestamp_ms?: number;
  direction?: "outgoing" | "incoming";
}

export function useChatSync(sessionId: string, markReadOnMount: boolean) {
  const [messages, setMessages] = useState<ChatMessageItem[]>([]);
  const [error, setError] = useState<string | null>(null);
  const seenIdsRef = useRef<Set<string>>(new Set());
  const fetchSeqRef = useRef(0);

  useEffect(() => {
    if (markReadOnMount) {
      emit("deskstream://chat-read", { sessionId }).catch(() => {});
    }

    const loadHistory = () => {
      const seq = ++fetchSeqRef.current;
      invoke<ChatMessageItem[]>("get_chat_messages_cmd")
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
    listen<ChatMessageItem>("chat-message", (event) => {
      const msg = event.payload;
      if (!msg?.id || seenIdsRef.current.has(msg.id)) return;
      seenIdsRef.current.add(msg.id);
      setMessages((prev) => [...prev, msg]);
      if (markReadOnMount) {
        emit("deskstream://chat-read", { sessionId }).catch(() => {});
      }
    }).then((fn) => {
      unlistenIncoming = fn;
    });

    return () => {
      window.clearInterval(timer);
      unlistenIncoming?.();
    };
  }, [sessionId, markReadOnMount]);

  const appendSent = (sent: ChatMessageItem) => {
    if (sent?.id && !seenIdsRef.current.has(sent.id)) {
      seenIdsRef.current.add(sent.id);
      setMessages((prev) => [...prev, { ...sent, direction: "outgoing" }]);
    }
  };

  return { messages, error, setError, appendSent };
}
