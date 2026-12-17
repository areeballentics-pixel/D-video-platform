// commands.rs — Tauri IPC handlers callable from React via `invoke()`.
//
// Each command is a thin layer over AppState + ApiClient + the encryption
// pipeline. Long-running work (encryption) runs in spawned tokio tasks and
// streams progress back to React via `emit("job:update", ...)`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use crate::api_client::{
    QualityEncryptionParams, RegisterEncryptedVideoRequest,
};
use crate::errors::AppError;
use crate::jobs::{self, status, JobInfo};
use crate::keystore;
use crate::mp4_probe;
use crate::pipeline::{self, EncryptJobInputs};
use crate::state::AppState;


// ─── App-state introspection ────────────────────────────────────────────────


#[derive(Debug, Clone, Serialize)]
pub struct AppStatus {
    pub server_url: String,
    pub authenticated: bool,
    pub master_key_loaded: bool,
    /// True only if the loaded master key belongs to the logged-in tenant.
    /// False after a tenant switch with a stale key → UI forces re-registration.
    pub master_key_matches_tenant: bool,
    pub last_admin_email: Option<String>,
    pub encryptor_device_id: Option<String>,
    pub tenant_id: Option<String>,
    pub tenant_name: Option<String>,
    pub output_dir: String,
    pub optimization: crate::compress::Options,
}


fn default_output_dir() -> String {
    if let Some(dirs) = directories::UserDirs::new() {
        if let Some(docs) = dirs.document_dir() {
            return docs.join("SVP Encryptor").join("output").to_string_lossy().to_string();
        }
    }
    "./svp-encryptor-output".to_string()
}


#[tauri::command]
pub async fn get_status(state: State<'_, AppState>) -> Result<AppStatus, AppError> {
    let cfg = state.config.lock().await.clone();
    let mk_loaded = state.master_key.lock().await.is_some();
    let auth = state.api.is_authenticated().await;
    // A loaded master key is only usable if it belongs to the tenant we're
    // logged into. After switching tenants the previous tenant's key is still
    // cached (master_key_loaded=true) but must not be used — the UI reads this
    // to force re-registration instead of dropping the admin into an encryptor
    // that can't encrypt for the new tenant. A key whose tenant was never
    // recorded (an older registration) is UNCONFIRMED → treated as not-matching
    // so the UI forces a re-registration (which records the tenant). A one-time
    // re-register is far safer than silently encrypting with a stale/wrong-tenant
    // key and producing undecryptable files.
    let mk_matches = mk_loaded
        && match (&cfg.master_key_tenant_id, &cfg.tenant_id) {
            (Some(mk), Some(t)) => mk == t,
            _ => false,
        };
    Ok(AppStatus {
        server_url: cfg.server_url,
        authenticated: auth,
        master_key_loaded: mk_loaded,
        master_key_matches_tenant: mk_matches,
        last_admin_email: cfg.last_admin_email,
        encryptor_device_id: cfg.encryptor_device_id,
        tenant_id: cfg.tenant_id,
        tenant_name: cfg.tenant_name,
        output_dir: cfg.output_dir.unwrap_or_else(default_output_dir),
        optimization: cfg.optimization,
    })
}


// ─── Auth / registration ────────────────────────────────────────────────────


#[derive(Debug, Clone, Serialize)]
pub struct LoginResult {
    pub email: String,
    pub tenant_id: String,
}


#[tauri::command]
pub async fn login(
    email: String,
    password: String,
    state: State<'_, AppState>,
) -> Result<LoginResult, AppError> {
    // Use a stable per-install fingerprint (svf-core cached) so re-launching
    // doesn't burn a "device" slot in the player schema for the encryptor's
    // login. The /encryptors/register call below uses a separate fingerprint.
    let fp = svf_core::collect_fingerprint()?;
    let resp = state
        .api
        .login(
            &email,
            &password,
            &format!("encryptor-app-{}", fp.fingerprint),
            &fp.hostname,
            &fp.os_version,
        )
        .await?;

    // Persist the non-secret state.
    {
        let mut cfg = state.config.lock().await;
        cfg.last_admin_email = Some(resp.email.clone());
        cfg.tenant_id = Some(resp.tenant_id.clone());
        keystore::save_config(&cfg).ok();
    }

    Ok(LoginResult {
        email: resp.email,
        tenant_id: resp.tenant_id,
    })
}


#[derive(Debug, Clone, Serialize)]
pub struct RegisterEncryptorResult {
    pub encryptor_device_id: String,
    pub master_key_hex: String,         // shown ONCE to the admin for offline backup
    pub seats_used: u32,
    pub seats_total: u32,
    pub is_first_registration: bool,
}


