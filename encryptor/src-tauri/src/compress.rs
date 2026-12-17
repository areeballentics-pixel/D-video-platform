// compress.rs - Video compression before AES encryption
// Size savings depend on the source bitrate and content.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::io::{BufRead, BufReader};

pub fn find_ffmpeg() -> Option<PathBuf> {
    // The Windows installer owns this private copy. Never change the user's
    // PATH or replace an existing FFmpeg installation.
    #[cfg(windows)]
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned)) {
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

pub fn is_ffmpeg_available() -> bool {
    find_ffmpeg().is_some()
}

/// Compress video using H.264 (CRF 26, preset fast) + AAC 128k.
/// Returns Ok(Some(temp_path)) if compressed file is successfully created and smaller than original.
/// Returns Ok(None) if compression was skipped or output was not smaller.
pub fn compress_video<F: FnMut(f32)>(
    input_path: &Path,
    duration_ms: u64,
    mut on_progress: F,
) -> Result<Option<PathBuf>, String> {
    let ffmpeg_bin = match find_ffmpeg() {
        Some(bin) => bin,
        None => return Err("FFmpeg not found on system".to_string()),
    };

    let original_size = match std::fs::metadata(input_path) {
        Ok(m) => m.len(),
        Err(e) => return Err(format!("Cannot read input metadata: {}", e)),
    };

    // If file is very small (< 5 MB), compression overhead is not worth it
    if original_size < 5 * 1024 * 1024 {
        return Ok(None);
    }

    let temp_output = {
        let parent = input_path.parent().unwrap_or_else(|| Path::new("."));
        let stem = input_path.file_stem().unwrap_or_default().to_string_lossy();
        parent.join(format!("{}.compressing.tmp.mp4", stem))
    };

    // Clean up any stale temp file
    let _ = std::fs::remove_file(&temp_output);

    let mut cmd = Command::new(&ffmpeg_bin);
    cmd.arg("-y")
        .arg("-i")
        .arg(input_path)
        .arg("-c:v")
        .arg("libx264")
        .arg("-crf")
        .arg("26")
        .arg("-preset")
        .arg("fast")
        .arg("-pix_fmt")
        .arg("yuv420p")
        .arg("-c:a")
        .arg("aac")
        .arg("-b:a")
        .arg("128k")
        .arg("-movflags")
        .arg("+faststart")
        .arg("-progress")
        .arg("pipe:1")
        .arg(&temp_output)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Err(format!("Failed to spawn ffmpeg: {}", e)),
    };

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            // ffmpeg outputs out_time_us=... or out_time_ms=...
            if let Some(us_str) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = us_str.trim().parse::<u64>() {
                    let cur_ms = us / 1000;
                    if duration_ms > 0 {
                        let pct = ((cur_ms as f64 / duration_ms as f64) * 100.0).clamp(0.0, 99.0) as f32;
                        on_progress(pct);
                    }
                }
            }
        }
    }

    let status = match child.wait() {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&temp_output);
            return Err(format!("FFmpeg wait failed: {}", e));
        }
    };

    if !status.success() {
        let _ = std::fs::remove_file(&temp_output);
        return Err(format!("FFmpeg exited with non-zero status: {:?}", status.code()));
    }

    let compressed_size = match std::fs::metadata(&temp_output) {
        Ok(m) => m.len(),
        Err(_) => {
            let _ = std::fs::remove_file(&temp_output);
            return Ok(None);
        }
    };

    // If compression reduced file size, keep it!
    if compressed_size > 0 && compressed_size < original_size {
        on_progress(100.0);
        Ok(Some(temp_output))
    } else {
        // Discard if compressed version is not smaller than original
        let _ = std::fs::remove_file(&temp_output);
        Ok(None)
    }
}
