import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface FileOffer {
  id: string;
  senderId: string;
  fileName: string;
  fileSize: number;
}

interface TransferInfo {
  transfer_id: string;
  file_name: string;
  total_bytes: number;
  transferred_bytes: number;
  speed_bytes_per_sec?: number;
  direction: "outgoing" | "incoming";
  status: string;
  saved_path?: string | null;
  error?: string | null;
}

interface FileTransferWindowProps {
  initialOffer?: FileOffer | null;
  remoteDeviceId: string;
}

export const FileTransferWindow: React.FC<FileTransferWindowProps> = ({
  initialOffer,
  remoteDeviceId,
}) => {
  const [offers, setOffers] = useState<FileOffer[]>(initialOffer ? [initialOffer] : []);
  const [activeTransfer, setActiveTransfer] = useState<TransferInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let unlistenOffer: (() => void) | undefined;
    let unlistenUpdate: (() => void) | undefined;

    invoke<TransferInfo[]>("list_file_transfers_cmd")
      .then((list) => {
        if (!Array.isArray(list)) return;
        const pending = list.filter((t) => {
          const s = (t.status || "").toLowerCase();
          return (
            t.direction === "incoming" &&
            (s === "waitingforacceptance" ||
              s === "waiting_for_acceptance" ||
              s === "pending" ||
              s === "offered" ||
              s === "waitingforreceiver")
          );
        });
        if (pending.length > 0) {
          setOffers((prev) => {
            const next = [...prev];
            for (const p of pending) {
              if (!next.some((o) => o.id === p.transfer_id)) {
                next.push({
                  id: p.transfer_id,
                  senderId: remoteDeviceId || "Remote Peer",
                  fileName: p.file_name,
                  fileSize: p.total_bytes,
                });
              }
            }
            return next;
          });
        }
      })
      .catch(() => {});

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
        setOffers((prev) =>
          prev.some((o) => o.id === p.id)
            ? prev
            : [
                ...prev,
                {
                  id: p.id,
                  senderId: p.sender_id || remoteDeviceId || "Remote Peer",
                  fileName,
                  fileSize,
                },
              ],
        );
      }
    }).then((fn) => {
      unlistenOffer = fn;
    });

    listen<TransferInfo>("file-transfer-updated", (event) => {
      if (event.payload?.transfer_id) {
        setActiveTransfer(event.payload);
      }
    }).then((fn) => {
      unlistenUpdate = fn;
    });

    return () => {
      unlistenOffer?.();
      unlistenUpdate?.();
    };
  }, [remoteDeviceId]);

  const handleDragMouseDown = async (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, input")) return;
    try {
      await getCurrentWindow().startDragging();
    } catch {
      // ignore
    }
  };

  const currentOffer = offers[0] ?? null;
  const ext = currentOffer?.fileName.includes(".")
    ? currentOffer.fileName.split(".").pop()?.toUpperCase()
    : "FILE";

  return (
    <div
      style={{
        width: "100vw",
        height: "100vh",
        background: "#111827",
        color: "#F8FAFC",
        border: "1px solid rgba(148,163,184,0.3)",
        borderRadius: 10,
        display: "flex",
        flexDirection: "column",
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
          padding: "10px 14px",
          background: "#1E293B",
          borderBottom: "1px solid rgba(148,163,184,0.2)",
          cursor: "grab",
          userSelect: "none",
        }}
      >
        <span style={{ fontWeight: 600, fontSize: 13, color: "#FFFFFF" }}>
          Incoming File Transfer
        </span>
        <button
          type="button"
          aria-label="Close File Transfer Window"
          onClick={() => invoke("close_file_transfer_window_cmd").catch(() => {})}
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

      <div style={{ flex: 1, overflowY: "auto", padding: 14, display: "flex", flexDirection: "column", gap: 10, fontSize: 13 }}>
        {currentOffer ? (
          <>
            <div style={{ color: "#94A3B8", fontSize: 12 }}>
              From: <strong style={{ color: "#FFFFFF" }}>{currentOffer.senderId}</strong>
            </div>
            <div style={{ background: "#1E293B", padding: 10, borderRadius: 8, border: "1px solid rgba(148,163,184,0.2)" }}>
              <div style={{ fontWeight: 600, color: "#FFFFFF", wordBreak: "break-all" }}>
                {currentOffer.fileName}
              </div>
              <div style={{ fontSize: 11, color: "#94A3B8", marginTop: 4 }}>
                {ext} · {(currentOffer.fileSize / 1024).toFixed(1)} KB
              </div>
            </div>
            <div style={{ display: "flex", gap: 8, marginTop: "auto" }}>
              <button
                type="button"
                onClick={async () => {
                  await invoke("respond_file_transfer_cmd", {
                    transferId: currentOffer.id,
                    accept: false,
                    savePath: null,
                  }).catch(() => {});
                  setOffers((prev) => prev.filter((o) => o.id !== currentOffer.id));
                }}
                style={{
                  flex: 1,
                  background: "#DC2626",
                  color: "#FFFFFF",
                  border: "none",
                  borderRadius: 6,
                  padding: "8px 12px",
                  fontWeight: 600,
                  cursor: "pointer",
                }}
              >
                Reject
              </button>
              <button
                type="button"
                onClick={async () => {
                  try {
                    const { save } = await import("@tauri-apps/plugin-dialog");
                    const savePath = await save({
                      defaultPath: currentOffer.fileName,
                      title: "Save received file",
                    });
                    if (!savePath) {
                      await invoke("respond_file_transfer_cmd", {
                        transferId: currentOffer.id,
                        accept: false,
                        savePath: null,
                      });
                    } else {
                      await invoke("respond_file_transfer_cmd", {
                        transferId: currentOffer.id,
                        accept: true,
                        savePath,
                      });
                    }
                    setOffers((prev) => prev.filter((o) => o.id !== currentOffer.id));
                  } catch (err) {
                    setError(`Save failed: ${String(err)}`);
                  }
                }}
                style={{
                  flex: 1.5,
                  background: "#2563EB",
                  color: "#FFFFFF",
                  border: "none",
                  borderRadius: 6,
                  padding: "8px 12px",
                  fontWeight: 600,
                  cursor: "pointer",
                }}
              >
                Accept & Save As
              </button>
            </div>
          </>
        ) : activeTransfer ? (
          <>
            <div style={{ fontWeight: 600, color: "#FFFFFF" }}>{activeTransfer.file_name}</div>
            <div
              style={{
                fontSize: 13,
                fontWeight: 600,
                padding: "6px 10px",
                borderRadius: 6,
                background:
                  activeTransfer.status === "Completed" || activeTransfer.status === "Delivered"
                    ? "#065F46"
                    : activeTransfer.status === "Failed" || activeTransfer.status === "Rejected" || activeTransfer.status === "Cancelled"
                      ? "#7F1D1D"
                      : "#1E293B",
                color:
                  activeTransfer.status === "Completed" || activeTransfer.status === "Delivered"
                    ? "#A7F3D0"
                    : activeTransfer.status === "Failed" || activeTransfer.status === "Rejected" || activeTransfer.status === "Cancelled"
                      ? "#FECACA"
                      : "#4ADE80",
              }}
            >
              {activeTransfer.status === "Completed" || activeTransfer.status === "Delivered"
                ? "File Transferred Successfully"
                : activeTransfer.status === "Failed"
                  ? `Transfer Failed${activeTransfer.error ? `: ${activeTransfer.error}` : ""}`
                  : activeTransfer.status === "Rejected"
                    ? "Transfer Rejected by Receiver"
                    : activeTransfer.status === "Cancelled"
                      ? "Transfer Cancelled"
                      : `Status: ${activeTransfer.status}`}
            </div>
            <div style={{ fontSize: 12, color: "#94A3B8" }}>
              {activeTransfer.transferred_bytes} / {activeTransfer.total_bytes} bytes (
              {activeTransfer.total_bytes > 0
                ? Math.round((activeTransfer.transferred_bytes / activeTransfer.total_bytes) * 100)
                : 0}
              %)
            </div>
            {activeTransfer.saved_path && (
              <div style={{ fontSize: 11, color: "#E2E8F0", wordBreak: "break-all", background: "#1E293B", padding: 8, borderRadius: 6 }}>
                Saved: {activeTransfer.saved_path}
              </div>
            )}
            {activeTransfer.status === "Completed" && activeTransfer.saved_path && (
              <div style={{ display: "flex", gap: 6, marginTop: "auto" }}>
                <button
                  type="button"
                  onClick={() => invoke("open_received_file_cmd", { transferId: activeTransfer.transfer_id }).catch((e) => setError(String(e)))}
                  style={{ flex: 1, background: "#243044", color: "#FFFFFF", border: "1px solid rgba(148,163,184,0.3)", borderRadius: 6, padding: "6px 8px", fontSize: 12, cursor: "pointer" }}
                >
                  Open File
                </button>
                <button
                  type="button"
                  onClick={() => invoke("open_received_folder_cmd", { transferId: activeTransfer.transfer_id }).catch((e) => setError(String(e)))}
                  style={{ flex: 1, background: "#243044", color: "#FFFFFF", border: "1px solid rgba(148,163,184,0.3)", borderRadius: 6, padding: "6px 8px", fontSize: 12, cursor: "pointer" }}
                >
                  Open Folder
                </button>
                <button
                  type="button"
                  onClick={() => {
                    if (activeTransfer.saved_path) {
                      navigator.clipboard?.writeText(activeTransfer.saved_path).catch((e) => setError(String(e)));
                    }
                  }}
                  style={{ flex: 1, background: "#243044", color: "#FFFFFF", border: "1px solid rgba(148,163,184,0.3)", borderRadius: 6, padding: "6px 8px", fontSize: 12, cursor: "pointer" }}
                >
                  Copy Saved Path
                </button>
              </div>
            )}
          </>
        ) : (
          <div style={{ color: "#94A3B8", textAlign: "center", marginTop: 40 }}>
            No pending file transfers.
          </div>
        )}
        {error && (
          <div style={{ fontSize: 11, color: "#FCA5A5", background: "#7F1D1D", padding: "6px 8px", borderRadius: 6 }}>
            {error}
          </div>
        )}
      </div>
    </div>
  );
};
