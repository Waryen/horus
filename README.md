# Horus

A small Windows viewer for console capture cards, with NVIDIA frame generation. In development.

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

## Contribute

`dev` is the trunk: target it with pull requests. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org/).

Optional pre-push hook (format, clippy, the Windows check above, `core` tests):

```
git config core.hooksPath .githooks
```
