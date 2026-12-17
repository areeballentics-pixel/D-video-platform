export interface WatchedFolderConfig {
  id: string;
  path: string;
  batch_name: string;
  enabled: boolean;
  auto_create_course: boolean;
  last_scanned_at?: string | null;
  last_status?: string | null;
  compress?: boolean;
}

// Typed wrappers around Tauri's invoke() — keeps page components from
// guessing at command names or argument shapes.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  AppStatus,
  JobInfo,
  LoginResult,
  RegisterEncryptorResult,
} from "./types";

export const tauri = {
  // ── App state ──
  getStatus: () => invoke<AppStatus>("get_status"),
  getAppVersion: () => invoke<string>("get_app_version"),

  // ── Auth + registration ──
  login: (email: string, password: string) =>
    invoke<LoginResult>("login", { email, password }),
  registerEncryptor: (password: string) =>
    invoke<RegisterEncryptorResult>("register_encryptor", { password }),
  refreshMasterKey: (password: string) =>
    invoke<void>("refresh_master_key", { password }),
  logout: () => invoke<void>("logout"),
  forgetMasterKey: () => invoke<void>("forget_master_key"),

  // ── Jobs ──
  listJobs: () => invoke<JobInfo[]>("list_jobs"),
  startEncryptionJob: (
    inputPath: string,
    title: string,
    qualityLabel?: string,
    existingVideoId?: string,
    compress: boolean = true,
  ) =>
    invoke<JobInfo>("start_encryption_job", {
      input: {
        input_path: inputPath,
        title,
        quality_label: qualityLabel ?? null,
        existing_video_id: existingVideoId ?? null,
        compress,
      },
    }),
  pauseJob: (jobId: string, paused: boolean) => invoke<void>("pause_job", { jobId, paused }),
  cancelJob: (jobId: string) => invoke<void>("cancel_job", { jobId }),
  startFolderBatch: (folderPath: string, batchName?: string, compress: boolean = true) =>
    invoke<{ batch_id: string; batch_name: string; queued: number; skipped: number; jobs: JobInfo[] }>("start_folder_batch", {
      input: { folder_path: folderPath, batch_name: batchName ?? null, compress },
    }),
  getWatchedFolders: () => invoke<WatchedFolderConfig[]>("get_watched_folders"),
  addWatchedFolder: (path: string, batchName: string, autoCreateCourse: boolean = true, compress: boolean = true) =>
    invoke<WatchedFolderConfig>("add_watched_folder", {
      input: { path, batch_name: batchName, auto_create_course: autoCreateCourse, compress },
    }),
  toggleWatchedFolder: (id: string, enabled: boolean) =>
    invoke<void>("toggle_watched_folder", { id, enabled }),
  removeWatchedFolder: (id: string) =>
    invoke<void>("remove_watched_folder", { id }),
  scanWatchedFoldersNow: () =>
    invoke<number>("scan_watched_folders_now"),
  checkFfmpegStatus: () =>
    invoke<{ available: boolean; path: string | null; automatic: string; machine: {cores: number; ram_mb: number; free_mb: number; battery: boolean} }>("check_ffmpeg_status"),
  submitDownloadUrls: (jobId: string, urls: Record<string, string>) =>
    invoke<JobInfo>("submit_download_urls", { input: { job_id: jobId, urls } }),

  // ── Settings ──
  setSettings: (settings: {
    server_url?: string;
    output_dir?: string;
    optimization?: AppStatus["optimization"];
  }) => invoke<void>("set_settings", { input: settings }),

  // ── Events ──
  onJobUpdate: (cb: (job: JobInfo) => void): Promise<UnlistenFn> =>
    listen<JobInfo>("job:update", (e) => cb(e.payload)),

  // ── File picker (Tauri dialog plugin) ──
  pickVideoFile: () =>
    openDialog({
      multiple: false,
      filters: [
        {
          name: "Video files",
          extensions: ["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v"],
        },
      ],
    }) as Promise<string | null>,
  pickFolder: () =>
    openDialog({ directory: true, multiple: false }) as Promise<string | null>,
};
