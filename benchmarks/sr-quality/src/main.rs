use std::{env, fs, path::PathBuf, time::Instant};

use image::imageops::FilterType;
use serde::Serialize;
use vision_core::{load, save, CancelToken, Frame};
use vision_gpu::GpuContext;
use vision_sr::{upscale, Method, SrParams};

const MAX_REFERENCE_PIXELS: u64 = 20_000_000;
const METHODS: [Method; 3] = [Method::Bicubic, Method::Lanczos3, Method::EdgeAdaptive];

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    reference_file: String,
    reference_width: u32,
    reference_height: u32,
    low_resolution_width: u32,
    low_resolution_height: u32,
    scale_factor: u32,
    repetitions: u32,
    operating_system: &'static str,
    architecture: &'static str,
    logical_cpu_threads: usize,
    processor_identifier: Option<String>,
    gpu_initialization_ms: Option<f64>,
    gpu_adapter: Option<GpuAdapter>,
    gpu_error: Option<String>,
    degradation: &'static str,
    metrics: &'static str,
    results: Vec<MethodResult>,
}

#[derive(Serialize)]
struct MethodResult {
    method: &'static str,
    backend: &'static str,
    elapsed_ms_median: f64,
    elapsed_ms_samples: Vec<f64>,
    psnr_db: Option<f64>,
    ssim_box11: f64,
    output_file: String,
}

