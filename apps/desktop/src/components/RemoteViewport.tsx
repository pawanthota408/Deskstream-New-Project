import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

const SPECIAL_VK: Record<string, number> = {
  Backspace: 0x08,
  Tab: 0x09,
  Enter: 0x0d,
  NumpadEnter: 0x0d,
  ShiftLeft: 0x10,
  ShiftRight: 0x10,
  ControlLeft: 0x11,
  ControlRight: 0x11,
  AltLeft: 0x12,
  AltRight: 0x12,
  Escape: 0x1b,
  Space: 0x20,
  PageUp: 0x21,
  PageDown: 0x22,
  End: 0x23,
  Home: 0x24,
  ArrowLeft: 0x25,
  ArrowUp: 0x26,
  ArrowRight: 0x27,
  ArrowDown: 0x28,
  Delete: 0x2e,
  Minus: 0xbd,
  Equal: 0xbb,
  BracketLeft: 0xdb,
  BracketRight: 0xdd,
  Backslash: 0xdc,
  Semicolon: 0xba,
  Quote: 0xde,
  Comma: 0xbc,
  Period: 0xbe,
  Slash: 0xbf,
  Backquote: 0xc0,
};

function codeToVk(code: string, fallbackKeyCode: number): number {
  if (code in SPECIAL_VK) return SPECIAL_VK[code];
  if (code.startsWith("Key") && code.length === 4) {
    return code.charCodeAt(3);
  }
  if (code.startsWith("Digit") && code.length === 6) {
    return code.charCodeAt(5);
  }
  if (code.startsWith("F") && code.length <= 3) {
    const n = Number(code.slice(1));
    if (n >= 1 && n <= 12) return 0x6f + n;
  }
  return fallbackKeyCode;
}

export interface RemoteCursorState {
  x_norm: number;
  y_norm: number;
  visible: boolean;
}

interface RemoteViewportProps {
  active: boolean;
  fitMode: "fit" | "original";
  paused: boolean;
  canControl?: boolean;
  remoteCursor?: RemoteCursorState | null;
}

