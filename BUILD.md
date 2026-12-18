# Build & Distribution

End-to-end build instructions for every distributable artifact.

## Components

| Artifact | Tooling | Output |
|---|---|---|
| Server (Docker image) | `docker compose build` | `svp-api:latest` |
| Encryptor (Win) | `cargo tauri build` | `SVPEncryptor_<v>_x64_en-US.msi` |
| Encryptor (macOS) | `cargo tauri build --target {x86_64,aarch64}-apple-darwin` | `SVPEncryptor_<v>.dmg` |
| Encryptor (Linux) | `cargo tauri build --bundles deb,appimage` | `.deb` + `.AppImage` |
| Player (Win) | `cargo tauri build` (in `player/`) | `SecurePlayer_<v>_x64_en-US.msi` |
| Android APK | `cd mobile && npm run android -- --variant=release` | `app-release.apk` |
| iOS IPA | Xcode → Product → Archive → Distribute App | `.ipa` |

## One-time setup

### Windows builds (encryptor + player)

```powershell
# Rust toolchain — install once
rustup default stable
rustup target add x86_64-pc-windows-msvc

# Install Tauri CLI
cargo install tauri-cli --version "^2.0"

# Visual Studio C++ Build Tools (required by tauri-build)
# Download from https://aka.ms/vs/17/release/vs_BuildTools.exe
```

### macOS builds (encryptor + player)

```bash
brew install rust
rustup target add x86_64-apple-darwin aarch64-apple-darwin
cargo install tauri-cli --version "^2.0"

# Optional — only needed for App Store / Gatekeeper notarization:
# Apple Developer Program ($99/yr)
# xcrun altool --notarize-app ...
```

### Linux builds (encryptor + player)

```bash
sudo apt install -y \
    libwebkit2gtk-4.1-dev \
    libssl-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    build-essential
cargo install tauri-cli --version "^2.0"
```

### Android (mobile)

```bash
# Android Studio with SDK + NDK
# In Android Studio: Tools → SDK Manager → SDK Tools → NDK (Side by side)

# Cargo NDK + targets
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install cargo-ndk
```

### iOS (mobile, Mac only)

```bash
# Xcode 16+
# Apple Developer Program account (for signing)

rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

cd mobile
npx pod-install
```

## Build commands

### Server image

```bash
docker compose -f docker-compose.prod.yml build server
docker tag svp-api:latest <your-registry>/svp-api:latest
docker push <your-registry>/svp-api:latest
```

### Encryptor (Windows)

The Windows installer ships an unmodified, private copy of Gyan's FFmpeg
8.1.1 essentials build for x64. Keep the extracted package layout, including
`LICENSE` and `README.txt` in the parent of `bin`. The staging script checks
the executable's SHA-256. Set `SVP_FFMPEG_EXE` to its full path if the first
FFmpeg on the build machine's PATH is a different version. End users do
not need to install FFmpeg. The installer leaves existing installations alone.

