# Design

## Context

The project starts from an empty repository. See proposal.md for motivation and scope, and the specs for required behavior.

Constraints that shape the approach:

- Target hardware for development and testing: RTX 4070 Super (Ada) and Elgato Game Capture 4K S (USB, UVC class device).
- A capture card only delivers finished pixels. Game-engine frame generation (DLSS Frame Generation through Streamline) needs motion vectors and depth from the game, so it cannot be used.
- The NVIDIA FRUC library (Optical Flow SDK 4.0 and later) interpolates between two frames at any timestamp, uses the GPU optical flow hardware plus CUDA, works with Direct3D 11 textures, and accepts only 8-bit NV12 or ARGB surfaces. It needs a Turing or newer GPU and driver 511.65 or later. When an interpolated frame misses its quality bar it returns the previous frame and sets `bHasFrameRepetitionOccurred`.
- Consoles keep a fixed HDMI refresh rate. A 30 fps PS5 game arrives in a 60 Hz signal with every frame repeated twice.
- All development happens on an Intel Mac. The app builds and runs only on Windows, and the maintainer runs the executables on a Windows PC.
- The repository is public on GitHub. Hosted runners are free for public repositories but have no NVIDIA GPU and no capture device.

## Goals / Non-Goals

**Goals:**

- Keep frames on the GPU from capture to present, with no CPU copies on the hot path.
- Keep the frame generation off path as low latency as the platform allows (fullscreen video eligible for independent flip).
- Keep testable logic in a crate that builds and tests on Linux.
- A small, readable codebase with one enhancement, in contrast to the reference app.

**Non-Goals:**

- Remote Play, Sunshine or screen capture sources. UVC capture devices only.
- Upscaling, denoising, color grading, LUTs, recording or export.
- Changing settings from inside fullscreen (no overlay UI).
- Rendering at a resolution other than the window size.
- AMD or Intel frame generation backends.
- Code signing the installer.
- HDR10+ or Dolby Vision. Static HDR10 only.

## Decisions

### D1. Rust core, Tauri and React control window, separate native video window

```
+------------------------- one process ----------------------------------+
|  Tauri window (React)            native video window (Win32 HWND)       |
|  settings, stats     --invoke-->  D3D11 flip-model swapchain            |
|                      <--event---  pipeline thread                       |
+-------------------------------------------------------------------------+
```

The video window is a plain Win32 window that the Rust core owns. It is never covered by web content. In fullscreen it is a borderless window covering the monitor, so Windows can use independent flip.

Alternatives considered:
- C++ with Dear ImGui: least friction with the NVIDIA and Microsoft samples, but the developer prefers Rust.
- C# with WinUI 3: a real native UI, at the cost of an extra interop layer and a heavier runtime.
- React overlay on the video (a transparent WebView2 over a child swapchain HWND): breaks on Windows airspace issues, forces compositor blending (about one extra frame of latency), and depends on Tauri multi-webview, which is unstable.
- egui overlay drawn into the swapchain: works in fullscreen, but no React.
- Streaming video into the webview: no stable zero-copy path into WebView2. Copies would add latency and CPU load.

### D2. Workspace layout

```
crates/core/   pure Rust, no Windows dependencies: cadence detection, multiplier
               rules, frame scheduling, A/V delay, settings state machine
crates/win/    Media Foundation capture, D3D11 rendering and shaders, WASAPI
               audio, FRUC bindings
src-tauri/     Tauri commands and events, thin glue between UI and pipeline
ui/            React control window
xtask/         developer tasks (fixtures, probe, spike-fruc, gpu-check)
```

`core` builds and tests on Linux, so most logic is tested on the cheapest runner. Windows APIs come through `windows-rs`, Microsoft's official Rust crate. Existing camera crates (for example `nokhwa`) are not used because they hand back CPU buffers.

### D3. Capture with the Media Foundation source reader on a D3D11 device manager

`IMFSourceReader` is created with an `IMFDXGIDeviceManager` attribute, so decoded frames arrive as D3D11 textures (NV12 for SDR, P010 for HDR when the device offers it). The same reader opens a video file from a URL. That gives the one justified abstraction, a frame-source trait with two implementations (device and file), and the file implementation exercises the real capture code in tests.

Capture modes come from the media types the device reports. The user never types a resolution or frame rate.

### D4. Cadence detection recovers the real game frame rate

