//! Headless seek and decode benchmark for the preview pipeline. No window, no
//! Tauri: decodes with the same code the app uses and prints latency figures.
//!
//!     cargo run --release --bin preview-bench -- clip.mp4 [more.mp4 ...]

use std::path::Path;
use std::time::Instant;

use montague_lib::preview::decode;
use montague_lib::preview::frames::FrameSource;

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: preview-bench <video> [video ...]");
        std::process::exit(2);
    }
    decode::init().expect("ffmpeg init");
    for path in &paths {
        if let Err(e) = bench(Path::new(path)) {
            eprintln!("{path}: {e}");
        }
    }
}

fn bench(path: &Path) -> Result<(), decode::Error> {
    let (mut media, info) = FrameSource::open(path)?;
    println!(
        "\n{}  ({} {}x{} {:.2} fps {}, {:.1}s)",
        path.file_name().unwrap_or_default().to_string_lossy(),
        info.codec,
        info.width,
        info.height,
        info.fps,
        info.pixel_format,
        info.duration
    );
    let d = info.duration;

    // Deterministic pseudo-random targets.
    let mut x: u64 = 0x2545F4914F6CDD1D;
    let random: Vec<f64> = (0..60)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % 10_000) as f64 / 10_000.0 * d * 0.95
        })
        .collect();
    let step = 1.0 / info.fps;
    // Keep every target inside the clip, whatever its length.
    let clamp = |t: f64| t.clamp(0.0, (d - step).max(0.0));
    let at = |frac: f64| d * frac;
    let run = |from: f64, delta: f64, n: usize| -> Vec<f64> { (0..n).map(|i| clamp(from + i as f64 * delta)).collect() };

    timed(&mut media, "random seek", random)?;
    // A scrub drag: mouse events at ~60 Hz moving 0.1 s of media each.
    timed(&mut media, "scrub forward 0.1s", run(at(0.25), 0.1, 150))?;
    timed(&mut media, "scrub backward 0.1s", run(at(0.5), -0.1, 150))?;
    timed(&mut media, "frame step forward", run(at(0.6), step, 60))?;
    timed(&mut media, "frame step backward", run(at(0.65), -step, 60))?;

    // Playback throughput: decode + convert to the planar frames the renderer
    // uploads, unpaced.
    media.seek(0.0)?;
    let start = Instant::now();
    let mut frames = 0;
    while frames < 600 {
        let Some(frame) = media.next(None)? else { break };
        std::hint::black_box(frame);
        frames += 1;
    }
    let secs = start.elapsed().as_secs_f64();
    println!(
        "  {:<22} {frames} frames in {secs:.2}s = {:.0} fps ({:.1}x realtime)",
        "decode + convert",
        frames as f64 / secs,
        frames as f64 / secs / info.fps
    );
    Ok(())
}

/// Seeks through the same frame cache the app uses, so results after the
/// first backward step reflect cache hits.
fn timed(media: &mut FrameSource, label: &str, targets: Vec<f64>) -> Result<(), decode::Error> {
    let mut ms = Vec::with_capacity(targets.len());
    let mut hits = 0;
    for t in targets {
        let start = Instant::now();
        if let Some(seek) = media.seek(t)? {
            hits += usize::from(seek.cached);
            std::hint::black_box(seek.frame);
        }
        ms.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(|a, b| a.total_cmp(b));
    let pick = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    println!(
        "  {label:<22} n={:<4} p50={:>6.1}  p95={:>6.1}  max={:>6.1} ms  cached {hits}",
        ms.len(),
        pick(0.5),
        pick(0.95),
        pick(1.0)
    );
    Ok(())
}