The upstream build notes list the libraries and build options. Include the
[FFmpeg source revision](https://github.com/FFmpeg/FFmpeg/tree/239f2c733d)
and the upstream license information with release notes.

```powershell
cd encryptor
$env:SVP_SERVER_URL = "https://api.allentics.com"
npm install
npm run tauri -- build --bundles nsis --ci
# Output: ../target/release/bundle/nsis/
```

For a clean Windows checkout, run `node stage-ffmpeg.mjs` from `encryptor/`
before running Cargo directly. The Tauri production build runs this step
automatically. The pinned [Essentials archive](https://github.com/GyanD/codexffmpeg/releases/download/8.1.1/ffmpeg-8.1.1-essentials_build.zip)
has SHA-256 `6f58ce889f59c311410f7d2b18895b33c03456463486f3b1ebc93d97a0f54541`.

### Encryptor local processing checks

From the repository root, set `SVP_TEST_VIDEO` to an absolute path to a
local H.264/AAC MP4. Repeat with a clip under 5 MiB and a low-bitrate lecture over three minutes.

```powershell
$env:PATH = (Resolve-Path encryptor/src-tauri/vendor/ffmpeg).Path + ';' + $env:PATH
$env:SVP_TEST_VIDEO = (Resolve-Path test-videos/sample.mp4).Path
cargo test --locked -p svp-encryptor --lib -- --include-ignored --test-threads=1 --nocapture
```

The optional media test checks pause, cancellation, automatic cleanup,
encryption, decryption and decoding. Set one test variable at a time to
`1` and unset it afterwards. `SVP_TEST_CPU` forces software encoding.
`SVP_TEST_FALLBACK` simulates an unavailable hardware encoder.
`SVP_TEST_RESIZE` exercises the resolution limit with a larger input.

Automatic mode rechecks memory, logical CPU count and power at job start.
Windows uses a background worker for encryption. The encoder samples load
every five seconds and reduces its CPU budget under pressure when Windows
permits job limits. Single, batch and watched jobs all require at least
40% savings on the final SVF. FFmpeg uses a bitrate budget and can retry
once at a tighter budget from the original. If the file is still too large,
no output is published. Use a fresh folder for testing to avoid existing outputs.

### Encryptor (macOS universal)

```bash
cd encryptor
SVP_SERVER_URL=https://api.yourplatform.com npm install
SVP_SERVER_URL=https://api.yourplatform.com cargo tauri build --target universal-apple-darwin
# Output: encryptor/src-tauri/target/universal-apple-darwin/release/bundle/dmg/*.dmg
```

### Encryptor (Linux)

```bash
cd encryptor
SVP_SERVER_URL=https://api.yourplatform.com npm install
SVP_SERVER_URL=https://api.yourplatform.com cargo tauri build
# Output: encryptor/src-tauri/target/release/bundle/{deb,appimage}/*.{deb,AppImage}
```

### Player (Windows / macOS / Linux)

Run the Encryptor build commands from `player/` with `SVP_SERVER_URL` set
in the build shell. The Allentics production API is `https://api.allentics.com`.
Release builds require an HTTPS origin without a trailing slash. Development
builds default to `http://127.0.0.1:8000` when the variable is absent.

For the Windows player installer, run from the repository root with the
updater signing key configured.

```powershell
Set-Location player
$env:SVP_SERVER_URL = "https://api.allentics.com"
Invoke-RestMethod "$env:SVP_SERVER_URL/health" -ErrorAction Stop
npm run tauri -- build --bundles nsis --ci
```

Before publishing, verify that the packaged player reaches the production
login service on a computer without a local API running.

### Android APK (release)

```bash
# 1. Build the Rust .so files for all 3 ABIs
cd crates/svf-core-jni
cargo ndk \
    -t arm64-v8a \
    -t armeabi-v7a \
    -t x86_64 \
    -o ../../mobile/android/app/src/main/jniLibs \
    build --release

# 2. Build the signed APK
cd ../../mobile
SVP_SERVER_URL=https://api.yourplatform.com \
    npx react-native run-android --variant=release
# Output: mobile/android/app/build/outputs/apk/release/app-release.apk
```

For a release-signed APK you need a keystore — see
`mobile/android/app/build.gradle` for `signingConfigs`. Don't commit the
keystore; pin its path via `MYAPP_UPLOAD_STORE_FILE` and friends in your
CI environment.

### iOS IPA (release, Mac only)

```bash
# 1. Build the Rust xcframework
cd crates/svf-core-ffi
cargo build --release --target aarch64-apple-ios
cargo build --release --target aarch64-apple-ios-sim
cargo build --release --target x86_64-apple-ios
mkdir -p target/sim
lipo -create \
    target/aarch64-apple-ios-sim/release/libsvf_core_ffi.a \
    target/x86_64-apple-ios/release/libsvf_core_ffi.a \
    -output target/sim/libsvf_core_ffi.a
xcodebuild -create-xcframework \
    -library target/aarch64-apple-ios/release/libsvf_core_ffi.a \
    -library target/sim/libsvf_core_ffi.a \
    -output ../../mobile/ios/svf-core/svf-core.xcframework

# 2. Open in Xcode
cd ../../mobile/ios
open SvpMobile.xcworkspace
# Product → Scheme → Edit Scheme → Run → Build Configuration: Release
# Product → Archive → Distribute App → App Store Connect / Ad Hoc
```

## Auto-updater

The encryptor app polls `GET /api/encryptor/latest` on launch (Tauri 2's
built-in updater). To publish a new version:

1. Build the new `.msi` / `.dmg` / `.AppImage`.
2. Sign it with your Tauri minisign key (one-time generated via
   `cargo tauri signer generate`).
3. Upload the artifacts to your CDN / S3 / GitHub Releases.
4. Set the server's `ENCRYPTOR_LATEST_JSON` env var to the new manifest:

```bash
ENCRYPTOR_LATEST_JSON='{"version":"0.2.0","notes":"...","pub_date":"2026-05-01T00:00:00Z","platforms":{"windows-x86_64":{"signature":"...","url":"https://your-cdn/SVPEncryptor_0.2.0_x64_en-US.msi"}}}'
```

Or write the same JSON to `/etc/svp/encryptor-latest.json` on the API host.

The encryptor will pick up the new version on its next launch.

## Distribution (initial)

| Channel | Artifact | Audience |
|---|---|---|
| Direct download from your site | Encryptor `.msi` / `.dmg` / `.AppImage` | Tenant admins |
| Direct download from your site | Player `.msi` / `.dmg` / `.AppImage` | Students (one-time install) |
| Google Play (internal testing → production) | Android APK / AAB | Students |
| TestFlight → App Store | iOS IPA | Students |
| Docker registry | Server image | You |