#[derive(Serialize)]
struct GpuAdapter {
    name: String,
    backend: String,
    device_type: String,
    driver: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        eprintln!("Kullanım: vision-sr-quality <referans-görsel> <yeni-çıktı-klasörü> [ölçek=2] [tekrar=3]");
        eprintln!("Klasör önceden var olmamalı. PNG/WEBP/JPEG/BMP/TIFF referansı desteklenir.");
        return Ok(());
    }
    if args.len() < 3 || args.len() > 5 {
        eprintln!("Kullanım: vision-sr-quality <referans-görsel> <yeni-çıktı-klasörü> [ölçek=2] [tekrar=3]");
        return Err("geçersiz argümanlar".into());
    }
    let reference_path = PathBuf::from(&args[1]);
    let output_dir = PathBuf::from(&args[2]);
    let scale: u32 = args.get(3).map(String::as_str).unwrap_or("2").parse()?;
    let repetitions: u32 = args.get(4).map(String::as_str).unwrap_or("3").parse()?;
    if !(2..=8).contains(&scale) {
        return Err("ölçek 2 ile 8 arasında olmalı".into());
    }
    if !(1..=10).contains(&repetitions) {
        return Err("tekrar sayısı 1 ile 10 arasında olmalı".into());
    }
    if output_dir.exists() {
        return Err(format!("çıktı klasörü zaten var: {}", output_dir.display()).into());
    }
    let (reference_width, reference_height) = image::image_dimensions(&reference_path)?;
    let pixels = u64::from(reference_width) * u64::from(reference_height);
    if !(4..=MAX_REFERENCE_PIXELS).contains(&pixels) {
        return Err("referans 4 piksel ile 20 megapiksel arasında olmalı".into());
    }
    let reference = load(&reference_path)?;
    let low_width = (reference.width / scale).max(1);
    let low_height = (reference.height / scale).max(1);
    if low_width >= reference.width || low_height >= reference.height {
        return Err("referans, seçilen ölçek için çok küçük".into());
    }
    let reference_rgba =
        image::RgbaImage::from_raw(reference.width, reference.height, reference.to_rgba8())
            .ok_or("referans piksel belleği bozuk")?;
    let low_image =
        image::imageops::resize(&reference_rgba, low_width, low_height, FilterType::Lanczos3);
    let low = Frame::from_rgba8(low_width, low_height, &low_image.into_raw())?;

    fs::create_dir(&output_dir)?;
    let mut results = Vec::with_capacity(METHODS.len());
    for method in METHODS {
        // Warm each method once so one-time setup does not dominate the recorded samples.
        let _warmup = upscale(
            &low,
            reference.width,
            reference.height,
            SrParams {
                method,
                ..SrParams::default()
            },
            &CancelToken::new(),
        )?;
        let mut elapsed_ms_samples = Vec::with_capacity(repetitions as usize);
        let mut last_output = None;
        for _ in 0..repetitions {
            let started = Instant::now();
            let output = upscale(
                &low,
                reference.width,
                reference.height,
                SrParams {
                    method,
                    ..SrParams::default()
                },
                &CancelToken::new(),
            )?;
            elapsed_ms_samples.push(started.elapsed().as_secs_f64() * 1000.0);
            last_output = Some(output);
        }
        elapsed_ms_samples.sort_by(f64::total_cmp);
        let elapsed_ms_median = if elapsed_ms_samples.len() % 2 == 0 {
            let mid = elapsed_ms_samples.len() / 2;
            (elapsed_ms_samples[mid - 1] + elapsed_ms_samples[mid]) / 2.0
        } else {
            elapsed_ms_samples[elapsed_ms_samples.len() / 2]
        };
        let output = last_output.ok_or("benchmark output missing")?;
        let psnr_db = psnr(&reference, &output);
        let ssim_box11 = ssim_box11_non_overlapping(&reference, &output);
        let file_name = format!("{}.png", method.name());
        save(&output_dir.join(&file_name), &output, 95)?;
        results.push(MethodResult {
            method: method.name(),
            backend: "cpu",
            elapsed_ms_median,
            elapsed_ms_samples,
            psnr_db,
            ssim_box11,
            output_file: file_name,
        });
    }

    let gpu_started = Instant::now();
    let gpu = pollster::block_on(GpuContext::create());
    let gpu_initialization_ms = gpu
        .as_ref()
        .map(|_| gpu_started.elapsed().as_secs_f64() * 1000.0);
    let gpu_adapter = gpu.as_ref().map(|context| GpuAdapter {
        name: context.info().name.clone(),
        backend: context.info().backend.clone(),
        device_type: context.info().device_type.clone(),
        driver: context.info().driver.clone(),
    });
    let mut gpu_error = None;
    if let Some(context) = gpu.as_ref() {
        for (method, amount) in [
            ("wgpu-catmull-rom", 0.0),
            ("wgpu-edge-adaptive", SrParams::default().amount),
        ] {
            let run_gpu = || {
                context.upscale(
                    &low,
                    reference.width,
                    reference.height,
                    amount,
                    SrParams::default().ring_tolerance,
                    &CancelToken::new(),
                )
            };
            if let Err(error) = run_gpu() {
                gpu_error.get_or_insert_with(|| error.to_string());
                continue;
            }
            let mut elapsed_ms_samples = Vec::with_capacity(repetitions as usize);
            let mut last_output = None;
            for _ in 0..repetitions {
                let started = Instant::now();
                match run_gpu() {
                    Ok(output) => {
                        elapsed_ms_samples.push(started.elapsed().as_secs_f64() * 1000.0);
                        last_output = Some(output);
                    }
                    Err(error) => {
                        gpu_error.get_or_insert_with(|| error.to_string());
                        break;
                    }
                }
            }
            if elapsed_ms_samples.len() == repetitions as usize {
                elapsed_ms_samples.sort_by(f64::total_cmp);
                let elapsed_ms_median = median(&elapsed_ms_samples);
                let output = last_output.ok_or("GPU benchmark output missing")?;
                let file_name = format!("{method}.png");
                save(&output_dir.join(&file_name), &output, 95)?;
                results.push(MethodResult {
                    method,
                    backend: "wgpu",
                    elapsed_ms_median,
                    elapsed_ms_samples,
                    psnr_db: psnr(&reference, &output),
                    ssim_box11: ssim_box11_non_overlapping(&reference, &output),
                    output_file: file_name,
                });
            }
        }
    } else {
        gpu_error = Some("wgpu adapter kullanılamıyor".into());
    }

    let report = Report {
        schema_version: 3,
        reference_file: reference_path.to_string_lossy().into_owned(),
        reference_width: reference.width,
        reference_height: reference.height,
        low_resolution_width: low_width,
        low_resolution_height: low_height,
        scale_factor: scale,
        repetitions,
        operating_system: env::consts::OS,
        architecture: env::consts::ARCH,
        logical_cpu_threads: std::thread::available_parallelism().map(usize::from).unwrap_or(1),
        processor_identifier: env::var("PROCESSOR_IDENTIFIER").ok(),
        gpu_initialization_ms,
        gpu_adapter,
        gpu_error,
        degradation: "Lanczos3 downsample of the reference; RGB/RGBA pixel aligned",
        metrics: "PSNR over RGB; SSIM uses non-overlapping up-to-11x11 box windows per RGB channel (not canonical Gaussian SSIM)",
        results,
    };
    fs::write(
        output_dir.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    let mut csv = String::from(
        "method,backend,elapsed_ms_median,elapsed_ms_samples,psnr_db,ssim_box11,output_file\n",
    );
    for row in &report.results {
        csv.push_str(&format!(
            "{},{},{:.3},{},{},{:.8},{}\n",
            row.method,
            row.backend,
            row.elapsed_ms_median,
            row.elapsed_ms_samples
                .iter()
                .map(|v| format!("{v:.3}"))
                .collect::<Vec<_>>()
                .join(";"),
            row.psnr_db
                .map(|value| format!("{value:.8}"))
                .unwrap_or_default(),
            row.ssim_box11,
            row.output_file
        ));
    }
    fs::write(output_dir.join("report.csv"), csv)?;
    println!(
        "SR quality benchmark: {} × {} -> {} × {} (Lanczos3 downsample, scale {})",
        low_width, low_height, reference.width, reference.height, scale
    );
    for row in &report.results {
        println!(
            "{} [{}]: median {:.1} ms ({} runs), PSNR {}, SSIM-box11 {:.5}",
            row.method,
            row.backend,
            row.elapsed_ms_median,
            row.elapsed_ms_samples.len(),
            row.psnr_db
                .map(|v| format!("{v:.3} dB"))
                .unwrap_or_else(|| "exact match".into()),
            row.ssim_box11
        );
    }
    println!("Outputs: {}", output_dir.display());
    if let Some(error) = report.gpu_error.as_deref() {
        eprintln!("GPU benchmark unavailable: {error}");
    }
    Ok(())
}

