// Mirrors the Rust types in commands.rs / jobs.rs. Keep in sync manually —
// the Tauri ecosystem doesn't auto-generate TS bindings without an extra crate.

export interface Optimization {
  mode: "Automatic" | "Eco" | "Balanced" | "Performance";
  cpu_only: boolean;
  limit_1080p: boolean;
}

export interface AppStatus {
  server_url: string;
  authenticated: boolean;
  master_key_loaded: boolean;
  master_key_matches_tenant: boolean;
  last_admin_email: string | null;
  encryptor_device_id: string | null;
  tenant_id: string | null;
  tenant_name: string | null;
  output_dir: string;
  optimization: Optimization;
}

export interface LoginResult {
  email: string;
  tenant_id: string;
}

export interface RegisterEncryptorResult {
  encryptor_device_id: string;
  master_key_hex: string;
  seats_used: number;
  seats_total: number;
  is_first_registration: boolean;
}

export type JobStatus =
  | "queued"
  | "running"
  | "awaiting_urls"
  | "live"
  | "failed"
  | "cancelled";

export interface JobInfo {
  id: string;
  video_id: string;
  title: string;
  input_path: string;
  output_path: string | null;
  quality_label: string;
  status: JobStatus;
  bytes_total: number;
  bytes_processed: number;
  error_message: string | null;
  started_at: string | null;
  finished_at: string | null;
  svf_file_size: number | null;
  content_hash_hex: string | null;
  needs_download_urls_for: string[];
  download_urls: Record<string, string>;
  cancel_requested: boolean;
  paused: boolean;
  interactive: boolean;
  eta_seconds: number | null;
  estimate: number | null;
  optimization: Optimization;
  /** Set for folder-batch jobs; null for single-file jobs. */
  batch_id: string | null;
  /** Human-readable batch name (= folder name). Null for single-file jobs. */
  batch_name: string | null;
  stage?: string | null;
  original_size: number;
  compression_note: string | null;
}