#[tauri::command]
pub async fn register_encryptor(
    password: String,
    state: State<'_, AppState>,
) -> Result<RegisterEncryptorResult, AppError> {
    let fp = svf_core::collect_fingerprint()?;
    let resp = state
        .api
        .register_encryptor(&password, &fp.fingerprint, &fp.hostname, &fp.os_version)
        .await?;

    // Decode + cache + persist.
    let master_bytes = hex::decode(&resp.master_key_hex)
        .map_err(|e| AppError::Encryption(format!("bad master_key hex: {}", e)))?;
    if master_bytes.len() != 32 {
        return Err(AppError::Encryption("master_key must be 32 bytes".into()));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&master_bytes);

    {
        let mut mk = state.master_key.lock().await;
        *mk = Some(arr);
    }

    keystore::save_master_key(&resp.master_key_hex)?;

    {
        let mut cfg = state.config.lock().await;
        cfg.encryptor_device_id = Some(resp.encryptor_device_id.clone());
        // Record which tenant this master key belongs to (the logged-in tenant),
        // so start_encryption_job can reject a stale key after a tenant switch.
        cfg.master_key_tenant_id = cfg.tenant_id.clone();
        keystore::save_config(&cfg).ok();
    }

    Ok(RegisterEncryptorResult {
        encryptor_device_id: resp.encryptor_device_id,
        master_key_hex: resp.master_key_hex,
        seats_used: resp.seats_used,
        seats_total: resp.seats_total,
        is_first_registration: resp.is_first_registration,
    })
}


#[tauri::command]
pub async fn refresh_master_key(
    password: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let cfg_snapshot = state.config.lock().await.clone();
    let device_id = cfg_snapshot
        .encryptor_device_id
        .ok_or_else(|| AppError::Validation("no encryptor_device_id on file — register first".into()))?;
    let fp = svf_core::collect_fingerprint()?;
    let resp = state
        .api
        .refresh_master_key(&password, &device_id, &fp.fingerprint)
        .await?;

    let bytes = hex::decode(&resp.master_key_hex)
        .map_err(|e| AppError::Encryption(format!("bad master_key hex: {}", e)))?;
    if bytes.len() != 32 {
        return Err(AppError::Encryption("master_key must be 32 bytes".into()));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    *state.master_key.lock().await = Some(arr);

    keystore::save_master_key(&resp.master_key_hex)?;
    {
        let mut cfg = state.config.lock().await;
        cfg.master_key_tenant_id = cfg.tenant_id.clone();
        keystore::save_config(&cfg).ok();
    }
    Ok(())
}


#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), AppError> {
    state.api.clear_tokens().await;
    Ok(())
}


/// Wipe the stored master key + tokens. Used when the laptop is being
/// retired or a different admin is taking over.
#[tauri::command]
pub async fn forget_master_key(state: State<'_, AppState>) -> Result<(), AppError> {
    state.api.clear_tokens().await;
    *state.master_key.lock().await = None;
    keystore::delete_master_key()?;
    {
        let mut cfg = state.config.lock().await;
        cfg.master_key_tenant_id = None;
        keystore::save_config(&cfg).ok();
    }
    Ok(())
}


// ─── Job creation + listing ────────────────────────────────────────────────


#[derive(Debug, serde::Deserialize)]
pub struct StartJobInput {
    pub input_path: String,
    pub title: String,
    /// Optional override; if None, the encryptor auto-detects from MP4 dims.
    pub quality_label: Option<String>,
    /// Optional video_id to attach this quality to an existing video record.
    /// If None, a new UUID is generated and a brand-new Video row is created
    /// when the encryption is registered with the server.
    pub existing_video_id: Option<String>,
    #[serde(default)]
    pub compress: Option<bool>,
}


