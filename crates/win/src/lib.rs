//! Windows glue: capture, rendering, audio and FRUC bindings.
//!
//! Windows only: on other hosts the crate is empty, and `scripts/check-windows.sh` checks it.
#![cfg(windows)]

pub mod audio;
pub mod capture;
pub mod d3d;
pub mod fruc;
pub mod metric;
pub mod pipeline;
pub mod video;

/// The generated test clips (`cargo xtask fixtures`), for tests.
#[cfg(test)]
pub(crate) fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}
