// Stage only the reviewed Windows x64 build and its upstream notices.
import { createHash } from "node:crypto";
import { createReadStream, copyFileSync, mkdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { execFileSync } from "node:child_process";

const source = process.env.SVP_FFMPEG_EXE ||
  execFileSync("where.exe", ["ffmpeg.exe"], { encoding: "utf8" }).trim().split(/\r?\n/)[0];
const hash = createHash("sha256");
for await (const chunk of createReadStream(source)) hash.update(chunk);
if (hash.digest("hex") !== "228d7a8556258de907fdb55f36850078ebc7680b84ec30d84ea02e99bec1d1eb") {
  throw new Error("Set SVP_FFMPEG_EXE to Gyan's ffmpeg 8.1.1 essentials build (Windows x64).");
}
const dest = "src-tauri/vendor/ffmpeg";
mkdirSync(dest, { recursive: true });
const root = dirname(dirname(source));
for (const file of ["LICENSE", "README.txt"]) {
  copyFileSync(join(root, file), join(dest, file));
}
copyFileSync(source, join(dest, "ffmpeg.exe"));