#[tauri::command]
pub async fn start_encryption_job(
    input: StartJobInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<JobInfo, AppError> {
    // ── Preflight checks ──
    if state.master_key.lock().await.is_none() {
        return Err(AppError::Auth(
            "Master key not loaded — register the encryptor first".into(),
        ));
    }
    let cfg = state.config.lock().await.clone();
    let tenant_id_str = cfg
        .tenant_id
        .clone()
        .ok_or_else(|| AppError::Auth("no tenant context — log in first".into()))?;
    let tenant_id = Uuid::parse_str(&tenant_id_str)
        .map_err(|_| AppError::Validation("tenant_id is not a UUID".into()))?;

    // ── Guard: the cached master key must be CONFIRMED to belong to the tenant
    // we're logged into. If it belongs to a different tenant, OR its tenant was
    // never recorded (an older registration), refuse — otherwise we'd encrypt
    // with a stale/unverified key and produce a permanently undecryptable .svf
    // (silent data loss). The UI's re-registration gate normally catches this
    // first; this is the last line of defense.
    if cfg.master_key_tenant_id.as_deref() != Some(tenant_id_str.as_str()) {
        return Err(AppError::Auth(
            "The loaded master key isn't confirmed for the tenant you're logged \
             into. Re-register the encryptor for this tenant (Register Encryptor) \
             before encrypting.".into(),
        ));
    }

    // ── Hard gate: reject non-video / corrupted inputs BEFORE spawning a job ──
    // (ENC-003/ENC-004) A .txt renamed .mp4 or a hex-corrupted MP4 must never
    // reach the encryption pipeline. This returns synchronously, so the error
    // surfaces in JobsPage's `handleStart` catch as a clean message.
    mp4_probe::validate_video_file(&input.input_path)?;

    // ── Probe metadata for auto-quality + dimensions ──
    let meta = mp4_probe::probe(&input.input_path).unwrap_or_else(|_| {
        mp4_probe::VideoMeta::unknown()
    });
    let quality_label = input
        .quality_label
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| meta.quality_label.clone());

    // Resolve video_id (existing or new).
    let video_id = match input.existing_video_id {
        Some(s) if !s.is_empty() => Uuid::parse_str(&s)
            .map_err(|_| AppError::Validation("existing_video_id is not a UUID".into()))?,
        _ => Uuid::new_v4(),
    };

    // Derive the name before compression can change the input path.
    let output_dir = PathBuf::from(
        cfg.output_dir.clone().unwrap_or_else(default_output_dir),
    );
    std::fs::create_dir_all(&output_dir)?;
    let output_path = pipeline::encrypted_path(&output_dir, input.input_path.as_ref());
    if output_path.try_exists()? {
        return Err(AppError::Validation(format!(
            "{} already exists. Move it or choose another output folder in Settings.",
            output_path.display()
        )));
    }

    let mut job = JobInfo::new_queued(
        input.title.clone(),
        input.input_path.clone(),
        quality_label.clone(),
        video_id,
    );
    job.optimization = cfg.optimization;
    job.output_path = Some(output_path.to_string_lossy().to_string());
    let job = state.jobs.add(job);
    jobs::emit_update(&app, &job);

    let compress = input.compress.unwrap_or(true);
    let master_key = *state.master_key.lock().await.as_ref().expect("checked above");

    spawn_pipeline_task(
        app.clone(),
        state.api.clone(),
        state.jobs.clone(),
        state.job_semaphore.clone(),
        job.clone(),
        output_path,
        meta,
        video_id,
        tenant_id,
        master_key,
        quality_label,
        compress,
    );

    Ok(job)
}


fn fail_job(reg: &Arc<jobs::JobRegistry>, app: &AppHandle, job_id: &str, err: String) {
    if let Some(j) = reg.update(job_id, |j| {
        j.status = if j.cancel_requested { status::CANCELLED } else { status::FAILED }.to_string();
        j.paused = false;
        j.interactive = false;
        j.eta_seconds = None;
        j.finished_at = Some(chrono_now());
        j.error_message = (!j.cancel_requested).then_some(err);
        j.stage = None;
    }) {
        jobs::emit_update(app, &j);
    }
}


fn chrono_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Plain seconds-since-epoch is enough for the dashboard's "X minutes ago"
    // logic. We don't need full RFC3339 here; React formats from this.
    format!("{}", n)
}


#[derive(Debug, serde::Serialize)]
pub struct FfmpegStatus {
    pub available: bool,
    pub machine: crate::performance::Machine,
    pub automatic: crate::performance::Mode,
    pub path: Option<String>,
}

#[tauri::command]
pub fn check_ffmpeg_status() -> FfmpegStatus {
    let p = crate::compress::find_ffmpeg();
    let machine = crate::performance::Machine::current();
    FfmpegStatus {
        machine,
        automatic: machine.choose(crate::performance::Mode::Automatic),
        available: p.is_some(),
        path: p.map(|pb| pb.to_string_lossy().to_string()),
    }
}


#[tauri::command]
pub async fn list_jobs(state: State<'_, AppState>) -> Result<Vec<JobInfo>, AppError> {
    Ok(state.jobs.list())
}


#[tauri::command]
pub async fn pause_job(
    job_id: String, paused: bool, app: AppHandle, state: State<'_, AppState>,
) -> Result<(), AppError> {
    let job = state.jobs.update(&job_id, |j| {
        if j.interactive && !j.cancel_requested { j.paused = paused; }
    }).ok_or_else(|| AppError::Validation("Job not found".into()))?;
    jobs::emit_update(&app, &job);
    Ok(())
}