Each incoming frame gets a cheap GPU difference metric against the previous frame (a downsampled luma difference computed in a compute shader, read back as a single value). The `core` crate classifies frames as new or repeated, estimates the content frame rate from the pattern over a sliding window, and drops repeats before frame generation. The user override (30, 40, 60) replaces the estimate when set. The metric is computed on the GPU, while classification and estimation are pure logic tested in `core`.

Alternative considered: always assume half the signal rate. Fails on 60 fps games, 40 fps modes and menus.

### D5. Frame generation with NVIDIA FRUC

FRUC is loaded at runtime from `NvFRUC.dll` (the NVIDIA-recommended secure load), so the app still runs without it and reports frame generation as unavailable. Bindings cover the five exported functions (create, register resource, process, unregister resource, destroy), handwritten or generated with `bindgen` from `NvFRUC.h`. Input and output are shared D3D11 NV12 textures synchronized with `ID3D11Fence`.

For multiplier `m`, each new source frame pair produces `m - 1` interpolated frames at timestamps `k/m` (k = 1..m-1). Frames are presented at even intervals of `1 / (game_fps * m)`. Interpolation needs the next source frame, so the added latency is at least one source frame interval plus processing time. The stats report this estimate.

Offered multipliers: `m` is offered when `game_fps * m` is no more than the display refresh rate (with a 0.5% tolerance, so 59.94 Hz counts as 60). The refresh rate does not need to be a multiple of the output: at 30 fps on a 144 Hz display x2 (60), x3 (90) and x4 (120) are all offered. Without VRR this shows uneven frame times, which is accepted so that 144 Hz and 165 Hz monitors get frame generation.

Alternatives considered: RIFE on TensorRT (better quality, much heavier, a larger dependency, kept as a possible later backend). Writing a custom interpolator now (see D6).

### D6. HDR with 8-bit FRUC and dithering (H1)

```
P010 (PQ, BT.2020) --+--> [FG off] -------------------------------+--> present
                     +--> [FG on]  10->8 bit, PQ kept, dithered   |
                                   --> FRUC NV12 --> generated ---+
                                   source frames stay 10-bit -----+
```

When frame generation is on with an HDR source, a shader converts P010 to NV12 while keeping the PQ encoding and BT.2020 primaries, with ordered or blue-noise dithering. FRUC only moves pixels, so it does not need to know about the color encoding. Source frames are presented at full 10-bit precision, and only generated frames go through 8 bits.

Presentation: on an HDR display (Windows HDR on), the swapchain is `R10G10B10A2` with `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`. On an SDR display, a tone-mapping shader maps HDR to SDR. HDR static metadata from the console is probably not available through UVC, so defaults are used.

HDR detection: from the capture media type when it reveals the transfer function. Otherwise the user sets a "Source is HDR" toggle.

Alternatives considered:
- H2, a custom 10-bit interpolator on the raw optical flow API: full precision, but most of FRUC's hole-filling quality would have to be rebuilt. This is the upgrade path if spike 2 shows visible banding.
- H3, falling back to SDR when frame generation is on: does not meet the goal.

### D7. Audio passthrough over WASAPI with a matching delay

The source reader's audio stream is played on the default output device through WASAPI shared mode. The `core` crate computes the target delay from the current video pipeline delay (cadence buffering, frame generation lookahead, presentation queue), and the audio path holds samples to match it. The delay is recomputed when settings change.

### D8. Control panel contract

The UI holds no pipeline logic. React calls Tauri commands (`list_devices`, `set_source`, `set_capture_mode`, `set_game_fps`, `set_hdr_source`, `set_frame_gen`, `set_fullscreen`, `start`, `stop`) and listens for events (`state`, `stats`, `error`). The `core` crate decides which choices are valid (for example the offered multipliers), and the UI only renders what it receives. Settings are saved in the Tauri app data directory and restored on start. Choosing a capture mode starts the stream. `start` covers the cases where the source is already selected (after a restart, a reconnect or closing the video window), since choosing the same value in a dropdown does nothing.

### D9. Testing

```
every push to dev (hosted, free)          before a release (Windows PC)
+----------------------------------+      +----------------------------------+
| ubuntu:  core unit + coverage    |      | xtask.exe gpu-check (from CI)    |
|          React Vitest            |      |  FRUC x2/x3 frame count, timing  |
| windows: build, clippy,          |      |  HDR + dither banding metric     |
|          WARP shader tests,      |      |  ms per frame at 1080p and 4K    |
|          pipeline e2e (fixtures),|      |  real PS5 clips (never in git)   |
|          test kit upload         |      | manual session with the app      |
+----------------------------------+      +----------------------------------+
```

