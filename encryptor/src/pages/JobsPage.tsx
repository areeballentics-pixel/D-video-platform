import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { tauri, WatchedFolderConfig } from "@/lib/tauri";
import { useAppStore } from "@/store/appStore";
import { JobInfo } from "@/lib/types";
import { apiGet, apiPost } from "@/lib/rest";
import { Course } from "@/lib/admin-types";

// Folder icon SVG
function FolderIcon({ className = "w-4 h-4" }: { className?: string }) {
  return (
    <svg className={className} fill="none" viewBox="0 0 24 24" stroke="currentColor">
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M3 7v10a2 2 0 002 2h14a2 2 0 002-2V9a2 2 0 00-2-2h-6l-2-2H5a2 2 0 00-2 2z" />
    </svg>
  );
}

// Film/Video icon SVG
function VideoIcon({ className = "w-4 h-4" }: { className?: string }) {
  return (
    <svg className={className} fill="none" viewBox="0 0 24 24" stroke="currentColor">
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15 10l4.553-2.276A1 1 0 0121 8.618v6.764a1 1 0 01-1.447.894L15 14M5 18h8a2 2 0 002-2V8a2 2 0 00-2-2H5a2 2 0 00-2 2v8a2 2 0 002 2z" />
    </svg>
  );
}

// Eye / Watcher icon SVG
function EyeIcon({ className = "w-4 h-4" }: { className?: string }) {
  return (
    <svg className={className} fill="none" viewBox="0 0 24 24" stroke="currentColor">
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z" />
    </svg>
  );
}

// Chevron icon SVG
function ChevronIcon({ className = "w-4 h-4", open = false }: { className?: string; open?: boolean }) {
  return (
    <svg className={`${className} transition-transform ${open ? "rotate-180" : ""}`} fill="none" viewBox="0 0 24 24" stroke="currentColor">
      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M19 9l-7 7-7-7" />
    </svg>
  );
}

interface BatchCourseInfo {
  courseId: string | null;
  courseName: string;
  autoCreate: boolean;
  linkedVideos: string[];
}