#[tauri::command]
pub async fn cancel_job(
    job_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    if state.jobs.request_cancel(&job_id) {
        if let Some(j) = state.jobs.get(&job_id) {
            jobs::emit_update(&app, &j);
        }
        Ok(())
    } else {
        Err(AppError::Validation(format!("job {} not found", job_id)))
    }
}


// ─── Awaiting-upload: paste Drive URLs ──────────────────────────────────────


#[derive(Debug, serde::Deserialize)]
pub struct SubmitUrlsInput {
    pub job_id: String,
    /// Map of quality → URL. Only entries for qualities listed in the job's
    /// `needs_download_urls_for` are sent to the server.
    pub urls: BTreeMap<String, String>,
}


#[tauri::command]
pub async fn submit_download_urls(
    input: SubmitUrlsInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<JobInfo, AppError> {
    let job = state
        .jobs
        .get(&input.job_id)
        .ok_or_else(|| AppError::Validation("job not found".into()))?;

    let resp = state
        .api
        .put_download_urls(&job.video_id, &input.urls)
        .await?;

    let new_needs = resp
        .get("needs_download_urls_for")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let server_status = resp
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("awaiting_urls")
        .to_string();

    let updated = state
        .jobs
        .update(&input.job_id, |j| {
            for (q, u) in &input.urls {
                j.download_urls.insert(q.clone(), u.clone());
            }
            j.needs_download_urls_for = new_needs.clone();
            j.status = if server_status == "live" {
                status::LIVE.to_string()
            } else {
                status::AWAITING_URLS.to_string()
            };
        })
        .ok_or_else(|| AppError::Validation("update failed".into()))?;
    jobs::emit_update(&app, &updated);
    Ok(updated)
}


// ─── Settings ───────────────────────────────────────────────────────────────


#[derive(Debug, serde::Deserialize)]
pub struct SetSettingsInput {
    pub server_url: Option<String>,
    pub output_dir: Option<String>,
    pub optimization: Option<crate::compress::Options>,
}


#[tauri::command]
pub async fn set_settings(
    input: SetSettingsInput,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let mut cfg = state.config.lock().await;
    if let Some(url) = input.server_url {
        cfg.server_url = url.trim_end_matches('/').to_string();
        // Note: changing the server URL on a logged-in instance leaves stale
        // tokens. The frontend's settings page should warn + force a re-login.
    }
    if let Some(dir) = input.output_dir {
        cfg.output_dir = Some(dir);
    }
    if let Some(options) = input.optimization {
        cfg.optimization = options;
    }
    keystore::save_config(&cfg)?;
    Ok(())
}


// ─── Dev / debug helpers ────────────────────────────────────────────────────


#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}


#[tauri::command]
pub async fn get_device_info() -> Result<svf_core::DeviceInfo, AppError> {
    Ok(svf_core::collect_fingerprint()?)
}


// ─── Bearer token + base URL exposure for the React-side REST client ───────
//
// The React UI now hosts a full admin surface (courses, students, etc.) that
// needs to call /api/admin/* endpoints directly. Rather than wrap every
// endpoint as a Tauri command, we expose just enough of the auth context
// for `fetch()` from React to work — same trust model as a browser tab
// holding a localStorage bearer token.

#[derive(Debug, Clone, serde::Serialize)]
pub struct ApiAuth {
    pub server_url: String,
    pub access_token: Option<String>,
}


#[tauri::command]
pub async fn get_api_auth(state: State<'_, AppState>) -> Result<ApiAuth, AppError> {
    let token = state.api.access_token().await;
    Ok(ApiAuth {
        server_url: state.api.base_url().to_string(),
        access_token: token,
    })
}


// --- Folder Batch Encryption -------------------------------------------------

#[derive(Debug, serde::Deserialize)]
pub struct StartFolderBatchInput {
    pub folder_path: String,
    /// If empty or None, the folder's own name is used as the batch name.
    pub batch_name: Option<String>,
    #[serde(default)]
    pub compress: Option<bool>,
}

#[derive(Debug, serde::Serialize)]
pub struct FolderBatchResult {
    pub batch_id: String,
    pub batch_name: String,
    pub queued: usize,
    pub skipped: usize,
    pub jobs: Vec<JobInfo>,
}

#[tauri::command]
pub async fn start_folder_batch(
    input: StartFolderBatchInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<FolderBatchResult, AppError> {
    // -- 1. Preflight checks ---------------------------------------------------
    if state.master_key.lock().await.is_none() {
        return Err(AppError::Auth(
            "Master key not loaded - register the encryptor first".into(),
        ));
    }
    let cfg = state.config.lock().await.clone();
    let tenant_id_str = cfg
        .tenant_id
        .clone()
        .ok_or_else(|| AppError::Auth("no tenant context - log in first".into()))?;
    let tenant_id = Uuid::parse_str(&tenant_id_str)
        .map_err(|_| AppError::Validation("tenant_id is not a UUID".into()))?;
    if cfg.master_key_tenant_id.as_deref() != Some(tenant_id_str.as_str()) {
        return Err(AppError::Auth(
            "The loaded master key isn't confirmed for the tenant you're logged              into. Re-register the encryptor for this tenant (Register Encryptor)              before encrypting."
                .into(),
        ));
    }

    let compress = input.compress.unwrap_or(true);

    // -- 2. Resolve batch name -------------------------------------------------
    let folder = std::path::Path::new(&input.folder_path);
    let batch_name = input
        .batch_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Batch")
                .to_string()
        });

    // -- 3. Scan folder for video files ----------------------------------------
    const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v"];
    let read_dir = std::fs::read_dir(folder)
        .map_err(|e| AppError::Validation(format!("Cannot read folder: {}", e)))?;

    let mut video_paths: Vec<std::path::PathBuf> = read_dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            if !p.is_file() {
                return false;
            }
            let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name.starts_with('.') || file_name.starts_with('~') {
                return false;
            }
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| VIDEO_EXTS.contains(&e.to_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();

    video_paths.sort();

    if video_paths.is_empty() {
        return Err(AppError::Validation(
            "No video files found in the selected folder.".into(),
        ));
    }

    // -- 4. Master key snapshot ------------------------------------------------
    let master_key = state
        .master_key
        .lock()
        .await
        .expect("checked above");

    // -- 5. Resolve output directory ({folder}/encrypted_videos) --------------
    let output_dir = folder.join("encrypted_videos");
    std::fs::create_dir_all(&output_dir)?;

    let batch_id = Uuid::new_v4().to_string();
    let mut queued_jobs: Vec<JobInfo> = Vec::new();
    let mut skipped: usize = 0;

    for video_path in video_paths {
        let path_str = video_path.to_string_lossy().to_string();

        if let Err(e) = mp4_probe::validate_video_file(&path_str) {
            log::warn!("Folder batch: skipping {:?}: {}", video_path, e);
            skipped += 1;
            continue;
        }

        let meta = mp4_probe::probe(&path_str)
            .unwrap_or_else(|_| mp4_probe::VideoMeta::unknown());
        let quality_label = meta.quality_label.clone();

        let title = video_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_string();

        let output_path = pipeline::encrypted_path(&output_dir, &video_path);
        let alt_output_path = output_dir.join(format!("{}_{}.svf", title, quality_label));

        // Smart Deduplication: skip if already encrypted (> 1KB)
        let already_encrypted = if output_path.exists() {
            std::fs::metadata(&output_path).map(|m| m.len() > 1024).unwrap_or(false)
        } else if alt_output_path.exists() {
            std::fs::metadata(&alt_output_path).map(|m| m.len() > 1024).unwrap_or(false)
        } else {
            false
        };

        if already_encrypted {
            log::info!("Folder batch: skipping already encrypted: {}", title);
            skipped += 1;
            continue;
        }

        let video_id = Uuid::new_v4();

        let mut job = JobInfo::new_queued(
            title.clone(),
            path_str.clone(),
            quality_label.clone(),
            video_id,
        );
        job.batch_id = Some(batch_id.clone());
        job.batch_name = Some(batch_name.clone());
        job.optimization = cfg.optimization;
        job.output_path = Some(output_path.to_string_lossy().to_string());

        let job = state.jobs.add(job);
        jobs::emit_update(&app, &job);

        spawn_pipeline_task(
            app.clone(),
            state.api.clone(),
            state.jobs.clone(),
            state.job_semaphore.clone(),
            job.clone(),
            output_path,
            meta,
            video_id,
            tenant_id,
            master_key,
            quality_label,
            compress,
        );

        queued_jobs.push(job);
    }

    Ok(FolderBatchResult {
        batch_id,
        batch_name,
        queued: queued_jobs.len(),
        skipped,
        jobs: queued_jobs,
    })
}

// ─── Shared Pipeline Task Runner ──────────────────────────────────────────

fn spawn_pipeline_task(
    app_handle: AppHandle,
    api: Arc<crate::api_client::ApiClient>,
    jobs_reg: Arc<jobs::JobRegistry>,
    semaphore: Arc<tokio::sync::Semaphore>,
    runner_job: JobInfo,
    output_path: PathBuf,
    meta: mp4_probe::VideoMeta,
    video_id: Uuid,
    tenant_id: Uuid,
    master_key: [u8; 32],
    quality_label: String,
    compress: bool,
) {
    let job_id = runner_job.id.clone();

    tauri::async_runtime::spawn(async move {
        let _permit = semaphore.acquire().await.ok();

        let started = chrono_now();
        let updated = jobs_reg.update(&job_id, |j| {
            if j.cancel_requested {
                j.status = status::CANCELLED.to_string();
                j.finished_at = Some(started.clone());
            } else {
                j.status = status::RUNNING.to_string();
                j.interactive = true;
                j.started_at = Some(started);
            }
        });
        if let Some(j) = updated {
            jobs::emit_update(&app_handle, &j);
            if j.status == status::CANCELLED {
                return;
            }
        }

        let original = PathBuf::from(&runner_job.input_path);
        let orig_size = original.metadata().map(|m| m.len()).unwrap_or_default();
        let mut temporary = None;
        let mut note = None;
        if compress {
            let jobs = jobs_reg.clone();
            let id = job_id.clone();
            let app = app_handle.clone();
            let source = original.clone();
            let metadata = meta.clone();
            let options = runner_job.optimization;
            if let Some(j) = jobs.update(&id, |j| {
                j.stage = Some("Checking video and hardware...".into());
                j.original_size = orig_size;
                j.bytes_total = orig_size;
            }) { jobs::emit_update(&app, &j); }
            let result = tauri::async_runtime::spawn_blocking(move || {
                crate::compress::compress_video(&source, &metadata, options,
                    || jobs.action(&id), |progress| {
                        if let Some(j) = jobs.update(&id, |j| {
                            j.stage = Some(progress.stage);
                            j.eta_seconds = progress.eta;
                            j.estimate = progress.estimate;
                            j.bytes_processed = (orig_size as f64 * progress.percent as f64 / 100.) as u64;
                        }) { jobs::emit_update(&app, &j); }
                    })
            }).await;
            match result.map_err(|e| e.to_string()).and_then(|outcome| outcome) {
                Ok(outcome) => {
                    temporary = outcome.path;
                    note = Some(outcome.note);
                }
                Err(message) => {
                    fail_job(&jobs_reg, &app_handle, &job_id, format!("Compression stopped: {message}"));
                    return;
                }
            }
        }
        let actual_input_path = temporary.as_ref().map(|path| path.to_path_buf()).unwrap_or(original);
        let final_meta = if temporary.is_some() {
            mp4_probe::probe(&actual_input_path).unwrap_or(meta)
        } else { meta };
        let quality_label = if temporary.is_some() && runner_job.optimization.limit_1080p {
            final_meta.quality_label.clone()
        } else {
            quality_label
        };
        let final_size = actual_input_path.metadata().map(|m| m.len()).unwrap_or_default();
        if let Some(directory) = output_path.parent() {
            if let Err(err) = crate::performance::check_space(directory, final_size.saturating_mul(2)) {
                fail_job(&jobs_reg, &app_handle, &job_id, err);
                return;
            }
        }
        if let Some(j) = jobs_reg.update(&job_id, |j| {
            j.stage = Some("Encrypting AES-256...".into());
            j.quality_label = quality_label.clone();
            j.original_size = orig_size;
            j.compression_note = note;
            j.eta_seconds = None;
            j.estimate = None;
            j.bytes_total = final_size;
            j.bytes_processed = 0;
        }) {
            jobs::emit_update(&app_handle, &j);
        }

        let inputs = EncryptJobInputs {
            input_path: actual_input_path.clone(),
            output_path: output_path.clone(),
            video_id,
            tenant_id,
            master_key,
            title: runner_job.title.clone(),
            quality_label: quality_label.clone(),
            meta: final_meta,
        };

        let app_for_progress = app_handle.clone();
        let jobs_for_progress = jobs_reg.clone();
        let job_id_for_progress = job_id.clone();

        let encrypt_result = tauri::async_runtime::spawn_blocking(move || {
            #[cfg(windows)]
            let _background = crate::performance::windows::Background::enter();
            let _cleanup = temporary;
            let mut started = std::time::Instant::now();
            let mut emit = started;
            pipeline::encrypt_to_svf(inputs, |bytes_processed, bytes_total| {
                use crate::compress::Action;
                let jobs = &jobs_for_progress;
                let id = &job_id_for_progress;
                while jobs.action(id) == Action::Pause {
                    let pause = std::time::Instant::now();
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    started += pause.elapsed();
                }
                if jobs.action(id) == Action::Cancel { return Err(jobs::cancelled_error(id)); }
                let done = bytes_processed == bytes_total;
                if done || emit.elapsed().as_millis() >= 250 {
                    emit = std::time::Instant::now();
                    if let Some(j) = jobs.update(id, |j| {
                        j.bytes_processed = bytes_processed;
                        j.bytes_total = bytes_total;
                        if done {
                            j.interactive = false;
                            j.paused = false;
                            j.eta_seconds = None;
                            j.stage = Some("Finalizing encrypted file...".into());
                        } else if bytes_processed > 0 {
                            j.eta_seconds = Some((started.elapsed().as_secs_f64() *
                                bytes_total.saturating_sub(bytes_processed) as f64 / bytes_processed as f64).ceil() as u64);
                        }
                    }) {
                        if j.cancel_requested { return Err(jobs::cancelled_error(id)); }
                        jobs::emit_update(&app_for_progress, &j);
                    }
                }
                Ok(())
            })
        }).await;

        let res = match encrypt_result {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                fail_job(&jobs_reg, &app_handle, &job_id, e.to_string());
                return;
            }
            Err(e) => {
                fail_job(&jobs_reg, &app_handle, &job_id, format!("task join: {}", e));
                return;
            }
        };

        let mut params_map: BTreeMap<String, QualityEncryptionParams> = BTreeMap::new();
        params_map.insert(
            quality_label.clone(),
            QualityEncryptionParams {
                salt: res.encryption_salt_hex.clone(),
                nonce: res.encryption_nonce_hex.clone(),
            },
        );
        let mut hashes: BTreeMap<String, String> = BTreeMap::new();
        hashes.insert(quality_label.clone(), res.content_hash_hex.clone());
        let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
        sizes.insert(quality_label.clone(), res.svf_file_size);

        let request = RegisterEncryptedVideoRequest {
            video_id: video_id.to_string(),
            title: runner_job.title.clone(),
            duration_ms: res.duration_ms,
            qualities: vec![quality_label.clone()],
            encryption_params: params_map,
            content_hashes: hashes,
            file_sizes: sizes,
        };

        match api.register_encrypted_video(&request).await {
            Ok(server_resp) => {
                if let Some(j) = jobs_reg.update(&job_id, |j| {
                    j.status = status::LIVE.to_string();
                    j.finished_at = Some(chrono_now());
                    j.svf_file_size = Some(res.svf_file_size);
                    j.content_hash_hex = Some(res.content_hash_hex.clone());
                    j.output_path = Some(output_path.to_string_lossy().to_string());
                    j.needs_download_urls_for = server_resp.needs_download_urls_for.clone();
                    j.stage = None;
                }) {
                    jobs::emit_update(&app_handle, &j);
                }
            }
            Err(e) => {
                fail_job(
                    &jobs_reg,
                    &app_handle,
                    &job_id,
                    format!("register-encrypted-video: {}", e),
                );
            }
        }
    });
}