- Unit tests: `cargo-llvm-cov` on `core` with a gate of 75% line coverage. Coverage on `win` is reported without a gate (FFI and COM glue cannot be meaningfully covered on hosted CI). Vitest covers React components and the command and event client.
- Pipeline end-to-end tests run on `windows-latest` with D3D11 on WARP (the software rasterizer): file source, cadence, presentation scheduling with frame generation off, HDR conversion shaders, and read-back of frame counts, timestamps and pixel checks.
- Fixtures are generated in CI with ffmpeg from a test pattern with a known moving object: 1080p60 with 30 fps content repeated, true 1080p60, 40 fps content, and 4K60 HDR10 P010. No binary fixtures or game footage in git. Where the hosted runner cannot decode a clip (HEVC Main10 is the likely case), tests use raw NV12 or P010 frames instead.
- Hosted CI has no NVIDIA GPU, capture device or audio output. Tests use stand-ins: injected device and error events, a stand-in interpolator, a forced refresh rate, and A/V offset computed from timestamps.
- UI end-to-end tests (`tauri-driver`) are left out. The UI is small, and component tests plus command tests cover it.
- GPU checks run on the Windows PC with the CI-built `xtask.exe gpu-check`, not on a self-hosted runner, because a self-hosted runner on a public repository would run fork PR code on that PC. The result is recorded in the release PR through a template checkbox.

### D10. Branching and CI triggers

```
commit --push--> dev (trunk, unprotected) --> CI on push
                  |
                  +-- release PR dev -> main (merge commit, never squash)
                          |
                          v
                       main (default branch, ruleset: PR only, required checks)
                          |
                          +--> release workflow
```

- Commits go straight to `dev`. CI runs on `push` to `dev` and on `pull_request` (for outside contributors).
- An optional local `pre-push` hook runs `cargo fmt --check`, `clippy` (Windows code through `scripts/check-windows.sh`) and `core` tests.
- `dev` merges into `main` with a merge commit, so the branches never diverge.
- Dependabot sets `target-branch: dev`. The PR template reminds contributors to target `dev`.
- Workflow speed: `Swatinem/rust-cache`, path filters (skip Windows jobs for changes to docs and plans only, so the test kit stays current) and `concurrency` with `cancel-in-progress`.

### D11. Automated release on merge to main (option A)

```
push to main
  --> git-cliff --bumped-version (conventional commits since last tag)
  --> no feat/fix since last tag? stop, no release
  --> write version into Cargo.toml / tauri.conf.json / package.json (workspace only)
  --> tauri build on windows-latest
  --> tag vX.Y.Z, GitHub Release: git-cliff changelog, installer, SHA-256 checksums
```

The version lives only in git tags. Repository files keep `0.0.0-dev`, so CI never commits back and `main` never diverges from `dev`. Before 1.0, `feat` and breaking changes bump the minor version, and `fix` bumps the patch version. A CI job on push to `dev` flags non-conventional commit messages, since nobody reviews commits.

Alternatives considered: CI commits the bump to `main` and back-merges into `dev` (more machinery, with conflict risk). `release-please` and `semantic-release` (built around their own release PR on the default branch, which would add a second PR).

### D12. Development loop from macOS

| Code | Written and checked on the Mac | Built and tested | Run for real |
|---|---|---|---|
| `core`, `ui` | build and tests | CI | Windows PC |
| `win`, `xtask` hardware commands | type check and `clippy` for `x86_64-pc-windows-msvc` | CI on `windows-latest` | Windows PC |
| `src-tauri` | format only | CI on `windows-latest` | Windows PC |

- The type check needs no linker or Windows SDK for `win` and `xtask`. `src-tauri` is left to CI, since its build script may need Windows tools.
- The Windows PC needs no developer tools. CI uploads a test kit (installer, `xtask.exe`, fixtures), downloaded from the Actions run. `NvFRUC.dll` is added by hand on that PC.
- Whatever runs on the Windows PC leaves something to send back: `xtask.exe` commands write a report file next to themselves, and the app writes a log in its app data directory.
- Hardware checks are grouped into a few checkpoints (tasks 2.3, 3.6, 9.4, 12.2) to limit round trips. The two spike checkpoints come early because their results can change the design.

Alternatives considered: a Windows virtual machine on the Mac (no NVIDIA GPU or optical flow hardware, so the hardware checks would still need the PC). A self-hosted runner on the Windows PC (see D9).

## Spike findings

### Hosted runner capabilities (task 1.8)

