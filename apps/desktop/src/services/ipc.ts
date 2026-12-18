import { invoke } from "@tauri-apps/api/core";
import type { HealthCheckResponse } from "../types/health";

export interface DeviceIdentity {
  device_id: string;
  device_name: string;
  os: string;
  arch: string;
}

export interface SessionPermissions {
  mouse_control: boolean;
  keyboard_control: boolean;
  microphone: boolean;
  file_transfer: boolean;
  reverse_share: boolean;
}

export async function getNativeHealthCheck(): Promise<HealthCheckResponse> {
  return invoke<HealthCheckResponse>("health_check");
}

export async function getDeviceIdentity(): Promise<DeviceIdentity> {
  return invoke<DeviceIdentity>("get_device_identity_cmd");
}

export async function getSessionPermissions(): Promise<SessionPermissions> {
  return invoke<SessionPermissions>("get_session_permissions_cmd");
}

export async function updateSessionPermissions(
  permissions: SessionPermissions,
): Promise<SessionPermissions> {
  return invoke<SessionPermissions>("update_session_permissions_cmd", { permissions });
}

export async function runWebRtcPrototype(
  binarySizeBytes = 256 * 1024,
  videoFrames = 15,
): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>("run_webrtc_prototype_cmd", {
    binarySizeBytes,
    videoFrames,
  });
}

export async function connectSignaling(url: string): Promise<{ connected: boolean; url?: string }> {
  return invoke("connect_signaling_cmd", { url });
}

export async function sendSignaling(payload: Record<string, unknown>): Promise<void> {
  return invoke("send_signaling_cmd", { payload: JSON.stringify(payload) });
}

export type ConnectionMode = "Automatic" | "DirectOnly" | "RelayOnly";

export interface NetworkConfig {
  mode: ConnectionMode;
  signaling_url: string;
  stun_urls: string[];
  turn_urls: string[];
  turn_username?: string | null;
  turn_credential?: string | null;
  ice_gathering_timeout_ms: number;
  connection_timeout_ms: number;
  max_retries: number;
}

export async function getNetworkConfig(): Promise<NetworkConfig> {
  return invoke<NetworkConfig>("get_network_config_cmd");
}

export async function updateNetworkConfig(config: NetworkConfig): Promise<NetworkConfig> {
  return invoke<NetworkConfig>("update_network_config_cmd", { config });
}

export async function runNetworkDiagnostic(): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>("run_network_diagnostic_cmd");
}

export interface MonitorInfo {
  index: number;
  device_name: string;
  width: number;
  height: number;
  is_primary: boolean;
}

export interface QualityProfile {
  id: string;
  label: string;
  target_width: number;
  target_height: number;
  target_fps: number;
  target_bitrate_kbps: number;
}

export async function listMonitors(): Promise<MonitorInfo[]> {
  return invoke<MonitorInfo[]>("list_monitors_cmd");
}

export async function getQualityProfiles(): Promise<QualityProfile[]> {
  return invoke<QualityProfile[]>("get_quality_profiles_cmd");
}

export interface AudioStatus {
  permission_granted: boolean;
  muted: boolean;
  active: boolean;
  queued_frames: number;
}

export interface ChatMessage {
  id: string;
  sender_id: string;
  text: string;
  timestamp_ms: number;
  status: "sending" | "sent" | "delivered" | "failed";
}

export interface FileTransferInfo {
  transfer_id: string;
  file_name: string;
  relative_path: string;
  total_bytes: number;
  transferred_bytes: number;
  speed_bytes_per_sec?: number;
  sha256_hex: string;
  direction: "outgoing" | "incoming";
  status:
    | "preparing"
    | "waiting_for_acceptance"
    | "selecting_destination"
    | "accepted"
    | "transferring"
    | "verifying"
    | "completed"
    | "delivered"
    | "cancelled"
    | "rejected"
    | "failed";
  sender_id?: string | null;
  receiver_id?: string | null;
  saved_path?: string | null;
  error?: string | null;
}

export type SharingDirection = "idle" | "host_to_viewer" | "viewer_to_host";