// ─── Auto-Watch Folder System (Req 5) ────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct AddWatchedFolderInput {
    pub path: String,
    pub batch_name: String,
    #[serde(default)]
    pub auto_create_course: bool,
    #[serde(default)]
    pub compress: Option<bool>,
}

#[tauri::command]
pub async fn get_watched_folders(
    state: State<'_, AppState>,
) -> Result<Vec<keystore::WatchedFolderConfig>, AppError> {
    let cfg = state.config.lock().await;
    Ok(cfg.watched_folders.clone())
}

#[tauri::command]
pub async fn add_watched_folder(
    input: AddWatchedFolderInput,
    state: State<'_, AppState>,
) -> Result<keystore::WatchedFolderConfig, AppError> {
    let p = std::path::Path::new(&input.path);
    if !p.exists() || !p.is_dir() {
        return Err(AppError::Validation(
            "Specified path does not exist or is not a folder".into(),
        ));
    }

    let mut cfg = state.config.lock().await;
    if cfg.watched_folders.iter().any(|wf| wf.path == input.path) {
        return Err(AppError::Validation(
            "This folder is already being watched".into(),
        ));
    }

    let batch_name = if input.batch_name.trim().is_empty() {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Batch")
            .to_string()
    } else {
        input.batch_name.trim().to_string()
    };

    let item = keystore::WatchedFolderConfig {
        id: Uuid::new_v4().to_string(),
        path: input.path,
        batch_name,
        enabled: true,
        auto_create_course: input.auto_create_course,
        last_scanned_at: None,
        last_status: Some("Active".into()),
        compress: input.compress.unwrap_or(true),
    };

    cfg.watched_folders.push(item.clone());
    keystore::save_config(&cfg)?;
    Ok(item)
}

