# Horus

A small Windows viewer for console capture cards, with NVIDIA frame generation. In development.

## Develop

`crates/core` and `ui/` build and test on macOS and Linux. The app builds and runs on Windows.

```
cargo test -p core
cd ui && npm install && npm test
```

Test clips for the pipeline are generated, never committed (needs `ffmpeg` on `PATH`):

```
cargo xtask fixtures
```

## Contribute

`dev` is the trunk: target it with pull requests. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org/).

Optional pre-push hook (format, clippy, `core` tests):

```
git config core.hooksPath .githooks
```