export type RemoteInputEvent =
  | { kind: "mouse_move"; x_norm: number; y_norm: number }
  | { kind: "mouse_down"; button: "left" | "right" | "middle"; x_norm: number; y_norm: number }
  | { kind: "mouse_up"; button: "left" | "right" | "middle"; x_norm: number; y_norm: number }
  | { kind: "mouse_wheel"; delta_y: number }
  | { kind: "key_down"; vk_code: number }
  | { kind: "key_up"; vk_code: number };

export async function setMicPermission(granted: boolean): Promise<AudioStatus> {
  return invoke<AudioStatus>("set_mic_permission_cmd", { granted });
}

export async function setMicMuted(muted: boolean): Promise<AudioStatus> {
  return invoke<AudioStatus>("set_mic_muted_cmd", { muted });
}

export async function getAudioStatus(): Promise<AudioStatus> {
  return invoke<AudioStatus>("get_audio_status_cmd");
}

export async function sendChatMessage(
  senderId: string,
  text: string,
  authorized: boolean,
): Promise<ChatMessage> {
  return invoke<ChatMessage>("send_chat_message_cmd", { senderId, text, authorized });
}

export async function getChatMessages(): Promise<ChatMessage[]> {
  return invoke<ChatMessage[]>("get_chat_messages_cmd");
}

export async function offerFileTransfer(filePath: string): Promise<FileTransferInfo> {
  return invoke<FileTransferInfo>("offer_file_transfer_cmd", { filePath });
}

export async function respondFileTransfer(transferId: string, accept: boolean): Promise<void> {
  return invoke<void>("respond_file_transfer_cmd", { transferId, accept });
}

export async function cancelFileTransfer(transferId: string): Promise<void> {
  return invoke<void>("cancel_file_transfer_cmd", { transferId });
}

export async function listFileTransfers(): Promise<FileTransferInfo[]> {
  return invoke<FileTransferInfo[]>("list_file_transfers_cmd");
}

export async function requestReverseShare(): Promise<boolean> {
  return invoke<boolean>("request_reverse_share_cmd");
}

export async function respondReverseShare(accept: boolean): Promise<SharingDirection> {
  return invoke<SharingDirection>("respond_reverse_share_cmd", { accept });
}

export async function getSharingDirection(): Promise<SharingDirection> {
  return invoke<SharingDirection>("get_sharing_direction_cmd");
}

export async function setRemoteControlEnabled(enabled: boolean): Promise<boolean> {
  return invoke<boolean>("set_remote_control_enabled_cmd", { enabled });
}

export async function getRemoteControlEnabled(): Promise<boolean> {
  return invoke<boolean>("get_remote_control_enabled_cmd");
}

export async function sendRemoteInput(event: RemoteInputEvent): Promise<void> {
  return invoke<void>("send_remote_input_cmd", { event });
}

export interface MediaDiagnostics {
  session_id: string | null;
  role: string;
  ice_state: string;
  dtls_state: string;
  negotiated_codec: string;
  selected_candidate_pair: string;
  captured_frames: number;
  encoded_frames: number;
  decoded_frames: number;
  rendered_frames: number;
  last_error: string | null;
}

export async function startWebRtcSession(sessionId: string, role: "host" | "viewer"): Promise<MediaDiagnostics> {
  return invoke<MediaDiagnostics>("start_webrtc_session_cmd", { sessionId, role });
}

export async function handleWebRtcSignal(
  signalType: "signal.offer" | "signal.answer" | "signal.ice",
  sdp?: string,
  candidate?: Record<string, unknown> | null,
): Promise<void> {
  return invoke<void>("handle_webrtc_signal_cmd", { signalType, sdp, candidate });
}

export async function stopWebRtcSession(): Promise<MediaDiagnostics> {
  return invoke<MediaDiagnostics>("stop_webrtc_session_cmd");
}

export async function getMediaDiagnostics(): Promise<MediaDiagnostics> {
  return invoke<MediaDiagnostics>("get_media_diagnostics_cmd");
}
