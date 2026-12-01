# Tasks

All code is written on macOS. A task without a tag is complete when it passes on the Mac or in CI. A task tagged **[Windows]** is run by the maintainer on the Windows PC with executables built by CI, and is complete when its report and results come back. A problem found there is fixed and rechecked before the task is ticked.

## 1. Repository and workspace setup

- [x] 1.1 Create the Cargo workspace (`crates/core`, `crates/win`, `src-tauri`, `xtask`) and the `ui/` React app with version `0.0.0-dev` everywhere; verify `cargo build -p core` passes on macOS and `cargo build --workspace` passes on Windows
- [x] 1.2 Create the `dev` branch as trunk and keep `main` as default; add a `main` ruleset (PRs only, required checks) and verify a direct push to `main` is rejected
- [x] 1.3 Add the CI workflow on `push` to `dev` and `pull_request`: ubuntu job (`fmt`, `clippy`, `cargo test -p core`, Vitest) and windows job (build, `clippy`), with `rust-cache`, path filters and `cancel-in-progress`; verify both jobs pass on a push to `dev`
- [x] 1.4 Add the conventional commit check on push to `dev`; verify a commit named `wip` is flagged and `feat: x` passes
- [x] 1.5 Add the optional `pre-push` hook script, Dependabot with `target-branch: dev`, and a PR template with the target-`dev` note and the `gpu-check` checkbox; document hook setup in README and verify the hook blocks a push with a failing `core` test
- [x] 1.6 Make Windows code checkable from macOS: gate Windows-only code in `crates/win` and `xtask` with `cfg(windows)`, add `scripts/check-windows.sh` (rustup toolchain, not Homebrew `cargo`; `clippy` for `x86_64-pc-windows-msvc`), and update the `pre-push` hook and README; verify the script passes on the Mac, fails on a deliberate type error in `crates/win`, and `cargo test -p core` and `cargo xtask fixtures` still run on the Mac
- [ ] 1.7 Upload a Windows test kit from CI on every push to `dev`, including UI-only changes: the app installer, a release `xtask.exe` and the fixtures, which `xtask.exe` finds next to itself; never `NvFRUC.dll`. The app writes a log file in its app data directory. Document download, run and log location in README; verify `gh run download` on the Mac returns the kit with those files
- [ ] 1.8 Probe in CI what `windows-latest` can do: a D3D11 WARP device, the source reader delivering H.264 and HEVC Main10 fixtures as textures, offscreen read-back and window creation; record the findings and the fallback for each gap in design.md (raw NV12/P010 frames for clips it cannot decode); verify the probe's CI output matches what is recorded

## 2. Spike 1: Media Foundation capture into D3D11 from Rust

- [ ] 2.1 Add `xtask.exe probe` listing UVC devices and their media types through `windows-rs` and writing a report file; verify in CI that it builds, runs with no device and writes a report saying none was found
- [ ] 2.2 Extend the probe to open a source with `IMFSourceReader` on an `IMFDXGIDeviceManager`, receive frames as D3D11 textures (texture handles, not CPU buffers) and report the measured frame rate; verify in CI with a fixture file, or the fallback from 1.8
- [ ] 2.3 **[Windows]** Run `xtask.exe probe` with the 4K S and a PS5, once in SDR and once in HDR; verify the report lists 1080p60 and 4K60, shows whether a 10-bit (P010) type appears in HDR, and shows frames arriving as textures at the mode rate
- [ ] 2.4 Write the spike findings (formats, HDR availability, pitfalls) into design.md; if P010 is not available, stop and revisit the HDR scope with the user before group 8; verify design.md records each item

## 3. Spike 2: FRUC through FFI

