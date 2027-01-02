// Tauri bridge for the desktop host.
//
// Only ids, paths and settings cross the IPC boundary. File bytes never do:
// Rust does every read, write and network send.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export interface LanAddress {
  ip: string;
  interface: string;
  is_private: boolean;
  display: string;
}

export interface SessionInfo {
  session_id: string;
  host_name: string;
  ip: string;
  port: number;
  url: string;
  manual_address: string;
  pairing_code: string;
  pairing_link: string;
  pairing_expires_at_ms: number;
  qr_svg: string;
  qr_terminal: string;
  incoming_dir: string;
  started_at_ms: number;
  session_expires_at_ms: number;
  encrypted: boolean;
  /** SHA-256 of the session certificate. Native (TLS) sessions only. */
  certificate_fingerprint: string | null;
  /** `bitfast://pair?...` link for the mobile app. Native (TLS) sessions only. */
  native_pairing_link: string | null;
}

export type DeviceState = 'pending' | 'approved' | 'denied' | 'revoked';

export interface DeviceView {
  id: string;
  name: string;
  platform: string;
  state: DeviceState;
  can_upload: boolean;
  can_download: boolean;
  request_id: string;
  requested_at_ms: number;
  approved_at_ms: number | null;
}

export interface SharedFileHostView {
  id: string;
  name: string;
  size_bytes: number;
  mime: string;
  added_at_ms: number;
  /** Local path chosen by the user. Host UI only. */
  path: string;
}

export type UploadStatus =
  | 'pending_approval'
  | 'accepted'
  | 'in_progress'
  | 'interrupted'
  | 'completed'
  | 'cancelled'
  | 'declined'
  | 'failed';

export interface UploadView {
  id: string;
  name: string;
  size_bytes: number;
  chunk_size: number;
  total_chunks: number;
  completed_chunks: number[];
  missing_chunks: number[];
  received_bytes: number;
  status: UploadStatus;
  device_name: string;
  checksum: string | null;
  final_name: string | null;
  error: string | null;
  created_at_ms: number;
}

export interface HostSnapshot {
  running: boolean;
  session_id: string | null;
  host_name: string;
  pairing_expires_at_ms: number | null;
  auto_accept_uploads: boolean;
  incoming_dir: string;
  devices: DeviceView[];
  pending_devices: DeviceView[];
  shared_files: SharedFileHostView[];
  uploads: UploadView[];
  staged_bytes: number;
}

export interface ProgressSnapshot {
  transfer_id: string;
  direction: 'upload' | 'download';
  status: 'active' | 'completed' | 'failed' | 'cancelled';
  name: string;
  transferred_bytes: number;
  total_bytes: number;
  bytes_per_sec: number;
  eta_seconds: number | null;
}

export type HostEvent =
  | { type: 'device_requested'; device_id: string; request_id: string; name: string; platform: string }
  | { type: 'device_approved'; device_id: string; name: string; can_upload: boolean; can_download: boolean }
  | { type: 'device_denied'; device_id: string; name: string }
  | { type: 'device_revoked'; device_id: string; name: string }
  | { type: 'pairing_code_changed'; expires_at_ms: number; expired: boolean }
  | { type: 'upload_requested'; upload_id: string; name: string; size_bytes: number; device_name: string }
  | { type: 'upload_approved'; upload_id: string }
  | { type: 'upload_declined'; upload_id: string }
  | { type: 'upload_cancelled'; upload_id: string }
  | { type: 'progress'; snapshot: ProgressSnapshot }
  | {
      type: 'upload_completed';
      upload_id: string;
      name: string;
      final_name: string;
      size_bytes: number;
      checksum: string;
      duration_ms: number;
      average_bytes_per_sec: number;
    }
  | { type: 'upload_failed'; upload_id: string; name: string; error: string }
  | { type: 'session_started'; session_id: string; started_at_ms: number }
  | { type: 'session_stopped'; session_id: string }
  | { type: 'shared_files_changed' };

export interface StartRequest {
  bind_ip: string;
  port: number;
  host_name: string;
  incoming_dir: string | null;
  auto_accept_uploads: boolean;
  /** Serve over TLS 1.3 for the native mobile app (browsers keep the HTTP mode). */
  native_tls?: boolean;
}

/** Result of sharing files: what was accepted, and why anything was rejected. */
export interface ShareReport {
  shared: SharedFileHostView[];
  errors: string[];
}

export interface DefaultPaths {
  incoming_dir: string;
  db_path: string;
}

export const eventName = 'bitfast://event';

export const desktopApi = {
  listNetworkAddresses: () => invoke<LanAddress[]>('list_network_addresses'),
  defaultPaths: () => invoke<DefaultPaths>('default_paths'),
  startSession: (request: StartRequest) => invoke<SessionInfo>('start_session', { request }),
  stopSession: () => invoke<void>('stop_session'),
  sessionInfo: () => invoke<SessionInfo | null>('session_info'),
  snapshot: () => invoke<HostSnapshot>('host_snapshot'),
  refreshPairingCode: () => invoke<SessionInfo>('refresh_pairing_code'),
  shareFiles: (paths: string[]) => invoke<ShareReport>('share_files', { paths }),
  removeSharedFile: (id: string) => invoke<void>('remove_shared_file', { id }),
  approveDevice: (id: string, canUpload: boolean, canDownload: boolean) =>
    invoke<void>('approve_device', { id, canUpload, canDownload }),
  denyDevice: (id: string) => invoke<void>('deny_device', { id }),
  revokeDevice: (id: string) => invoke<void>('revoke_device', { id }),
  setDevicePermissions: (id: string, canUpload: boolean, canDownload: boolean) =>
    invoke<void>('set_device_permissions', { id, canUpload, canDownload }),
  approveUpload: (id: string) => invoke<void>('approve_upload', { id }),
  declineUpload: (id: string) => invoke<void>('decline_upload', { id }),
  cancelUpload: (id: string) => invoke<void>('cancel_upload', { id }),
  setAutoAcceptUploads: (enabled: boolean) =>
    invoke<void>('set_auto_accept_uploads', { enabled }),
  openIncomingFolder: () => invoke<void>('open_incoming_folder'),
};

/** Subscribe to host events. Returns an unlisten function. */
export async function onHostEvent(handler: (event: HostEvent) => void): Promise<UnlistenFn> {
  return listen<HostEvent>(eventName, (payload) => handler(payload.payload));
}

export function describeInvokeError(error: unknown): string {
  if (typeof error === 'string') return error;
  if (error instanceof Error) return error.message;
  return 'The desktop backend reported an unexpected error.';
}
