//! Developer tasks: `cargo xtask <command>`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod runner_probe;

fn main() -> ExitCode {
    // Tasks (gpu-check) are added with the features they check. Windows-only tasks live in
    // `#[cfg(windows)]` modules so `fixtures` still runs on macOS.
    match std::env::args().nth(1).as_deref() {
        Some("fixtures") => match fixtures() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        #[cfg(windows)]
        Some("probe") => match probe::run(
            match std::env::args().nth(2).as_deref() {
                Some("--file") => std::env::args().nth(3).map(PathBuf::from),
                _ => None,
            }
            .as_deref(),
            &report_path("probe"),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        #[cfg(windows)]
        Some("runner-probe") => {
            let report = report_path("runner-probe");
            match runner_probe::run(&fixtures_dir(), &report) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: cargo xtask fixtures | probe [--file <clip>] | runner-probe");
            ExitCode::FAILURE
        }
    }
}

/// The test clips: `fixtures/` next to the executable in the test kit, else the repository's
/// (git-ignored) `fixtures/`.
fn fixtures_dir() -> PathBuf {
    let kit = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("fixtures")));
    match kit {
        Some(dir) if dir.is_dir() => dir,
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
    }
}

/// `<name>.txt` next to the executable: what the maintainer sends back from the Windows PC.
#[cfg(windows)]
fn report_path(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name(format!("{name}.txt"))
}

/// Writes the test clips into [`fixtures_dir`] with the `ffmpeg` on `PATH`.
fn fixtures() -> Result<(), String> {
    let dir = fixtures_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // Near-lossless, but not `-qp 0`: Media Foundation cannot decode lossless H.264.
    let sdr = "-c:v libx264 -preset veryfast -crf 10 -profile:v high -pix_fmt yuv420p";
    let hdr = "-c:v libx265 -preset ultrafast -crf 12 -tag:v hvc1 -pix_fmt yuv420p10le \
               -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc \
               -x265-params colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc";
    // Name, size, content frame rate (the signal is always 60), encoder.
    for (name, width, height, content_fps, encoder) in [
        ("30in60_1080p", 1920, 1080, 30, sdr),
        ("60_1080p", 1920, 1080, 60, sdr),
        ("40in60_1080p", 1920, 1080, 40, sdr),
        ("hdr10_4k60", 3840, 2160, 60, hdr),
    ] {
        // A full-height white bar crossing a quarter of the width per second. Full height so
        // that one step of motion stays well above the repeated-frame threshold.
        let graph = format!(
            "color=black:s={width}x{height}:r={content_fps}:d=3[bg];\
             color=white:s={bar}x{height}:r={content_fps}[bar];\
             [bg][bar]overlay=x='mod(t*{speed},W-w)':shortest=1,fps=60",
            bar = width / 8,
            speed = width / 4,
        );
        ffmpeg(&dir, name, &graph, encoder, &[])?;
    }
    // A/V sync: a one-frame white flash and a 100 ms 1 kHz beep at 0, 1 and 2 seconds, 30 fps
    // content in a 60 Hz signal, 48 kHz stereo AAC.
    let graph = "color=black:s=640x360:r=30:d=3[bg];color=white:s=640x360:r=30[fl];\
                 [bg][fl]overlay=enable='lt(mod(t\\,1)\\,0.02)':shortest=1,fps=60[v];\
                 aevalsrc='0.5*sin(2*PI*1000*t)*lt(mod(t\\,1)\\,0.1)':s=48000:d=3,\
                 aformat=channel_layouts=stereo[a]";
    let audio = ["-map", "[v]", "-map", "[a]", "-c:a", "aac", "-b:a", "192k"];
    ffmpeg(&dir, "flash_beep_360p", graph, sdr, &audio)?;
    Ok(())
}

/// Encodes `graph` into `<dir>/<name>.mp4`.
fn ffmpeg(
    dir: &Path,
    name: &str,
    graph: &str,
    encoder: &str,
    extra: &[&str],
) -> Result<(), String> {
    let file = dir.join(format!("{name}.mp4"));
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-filter_complex", graph])
        .args(extra)
        .args(encoder.split_whitespace())
        .arg(&file)
        .status()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg failed on {name}: {status}"));
    }
    println!("{}", file.display());
    Ok(())
}
