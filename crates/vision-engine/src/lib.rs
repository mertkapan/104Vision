//! Shared image/frame processing orchestration for the desktop app and CLI.

use std::time::Instant;
use vision_adaptive::Profile;
use vision_core::{CancelToken, Frame, Result, VisionError};
use vision_gpu::GpuContext;
use vision_sr::{Method, SrParams};

const MAX_OUTPUT_PIXELS: u64 = 20_000_000;

#[cfg(test)]
mod dimensions_tests {
    use super::output_dimensions_for_height;

    #[test]
    fn four_k_target_preserves_widescreen_aspect_ratio() {
        assert_eq!(
            output_dimensions_for_height(640, 360, 2160).unwrap(),
            (3840, 2160)
        );
    }

    #[test]
    fn source_is_never_downscaled_and_panorama_stays_within_pixel_budget() {
        assert_eq!(
            output_dimensions_for_height(1920, 1080, 720).unwrap(),
            (1920, 1080)
        );
        assert_eq!(
            output_dimensions_for_height(20_000, 1_000, 2160).unwrap(),
            (20_000, 1_000)
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SrBackend {
    Wgpu,
    Cpu,
    CpuFallback,
}

impl SrBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wgpu => "wgpu compute",
            Self::Cpu => "CPU",
            Self::CpuFallback => "CPU (GPU fallback)",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcessedFrame {
    pub frame: Frame,
    pub sr_backend: SrBackend,
    pub gpu_dr_fused: bool,
    pub stage_timings: FrameStageTimings,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStageTimings {
    /// CPU wall time spent in NR for this frame.
    pub nr_ms: f64,
    /// SR wall time, including GPU upload/readback; fused GPU DR is included here too.
    pub sr_ms: f64,
    /// CPU wall time spent in DR. This is zero when GPU DR is fused into SR wall time.
    pub dr_ms: f64,
    /// CPU wall time for the profile's gamut-bounded color adjustment.
    pub color_ms: f64,
    /// Total wall time spent in `process_frame`.
    pub total_ms: f64,
}

/// Applies the selected adaptive profile to one frame using the shared NR→SR→DR path.
pub fn process_frame(
    input: &Frame,
    profile: &Profile,
    gpu: Option<&GpuContext>,
    cancel: &CancelToken,
) -> Result<ProcessedFrame> {
    if input.width == 0 || input.height == 0 {
        return Err(VisionError::Invalid(
            "kaynak kare boyutu sıfır olamaz".into(),
        ));
    }
    let profile_height = input.height.max(profile.target_height.max(1));
    let profile_width =
        ((input.width as f64 * profile_height as f64 / input.height as f64).round() as u32).max(1);
    if u64::from(profile_width) * u64::from(profile_height) > MAX_OUTPUT_PIXELS {
        return Err(VisionError::Limit(
            "uyarlamalı hedef 20 megapiksel sınırını aşıyor".into(),
        ));
    }
    process_frame_at_height(input, profile, gpu, cancel, profile.target_height)
}

/// Applies the standard frame pipeline with a caller-selected output-height target.
/// The source is never downscaled and output stays within the engine's pixel budget.
pub fn process_frame_at_height(
    input: &Frame,
    profile: &Profile,
    gpu: Option<&GpuContext>,
    cancel: &CancelToken,
    requested_height: u32,
) -> Result<ProcessedFrame> {
    let frame_started = Instant::now();
    cancel.check()?;
    if input.width == 0 || input.height == 0 {
        return Err(VisionError::Invalid(
            "kaynak kare boyutu sıfır olamaz".into(),
        ));
    }
    let (target_width, target_height) =
        output_dimensions_for_height(input.width, input.height, requested_height)?;

    let method = profile.sr();
    let nr_applied = profile.nr_strength > 0.001;
    let nr_started = Instant::now();
    let denoised = if nr_applied {
        vision_nr::denoise(
            input,
            vision_nr::NrParams {
                strength: profile.nr_strength,
                preserve_grain: profile.preserve_grain,
                deblock: profile.deblock,
            },
            cancel,
        )?
    } else {
        input.clone()
    };
    let nr_ms = if nr_applied {
        nr_started.elapsed().as_secs_f64() * 1000.0
    } else {
        0.0
    };
    let params = SrParams {
        method,
        amount: profile.sr_amount,
        ring_tolerance: 0.02,
    };
    let sr_started = Instant::now();
    let gpu_result = if method == Method::EdgeAdaptive {
        gpu.map(|context| {
            context.upscale_with_detail(
                &denoised,
                target_width,
                target_height,
                vision_gpu::GpuUpscaleOptions {
                    sr_amount: profile.sr_amount,
                    ring_tolerance: 0.02,
                    dr_amount: profile.dr_amount,
                },
                cancel,
            )
        })
    } else {
        None
    };

    let (mut output, sr_backend) = match gpu_result {
        Some(Ok(frame)) => (frame, SrBackend::Wgpu),
        Some(Err(error)) if cancel.is_cancelled() => return Err(error),
        Some(Err(_)) => (
            vision_sr::upscale(&denoised, target_width, target_height, params, cancel)?,
            SrBackend::CpuFallback,
        ),
        None => (
            vision_sr::upscale(&denoised, target_width, target_height, params, cancel)?,
            SrBackend::Cpu,
        ),
    };
    let sr_ms = sr_started.elapsed().as_secs_f64() * 1000.0;
    let gpu_dr_fused = matches!(sr_backend, SrBackend::Wgpu) && profile.dr_amount > 0.001;
    cancel.check()?;
    let dr_started = Instant::now();
    if profile.dr_amount > 0.001 && !gpu_dr_fused {
        output = vision_dr::enhance(
            &output,
            vision_dr::DrParams {
                amount: profile.dr_amount,
                radius: 2,
            },
            cancel,
        )?;
    }
    let dr_ms = if profile.dr_amount > 0.001 && !gpu_dr_fused {
        dr_started.elapsed().as_secs_f64() * 1000.0
    } else {
        0.0
    };
    cancel.check()?;
    let color_started = Instant::now();
    if profile.saturation_boost > 0.001 {
        vision_core::color::boost_saturation(&mut output, profile.saturation_boost);
    }
    let color_ms = if profile.saturation_boost > 0.001 {
        color_started.elapsed().as_secs_f64() * 1000.0
    } else {
        0.0
    };
    Ok(ProcessedFrame {
        frame: output,
        sr_backend,
        gpu_dr_fused,
        stage_timings: FrameStageTimings {
            nr_ms,
            sr_ms,
            dr_ms,
            color_ms,
            total_ms: frame_started.elapsed().as_secs_f64() * 1000.0,
        },
    })
}

/// Computes an aspect-preserving output size without exceeding the pixel budget.
/// For panoramic inputs the requested height may be reduced; inputs are never shrunk.
pub fn output_dimensions_for_height(
    source_width: u32,
    source_height: u32,
    requested_height: u32,
) -> Result<(u32, u32)> {
    if source_width == 0 || source_height == 0 {
        return Err(VisionError::Invalid(
            "kaynak kare boyutu sıfır olamaz".into(),
        ));
    }
    let mut height = source_height.max(requested_height.max(1));
    loop {
        let width =
            ((source_width as f64 * height as f64 / source_height as f64).round() as u32).max(1);
        if u64::from(width) * u64::from(height) <= MAX_OUTPUT_PIXELS {
            return Ok((width, height));
        }
        if height <= source_height {
            return Err(VisionError::Limit(
                "kaynak veya hedef 20 megapiksel sınırını aşıyor".into(),
            ));
        }
        height -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision_adaptive::ContentKind;

    fn profile(target_height: u32) -> Profile {
        Profile {
            kind: ContentKind::Unknown,
            sr_method: "bicubic".into(),
            sr_amount: 0.0,
            dr_amount: 0.0,
            saturation_boost: 0.0,
            nr_strength: 0.0,
            preserve_grain: 1.0,
            deblock: false,
            target_height,
            reason: "test".into(),
        }
    }

    #[test]
    fn processes_with_cpu_and_preserves_dimensions_when_already_at_target() {
        let input = Frame::solid(16, 12, [0.2, 0.4, 0.8, 1.0]);
        let result = process_frame(&input, &profile(12), None, &CancelToken::new()).unwrap();
        assert_eq!((result.frame.width, result.frame.height), (16, 12));
        assert_eq!(result.sr_backend, SrBackend::Cpu);
        assert_eq!(result.frame.pixels, input.pixels);
        assert_eq!(result.stage_timings.nr_ms, 0.0);
        assert_eq!(result.stage_timings.dr_ms, 0.0);
        assert_eq!(result.stage_timings.color_ms, 0.0);
        assert!(result.stage_timings.sr_ms >= 0.0);
        assert!(result.stage_timings.total_ms >= result.stage_timings.sr_ms);
    }

    #[test]
    fn rejects_oversized_profile_before_processing() {
        let input = Frame::solid(1, 1, [0.2, 0.4, 0.8, 1.0]);
        let error =
            process_frame(&input, &profile(20_000_001), None, &CancelToken::new()).unwrap_err();
        assert!(matches!(error, VisionError::Limit(_)));
    }

    #[test]
    fn reports_gpu_sr_wall_time_when_adapter_is_available() {
        let Some(gpu) = pollster::block_on(GpuContext::create()) else {
            eprintln!("no wgpu adapter; skipping GPU stage-timing check");
            return;
        };
        let input = Frame::solid(128, 128, [0.2, 0.4, 0.8, 1.0]);
        let mut profile = profile(256);
        profile.sr_method = "edge-adaptive".into();
        profile.sr_amount = 0.25;
        let result = process_frame(&input, &profile, Some(&gpu), &CancelToken::new()).unwrap();
        assert_eq!(result.sr_backend, SrBackend::Wgpu);
        assert!(!result.gpu_dr_fused);
        assert!(result.stage_timings.sr_ms > 0.1);
        assert!(result.stage_timings.total_ms >= result.stage_timings.sr_ms);
    }

    #[test]
    fn fused_gpu_detail_matches_cpu_detail_within_float_tolerance() {
        let Some(gpu) = pollster::block_on(GpuContext::create()) else {
            eprintln!("no wgpu adapter; skipping GPU DR parity check");
            return;
        };
        let mut input = Frame::new(48, 40).unwrap();
        for y in 0..input.height {
            for x in 0..input.width {
                let edge = if x > 20 && x < 30 { 0.35 } else { 0.0 };
                input.set(
                    x,
                    y,
                    [
                        ((x * 13 + y * 7) % 101) as f32 / 160.0 + edge,
                        ((x * 3 + y * 11) % 97) as f32 / 150.0,
                        ((x * 5 + y * 17) % 89) as f32 / 140.0,
                        1.0,
                    ],
                );
            }
        }
        let mut profile = profile(80);
        profile.sr_method = "edge-adaptive".into();
        profile.sr_amount = 0.2;
        profile.dr_amount = 0.55;
        let gpu_result = process_frame(&input, &profile, Some(&gpu), &CancelToken::new()).unwrap();
        let sr = gpu
            .upscale(&input, 96, 80, profile.sr_amount, 0.02, &CancelToken::new())
            .unwrap();
        let cpu_result = vision_dr::enhance(
            &sr,
            vision_dr::DrParams {
                amount: profile.dr_amount,
                radius: 2,
            },
            &CancelToken::new(),
        )
        .unwrap();
        let (max_index, max_error) = gpu_result
            .frame
            .pixels
            .iter()
            .zip(&cpu_result.pixels)
            .enumerate()
            .map(|(i, (a, b))| (i, (a - b).abs()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(max_error < 2e-4, "GPU/CPU DR maximum error {max_error} at component {max_index}: fused {}, CPU DR {}, SR {}", gpu_result.frame.pixels[max_index], cpu_result.pixels[max_index], sr.pixels[max_index]);
        assert!(gpu_result.gpu_dr_fused);
        assert_eq!(gpu_result.stage_timings.dr_ms, 0.0);
    }
}
