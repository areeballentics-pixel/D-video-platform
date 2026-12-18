// compress.rs - Video compression before AES encryption
// Size savings depend on the source bitrate and content.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn find_ffmpeg() -> Option<PathBuf> {
    // The Windows installer owns this private copy. Never change the user's
    // PATH or replace an existing FFmpeg installation.
    #[cfg(windows)]
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned))
    {
        let private = dir.join("ffmpeg").join("ffmpeg.exe");
        if private.is_file() {
            return Some(private);
        }
        // A damaged release installation should not run arbitrary PATH tools.
        if !cfg!(debug_assertions) {
            return None;
        }
    }
    // 1. Direct invocation test
    let mut check_cmd = Command::new("ffmpeg");
    check_cmd.arg("-version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        check_cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Ok(out) = check_cmd.output() {
        if out.status.success() {
            return Some(PathBuf::from("ffmpeg"));
        }
    }

    // 2. Search PATH directories manually
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let exe = dir.join("ffmpeg.exe");
            if exe.is_file() {
                return Some(exe);
            }
            let bin = dir.join("ffmpeg");
            if bin.is_file() {
                return Some(bin);
            }
        }
    }

    // 3. Search common Windows locations (e.g. WinGet Gyan.FFmpeg package)
    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let winget_dir = PathBuf::from(&local_app_data)
                .join("Microsoft")
                .join("WinGet")
                .join("Packages");
            if winget_dir.exists() {
                if let Ok(entries) = std::fs::read_dir(&winget_dir) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.contains("FFmpeg") {
                            let sub_dir = entry.path();
                            if let Ok(sub_entries) = std::fs::read_dir(&sub_dir) {
                                for sub in sub_entries.flatten() {
                                    let cand = sub.path().join("bin").join("ffmpeg.exe");
                                    if cand.exists() {
                                        return Some(cand);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let cand = PathBuf::from("C:\\ffmpeg\\bin\\ffmpeg.exe");
        if cand.exists() {
            return Some(cand);
        }
    }

    None
}

use crate::performance::{check_space, Machine, Mode};
use std::{
    sync::{mpsc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempPath;

#[derive(Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    pub cpu_only: bool,
    pub limit_1080p: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Run,
    Pause,
    Cancel,
}

pub struct Progress {
    pub stage: String,
    pub percent: f32,
    pub eta: Option<u64>,
    pub estimate: Option<u64>,
}

pub struct Outcome {
    pub path: TempPath,
    pub note: String,
}

fn command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
        };
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    cmd
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Encoder {
    #[cfg(test)]
    Unavailable,
    Intel,
    Nvidia,
    Amd,
    Cpu,
}
impl Encoder {
    fn label(self) -> &'static str {
        match self {
            #[cfg(test)]
            Self::Unavailable => "Test encoder",
            Self::Intel => "Intel Quick Sync",
            Self::Nvidia => "NVIDIA NVENC",
            Self::Amd => "AMD AMF",
            Self::Cpu => "CPU",
        }
    }
    fn configure(self, cmd: &mut Command, mode: Mode, threads: &str) {
        match self {
            #[cfg(test)]
            Self::Unavailable => cmd.args(["-c:v", "missing_encoder_for_test"]),
            Self::Intel => cmd.args([
                "-c:v", "h264_qsv", "-preset", "veryfast", "-pix_fmt", "nv12",
            ]),
            Self::Nvidia => cmd.args([
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "25",
                "-pix_fmt",
                "yuv420p",
            ]),
            Self::Amd => cmd.args([
                "-c:v", "h264_amf", "-quality", "balanced", "-rc", "vbr_peak", "-pix_fmt", "nv12",
            ]),
            Self::Cpu => cmd.args([
                "-c:v",
                "libx264",
                "-crf",
                "25",
                "-preset",
                mode.preset(),
                "-threads:v",
                threads,
                "-pix_fmt",
                "yuv420p",
            ]),
        };
    }
}

fn detect(bin: &Path) -> Encoder {
    static CHOICE: OnceLock<Encoder> = OnceLock::new();
    *CHOICE.get_or_init(|| {
        if cfg!(windows) {
            for encoder in [Encoder::Intel, Encoder::Nvidia, Encoder::Amd] {
                let mut cmd = command(bin);
                cmd.args([
                    "-f",
                    "lavfi",
                    "-i",
                    "color=size=640x360:rate=30",
                    "-frames:v",
                    "2",
                ]);
                encoder.configure(&mut cmd, Mode::Balanced, "1");
                if let Ok(mut child) = cmd.args(["-f", "null", "-"]).spawn() {
                    let start = Instant::now();
                    loop {
                        match child.try_wait() {
                            Ok(Some(status)) if status.success() => return encoder,
                            Ok(Some(_)) => break,
                            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                                thread::sleep(Duration::from_millis(50))
                            }
                            _ => {
                                let _ = child.kill();
                                let _ = child.wait();
                                break;
                            }
                        }
                    }
                }
            }
        }
        Encoder::Cpu
    })
}

pub fn final_limit(bytes: u64) -> u64 {
    (u128::from(bytes) * 60 / 100) as u64
}

// Allow for the SVF header, title, trailer and 44-byte chunk index entries.
fn media_limit(bytes: u64) -> u64 {
    let limit = final_limit(bytes);
    limit.saturating_sub(1024 + 44 * limit.div_ceil(crate::pipeline::CHUNK_SIZE as u64))
}

// Leave headroom for MP4 tables, audio overhead and encoder rate variation.
fn rates(limit: u64, duration_ms: u64, retry: bool) -> (u64, u64) {
    let total = if duration_ms == 0 {
        5_096_000
    } else {
        (u128::from(limit) * 80 * if retry { 72 } else { 89 } / u128::from(duration_ms))
            .min(12_096_000) as u64
    };
    let audio = (total / 4).clamp(32_000, 96_000);
    (total.saturating_sub(audio).max(16_000), audio)
}

#[cfg(test)]
fn compatible(path: &Path) -> (bool, bool) {
    let Ok(file) = std::fs::File::open(path) else {
        return (false, false);
    };
    let Ok(meta) = file.metadata() else {
        return (false, false);
    };
    let Ok(mp4) = mp4::Mp4Reader::read_header(BufReader::new(file), meta.len()) else {
        return (false, false);
    };
    let tracks = mp4.tracks();
    let video = tracks
        .values()
        .filter(|t| matches!(t.track_type(), Ok(mp4::TrackType::Video)))
        .all(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264)))
        && tracks
            .values()
            .any(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264)));
    let audio = tracks
        .values()
        .filter(|t| matches!(t.track_type(), Ok(mp4::TrackType::Audio)))
        .all(|t| {
            matches!(
                t.audio_profile(),
                Ok(mp4::AudioObjectType::AacLowComplexity)
            )
        });
    (video && audio, audio)
}

