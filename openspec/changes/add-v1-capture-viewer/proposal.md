# Proposal

## Why

Console players who capture their console (for example a PS5 through an Elgato Game Capture 4K S) have no lean Windows app that both shows the feed with low latency and raises its frame rate with an NVIDIA GPU. The existing option (Veyra-NRVideo) bundles many backends, editors and models, which is more than this use case needs. V1 delivers a minimal viewer whose one enhancement is frame generation, for example a 30 fps game shown at 60 fps or more.

## What Changes

- New native Windows app with two windows in one process: a small control window and a separate video window that can go fullscreen.
- Capture from a UVC capture device: the user picks the device and one of the capture modes it reports (resolution and frame rate). No free-form numbers.
- As-is playback: the stream is shown unmodified and scaled to the video window size. Audio from the device plays in sync with the video.
- Game frame rate detection: the app detects the real content frame rate inside the capture signal (for example 30 fps game frames repeated in a 60 Hz signal), with a manual override (Auto, 30, 40, 60).
- Frame generation: the user picks a multiplier (off, x2, x3, x4). Only multipliers that fit the display refresh rate are offered.
- HDR10: HDR sources are captured and shown in HDR on HDR displays, and mapped to SDR on SDR displays. Frame generation also works with HDR sources.
- Live stats in the control window: input fps, detected game fps, output fps, estimated added latency and repeated-frame count.
- Project tooling: unit tests with a coverage gate, pipeline end-to-end tests on generated fixtures, development on macOS with CI building the Windows executables, a GPU check on the Windows PC before release, trunk-based development on `dev`, and an automated version, tag and GitHub Release on merge to `main`.

## Capabilities

### New Capabilities

- `capture-source`: discovering capture devices, listing and selecting their capture modes, and receiving video and audio from them.
- `stream-playback`: showing the stream in the video window, scaling to the window size, fullscreen, and keeping audio in sync with the video.
- `frame-generation`: detecting the source content frame rate and generating extra frames by a user-selected multiplier.
- `hdr`: handling HDR10 sources through capture, frame generation and display, including mapping to SDR displays.
- `control-panel`: the control window's settings, the rules for which choices are offered, and the live stats.

### Modified Capabilities

None. This is the first change in the project.

## Impact

- New codebase: a Rust workspace (pure-logic `core` crate, Windows-specific `win` crate, Tauri app) and a React UI.
- Dependencies: Windows APIs (Media Foundation, Direct3D 11, WASAPI) through `windows-rs`, the NVIDIA Optical Flow SDK FRUC library (`NvFRUC.dll`), Tauri 2, React.
- Requirements: Windows 10 or 11, NVIDIA Turing (RTX 20) or newer GPU with driver 511.65 or later for frame generation. Development target: RTX 4070 Super with an Elgato Game Capture 4K S.
- Development on macOS. Hardware behavior is checked by running CI-built executables on a Windows PC.
- Public GitHub repository with GitHub Actions on hosted runners. Releases are unsigned Windows installers in V1.
- Open licensing check: whether `NvFRUC.dll` may be bundled in the installer.
