// Wire types shared by the phone client, the desktop host and the tests.
// They mirror the JSON produced by `crates/bitfast-server`.

export type DeviceState = 'pending' | 'approved' | 'denied' | 'revoked';

export interface PairInput {
  code: string;
  device_key: string;
  device_name: string;
  platform: string;
}

export interface PairResponse {
  protocol: number;
  request_id: string;
  device_id: string;
  state: DeviceState;
  approved: boolean;
  host_name: string;
  auto_accept_uploads: boolean;
  server_time_ms: number;
}

export interface SessionDescription {
  protocol: number;
  app_version: string;
  host_name: string;
  session_id: string | null;
  device: {
    name: string;
    can_upload: boolean;
    can_download: boolean;
  };
  transport: {
    mode: string;
    encrypted: boolean;
    warning: string;
  };
  chunk_size: number;
  max_upload_bytes: number;
  auto_accept_uploads: boolean;
  server_time_ms: number;
}

export interface SharedFile {
  id: string;
  name: string;
  size_bytes: number;
  mime: string;
}

export interface FileList {
  files: SharedFile[];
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
  device_id: string;
  device_name: string;
  checksum: string | null;
  final_name: string | null;
  error: string | null;
  created_at_ms: number;
}

export interface UploadList {
  uploads: UploadView[];
}

export interface CompleteResponse {
  upload: UploadView;
  checksum: string;
  final_name: string;
  size_bytes: number;
  duration_ms: number;
  average_bytes_per_sec: number;
}

export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
  };
}

export interface CreateUploadInput {
  name: string;
  size_bytes: number;
  resume_key?: string;
  checksum?: string;
}
