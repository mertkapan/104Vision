//! Hold out every other frame as ground truth and compare the experimental midpoint
//! synthesizer with a direct sRGB crossfade. FFmpeg is used only as a streaming decoder.
use std::{
    env,
    fs::File,
    io::{self, Read},
    path::PathBuf,
    process::{Command, Stdio},
    time::Instant,
};

use serde::Serialize;
use vision_core::{CancelToken, Frame};
use vision_fg::{interpolate, InterpolationMode};

#[derive(Serialize)]
struct Report {
    input: String,
    width: u32,
    height: u32,
    source_fps: f64,
    decoded_frames: u64,
    evaluated_midpoints: u64,
    sampled_interval_fps: f64,
    metrics: &'static str,
    methods: Vec<MethodReport>,
}

#[derive(Serialize)]
struct MethodReport {
    method: &'static str,
    mean_psnr_db: Option<f64>,
    mean_ssim_box11: f64,
    elapsed_ms_per_midpoint: f64,
}

#[derive(Default)]
struct MetricTotals {
    psnr_db: f64,
    perfect: u64,
    ssim: f64,
    elapsed_ms: f64,
    count: u64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    if args.len() != 3 || args.iter().any(|s| s == "--help" || s == "-h") {
        eprintln!("Kullanım: vision-fg-benchmark <girdi-video> <yeni-rapor.json>");
        eprintln!("Her iki kaynak karesinden birini kullanıp aradaki gerçek kareyi karşılaştırır.");
        if args.len() == 2 {
            return Ok(());
        }
        return Err("geçersiz argümanlar".into());
    }
    let input = PathBuf::from(&args[1]);
    let output = PathBuf::from(&args[2]);
    if output.exists() {
        return Err(format!("çıktı zaten var: {}", output.display()).into());
    }
    let info = vision_media::probe(&input)?;
    if info.is_hdr {
        return Err("HDR kaynak desteklenmiyor; ölçüm renk yönetimli SDR gerektirir".into());
    }
    let pixels = u64::from(info.width) * u64::from(info.height);
    if pixels == 0 || pixels > 20_000_000 {
        return Err("video karesi 1..20 megapiksel aralığında olmalı".into());
    }
    let frame_bytes = usize::try_from(pixels.checked_mul(4).ok_or("boyut taşması")?)?;
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&input)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().ok_or("ffmpeg stdout açılamadı")?;
    let mut reader = io::BufReader::new(stdout);
    let mut decoded_frames = 0u64;
    let mut evaluated_midpoints = 0u64;
    let mut motion_modes = 0u64;
    let mut cut_fallbacks = 0u64;
    let mut crossfade = MetricTotals::default();
    let mut compensated = MetricTotals::default();
    let cancel = CancelToken::new();

    let Some(mut first) = read_frame(&mut reader, frame_bytes, info.width, info.height)? else {
        let _ = child.kill();
        return Err("FFmpeg görüntü karesi döndürmedi".into());
    };
    decoded_frames += 1;
    let Some(mut reference) = read_frame(&mut reader, frame_bytes, info.width, info.height)? else {
        let status = child.wait()?;
        if !status.success() {
            return Err("FFmpeg video çözümlemesi başarısız".into());
        }
        return Err("ara kare kıyası için en az üç video karesi gerekli".into());
    };
    decoded_frames += 1;

    while let Some(last) = read_frame(&mut reader, frame_bytes, info.width, info.height)? {
        decoded_frames += 1;
        let start = Instant::now();
        let result = interpolate(&first, &last, 0.5, &cancel)?;
        compensated.elapsed_ms += start.elapsed().as_secs_f64() * 1000.0;
        match result.mode {
            InterpolationMode::MotionCompensated => motion_modes += 1,
            InterpolationMode::SceneCutFallback => cut_fallbacks += 1,
        }
        add_metrics(&mut compensated, &reference, &result.frame);

        let mut baseline = Frame::new(info.width, info.height)?;
        let start = Instant::now();
        for (out, (a, b)) in baseline
            .pixels
            .iter_mut()
            .zip(first.pixels.iter().zip(&last.pixels))
        {
            *out = (a + b) * 0.5;
        }
        crossfade.elapsed_ms += start.elapsed().as_secs_f64() * 1000.0;
        add_metrics(&mut crossfade, &reference, &baseline);
        evaluated_midpoints += 1;

        first = last;
        let Some(next_reference) = read_frame(&mut reader, frame_bytes, info.width, info.height)?
        else {
            break;
        };
        decoded_frames += 1;
        reference = next_reference;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err("FFmpeg video çözümlemesi başarısız".into());
    }
    if evaluated_midpoints == 0 {
        return Err("video içinde ölçülebilir ara kare bulunamadı".into());
    }
    let report = Report {
        input: input.to_string_lossy().into_owned(),
        width: info.width,
        height: info.height,
        source_fps: info.fps,
        decoded_frames,
        evaluated_midpoints,
        sampled_interval_fps: info.fps / 2.0,
        metrics: "RGB PSNR; SSIM non-overlapping box 11x11/channel (same variant as SR corpus); hold every odd frame out; one midpoint per two-frame interval",
        methods: vec![
            summarize("sRGB direct crossfade", crossfade),
            summarize("104Vision bidirectional block motion", compensated),
        ],
    };
    let serialized = serde_json::to_vec_pretty(&report)?;
    let mut file = File::create(&output)?;
    use std::io::Write;
    file.write_all(&serialized)?;
    println!("{}", String::from_utf8(serialized)?);
    eprintln!("motion compensated: {motion_modes}; scene-cut fallback: {cut_fallbacks}");
    Ok(())
}

