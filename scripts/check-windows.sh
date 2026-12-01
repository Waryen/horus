#!/bin/sh
# Type checks and lints the Windows code (`win`, `xtask`) for x86_64-pc-windows-msvc from macOS
# or Linux. Nothing is linked, so no Windows SDK is needed. `src-tauri` is left to CI.
# Uses the rustup toolchain: a Homebrew `cargo` earlier on PATH has no Windows target.
set -e
target=x86_64-pc-windows-msvc
rustup target add --toolchain stable "$target" >/dev/null 2>&1
rustup component add --toolchain stable clippy >/dev/null 2>&1
# `rustup run` alone still finds the Homebrew `rustc` first, so put the toolchain first on PATH.
PATH="$(dirname "$(rustup which --toolchain stable rustc)"):$PATH"
exec cargo clippy --target "$target" -p win -p xtask --all-targets -- -D warnings