export function RemoteViewport({ active, fitMode, paused, canControl = false, remoteCursor = null }: RemoteViewportProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const lastSeqRef = useRef<number>(0);
  const lastMoveTsRef = useRef<number>(0);
  const [renderedFrames, setRenderedFrames] = useState(0);
  const [resolution, setResolution] = useState<string>("Waiting for remote frame...");

  const sendInput = (event: Record<string, unknown>) => {
    if (!canControl || !active || paused) return;
    invoke("send_remote_input_cmd", { event }).catch(() => {});
  };

  const mapCoords = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const x = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    const y = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    return { x, y };
  };

  useEffect(() => {
    if (!active || paused) return;
    let cancelled = false;
    let inFlight = false;
    let rafId = 0;
    let cachedCtx: CanvasRenderingContext2D | null = null;
    let cachedImgData: ImageData | null = null;
    let localRendered = 0;
    let lastUiSync = performance.now();
    let gotNewFrame = false;
    // Per-second render diagnostics, flushed to the backend (video_diag.rs) -> deskstream-diag.log
    let dg = { frames: 0, ipc: 0, copy: 0, put: 0, polls: 0, empty: 0, raf: 0 };
    let lastDiagFlush = performance.now();

    const tick = () => {
      if (cancelled) return;
      dg.raf += 1;
      const tickNow = performance.now();
      if (tickNow - lastDiagFlush >= 1000) {
        lastDiagFlush = tickNow;
        const snap = dg;
        dg = { frames: 0, ipc: 0, copy: 0, put: 0, polls: 0, empty: 0, raf: 0 };
        invoke("report_viewer_render_stats_cmd", {
          frames: snap.frames,
          ipcMsSum: snap.ipc,
          copyMsSum: snap.copy,
          putMsSum: snap.put,
          polls: snap.polls,
          emptyPolls: snap.empty,
          rafTicks: snap.raf,
        }).catch(() => {});
      }
      if (!inFlight) {
        inFlight = true;
        gotNewFrame = false;
        const ipcStart = performance.now();
        invoke<ArrayBuffer | Uint8Array | number[]>("get_latest_remote_frame_cmd", { lastSeq: lastSeqRef.current })
          .then((raw) => {
            dg.polls += 1;
            const ipcMs = performance.now() - ipcStart;
            if (cancelled || !raw) return;
            const buf =
              raw instanceof ArrayBuffer
                ? raw
                : ArrayBuffer.isView(raw)
                  ? raw.byteOffset === 0 && raw.byteLength === raw.buffer.byteLength
                    ? raw.buffer
                    : raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength)
                  : Array.isArray(raw)
                    ? new Uint8Array(raw).buffer
                    : null;
            if (!buf) {
              setResolution(`Unsupported IPC type: ${typeof raw} (${Object.prototype.toString.call(raw)})`);
              return;
            }
            if (buf.byteLength === 0) {
              dg.empty += 1;
              return;
            }
            if (buf.byteLength < 16) {
              setResolution(`Frame header too short: ${buf.byteLength} bytes`);
              return;
            }
            const view = new DataView(buf);
            const seq = Number(view.getBigUint64(0, true));
            if (seq <= lastSeqRef.current) return;
            const width = view.getUint32(8, true);
            const height = view.getUint32(12, true);
            if (width === 0 || height === 0 || buf.byteLength < 16 + width * height * 4) {
              setResolution(`Invalid frame ${width}x${height} (${buf.byteLength} bytes)`);
              return;
            }

            const canvas = canvasRef.current;
            if (!canvas) {
              setResolution("Canvas ref unavailable");
              return;
            }
            if (canvas.width !== width || canvas.height !== height) {
              canvas.width = width;
              canvas.height = height;
              cachedImgData = null;
              setResolution(`${width}x${height}`);
            }
            if (!cachedCtx) {
              cachedCtx = canvas.getContext("2d", { alpha: false });
            }
            if (!cachedCtx) {
              setResolution("2D context unavailable");
              return;
            }
            if (!cachedImgData || cachedImgData.width !== width || cachedImgData.height !== height) {
              cachedImgData = cachedCtx.createImageData(width, height);
            }
            const copyStart = performance.now();
            const pixels = new Uint8ClampedArray(buf as ArrayBuffer, 16, width * height * 4);
            cachedImgData.data.set(pixels);
            const putStart = performance.now();
            cachedCtx.putImageData(cachedImgData, 0, 0);
            const putEnd = performance.now();
            dg.copy += putStart - copyStart;
            dg.put += putEnd - putStart;
            dg.ipc += ipcMs;
            dg.frames += 1;
            lastSeqRef.current = seq;
            gotNewFrame = true;
            localRendered += 1;
            const now = performance.now();
            if (now - lastUiSync >= 500) {
              lastUiSync = now;
              const delta = localRendered;
              localRendered = 0;
              setRenderedFrames((c) => c + delta);
            }
          })
          .catch((e) => {
            if (!cancelled) setResolution(`Render error: ${String(e)}`);
          })
          .finally(() => {
            inFlight = false;
            if (!cancelled && gotNewFrame) {
              queueMicrotask(tick);
            }
          });
      }
      rafId = requestAnimationFrame(tick);
    };

    rafId = requestAnimationFrame(tick);
    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
    };
  }, [active, paused]);

  return (
    <div>
      <div data-testid="rendered-frames-counter" style={{ fontSize: 12, marginBottom: 6, opacity: 0.8 }}>
        Viewport: {paused ? "Paused" : resolution} | Rendered Frames: {renderedFrames}
      </div>
      <div style={{ borderRadius: 8, background: "#000", minHeight: 280, display: "flex", alignItems: "center", justifyContent: "center", overflow: "auto" }}>
        <div style={{ position: "relative", display: "inline-block", lineHeight: 0 }}>
          <canvas
            ref={canvasRef}
            id="deskstream-remote-viewport"
            data-testid="remote-canvas"
            tabIndex={0}
          onMouseMove={(e) => {
            const now = performance.now();
            if (now - lastMoveTsRef.current < 30) return;
            lastMoveTsRef.current = now;
            const pt = mapCoords(e);
            if (!pt) return;
            if (active && !paused) {
              invoke("send_viewer_cursor_cmd", { xNorm: pt.x, yNorm: pt.y, visible: true }).catch(() => {});
            }
            if (canControl) sendInput({ kind: "mouse_move", x_norm: pt.x, y_norm: pt.y });
          }}
          onMouseDown={(e) => {
            if (!canControl) return;
            e.currentTarget.focus();
            const pt = mapCoords(e);
            const btn = e.button === 2 ? "right" : e.button === 1 ? "middle" : "left";
            if (pt) sendInput({ kind: "mouse_down", button: btn, x_norm: pt.x, y_norm: pt.y });
          }}
          onMouseUp={(e) => {
            if (!canControl) return;
            const pt = mapCoords(e);
            const btn = e.button === 2 ? "right" : e.button === 1 ? "middle" : "left";
            if (pt) sendInput({ kind: "mouse_up", button: btn, x_norm: pt.x, y_norm: pt.y });
          }}
          onContextMenu={(e) => {
            if (canControl) e.preventDefault();
          }}
          onWheel={(e) => {
            if (!canControl) return;
            e.preventDefault();
            sendInput({ kind: "mouse_wheel", delta_y: Math.round(-e.deltaY) });
          }}
          onKeyDown={(e) => {
            if (!canControl) return;
            e.preventDefault();
            const vk = codeToVk(e.code, e.keyCode || e.which);
            if (vk > 0) sendInput({ kind: "key_down", vk_code: vk });
          }}
          onKeyUp={(e) => {
            if (!canControl) return;
            e.preventDefault();
            const vk = codeToVk(e.code, e.keyCode || e.which);
            if (vk > 0) sendInput({ kind: "key_up", vk_code: vk });
          }}
            style={{ maxWidth: fitMode === "fit" ? "100%" : "none", height: "auto", outline: "none", cursor: "default" }}
          />
          {remoteCursor && remoteCursor.visible && (
            <div
              style={{
                position: "absolute",
                left: `${Math.min(100, Math.max(0, remoteCursor.x_norm * 100))}%`,
                top: `${Math.min(100, Math.max(0, remoteCursor.y_norm * 100))}%`,
                pointerEvents: "none",
                zIndex: 10,
                transform: "translate(-1px, -1px)",
              }}
            >
              <svg width="18" height="22" viewBox="0 0 18 22" fill="none">
                <path
                  d="M1 1L1 17L5.5 13L9 20L11.5 18.8L8 12L14 12L1 1Z"
                  fill="#FFFFFF"
                  stroke="#2563EB"
                  strokeWidth="1.5"
                />
              </svg>
              <span
                style={{
                  marginLeft: 2,
                  padding: "1px 4px",
                  borderRadius: 4,
                  background: "#2563EB",
                  color: "#FFFFFF",
                  fontSize: 9,
                  fontWeight: 700,
                }}
              >
                Host
              </span>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
