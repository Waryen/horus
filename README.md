# Horus

A small Windows viewer for console capture cards, with NVIDIA frame generation. In development.

## Frame generation

Frame generation needs an NVIDIA RTX 20 series or newer GPU, driver 511.65 or newer, and
`NvFRUC.dll` from the NVIDIA Optical Flow SDK. Its license does not let Horus ship the DLL,
so the installer does not include it:

1. Download the [Optical Flow SDK](https://developer.nvidia.com/optical-flow-sdk) (4.0 or newer)
   with an NVIDIA Developer account.
2. Find the 64-bit `NvFRUC.dll` in the extracted SDK and copy it next to `horus.exe`
   (by default `%LOCALAPPDATA%\Horus\`).
3. Restart Horus.

Horus only loads the DLL from its own folder or System32, never from the current directory or
`PATH`. Without it, the control window says why frame generation is unavailable and playback
works as usual.

## Develop

`crates/core` and `ui/` build and test on macOS and Linux. The app builds and runs on Windows.

```
cargo test -p core
cd ui && npm install && npm test
```

The Windows code (`crates/win`, `xtask`) is type checked and linted from macOS against
`x86_64-pc-windows-msvc`. It needs [rustup](https://rustup.rs); the script uses the rustup
toolchain even when a Homebrew `cargo` comes first on `PATH`, and adds the target and `clippy`:

```
scripts/check-windows.sh
```

`src-tauri` is built and linted in CI only.

Test clips for the pipeline are generated, never committed (needs `ffmpeg` on `PATH`):

```
cargo xtask fixtures
```

## Test on Windows

Every push to `dev` uploads a test kit from CI: the app installer, `xtask.exe` and the
`fixtures/` it reads from next to itself. `NvFRUC.dll` is never in it; add it by hand.
The Windows PC needs no developer tools. Download the kit of the latest run on `dev`:

```
gh run download $(gh run list -b dev -w ci -L 1 --json databaseId -q '.[0].databaseId') -n horus-test-kit -D kit
```

On the PC, run the installer, and run `xtask.exe <command>` from the kit folder; each command
writes its report next to `xtask.exe`. The app writes `horus.log` in its app data directory,
`%APPDATA%\com.waryen.horus\`, next to `settings.json`. Send back the report or log for any
failure.

## Contribute

`dev` is the trunk: target it with pull requests. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org/).

Optional pre-push hook (format, clippy, the Windows check above, `core` tests):

```
git config core.hooksPath .githooks
```
