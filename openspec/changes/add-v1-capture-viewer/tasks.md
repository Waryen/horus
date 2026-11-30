# Tasks

## 1. Repository and workspace setup

- [x] 1.1 Create the Cargo workspace (`crates/core`, `crates/win`, `src-tauri`, `xtask`) and the `ui/` React app with version `0.0.0-dev` everywhere; verify `cargo build -p core` passes on macOS and `cargo build --workspace` passes on Windows
- [x] 1.2 Create the `dev` branch as trunk and keep `main` as default; add a `main` ruleset (PRs only, required checks) and verify a direct push to `main` is rejected
- [x] 1.3 Add the CI workflow on `push` to `dev` and `pull_request`: ubuntu job (`fmt`, `clippy`, `cargo test -p core`, Vitest) and windows job (build, `clippy`), with `rust-cache`, path filters and `cancel-in-progress`; verify both jobs pass on a push to `dev`
- [x] 1.4 Add the conventional commit check on push to `dev`; verify a commit named `wip` is flagged and `feat: x` passes
- [x] 1.5 Add the optional `pre-push` hook script, Dependabot with `target-branch: dev`, and a PR template with the target-`dev` note and the `gpu-check` checkbox; document hook setup in README and verify the hook blocks a push with a failing `core` test

## 2. Spike 1: Media Foundation capture into D3D11 from Rust

- [ ] 2.1 Build a throwaway binary in `xtask` that lists UVC devices and their media types through `windows-rs`; verify on the 4K S that 1080p60 and 4K60 modes are listed, and record whether a 10-bit (P010) type appears in HDR mode
- [ ] 2.2 Open the 4K S with `IMFSourceReader` on an `IMFDXGIDeviceManager` and receive frames as D3D11 textures; verify frames arrive at the mode rate with no CPU copy (texture handles, not buffers)
- [ ] 2.3 Write the spike findings (formats, HDR availability, pitfalls) into design.md; if P010 is not available, stop and revisit the HDR scope with the user before group 8

## 3. Spike 2: FRUC through FFI

- [ ] 3.1 Write Rust bindings for the five `NvFRUC.dll` functions with a runtime secure load; verify create and destroy succeed on the 4070 Super
- [ ] 3.2 Interpolate between two D3D11 NV12 textures with fence sync; verify the midpoint frame of a moving test pattern places the object halfway
- [ ] 3.3 Measure ms per frame for 1080p and 4K at x2 and x3; record results in design.md and set the per-resolution multiplier limit if 4K misses its frame budget
- [ ] 3.4 Prototype the P010 to dithered NV12 PQ conversion, run FRUC on an HDR fixture, and compare banding against 10-bit source frames; record whether H1 is acceptable in design.md
- [x] 3.5 Read the NVIDIA Optical Flow SDK license on redistributing `NvFRUC.dll`; record in design.md whether the installer bundles it or the user supplies it

## 4. Core logic (`crates/core`)

- [x] 4.1 Implement repeated-frame classification and content frame rate estimation from per-frame difference values; verify unit tests cover 30-in-60, 60-in-60, 40 fps content, static images and noise
- [x] 4.2 Implement the game frame rate override (Auto, 30, 40, 60); verify unit tests show override replacing detection and Auto restoring it
- [x] 4.3 Implement the offered-multiplier rule (output no higher than refresh); verify unit tests for 60 Hz, 120 Hz, 144 Hz and 165 Hz at 30, 40 and 60 fps
- [x] 4.4 Implement frame scheduling (interpolation timestamps k/m and even present intervals); verify unit tests for x2, x3 and x4 timestamps and intervals
- [x] 4.5 Implement the A/V delay calculation from pipeline delays; verify unit tests show audio delay tracking video delay for each multiplier
- [x] 4.6 Implement the settings and pipeline state machine (start, stop, mode change, FG on/off, fallback multiplier, error states); verify unit tests for every transition
- [ ] 4.7 Add the `cargo-llvm-cov` gate at 75% line coverage on `core` to CI; verify the job fails when coverage drops below 75%

## 5. Capture (`crates/win`)

- [ ] 5.1 Implement device listing, mode listing and hotplug notifications; verify on the 4K S that plugging and unplugging updates the list without restart
- [ ] 5.2 Implement the frame-source trait with device and file implementations on the D3D11 source reader; verify a fixture file and the 4K S deliver frames through the same code path
- [ ] 5.3 Implement disconnect detection and error reporting; verify unplugging during capture stops the stream with an error and the app keeps running
- [x] 5.4 Add `cargo xtask fixtures` generating the ffmpeg fixtures (30-in-60, true 60, 40 fps, 4K60 HDR10 P010) and run it in the Windows CI job; verify fixtures are generated and none are committed
- [ ] 5.5 Add the GPU difference metric compute shader feeding cadence detection; verify the pipeline e2e test on WARP detects 30 fps on the 30-in-60 fixture and 60 fps on the true 60 fixture