fn median(samples: &[f64]) -> f64 {
    if samples.len() % 2 == 0 {
        let mid = samples.len() / 2;
        (samples[mid - 1] + samples[mid]) / 2.0
    } else {
        samples[samples.len() / 2]
    }
}

fn psnr(reference: &Frame, actual: &Frame) -> Option<f64> {
    if reference.width != actual.width || reference.height != actual.height {
        return None;
    }
    let (sum, count) = reference
        .pixels
        .chunks_exact(4)
        .zip(actual.pixels.chunks_exact(4))
        .fold((0.0f64, 0u64), |(sum, count), (a, b)| {
            let error = (0..3)
                .map(|c| {
                    let d = f64::from(a[c] - b[c]);
                    d * d
                })
                .sum::<f64>();
            (sum + error, count + 3)
        });
    let mse = sum / count as f64;
    (mse > 0.0).then(|| 10.0 * (1.0 / mse).log10())
}

fn ssim_box11_non_overlapping(reference: &Frame, actual: &Frame) -> f64 {
    if reference.width != actual.width || reference.height != actual.height {
        return f64::NAN;
    }
    let (c1, c2) = (0.01f64.powi(2), 0.03f64.powi(2));
    let mut total = 0.0;
    let mut windows = 0u64;
    for top in (0..reference.height).step_by(11) {
        for left in (0..reference.width).step_by(11) {
            let right = (left + 11).min(reference.width);
            let bottom = (top + 11).min(reference.height);
            for channel in 0..3 {
                let n = u64::from(right - left) * u64::from(bottom - top);
                let mut means = [0.0f64; 2];
                for y in top..bottom {
                    for x in left..right {
                        let index = reference.idx(x, y) + channel;
                        means[0] += f64::from(reference.pixels[index]);
                        means[1] += f64::from(actual.pixels[index]);
                    }
                }
                means[0] /= n as f64;
                means[1] /= n as f64;
                let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
                for y in top..bottom {
                    for x in left..right {
                        let index = reference.idx(x, y) + channel;
                        let a = f64::from(reference.pixels[index]) - means[0];
                        let b = f64::from(actual.pixels[index]) - means[1];
                        va += a * a;
                        vb += b * b;
                        cov += a * b;
                    }
                }
                let divisor = n as f64;
                va /= divisor;
                vb /= divisor;
                cov /= divisor;
                total += ((2.0 * means[0] * means[1] + c1) * (2.0 * cov + c2))
                    / ((means[0].powi(2) + means[1].powi(2) + c1) * (va + vb + c2));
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
    fn exact_match_has_undefined_psnr_and_unit_ssim() {
        let image = Frame::solid(13, 9, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(psnr(&image, &image), None);
        assert!((ssim_box11_non_overlapping(&image, &image) - 1.0).abs() < 1e-12);
    }
}