#[tauri::command]
pub async fn toggle_watched_folder(
    id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let mut cfg = state.config.lock().await;
    if let Some(wf) = cfg.watched_folders.iter_mut().find(|w| w.id == id) {
        wf.enabled = enabled;
        wf.last_status = Some(if enabled { "Active".into() } else { "Paused".into() });
        keystore::save_config(&cfg)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_watched_folder(
    id: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let mut cfg = state.config.lock().await;
    cfg.watched_folders.retain(|w| w.id != id);
    keystore::save_config(&cfg)?;
    Ok(())
}

#[tauri::command]
pub async fn scan_watched_folders_now(
    app: AppHandle,
) -> Result<usize, AppError> {
    scan_watched_folders_internal(&app).await
}

/// Periodic background watcher scanner
pub async fn scan_watched_folders_internal(app: &AppHandle) -> Result<usize, AppError> {
    let state = app.state::<AppState>();

    // Guard: master key & tenant must be confirmed
    if state.master_key.lock().await.is_none() {
        return Ok(0);
    }
    let cfg = state.config.lock().await.clone();
    let tenant_id_str = match &cfg.tenant_id {
        Some(t) => t.clone(),
        None => return Ok(0),
    };
    let tenant_id = match Uuid::parse_str(&tenant_id_str) {
        Ok(u) => u,
        Err(_) => return Ok(0),
    };
    if cfg.master_key_tenant_id.as_deref() != Some(tenant_id_str.as_str()) {
        return Ok(0);
    }

    let watched_folders = cfg.watched_folders.clone();
    if watched_folders.is_empty() {
        return Ok(0);
    }

    let master_key = match *state.master_key.lock().await {
        Some(k) => k,
        None => return Ok(0),
    };

    const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v"];
    let mut total_queued = 0;

    for wf in watched_folders {
        if !wf.enabled {
            continue;
        }

        let folder = std::path::Path::new(&wf.path);
        if !folder.exists() || !folder.is_dir() {
            continue;
        }

        let read_dir = match std::fs::read_dir(folder) {
            Ok(rd) => rd,
            Err(_) => continue,
        };

        let output_dir = folder.join("encrypted_videos");
        let _ = std::fs::create_dir_all(&output_dir);

        let video_paths: Vec<std::path::PathBuf> = read_dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                if !p.is_file() {
                    return false;
                }
                let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if file_name.starts_with('.') || file_name.starts_with('~') {
                    return false;
                }
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| VIDEO_EXTS.contains(&e.to_lowercase().as_str()))
                    .unwrap_or(false)
            })
            .collect();

        for video_path in video_paths {
            let path_str = video_path.to_string_lossy().to_string();

            let title = video_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("video")
                .to_string();

            let output_path = pipeline::encrypted_path(&output_dir, &video_path);
            let alt_output_path = output_dir.join(format!("{}_1080p.svf", title));

            // Deduplication: skip if already encrypted
            if output_path.exists() {
                if let Ok(meta) = std::fs::metadata(&output_path) {
                    if meta.len() > 1024 {
                        continue;
                    }
                }
            }
            if alt_output_path.exists() {
                if let Ok(meta) = std::fs::metadata(&alt_output_path) {
                    if meta.len() > 1024 {
                        continue;
                    }
                }
            }

            // Skip if currently in job queue
            let active_jobs = state.jobs.list();
            if active_jobs.iter().any(|j| {
                j.input_path == path_str && (j.status == "queued" || j.status == "running")
            }) {
                continue;
            }

            // Stability check: file must be readable
            if std::fs::File::open(&video_path).is_err() {
                continue;
            }

            if let Err(_) = mp4_probe::validate_video_file(&path_str) {
                continue;
            }

            let meta = mp4_probe::probe(&path_str)
                .unwrap_or_else(|_| mp4_probe::VideoMeta::unknown());
            let quality_label = meta.quality_label.clone();
            let video_id = Uuid::new_v4();

            let mut job = JobInfo::new_queued(
                title.clone(),
                path_str.clone(),
                quality_label.clone(),
                video_id,
            );
            job.batch_id = Some(format!("watch-{}", wf.id));
            job.batch_name = Some(wf.batch_name.clone());
            job.optimization = cfg.optimization;
            job.output_path = Some(output_path.to_string_lossy().to_string());

            let job = state.jobs.add(job);
            jobs::emit_update(app, &job);

            spawn_pipeline_task(
                app.clone(),
                state.api.clone(),
                state.jobs.clone(),
                state.job_semaphore.clone(),
                job.clone(),
                output_path,
                meta,
                video_id,
                tenant_id,
                master_key,
                quality_label,
                wf.compress,
            );

            total_queued += 1;
        }
    }

    Ok(total_queued)
}