fn read_frame<R: Read>(
    reader: &mut R,
    frame_bytes: usize,
    width: u32,
    height: u32,
) -> io::Result<Option<Frame>> {
    let mut bytes = vec![0u8; frame_bytes];
    match reader.read(&mut bytes[..1])? {
        0 => return Ok(None),
        1 => reader.read_exact(&mut bytes[1..])?,
        _ => unreachable!("one-byte read exceeded its buffer"),
    }
    Frame::from_rgba8(width, height, &bytes)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn add_metrics(totals: &mut MetricTotals, reference: &Frame, actual: &Frame) {
    let (sum, count) = reference
        .pixels
        .chunks_exact(4)
        .zip(actual.pixels.chunks_exact(4))
        .fold((0.0f64, 0u64), |(sum, n), (a, b)| {
            let err = (0..3)
                .map(|c| {
                    let d = f64::from(a[c] - b[c]);
                    d * d
                })
                .sum::<f64>();
            (sum + err, n + 3)
        });
    let mse = sum / count as f64;
    if mse == 0.0 {
        totals.perfect += 1;
    } else {
        totals.psnr_db += 10.0 * (1.0 / mse).log10();
    }
    totals.ssim += ssim_box11(reference, actual);
    totals.count += 1;
}

fn summarize(method: &'static str, totals: MetricTotals) -> MethodReport {
    let count = totals.count.max(1);
    MethodReport {
        method,
        mean_psnr_db: (totals.perfect == 0).then_some(totals.psnr_db / count as f64),
        mean_ssim_box11: totals.ssim / count as f64,
        elapsed_ms_per_midpoint: totals.elapsed_ms / count as f64,
    }
}

fn ssim_box11(reference: &Frame, actual: &Frame) -> f64 {
    let (c1, c2) = (0.01f64.powi(2), 0.03f64.powi(2));
    let mut total = 0.0;
    let mut windows = 0u64;
    for top in (0..reference.height).step_by(11) {
        for left in (0..reference.width).step_by(11) {
            let right = (left + 11).min(reference.width);
            let bottom = (top + 11).min(reference.height);
            let n = u64::from(right - left) * u64::from(bottom - top);
            for channel in 0..3 {
                let mut ma = 0.0;
                let mut mb = 0.0;
                for y in top..bottom {
                    for x in left..right {
                        let i = reference.idx(x, y) + channel;
                        ma += f64::from(reference.pixels[i]);
                        mb += f64::from(actual.pixels[i]);
                    }
                }
                ma /= n as f64;
                mb /= n as f64;
                let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
                for y in top..bottom {
                    for x in left..right {
                        let i = reference.idx(x, y) + channel;
                        let a = f64::from(reference.pixels[i]) - ma;
                        let b = f64::from(actual.pixels[i]) - mb;
                        va += a * a;
                        vb += b * b;
                        cov += a * b;
                    }
                }
                let d = n as f64;
                va /= d;
                vb /= d;
                cov /= d;
                total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                    / ((ma * ma + mb * mb + c1) * (va + vb + c2));
                windows += 1;
            }
        }
    }
    total / windows.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_metric_window_has_unit_ssim() {
        let frame = Frame::solid(13, 9, [0.2, 0.4, 0.8, 1.0]);
        assert!((ssim_box11(&frame, &frame) - 1.0).abs() < 1e-12);
    }
}