## 6. Video window and presentation

- [ ] 6.1 Create the native video window and flip-model swapchain; verify the file source plays on WARP and frames are read back in order with frame generation off
- [ ] 6.2 Implement aspect-preserving scaling with black bars; verify a WARP read-back test of a 16:9 frame in a 16:10 window shows bars at top and bottom
- [ ] 6.3 Implement fullscreen on the current monitor, F11 toggle and Escape exit, restoring the previous window placement; verify manually on Windows and with a unit test of the placement state in `core`
- [ ] 6.4 Implement close behavior (video window close stops stream, control window close exits); verify manually on Windows

## 7. Frame generation integration

- [ ] 7.1 Wire FRUC into the pipeline with the `core` scheduler, dropping repeated frames before interpolation; verify with `cargo xtask gpu-check` that the 30-in-60 fixture at x2 outputs 60 fps with alternating real and generated frames
- [ ] 7.2 Detect GPU and driver support and library load failure, disabling frame generation with a reason; verify on WARP CI that frame generation reports unavailable and playback still works
- [ ] 7.3 Handle runtime FRUC errors by turning frame generation off and keeping the stream; verify with an injected failure in a test that the stream continues
- [ ] 7.4 Count FRUC repeated frames (`bHasFrameRepetitionOccurred`) and compute the added latency estimate for stats; verify values appear in `gpu-check` output
- [ ] 7.5 Implement the multiplier fallback when the video window moves to a monitor where it no longer fits; verify manually with two monitors or a forced refresh rate in a test

## 8. HDR

- [ ] 8.1 Identify HDR from the capture media type and support the "Source is HDR" toggle; verify on WARP that the HDR fixture is identified as HDR10
- [ ] 8.2 Present HDR10 with an `R10G10B10A2` swapchain in the PQ / BT.2020 color space when Windows HDR is on; verify manually on an HDR monitor with the 4K S and a PS5 in HDR
- [ ] 8.3 Implement HDR to SDR tone mapping for SDR displays and switching when the window changes monitors; verify a WARP read-back test of the HDR fixture yields values inside SDR range
- [ ] 8.4 Add the P010 to dithered NV12 PQ conversion before FRUC, keeping real frames at 10-bit; verify with `gpu-check` that real frames are bit-identical to the source and the banding metric is within the threshold set in 3.4
- [ ] 8.5 Keep SDR sources unaltered on HDR displays; verify manually that an SDR source on an HDR monitor matches SDR content in other apps

## 9. Audio

- [ ] 9.1 Play the device audio stream on the default output device through WASAPI shared mode; verify manually that PS5 audio plays through the 4K S
- [ ] 9.2 Apply the `core` A/V delay and recompute it on settings changes; verify with an e2e fixture carrying a synced flash and beep that A/V offset stays within 20 ms with frame generation off and at x2
- [ ] 9.3 Handle devices without audio; verify a video-only fixture plays and the control window shows no audio available

## 10. Control panel (Tauri and React)

- [x] 10.1 Implement Tauri commands (`list_devices`, `set_source`, `set_capture_mode`, `set_game_fps`, `set_hdr_source`, `set_frame_gen`, `set_fullscreen`, `start`, `stop`) and events (`state`, `stats`, `error`); verify Rust unit tests for command validation against `core` rules
- [x] 10.2 Build the React control window with all settings as dropdowns or toggles, the Start/Stop button and the read-only output; verify Vitest component tests show only offered choices and the derived output frame rate
- [ ] 10.3 Show live stats once per second and readable errors that clear when resolved; verify Vitest tests with mocked events
- [ ] 10.4 Persist settings in the app data directory and restore them on start (fullscreen off, multiplier fallback); verify a Rust test of save and restore and a manual restart on Windows

## 11. Release automation

- [x] 11.1 Add `cliff.toml` with pre-1.0 bump rules (feat and breaking bump minor, fix bumps patch); verify `git-cliff --bumped-version` on sample commits returns the expected versions
- [ ] 11.2 Add the release workflow on push to `main`: compute version, stop when nothing to release, write the version into the workspace files, `tauri build`, tag, and create the GitHub Release with changelog, installer and SHA-256 checksums; verify with a first `dev` to `main` merge that `v0.1.0` and its release appear and the repository files still say `0.0.0-dev`
- [ ] 11.3 Bundle or document `NvFRUC.dll` according to the license result from 3.5; verify a clean Windows install either finds the bundled DLL or explains how to provide it

## 12. Integration check

- [ ] 12.1 Implement `cargo xtask gpu-check` covering FRUC x2/x3 frame count and timing, the HDR banding metric, ms per frame at 1080p and 4K, and optional local PS5 clips; verify it runs end to end on the 4070 Super and prints a pass/fail summary
- [ ] 12.2 Run a full manual session: PS5 at 30 fps in SDR and in HDR through the 4K S, x2 fullscreen on the target monitor, audio in sync; verify every spec scenario marked as manual passes and record the result in the first release PR