Measured by `cargo xtask runner-probe` in the `windows` CI job (run 46652529887, `windows-latest`, 2026-12-01). The job prints the same lines on every run.

| Check | Result | Consequence or fallback |
|---|---|---|
| D3D11 WARP device | ok, feature level 11.0 | Pipeline tests run on WARP |
| `D3D11_CREATE_DEVICE_VIDEO_SUPPORT` on WARP | rejected | No D3D11 video processor in CI: format conversion and scaling stay in our own shaders (D6), so CI covers them |
| Offscreen render and staging read-back | ok, exact pixel values | Pixel checks read back through a staging texture |
| NV12 and P010 textures | create and shader sample ok | Raw frames can be uploaded and sampled |
| Win32 window and flip-model swapchain on WARP | ok, presented | Window creation and present run in CI (offscreen read-back is still the check) |
| H.264 1080p through the source reader on a DXGI device manager | ok, 30 of 30 frames as NV12 textures, with or without advanced video processing | File source tests use H.264 fixtures through the real reader code |
| HEVC Main10 (4K HDR10) through the source reader | fails, `MF_E_TOPO_CODEC_NOT_FOUND` (0xC00D5212): no HEVC decoder on the runner | HDR tests use raw P010 frames (ffmpeg `-pix_fmt p010le -f rawvideo`) uploaded into P010 textures; the reader code is covered by the H.264 clips |

Pitfalls seen:

- Decoded 1080p textures are 1920x1088 (the decoder pads to 16-line macroblocks). The pipeline crops to the media type's frame size or display aperture.
- Decoded luma is limited range (white is 235, not 255), so pixel checks expect video levels.

### `NvFRUC.dll` redistribution (task 3.5)

**Decision: the installer does not bundle `NvFRUC.dll`. The user supplies it.**

Basis: the public [Optical Flow SDK 5.0 license](https://docs.nvidia.com/video-technologies/optical-flow-sdk/license/index.html) (NVIDIA DesignWorks SDK License, v. May 10, 2022), read 2026-11-30.

- §1.c grants distribution of sample source code (and derivatives, in object form) only. It grants nothing for binaries.
- §2.b mentions "distributable portions" without defining them. `NvFRUC.dll` and FRUC are not named, and no file list is given.
- §4.b forbids distribution that is not expressly allowed. §4.e forbids use that would put the SDK under an open source license.

Not checked: the PDF copy (not readable) and any license or redistributable list inside the SDK download, which needs a Developer Program login. If that package expressly allows redistribution, revisit this decision. This is a reading of the text, not legal advice.

## Risks / Trade-offs

- [Media Foundation capture into D3D11 textures from Rust has few examples] → Spike 1 first, before any UI work.
- [The 4K S may not offer P010 to Media Foundation in HDR mode] → Spike 1 checks the reported media types. If it doesn't, HDR capture needs another format path, and the HDR scope is revisited before building it.
- [FRUC at 4K x2 may not keep up on the 4070 Super] → Spike 2 measures time per frame. If too slow, multipliers are limited per resolution.
- [8-bit generated frames may show banding or shimmer next to 10-bit source frames in HDR] → Dithering, and a banding metric in `gpu-check`. H2 is the upgrade path.
- [Added latency from frame generation (at least one source frame, about 33 ms at 30 fps)] → Shown in stats. The frame generation off path stays low latency.
- [Cadence misdetection in menus, static scenes or variable frame rate games] → Manual override, and the repeated-frame metric visible in stats.
- [`NvFRUC.dll` redistribution may not be allowed] → License check in spike 2. If not allowed, the app loads the DLL from a user-chosen path and documents how to obtain it.
- [Unsigned installer triggers SmartScreen warnings] → Accepted for V1. SHA-256 checksums with every release.
- [Commits go to `dev` without review, so `dev` can break] → CI on push, fix forward, and the optional pre-push hook.
- [Windows code cannot run on the Mac] → Type check locally, test in CI, and run the CI-built executables on the Windows PC (D12).
- [The hosted runner may not support what the pipeline tests need (WARP video, Media Foundation decoders)] → Probed first (task 1.8), with raw frames as the fallback.
- [A problem seen only on hardware costs a round trip through the maintainer, with no debugger] → Report files and app logs, and early spike checkpoints.

## Migration Plan

Not applicable. This is the first release.

## Open Questions

- Default dithering pattern (ordered or blue noise): decided from the spike 2 banding results.
- Exact FRUC ms/frame budget at each resolution: measured in spike 2, used to tune which multipliers are offered at 4K.