- [ ] 3.1 Write bindings for the five `NvFRUC.dll` functions with a runtime secure load, from the SDK header (the maintainer downloads the SDK with a developer login; neither header nor DLL goes into git), as part of `xtask.exe spike-fruc --dll <path>`; verify in CI that it builds and reports a missing library cleanly
- [ ] 3.2 Add to the spike: interpolate between two D3D11 NV12 textures with fence sync and check that the midpoint frame of a moving test pattern places the object halfway; verify the position check itself with a unit test on synthetic frames
- [ ] 3.3 Add to the spike: ms per frame for 1080p and 4K at x2 and x3, written to the report; verify the timing statistics with a unit test
- [ ] 3.4 Add to the spike: the P010 to dithered NV12 PQ conversion, FRUC on an HDR input, a banding metric against 10-bit source frames and dumped comparison images; verify the conversion and metric on WARP in CI
- [x] 3.5 Read the NVIDIA Optical Flow SDK license on redistributing `NvFRUC.dll`; record in design.md whether the installer bundles it or the user supplies it
- [ ] 3.6 **[Windows]** Run `xtask.exe spike-fruc` on the 4070 Super with `NvFRUC.dll` from the SDK; verify the report shows create and destroy succeeding, the midpoint check, ms per frame and the banding metric, and send back the comparison images
- [ ] 3.7 Record the results in design.md: set the per-resolution multiplier limit if 4K misses its frame budget and state whether H1 is acceptable (if not, revisit with the user before group 8); verify design.md records each and the matching Open Questions are closed

## 4. Core logic (`crates/core`)

- [x] 4.1 Implement repeated-frame classification and content frame rate estimation from per-frame difference values; verify unit tests cover 30-in-60, 60-in-60, 40 fps content, static images and noise
- [x] 4.2 Implement the game frame rate override (Auto, 30, 40, 60); verify unit tests show override replacing detection and Auto restoring it
- [x] 4.3 Implement the offered-multiplier rule (output no higher than refresh); verify unit tests for 60 Hz, 120 Hz, 144 Hz and 165 Hz at 30, 40 and 60 fps
- [x] 4.4 Implement frame scheduling (interpolation timestamps k/m and even present intervals); verify unit tests for x2, x3 and x4 timestamps and intervals
- [x] 4.5 Implement the A/V delay calculation from pipeline delays; verify unit tests show audio delay tracking video delay for each multiplier
- [x] 4.6 Implement the settings and pipeline state machine (start, stop, mode change, FG on/off, fallback multiplier, error states); verify unit tests for every transition
- [x] 4.7 Add the `cargo-llvm-cov` gate at 75% line coverage on `core` to CI; verify the job fails when coverage drops below 75%

## 5. Capture (`crates/win`)

- [ ] 5.1 Implement device listing, mode listing and hotplug notifications; verify with CI tests that injected arrival and removal notifications update the list
- [ ] 5.2 Implement the frame-source trait with device and file implementations on the D3D11 source reader; verify in CI that a fixture delivers frames through the shared reader code (or the fallback from 1.8)
- [ ] 5.3 Implement disconnect detection and error reporting; verify with an injected device-lost error that the stream stops with an error and the process keeps running
- [x] 5.4 Add `cargo xtask fixtures` generating the ffmpeg fixtures (30-in-60, true 60, 40 fps, 4K60 HDR10 P010) and run it in the Windows CI job; verify fixtures are generated and none are committed
- [ ] 5.5 Add the GPU difference metric compute shader feeding cadence detection; verify the pipeline e2e test on WARP detects 30 fps on the 30-in-60 fixture and 60 fps on the true 60 fixture

## 6. Video window and presentation

- [ ] 6.1 Create the native video window and flip-model swapchain; verify on WARP that the file source renders offscreen and frames read back in order with frame generation off
- [ ] 6.2 Implement aspect-preserving scaling with black bars; verify a WARP read-back test of a 16:9 frame in a 16:10 window shows bars at top and bottom
- [ ] 6.3 Implement fullscreen on the current monitor, F11 toggle and Escape exit, restoring the previous window placement; verify with a unit test of the placement state in `core`
- [ ] 6.4 Implement close behavior (video window close stops stream, control window close exits); verify with a unit test of the state transitions in `core`
- [ ] 6.5 Connect capture and presentation to the control window: commands drive the pipeline, and the device list, errors and stats come from it; verify a Windows CI test drives the commands with a file source and receives `state` and `stats` events

## 7. Frame generation integration

- [ ] 7.1 Wire FRUC into the pipeline with the `core` scheduler, dropping repeated frames before interpolation, and add the check to `gpu-check`; verify on WARP with a stand-in interpolator that the 30-in-60 fixture at x2 schedules 60 fps with alternating real and generated frames
- [ ] 7.2 Detect GPU and driver support and library load failure, disabling frame generation with a reason; verify on WARP CI that frame generation reports unavailable and playback still works
- [ ] 7.3 Handle runtime FRUC errors by turning frame generation off and keeping the stream; verify with an injected failure in a test that the stream continues
- [ ] 7.4 Count FRUC repeated frames (`bHasFrameRepetitionOccurred`), compute the added latency estimate for stats and print both in `gpu-check`; verify with the stand-in interpolator that both values reach the `stats` event
- [ ] 7.5 Implement the multiplier fallback when the video window moves to a monitor where it no longer fits; verify with a test that forces a different refresh rate