struct Plan<'a> {
    limit: u64,
    retry: bool,
    bin: &'a Path,
    input: &'a Path,
    output: &'a Path,
    mode: Mode,
    encoder: Encoder,
    threads: usize,
    resize: bool,
    duration: u64,
}

impl Plan<'_> {
    fn run(
        &self,
        control: &impl Fn() -> Action,
        report: &mut impl FnMut(Progress),
    ) -> Result<(), String> {
        let mut cmd = command(self.bin);
        let threads = self.threads.to_string();
        let decode = self.threads.min(3).to_string();
        cmd.args(["-threads", &decode, "-filter_threads", &decode]);
        cmd.arg("-i")
            .arg(self.input)
            .args(["-map", "0:V:0", "-map", "0:a:0?", "-sn", "-dn"]);
        if self.resize {
            cmd.args([
                "-vf",
                "scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",
            ]);
        } else {
            cmd.args(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2"]);
        }
        self.encoder.configure(&mut cmd, self.mode, &threads);
        let (video, audio) = rates(self.limit, self.duration, self.retry);
        if self.encoder != Encoder::Cpu {
            cmd.args(["-b:v", &(video * 9 / 10).to_string()]);
        }
        cmd.args([
            "-maxrate",
            &video.to_string(),
            "-bufsize",
            &video.to_string(),
            "-c:a",
            "aac",
            "-b:a",
            &audio.to_string(),
            "-ac",
            if audio < 64000 { "1" } else { "2" },
        ]);
        cmd.args([
            "-movflags",
            "+faststart",
            "-progress",
            "pipe:1",
            "-f",
            "mp4",
        ])
        .arg(self.output)
        .stdout(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Cannot launch FFmpeg: {e}"))?;
        #[cfg(windows)]
        let limit = crate::performance::windows::Limit::attach(&child, self.mode);
        #[cfg(windows)]
        let load = crate::performance::windows::Load::new();
        let (tx, rx) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(us) = line
                    .strip_prefix("out_time_us=")
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    if tx.send(us / 1000).is_err() {
                        break;
                    }
                }
            }
        });
        let mut paused = false;
        let mut elapsed = Duration::ZERO;
        let mut last = Instant::now();
        let mut sampled = last;
        let mut busy = false;
        let label = if self.retry {
            "Retrying at lower bitrate"
        } else {
            "Compressing"
        };
        let mut processed = 0;
        let mut initial = true;
        let result = loop {
            match child.try_wait() {
                Ok(Some(s)) => {
                    break if s.success() {
                        Ok(())
                    } else {
                        Err(format!("{} encoding failed ({s})", self.encoder.label()))
                    }
                }
                Err(e) => break Err(e.to_string()),
                _ => {}
            }
            let action = control();
            if action == Action::Cancel {
                break Err("Cancelled".into());
            }
            let now = Instant::now();
            if !paused {
                elapsed += now - last;
            }
            last = now;
            if (action == Action::Pause) != paused {
                #[cfg(windows)]
                if let Err(e) = crate::performance::windows::pause(&child, !paused) {
                    break Err(e);
                }
                paused = !paused;
            }
            if sampled.elapsed() >= Duration::from_secs(5) && !paused {
                sampled = now;
                #[cfg(windows)]
                {
                    busy = load.busy();
                    if let Some(job) = &limit {
                        job.set(if busy {
                            self.mode.cap() / 2
                        } else {
                            self.mode.cap()
                        });
                    }
                }
                if let Err(e) = check_space(self.output.parent().unwrap(), 0) {
                    break Err(e);
                }
            }
            let update = rx.try_iter().last();
            if initial || update.is_some() {
                initial = false;
                processed = update.unwrap_or(processed);
                let fraction = if self.duration == 0 {
                    0.
                } else {
                    (processed as f64 / self.duration as f64).min(0.99)
                };
                let eta = (fraction > 0. && elapsed.as_secs() >= 2)
                    .then(|| (elapsed.as_secs_f64() * (1. - fraction) / fraction).ceil() as u64);
                report(Progress {
                    stage: format!(
                        "{} · {:?} · {}{}",
                        label,
                        self.mode,
                        self.encoder.label(),
                        if busy { " · Reduced load" } else { "" }
                    ),
                    percent: fraction as f32 * 100.,
                    eta,
                    estimate: Some(self.limit),
                });
            }
            thread::sleep(Duration::from_millis(150));
        };
        if result.is_err() {
            let _ = child.kill();
        }
        let _ = child.wait();
        let _ = reader.join();
        result
    }
}