export default function JobsPage() {
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [mode, setMode] = useState<"single" | "folder" | "watch">("single");
  const [watchedFolders, setWatchedFolders] = useState<WatchedFolderConfig[]>([]);
  const [newWatchPath, setNewWatchPath] = useState<string | null>(null);
  const [newWatchName, setNewWatchName] = useState("");
  const [scanningWatched, setScanningWatched] = useState(false);
  const [watchMessage, setWatchMessage] = useState("");

  // Single-file state
  const [pickedFile, setPickedFile] = useState<string | null>(null);
  const [customTitle, setCustomTitle] = useState("");
  const [singleSubmitting, setSingleSubmitting] = useState(false);
  const [singleError, setSingleError] = useState("");
  const [compressSingle, setCompressSingle] = useState(true);
  const [compressBatch, setCompressBatch] = useState(true);
  const [compressWatch, setCompressWatch] = useState(true);
  const options = useAppStore(s => s.status?.optimization);
  const [ffmpegStatus, setFfmpegStatus] = useState<Awaited<ReturnType<typeof tauri.checkFfmpegStatus>> | null>(null);

  useEffect(() => {
    tauri.checkFfmpegStatus().then(setFfmpegStatus).catch(() => {});
  }, []);

  // Folder batch state
  const [batch, setBatch] = useState<{
    folderPath: string | null;
    batchName: string;
    autoCreateCourse: boolean;
    submitting: boolean;
    error: string;
    successMessage: string;
  }>({
    folderPath: null,
    batchName: "",
    autoCreateCourse: true,
    submitting: false,
    error: "",
    successMessage: "",
  });

  // Batch to Course mapping (persisted in localStorage)
  const [batchCourseMap, setBatchCourseMap] = useState<Record<string, BatchCourseInfo>>(() => {
    try {
      const saved = localStorage.getItem("svp_batch_course_map");
      return saved ? JSON.parse(saved) : {};
    } catch {
      return {};
    }
  });

  const saveBatchCourseMap = (updater: (prev: Record<string, BatchCourseInfo>) => Record<string, BatchCourseInfo>) => {
    setBatchCourseMap((prev) => {
      const next = updater(prev);
      try {
        localStorage.setItem("svp_batch_course_map", JSON.stringify(next));
      } catch (e) {
        console.error("Failed to save batch course map:", e);
      }
      return next;
    });
  };

  // Poll / listen for job updates
  const loadJobs = useCallback(async () => {
    try {
      const list = await tauri.listJobs();
      setJobs(list);
    } catch (e) {
      console.error("list_jobs error:", e);
    }
  }, []);

  useEffect(() => {
    loadJobs();
    const interval = setInterval(loadJobs, 2000);
    tauri.getWatchedFolders().then(setWatchedFolders).catch(console.error);
    return () => clearInterval(interval);
  }, [loadJobs]);

  const refreshWatchedFolders = useCallback(async () => {
    try {
      const list = await tauri.getWatchedFolders();
      setWatchedFolders(list);
    } catch (e) {
      console.error(e);
    }
  }, []);

  const pickWatchFolder = async () => {
    try {
      const selected = await openDialog({ directory: true, multiple: false });
      if (typeof selected === "string") {
        setNewWatchPath(selected);
        if (!newWatchName) {
          const folderName = selected.replace(/\\/g, "/").split("/").pop() || "";
          setNewWatchName(folderName);
        }
      }
    } catch (e) {
      console.error(e);
    }
  };

  const addWatchFolderSubmit = async () => {
    if (!newWatchPath) return;
    setWatchMessage("");
    try {
      await tauri.addWatchedFolder(newWatchPath, newWatchName || "Batch", true, compressWatch);
      setNewWatchPath(null);
      setNewWatchName("");
      setWatchMessage("Watched folder added! Videos dropped here will be auto-encrypted.");
      await refreshWatchedFolders();
    } catch (e) {
      setWatchMessage(e instanceof Error ? e.message : "Failed to add watched folder");
    }
  };

  const toggleWatcher = async (id: string, currentEnabled: boolean) => {
    try {
      await tauri.toggleWatchedFolder(id, !currentEnabled);
      await refreshWatchedFolders();
    } catch (e) {
      console.error(e);
    }
  };

  const removeWatcher = async (id: string) => {
    if (!confirm("Stop watching this folder?")) return;
    try {
      await tauri.removeWatchedFolder(id);
      await refreshWatchedFolders();
    } catch (e) {
      console.error(e);
    }
  };

  const scanWatchedNow = async () => {
    setScanningWatched(true);
    setWatchMessage("");
    try {
      const queuedCount = await tauri.scanWatchedFoldersNow();
      setWatchMessage(
        queuedCount > 0
          ? `Scan complete: queued ${queuedCount} new video(s) for encryption!`
          : "Scan complete: all videos are already encrypted. No new files found."
      );
      await loadJobs();
    } catch (e) {
      setWatchMessage(e instanceof Error ? e.message : "Scan failed");
    } finally {
      setScanningWatched(false);
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    tauri.onJobUpdate((job) => {
      setJobs((prev) => {
        const idx = prev.findIndex((j) => j.id === job.id);
        if (idx === -1) return [job, ...prev];
        const next = [...prev];
        next[idx] = job;
        return next;
      });
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  // Auto-link completed live videos to their assigned course
  const linkedVideosRef = useRef<Set<string>>(new Set());

  const linkVideoToCourse = useCallback(
    async (batchId: string, videoId: string) => {
      const info = batchCourseMap[batchId];
      if (!info || !info.courseId || !info.autoCreate) return;

      const cacheKey = `${info.courseId}:${videoId}`;
      if (linkedVideosRef.current.has(cacheKey)) return;
      linkedVideosRef.current.add(cacheKey);

      try {
        await apiPost(`/api/admin/courses/${info.courseId}/videos`, {
          video_id: videoId,
          display_order: null,
        });
        saveBatchCourseMap((prev) => {
          const cur = prev[batchId];
          if (!cur) return prev;
          if (cur.linkedVideos.includes(videoId)) return prev;
          return {
            ...prev,
            [batchId]: {
              ...cur,
              linkedVideos: [...cur.linkedVideos, videoId],
            },
          };
        });
      } catch (err) {
        console.error(`Failed to link video ${videoId} to course ${info.courseId}:`, err);
      }
    },
    [batchCourseMap],
  );

  useEffect(() => {
    jobs.forEach((j) => {
      if (j.status === "live" && j.batch_id && batchCourseMap[j.batch_id]) {
        linkVideoToCourse(j.batch_id, j.video_id);
      }
    });
  }, [jobs, batchCourseMap, linkVideoToCourse]);

  // Single-file handlers
  const pickSingleFile = async () => {
    setSingleError("");
    try {
      const selected = await openDialog({
        multiple: false,
        filters: [{ name: "Video", extensions: ["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v"] }],
      });
      if (typeof selected === "string") {
        setPickedFile(selected);
        if (!customTitle) {
          const base = selected.replace(/\\/g, "/").split("/").pop() || "";
          const stem = base.replace(/\.[^.]+$/, "");
          setCustomTitle(stem);
        }
      }
    } catch (e) {
      setSingleError(e instanceof Error ? e.message : "Failed to pick file");
    }
  };

  const startSingleJob = async () => {
    if (!pickedFile) return;
    setSingleSubmitting(true);
    setSingleError("");
    try {
      const base = pickedFile.replace(/\\/g, "/").split("/").pop() || "video";
      const autoTitle = base.lastIndexOf(".") !== -1 ? base.substring(0, base.lastIndexOf(".")) : base;
      const title = customTitle.trim() || autoTitle || "video";
      const job = await tauri.startEncryptionJob(pickedFile, title, undefined, undefined, compressSingle);
      setJobs((prev) => [job, ...prev]);
      setPickedFile(null);
      setCustomTitle("");
    } catch (e) {
      setSingleError(e instanceof Error ? e.message : "Failed to start job");
    } finally {
      setSingleSubmitting(false);
    }
  };

  // Folder batch handlers
  const pickFolder = async () => {
    setBatch((b) => ({ ...b, error: "", successMessage: "" }));
    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Select folder with videos to encrypt",
      });
      if (typeof selected === "string") {
        const folderName = selected.replace(/\\/g, "/").split("/").pop() || "Batch";
        setBatch((b) => ({
          ...b,
          folderPath: selected,
          batchName: b.batchName || folderName,
        }));
      }
    } catch (e) {
      setBatch((b) => ({
        ...b,
        error: e instanceof Error ? e.message : "Failed to open folder picker",
      }));
    }
  };

  const startBatchJobs = async () => {
    if (!batch.folderPath) return;
    setBatch((b) => ({ ...b, submitting: true, error: "", successMessage: "" }));

    const batchName = batch.batchName.trim() || (batch.folderPath ? batch.folderPath.replace(/\\/g, "/").split("/").pop() : "Batch") || "Batch";
    let targetCourseId: string | null = null;

    try {
      // Step 1: If autoCreateCourse is enabled, check or create the course
      if (batch.autoCreateCourse) {
        try {
          const existingCourses = await apiGet<Course[]>("/api/admin/courses");
          const found = existingCourses.find(
            (c) => c.name.toLowerCase() === batchName.toLowerCase(),
          );
          if (found) {
            targetCourseId = found.id;
          } else {
            const created = await apiPost<Course>("/api/admin/courses", {
              name: batchName,
              description: `Batch imported from folder ${batchName}`,
              tags: [],
            });
            targetCourseId = created.id;
          }
        } catch (courseErr) {
          console.error("Course creation warning:", courseErr);
          // Don't abort encryption if course creation network fails, just warn
        }
      }

      // Step 2: Queue all videos in the folder for encryption
      const result = await tauri.startFolderBatch(batch.folderPath, batchName, compressBatch);

      // Step 3: Register batch in batchCourseMap
      saveBatchCourseMap((prev) => ({
        ...prev,
        [result.batch_id]: {
          courseId: targetCourseId,
          courseName: batchName,
          autoCreate: batch.autoCreateCourse,
          linkedVideos: [],
        },
      }));

      // Update state with newly queued jobs
      setJobs((prev) => {
        const newIds = new Set(result.jobs.map((j) => j.id));
        const kept = prev.filter((j) => !newIds.has(j.id));
        return [...result.jobs, ...kept];
      });

      const courseMsg = batch.autoCreateCourse && targetCourseId
        ? ` Course "${batchName}" linked.`
        : "";
      const msg = result.queued > 0
        ? `Queued ${result.queued} video(s) from "${batchName}".${result.skipped > 0 ? ` (${result.skipped} already-encrypted/invalid files skipped).` : ""}${courseMsg}`
        : `All ${result.skipped} video(s) in "${batchName}" are already encrypted in encrypted_videos/. No new videos to encrypt.${courseMsg}`;
      setBatch({
        folderPath: null,
        batchName: "",
        autoCreateCourse: true,
        submitting: false,
        error: "",
        successMessage: msg,
      });
    } catch (e) {
      setBatch((b) => ({
        ...b,
        submitting: false,
        error: e instanceof Error ? e.message : "Failed to start folder batch",
      }));
    }
  };

  const cancelJob = async (jobId: string) => {
    try {
      await tauri.cancelJob(jobId);
    } catch (e) {
      console.error("Failed to cancel job:", e);
    }
  };

  // Split jobs into active and history
  const activeJobs = jobs.filter((j) => j.status === "queued" || j.status === "running");
  const historyJobs = jobs.filter((j) => j.status !== "queued" && j.status !== "running");

  return (
    <div className="mx-auto max-w-5xl space-y-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold text-white">Encryption jobs</h1>
          <p className="text-sm text-slate-400">
            Encrypt videos into offline-secure .svf format and register with the server.
          </p>
        </div>

        {/* Tab Toggle: Single Video vs Folder Batch */}
        <div className="flex items-center gap-3">
          {ffmpegStatus?.available && (
            <div className="flex items-center gap-1.5 rounded-full bg-emerald-950/70 border border-emerald-800 px-2.5 py-1 text-[11px] font-semibold text-emerald-300">
              <span className="h-1.5 w-1.5 rounded-full bg-emerald-400 animate-pulse" />
              <span>Compression ready</span>
            </div>
          )}
          {ffmpegStatus && !ffmpegStatus.available && (
            <span className="text-xs text-amber-300">FFmpeg missing. Reinstall or turn off compression.</span>
          )}
          <div className="flex rounded-lg bg-slate-900 p-1 border border-slate-800">
          <button
            type="button"
            onClick={() => setMode("single")}
            className={`flex items-center gap-2 rounded-md px-3.5 py-1.5 text-xs font-semibold transition ${
              mode === "single"
                ? "bg-indigo-600 text-white shadow"
                : "text-slate-400 hover:text-white"
            }`}
          >
            <VideoIcon className="w-3.5 h-3.5" />
            Single video
          </button>
          <button
            type="button"
            onClick={() => setMode("folder")}
            className={`flex items-center gap-2 rounded-md px-3.5 py-1.5 text-xs font-semibold transition ${
              mode === "folder"
                ? "bg-indigo-600 text-white shadow"
                : "text-slate-400 hover:text-white"
            }`}
          >
            <FolderIcon className="w-3.5 h-3.5" />
            Folder Batch
          </button>
          <button
            type="button"
            onClick={() => setMode("watch")}
            className={`flex items-center gap-2 rounded-md px-3.5 py-1.5 text-xs font-semibold transition ${
              mode === "watch"
                ? "bg-indigo-600 text-white shadow"
                : "text-slate-400 hover:text-white"
            }`}
          >
            <EyeIcon className="w-3.5 h-3.5" />
            Auto-Watch Folders
          </button>
          </div>
        </div>
      </div>

      {options && ffmpegStatus && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-800 bg-slate-900/60 px-4 py-3 text-xs text-slate-400">
          <div>
            <span className="font-semibold text-slate-100">{options.mode}</span>
            {options.mode === "Automatic" && " · " + ffmpegStatus.automatic}
            {" · "}{options.cpu_only ? "CPU only" : "Hardware detection on"}
            {" · "}{options.limit_1080p ? "1080p limit" : "Original resolution"}
          </div>
          <span>{ffmpegStatus.machine.cores} logical CPUs
            {ffmpegStatus.machine.ram_mb > 0 && " · " + (ffmpegStatus.machine.ram_mb / 1024).toFixed(1) + " GB RAM"}
            {ffmpegStatus.machine.battery && " · On battery"}
            {" · Change in Settings"}</span>
        </div>
      )}

      {/* Mode A: Single Video Form */}
      {mode === "single" && (
        <div className="rounded-xl border border-slate-800 bg-slate-900/60 p-5 space-y-4">
          <h2 className="text-sm font-semibold text-slate-200">Start a single video encryption</h2>
          {singleError && (
            <p className="rounded-md border border-red-900 bg-red-950 px-3 py-2 text-xs text-red-300">
              {singleError}
            </p>
          )}

          <div className="flex items-center gap-3">
            <button
              type="button"
              onClick={pickSingleFile}
              className="rounded-lg bg-slate-800 px-4 py-2 text-xs font-semibold text-white hover:bg-slate-700 transition"
            >
              {pickedFile ? "Change file..." : "Pick video file..."}
            </button>
            <span className="text-xs text-slate-400 truncate max-w-lg">
              {pickedFile || "No file selected"}
            </span>
          </div>

          <div>
            <label className="block text-xs font-medium text-slate-400 mb-1">
              Video title (optional)
            </label>
            <input
              type="text"
              value={customTitle}
              onChange={(e) => setCustomTitle(e.target.value)}
              placeholder="Defaults to filename without extension"
              className="w-full rounded-lg border border-slate-800 bg-slate-950 px-3 py-2 text-xs text-white placeholder-slate-500 focus:border-indigo-500 focus:outline-none"
            />
          </div>

          <p className="text-xs text-slate-500">
            The encrypted file keeps the original filename with a .svf extension. Editing the title only changes what students see.
          </p>

          <div className="rounded-lg border border-slate-800 bg-slate-950 p-3">
            <label className="flex items-center gap-2.5 cursor-pointer select-none text-xs text-slate-300">
              <input
                type="checkbox"
                checked={compressSingle}
                onChange={(e) => setCompressSingle(e.target.checked)}
                className="h-4 w-4 rounded border-slate-700 bg-slate-900 text-indigo-600 focus:ring-indigo-500"
              />
              <span className="font-semibold text-slate-200">
                Compress video before encryption
              </span>
              <span className="rounded bg-indigo-950/80 border border-indigo-700/60 px-2 py-0.5 text-[10px] font-semibold text-indigo-300">
                H.264 + AAC
              </span>
            </label>
            <p className="mt-1 pl-6 text-[11px] text-slate-500">
              Compresses locally using H.264. Savings depend on the original video. Long compatible videos are sampled first.
            </p>
          </div>

          <button
            type="button"
            disabled={!pickedFile || singleSubmitting}
            onClick={startSingleJob}
            className="rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-50 transition"
          >
            {singleSubmitting ? "Starting..." : "Start encryption"}
          </button>
        </div>
      )}

      {/* Mode B: Folder Batch Form */}
      {mode === "folder" && (
        <div className="rounded-xl border border-slate-800 bg-slate-900/60 p-5 space-y-4">
          <div>
            <h2 className="text-sm font-semibold text-slate-200">Encrypt an entire folder</h2>
            <p className="text-xs text-slate-400 mt-0.5">
              Pick a folder - every video inside will be encrypted automatically. The folder name is used as the batch name.
            </p>
          </div>

          {batch.error && (
            <p className="rounded-md border border-red-900 bg-red-950 px-3 py-2 text-xs text-red-300">
              {batch.error}
            </p>
          )}

          {batch.successMessage && (
            <p className="rounded-md border border-emerald-900 bg-emerald-950/80 px-3 py-2 text-xs text-emerald-300">
              {batch.successMessage}
            </p>
          )}

          <div className="flex items-center gap-3">
            <button
              type="button"
              onClick={pickFolder}
              className="flex items-center gap-2 rounded-lg bg-slate-800 px-4 py-2 text-xs font-semibold text-white hover:bg-slate-700 transition"
            >
              <FolderIcon className="w-3.5 h-3.5" />
              {batch.folderPath ? "Change folder..." : "Pick folder..."}
            </button>
            <span className="text-xs text-slate-400 truncate max-w-lg">
              {batch.folderPath || "No folder selected"}
            </span>
          </div>

          <div>
            <label className="block text-xs font-medium text-slate-400 mb-1">
              Batch name
            </label>
            <input
              type="text"
              value={batch.batchName}
              onChange={(e) => setBatch((b) => ({ ...b, batchName: e.target.value }))}
              placeholder="Auto-filled from folder name"
              className="w-full rounded-lg border border-slate-800 bg-slate-950 px-3 py-2 text-xs text-white placeholder-slate-500 focus:border-indigo-500 focus:outline-none"
            />
            <p className="text-xs text-slate-500 mt-1">
              You can edit this - it is how the batch will appear in your job history.
            </p>
          </div>

          {/* Course Auto-Creation Toggle */}
          <div className="pt-1">
            <label className="flex items-start gap-3 cursor-pointer p-3.5 rounded-lg bg-slate-950/80 border border-slate-800 hover:border-slate-700 transition">
              <input
                type="checkbox"
                checked={batch.autoCreateCourse}
                onChange={(e) => setBatch((b) => ({ ...b, autoCreateCourse: e.target.checked }))}
                className="mt-0.5 h-4 w-4 rounded border-slate-700 bg-slate-900 text-indigo-600 focus:ring-indigo-500"
              />
              <div className="flex-1">
                <span className="text-xs font-semibold text-slate-200 flex items-center gap-2">
                  Automatically create Course and link all videos
                  {batch.autoCreateCourse && (
                    <span className="rounded bg-indigo-900/60 px-2 py-0.5 text-[10px] text-indigo-300 border border-indigo-700/50">
                      Auto-Course Enabled
                    </span>
                  )}
                </span>
                <p className="text-xs text-slate-400 mt-1">
                  {batch.autoCreateCourse
                    ? `A new Course named "${batch.batchName || "your folder name"}" will be created (or linked if it exists), and every video will be attached to it upon encryption.`
                    : "Videos will only be encrypted in bulk. No course will be created, allowing you to assign them to courses manually later."}
                </p>
              </div>
            </label>
          </div>

          <div className="rounded-lg border border-slate-800 bg-slate-950 p-3">
            <label className="flex items-center gap-2.5 cursor-pointer select-none text-xs text-slate-300">
              <input
                type="checkbox"
                checked={compressBatch}
                onChange={(e) => setCompressBatch(e.target.checked)}
                className="h-4 w-4 rounded border-slate-700 bg-slate-900 text-indigo-600 focus:ring-indigo-500"
              />
              <span className="font-semibold text-slate-200">
                Compress all videos before encryption
              </span>
              <span className="rounded bg-indigo-950/80 border border-indigo-700/60 px-2 py-0.5 text-[10px] font-semibold text-indigo-300">
                H.264 + AAC
              </span>
            </label>
            <p className="mt-1 pl-6 text-[11px] text-slate-500">
              Files under 5 MiB normally skip compression. Compatible videos with little potential savings keep their original quality.
            </p>
          </div>

          <button
            type="button"
            disabled={!batch.folderPath || batch.submitting}
            onClick={startBatchJobs}
            className="flex items-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-50 transition"
          >
            <FolderIcon className="w-3.5 h-3.5" />
            {batch.submitting ? "Queuing videos..." : "Start batch encryption"}
          </button>
        </div>
      )}

      {/* Mode C: Auto-Watch Folders */}
      {mode === "watch" && (
        <div className="rounded-xl border border-slate-800 bg-slate-900/60 p-5 space-y-5">
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
            <div>
              <h2 className="text-sm font-bold text-white flex items-center gap-2">
                <EyeIcon className="w-4 h-4 text-indigo-400" />
                Auto-Watch Folders (Zero-Click Encryption)
              </h2>
              <p className="text-xs text-slate-400 mt-1">
                Monitors local or Google Drive synced folders. Dropping new recordings automatically encrypts them into{" "}
                <code className="text-indigo-300 bg-slate-950 px-1 py-0.5 rounded">encrypted_videos/</code>.
              </p>
            </div>
            <button
              type="button"
              onClick={scanWatchedNow}
              disabled={scanningWatched}
              className="flex items-center gap-2 self-start sm:self-auto rounded-lg border border-slate-700 bg-slate-800 px-3.5 py-1.5 text-xs font-semibold text-slate-200 hover:bg-slate-700 disabled:opacity-50 transition"
            >
              {scanningWatched ? "Scanning..." : "Scan Now"}
            </button>
          </div>

          {watchMessage && (
            <p className="rounded-md border border-indigo-900/60 bg-indigo-950/70 px-3 py-2 text-xs text-indigo-200">
              {watchMessage}
            </p>
          )}

          {/* Add Watched Folder Box */}
          <div className="rounded-lg border border-slate-800 bg-slate-950/70 p-4 space-y-3">
            <h3 className="text-xs font-semibold text-slate-300">Add a folder to watch</h3>
            <div className="flex flex-col sm:flex-row gap-3 items-stretch sm:items-center">
              <button
                type="button"
                onClick={pickWatchFolder}
                className="flex items-center justify-center gap-2 rounded-lg bg-slate-800 px-3 py-2 text-xs font-semibold text-white hover:bg-slate-700 transition"
              >
                <FolderIcon className="w-3.5 h-3.5" />
                {newWatchPath ? "Change folder..." : "Pick folder..."}
              </button>
              <input
                type="text"
                value={newWatchName}
                onChange={(e) => setNewWatchName(e.target.value)}
                placeholder="Batch / Course Name (e.g. Batch 2026)"
                className="flex-1 rounded-lg border border-slate-800 bg-slate-900 px-3 py-2 text-xs text-white placeholder-slate-500 focus:border-indigo-500 focus:outline-none"
              />
              <button
                type="button"
                onClick={addWatchFolderSubmit}
                disabled={!newWatchPath}
                className="rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-50 transition"
              >
                + Add Watcher
              </button>
            </div>

            <label className="flex items-center gap-2 cursor-pointer select-none text-xs text-slate-300 pt-1">
              <input
                type="checkbox"
                checked={compressWatch}
                onChange={(e) => setCompressWatch(e.target.checked)}
                className="h-4 w-4 rounded border-slate-700 bg-slate-900 text-indigo-600 focus:ring-indigo-500"
              />
              <span className="text-slate-300">
                Auto-compress incoming videos before encryption
              </span>
            </label>
            {newWatchPath && (
              <p className="text-[11px] text-slate-400 truncate">
                Selected: <span className="font-mono text-slate-300">{newWatchPath}</span>
              </p>
            )}
          </div>

          {/* List of Watched Folders */}
          <div className="space-y-2">
            <h3 className="text-xs font-semibold text-slate-400">
              Watched Folders ({watchedFolders.length})
            </h3>
            {watchedFolders.length === 0 ? (
              <p className="rounded-lg border border-slate-800/80 bg-slate-950/40 p-6 text-center text-xs text-slate-500">
                No folders being watched yet. Pick a folder above to start automatic monitoring.
              </p>
            ) : (
              <div className="space-y-2">
                {watchedFolders.map((wf) => (
                  <div
                    key={wf.id}
                    className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 rounded-lg border border-slate-800 bg-slate-950/80 p-3.5"
                  >
                    <div className="space-y-1">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-bold text-white">{wf.batch_name}</span>
                        <span
                          className={`rounded px-1.5 py-0.5 text-[10px] font-semibold ${
                            wf.enabled
                              ? "bg-emerald-950 text-emerald-300 border border-emerald-800"
                              : "bg-slate-800 text-slate-400"
                          }`}
                        >
                          {wf.enabled ? "Watching" : "Paused"}
                        </span>
                      </div>
                      <p className="font-mono text-[11px] text-slate-400 break-all">{wf.path}</p>
                    </div>

                    <div className="flex items-center gap-2 self-end sm:self-auto">
                      <button
                        type="button"
                        onClick={() => toggleWatcher(wf.id, wf.enabled)}
                        className={`rounded px-2.5 py-1 text-xs font-semibold transition border ${
                          wf.enabled
                            ? "border-amber-900/60 bg-amber-950/40 text-amber-300 hover:bg-amber-900/60"
                            : "border-emerald-900/60 bg-emerald-950/40 text-emerald-300 hover:bg-emerald-900/60"
                        }`}
                      >
                        {wf.enabled ? "Pause" : "Resume"}
                      </button>
                      <button
                        type="button"
                        onClick={() => removeWatcher(wf.id)}
                        className="rounded border border-red-900/60 bg-red-950/40 px-2.5 py-1 text-xs font-semibold text-red-300 hover:bg-red-900/60 transition"
                      >
                        Remove
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Active Jobs Section */}
      <div className="space-y-3">
        <h2 className="text-sm font-semibold text-slate-400">
          Active ({activeJobs.length})
        </h2>
        {activeJobs.length === 0 ? (
          <p className="text-xs text-slate-500">No active encryption jobs.</p>
        ) : (
          <JobGroupedList
            jobs={activeJobs}
            onCancel={cancelJob}
            batchCourseMap={batchCourseMap}
          />
        )}
      </div>

      {/* History Section */}
      <div className="space-y-3">
        <h2 className="text-sm font-semibold text-slate-400">
          History ({historyJobs.length})
        </h2>
        {historyJobs.length === 0 ? (
          <p className="text-xs text-slate-500">No completed jobs yet.</p>
        ) : (
          <JobGroupedList
            jobs={historyJobs}
            batchCourseMap={batchCourseMap}
          />
        )}
      </div>
    </div>
  );
}

// Group jobs by batch_id
function JobGroupedList({
  jobs,
  onCancel,
  batchCourseMap,
}: {
  jobs: JobInfo[];
  onCancel?: (id: string) => void;
  batchCourseMap: Record<string, BatchCourseInfo>;
}) {
  const { singles, batches } = useMemo(() => {
    const singles: JobInfo[] = [];
    const batches = new Map<string, JobInfo[]>();

    for (const job of jobs) {
      if (job.batch_id) {
        const existing = batches.get(job.batch_id) || [];
        existing.push(job);
        batches.set(job.batch_id, existing);
      } else {
        singles.push(job);
      }
    }
    return { singles, batches };
  }, [jobs]);

  return (
    <div className="space-y-4">
      {/* Batch Groups */}
      {Array.from(batches.entries()).map(([batchId, batchJobs]) => (
        <BatchGroupCard
          key={batchId}
          batchId={batchId}
          jobs={batchJobs}
          onCancel={onCancel}
          courseInfo={batchCourseMap[batchId]}
        />
      ))}

      {/* Single Jobs */}
      {singles.map((job) => (
        <JobCard key={job.id} job={job} onCancel={onCancel} />
      ))}
    </div>
  );
}

// Collapsible Batch Group Card
function BatchGroupCard({
  batchId: _batchId,
  jobs,
  onCancel,
  courseInfo,
}: {
  batchId: string;
  jobs: JobInfo[];
  onCancel?: (id: string) => void;
  courseInfo?: BatchCourseInfo;
}) {
  const [open, setOpen] = useState(true);

  const batchName = jobs[0]?.batch_name || "Batch";
  const total = jobs.length;
  const completed = jobs.filter((j) => j.status === "live").length;
  const running = jobs.filter((j) => j.status === "running").length;
  const queued = jobs.filter((j) => j.status === "queued").length;
  const failed = jobs.filter((j) => j.status === "failed").length;

  const percent = total > 0 ? Math.round((completed / total) * 100) : 0;
  const isFinished = running === 0 && queued === 0;

  return (
    <div className="rounded-xl border border-slate-800 bg-slate-900/60 overflow-hidden">
      {/* Batch Header Bar */}
      <div
        onClick={() => setOpen((o) => !o)}
        className="flex items-center justify-between px-4 py-3 bg-slate-800/40 hover:bg-slate-800/60 cursor-pointer select-none transition"
      >
        <div className="flex items-center gap-3">
          <FolderIcon className="w-5 h-5 text-indigo-400 flex-shrink-0" />
          <div>
            <div className="flex items-center gap-2">
              <span className="text-sm font-semibold text-white">{batchName}</span>
              <span className="text-xs text-slate-400">
                ({completed}/{total} completed)
              </span>

              {/* Course Assignment Badge */}
              {courseInfo?.autoCreate && courseInfo.courseId ? (
                <span className="rounded bg-indigo-950 px-2 py-0.5 text-[10px] font-medium text-indigo-300 border border-indigo-800">
                  Course: {courseInfo.courseName} ({courseInfo.linkedVideos.length}/{total} added)
                </span>
              ) : courseInfo && !courseInfo.autoCreate ? (
                <span className="rounded bg-slate-800 px-2 py-0.5 text-[10px] font-medium text-slate-400 border border-slate-700">
                  Unassigned (Encrypt only)
                </span>
              ) : null}
            </div>

            <p className="text-[11px] text-slate-400 mt-0.5">
              {running > 0 && `${running} running · `}
              {queued > 0 && `${queued} queued · `}
              {failed > 0 && `${failed} failed · `}
              {isFinished ? "Batch complete" : "Batch in progress"}
            </p>
          </div>
        </div>

        <div className="flex items-center gap-3">
          {/* Progress Bar */}
          <div className="w-32 bg-slate-800 rounded-full h-2 overflow-hidden hidden sm:block">
            <div
              className={`h-2 transition-all duration-300 ${
                isFinished && failed === 0 ? "bg-emerald-500" : "bg-indigo-500"
              }`}
              style={{ width: `${percent}%` }}
            />
          </div>
          <span className="text-xs font-semibold text-slate-300 w-10 text-right">
            {percent}%
          </span>
          <ChevronIcon className="w-4 h-4 text-slate-400" open={open} />
        </div>
      </div>

      {/* Expanded Jobs List */}
      {open && (
        <div className="divide-y divide-slate-800/60 p-2 space-y-2">
          {jobs.map((job) => (
            <JobCard key={job.id} job={job} onCancel={onCancel} isNested />
          ))}
        </div>
      )}
    </div>
  );
}

// Single Job Item
function JobCard({
  job,
  onCancel,
  isNested = false,
}: {
  job: JobInfo;
  onCancel?: (id: string) => void;
  isNested?: boolean;
}) {
  const percent =
    job.bytes_total > 0
      ? Math.min(100, Math.round((job.bytes_processed / job.bytes_total) * 100))
      : 0;

  const mbProcessed = (job.bytes_processed / (1024 * 1024)).toFixed(1);
  const mbTotal = (job.bytes_total / (1024 * 1024)).toFixed(1);

  return (
    <div
      className={`rounded-lg border p-4 space-y-2 transition ${
        isNested
          ? "border-slate-800/60 bg-slate-950/40"
          : "border-slate-800 bg-slate-900/60"
      }`}
    >
      <div className="flex items-start justify-between gap-4">
        <div>
          <div className="flex items-center gap-2">
            <span className="text-sm font-semibold text-white">{job.title}</span>
            <span className="rounded bg-slate-800 px-2 py-0.5 text-[10px] text-slate-400 font-mono">
              {job.quality_label}
            </span>
          </div>
          <p className="text-xs text-slate-500 truncate max-w-xl mt-0.5">
            {job.input_path}
          </p>
        </div>

        <div className="flex items-center gap-2">
          {job.paused ? <span className="text-xs text-amber-300">Paused</span> : <StatusBadge status={job.status} />}
          {job.interactive && !job.cancel_requested && (
            <button type="button" className="rounded bg-indigo-950 px-2 py-1 text-xs text-indigo-200 hover:bg-indigo-900"
              onClick={() => void tauri.pauseJob(job.id, !job.paused).catch(console.error)}>
              {job.paused ? "Resume" : "Pause"}
            </button>
          )}
          {(job.interactive || job.status === "queued") && onCancel && (
            <button
              type="button"
              onClick={() => onCancel(job.id)}
              className="text-xs text-rose-400 hover:text-rose-300 px-2 py-1 rounded bg-rose-950/50 border border-rose-900 transition"
            >
              Cancel
            </button>
          )}
        </div>
      </div>

      {job.status === "running" && (
        <div className="space-y-1 pt-1">
          <div className="flex justify-between text-xs text-slate-400">
            <span>{job.cancel_requested ? "Cancelling..." : job.stage || "Processing..."}</span>
            {!job.paused && job.eta_seconds != null && job.eta_seconds > 0 && (
              <span>About {job.eta_seconds < 60 ? job.eta_seconds + "s" : Math.ceil(job.eta_seconds / 60) + " min"} left in stage</span>
            )}
            <span>
              {job.estimate ? "Estimated " + (job.estimate / 1048576).toFixed(1) + " MiB" :
                job.stage?.startsWith("Encrypting") ? mbProcessed + " / " + mbTotal + " MiB" : mbTotal + " MiB"}
            </span>
            <span className="font-semibold">{percent}%</span>
          </div>
          <div className="h-1.5 w-full rounded-full bg-slate-800 overflow-hidden">
            <div
              className="h-full bg-indigo-500 transition-all duration-200"
              style={{ width: `${percent}%` }}
            />
          </div>
        </div>
      )}

      {job.compression_note && (
        <p className="text-xs text-slate-400">{job.compression_note}</p>
      )}
      {job.status === "live" && job.original_size > 0 && job.svf_file_size != null && (
        <p className="text-xs text-slate-300">
          Original {(job.original_size / 1048576).toFixed(2)} MiB → Encrypted {(job.svf_file_size / 1048576).toFixed(2)} MiB
          {" · "}{(100 * Math.max(0, 1 - job.svf_file_size / job.original_size)).toFixed(1)}% saved
        </p>
      )}
      {job.status === "live" && job.output_path && (
        <p className="text-xs text-emerald-400">
          Encryption complete - file saved at {job.output_path}
        </p>
      )}

      {job.status === "failed" && job.error_message && (
        <p className="text-xs text-red-400">{job.error_message}</p>
      )}
    </div>
  );
}

function StatusBadge({ status }: { status: string }) {
  const styles: Record<string, string> = {
    queued: "bg-slate-800 text-slate-300 border-slate-700",
    running: "bg-indigo-950 text-indigo-300 border-indigo-800",
    live: "bg-emerald-950 text-emerald-300 border-emerald-800",
    failed: "bg-red-950 text-red-300 border-red-800",
    cancelled: "bg-amber-950 text-amber-300 border-amber-800",
  };
  return (
    <span
      className={`rounded px-2 py-0.5 text-xs font-medium border ${
        styles[status] || "bg-slate-800 text-slate-400 border-slate-700"
      }`}
    >
      {status}
    </span>
  );
}