## 8. HDR

- [ ] 8.1 Identify HDR from the capture media type and support the "Source is HDR" toggle; verify with tests on media type attributes (PQ, SDR, unspecified) that each is classified correctly
- [ ] 8.2 Present HDR10 with an `R10G10B10A2` swapchain in the PQ / BT.2020 color space when Windows HDR is on; verify with a unit test of the format and color space selection
- [ ] 8.3 Implement HDR to SDR tone mapping for SDR displays and switching when the window changes monitors; verify a WARP read-back test of an HDR input yields values inside SDR range
- [ ] 8.4 Add the P010 to dithered NV12 PQ conversion before FRUC, keeping real frames at 10-bit, and add the banding metric to `gpu-check` with the threshold from 3.7; verify on WARP that real frames are bit-identical to the source
- [ ] 8.5 Keep SDR sources unaltered on HDR displays; verify with a unit test that an SDR source selects an SDR swapchain format and color space whatever the display mode

## 9. Audio

- [ ] 9.1 Play the device audio stream on the default output device through WASAPI shared mode; verify in CI that sample conversion is correct and that having no output device is reported without stopping video
- [ ] 9.2 Apply the `core` A/V delay and recompute it on settings changes, adding a synced flash and beep fixture; verify in CI from the presentation and audio timestamps that the offset stays within 20 ms with frame generation off and at x2
- [ ] 9.3 Handle devices without audio; verify in CI that a video-only fixture plays and the `state` event reports no audio available
- [ ] 9.4 **[Windows]** After 10.4, install the app from the test kit and check with the 4K S and a PS5, frame generation off: device and mode lists, unplug and replug (idle and while streaming), playback and scaling, fullscreen button, F11 and Escape, closing each window, audio in sync, and settings after a restart; verify each item passes, sending back the log for any that fails

## 10. Control panel (Tauri and React)

- [x] 10.1 Implement Tauri commands (`list_devices`, `set_source`, `set_capture_mode`, `set_game_fps`, `set_hdr_source`, `set_frame_gen`, `set_fullscreen`, `start`, `stop`) and events (`state`, `stats`, `error`); verify Rust unit tests for command validation against `core` rules
- [x] 10.2 Build the React control window with all settings as dropdowns or toggles, the Start/Stop button and the read-only output; verify Vitest component tests show only offered choices and the derived output frame rate
- [x] 10.3 Show live stats once per second and readable errors that clear when resolved; verify Vitest tests with mocked events
- [ ] 10.4 Persist settings in the app data directory and restore them on start (fullscreen off, multiplier fallback); verify a Rust test of save and restore

## 11. Release automation

- [x] 11.1 Add `cliff.toml` with pre-1.0 bump rules (feat and breaking bump minor, fix bumps patch); verify `git-cliff --bumped-version` on sample commits returns the expected versions
- [ ] 11.2 Add the release workflow on push to `main`: compute version, stop when nothing to release, write the version into the workspace files, `tauri build`, tag, and create the GitHub Release with changelog, installer and SHA-256 checksums; verify with the first `dev` to `main` merge, made after 12.2, that `v0.1.0` and its release appear and the repository files still say `0.0.0-dev`
- [ ] 11.3 Document how to provide `NvFRUC.dll`, which the installer does not bundle (3.5); verify the installer contains no `NvFRUC.dll` and a test covers the missing-library message

## 12. Integration check

- [ ] 12.1 Complete `xtask.exe gpu-check` covering FRUC x2/x3 frame count and timing, the HDR banding metric, ms per frame at 1080p and 4K and optional local PS5 clips, with a pass/fail summary and a report file; verify in CI that it runs from the test kit layout, marks the GPU checks as skipped and exits successfully
- [ ] 12.2 **[Windows]** On a clean install, run `gpu-check` on the 4070 Super, then a full session: missing `NvFRUC.dll` is explained, PS5 at 30 fps in SDR and in HDR through the 4K S, x2 fullscreen on the target monitor, audio in sync, SDR on an HDR display matching other apps, HDR on an SDR display, and a move between monitors if two are available; verify every spec scenario passes and record the result in the first release PR