pub fn compress_video(
    input: &Path,
    meta: &crate::mp4_probe::VideoMeta,
    options: Options,
    control: impl Fn() -> Action,
    mut report: impl FnMut(Progress),
) -> Result<Outcome, String> {
    let size = input.metadata().map_err(|e| e.to_string())?.len();
    let limit = media_limit(size);
    let resize =
        options.limit_1080p && (meta.width > 1920 || meta.height > 1080 || meta.width == 0);
    let machine = Machine::current();
    let mode = machine.choose(options.mode);
    let duration = meta.duration_ms;
    let bin = find_ffmpeg().ok_or("FFmpeg missing. Reinstall Encryptor.")?;
    let encoder = if options.cpu_only {
        Encoder::Cpu
    } else {
        detect(&bin)
    };
    #[cfg(test)]
    let encoder = if std::env::var_os("SVP_TEST_FALLBACK").is_some() {
        Encoder::Unavailable
    } else {
        encoder
    };
    if control() == Action::Cancel {
        return Err("Cancelled".into());
    }
    // A private, uniquely named temporary file stays outside the watched
    // folder and is removed on errors, cancellation and after encryption.
    let tmp = tempfile::Builder::new()
        .prefix("svp-")
        .suffix(".tmp")
        .tempfile()
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let mut plan = Plan {
        limit,
        retry: false,
        bin: &bin,
        input,
        output: &tmp,
        mode,
        encoder,
        threads: mode.threads(machine.cores),
        resize,
        duration,
    };
    check_space(
        tmp.parent().unwrap(),
        if duration == 0 { size } else { limit },
    )?;
    let mut fallback = false;
    loop {
        if control() == Action::Cancel {
            return Err("Cancelled".into());
        }
        if let Err(error) = plan.run(&control, &mut report) {
            if plan.encoder == Encoder::Cpu || control() == Action::Cancel {
                return Err(error);
            }
            plan.encoder = Encoder::Cpu;
            fallback = true;
            continue;
        }
        let actual = tmp.metadata().map_err(|e| e.to_string())?.len();
        let output = crate::mp4_probe::probe(&tmp).map_err(|e| e.to_string())?;
        if actual == 0
            || output.width == 0
            || output.duration_ms == 0
            || output.duration_ms + (plan.duration / 100).clamp(250, 2000) < plan.duration
        {
            return Err("Compressed video was incomplete. Original file preserved.".into());
        }
        if actual <= limit {
            break;
        }
        if plan.retry {
            return Err(
                "Could not reduce this video by 40%. No encrypted file saved. Original preserved."
                    .into(),
            );
        }
        // Always retry from the source, never transcode a lossy result twice.
        plan.retry = true;
        plan.encoder = Encoder::Cpu;
        plan.duration = output.duration_ms;
    }
    let note = format!(
        "{:?} · {}{}",
        mode,
        plan.encoder.label(),
        if fallback {
            " · Software fallback"
        } else {
            ""
        }
    );
    Ok(Outcome { path: tmp, note })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4_probe::probe;

    #[test]
    fn size_budget_includes_container_and_rounds_down() {
        assert_eq!(final_limit(200_000_001), 120_000_000);
        assert!(media_limit(200_000_000) < 120_000_000);
        assert_eq!(media_limit(50), 0);
        assert!(rates(1000000, 10000, true).0 < rates(1000000, 10000, false).0);
    }

    #[test]
    fn old_settings_default_to_auto() {
        let settings: crate::keystore::AppConfig = serde_json::from_str(
            r#"{"server_url":"https://api.allentics.com","max_concurrent_jobs":8}"#,
        )
        .unwrap();
        assert_eq!(settings.optimization.mode, Mode::Automatic);
        assert!(!settings.optimization.limit_1080p && !settings.optimization.cpu_only);
    }

    #[test]
    #[ignore = "requires SVP_TEST_VIDEO pointing to a local H.264/AAC lecture and FFmpeg"]
    fn local_video_smoke() {
        let file = PathBuf::from(std::env::var_os("SVP_TEST_VIDEO").unwrap());
        let source = probe(&file).unwrap();
        assert!(compatible(&file).0);
        let initial = file.metadata().unwrap().len();
        let options = Options {
            mode: Mode::Eco,
            cpu_only: std::env::var_os("SVP_TEST_CPU").is_some(),
            limit_1080p: std::env::var_os("SVP_TEST_RESIZE").is_some(),
        };
        let start = Instant::now();
        let mut stages = Vec::new();
        let result = compress_video(
            &file,
            &source,
            options,
            || {
                if start.elapsed().as_millis() < 800 {
                    Action::Pause
                } else {
                    Action::Run
                }
            },
            |p| {
                if stages.last() != Some(&p.stage) {
                    eprintln!("{}", p.stage);
                    stages.push(p.stage);
                }
            },
        )
        .unwrap();
        eprintln!("{}", result.note);
        if std::env::var_os("SVP_TEST_FALLBACK").is_some() {
            assert!(result.note.contains("Software fallback"));
        }
        let compressed = result.path;
        let meta = probe(&compressed).unwrap();
        if options.limit_1080p {
            assert!(meta.width <= 1920 && meta.height <= 1080);
        } else {
            assert_eq!((meta.width, meta.height), (source.width, source.height));
        }
        assert!(meta.duration_ms.abs_diff(source.duration_ms) < 500);
        assert!(compatible(&compressed).0);
        let bytes = compressed.metadata().unwrap().len();
        eprintln!("{} to {} bytes in {:?}", initial, bytes, start.elapsed());
        assert!(bytes < initial);
        // Exercise the unmodified player format with actual compressed media.
        let dir = tempfile::tempdir().unwrap();
        let output_path = crate::pipeline::encrypted_path(dir.path(), &file);
        let master_key = [0x45; 32];
        let job = crate::pipeline::EncryptJobInputs {
            max_output_size: final_limit(initial),
            input_path: compressed.to_path_buf(),
            output_path: output_path.clone(),
            video_id: uuid::Uuid::new_v4(),
            tenant_id: uuid::Uuid::new_v4(),
            master_key,
            title: "Test lecture".into(),
            quality_label: meta.quality_label.clone(),
            meta,
        };
        crate::pipeline::encrypt_to_svf(job, |_, _| Ok(())).unwrap();
        let saved = output_path.metadata().unwrap().len();
        eprintln!("Final SVF {saved} bytes");
        assert!(saved <= final_limit(initial));
        let mut svf = svf_core::SvfFile::open(&output_path).unwrap();
        let key = svf_core::SecureKey::derive_video_key(
            &master_key,
            &svf.header.encryption_salt,
            &svf.header.video_id,
            &svf.header.tenant_id,
            svf.header.quality,
        )
        .unwrap();
        let mut recovered = Vec::new();
        for i in 0..svf.chunk_count() {
            let chunk = svf.read_chunk(i).unwrap();
            assert!(svf.verify_chunk_hash(i, &chunk));
            recovered.extend(
                svf_core::decrypt_chunk(&key, &svf.header.encryption_nonce, i as u64, &chunk)
                    .unwrap(),
            );
        }
        assert_eq!(
            recovered.as_slice(),
            std::fs::read(&compressed).unwrap().as_slice()
        );
        let decoded = command(&find_ffmpeg().unwrap())
            .args(["-xerror", "-threads", "2", "-i"])
            .arg(&compressed)
            .args(["-f", "null", "-"])
            .status()
            .unwrap();
        assert!(decoded.success());
        let temp = compressed.to_path_buf();
        drop(compressed);
        assert!(!temp.exists());
        let started = Instant::now();
        let cancelled = compress_video(
            &file,
            &source,
            options,
            || {
                if started.elapsed().as_millis() < 400 {
                    Action::Pause
                } else {
                    Action::Cancel
                }
            },
            |_| {},
        );
        assert!(matches!(cancelled, Err(reason) if reason == "Cancelled"));
        assert_eq!(file.metadata().unwrap().len(), initial);
    }
}
