//! Experimental CPU frame interpolation using bidirectional block matching.
//!
//! This is a research baseline, not a production-quality frame-generation model.

use std::sync::LazyLock;

use rayon::prelude::*;
use vision_core::{CancelToken, Frame, Result, VisionError};

const MAX_OUTPUT_PIXELS: u64 = 20_000_000;
const MAX_ANALYSIS_DIMENSION: u32 = 512;
const FLOW_STRIDE: u32 = 6;
const PATCH_RADIUS: i32 = 2;
const SEARCH_RADIUS: i32 = 6;
const SCENE_CUT_MEAN_DIFFERENCE: f32 = 0.22;
const SRGB_LUT_SIZE: usize = 16_384;
static SRGB_TO_LINEAR_LUT: LazyLock<[f32; SRGB_LUT_SIZE + 1]> = LazyLock::new(|| {
    std::array::from_fn(|index| srgb_to_linear_exact(index as f32 / SRGB_LUT_SIZE as f32))
});
static LINEAR_TO_SRGB_LUT: LazyLock<[f32; SRGB_LUT_SIZE + 1]> = LazyLock::new(|| {
    std::array::from_fn(|index| linear_to_srgb_exact(index as f32 / SRGB_LUT_SIZE as f32))
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterpolationMode {
    MotionCompensated,
    SceneCutFallback,
}

#[derive(Clone, Debug)]
pub struct InterpolationResult {
    pub frame: Frame,
    pub mode: InterpolationMode,
    /// Mean absolute difference between bounded, downsampled luma frames (0..=1).
    pub scene_difference: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Motion {
    dx: f32,
    dy: f32,
}

struct GrayFrame {
    width: u32,
    height: u32,
    source_scale: u32,
    pixels: Vec<f32>,
}

struct MotionField {
    width: u32,
    height: u32,
    cells: Vec<Motion>,
}

/// Interpolates a time fraction strictly between two same-size sRGB RGBA frames.
///
/// The motion search is limited to six pixels on a luma proxy whose longest side is at
/// most 512 pixels. Large mean luma changes bypass blending and return the nearer input
/// frame to avoid a visibly doubled image at likely scene cuts.
pub fn interpolate(
    first: &Frame,
    second: &Frame,
    fraction: f32,
    cancel: &CancelToken,
) -> Result<InterpolationResult> {
    cancel.check()?;
    validate_frame(first)?;
    validate_frame(second)?;
    if first.width != second.width || first.height != second.height {
        return Err(VisionError::Invalid(
            "interpolasyon karelerinin boyutları eşleşmeli".into(),
        ));
    }
    if !fraction.is_finite() || !(0.0..1.0).contains(&fraction) {
        return Err(VisionError::Invalid(
            "ara kare oranı 0 ile 1 arasında olmalı".into(),
        ));
    }

    let (gray_first, gray_second) = gray_pair(first, second, cancel)?;
    cancel.check()?;
    let scene_difference = mean_luma_difference(&gray_first, &gray_second);
    if scene_difference >= SCENE_CUT_MEAN_DIFFERENCE {
        return Ok(InterpolationResult {
            frame: if fraction <= 0.5 {
                first.clone()
            } else {
                second.clone()
            },
            mode: InterpolationMode::SceneCutFallback,
            scene_difference,
        });
    }

    let forward = estimate_motion(&gray_first, &gray_second, cancel)?;
    let backward = estimate_motion(&gray_second, &gray_first, cancel)?;
    let mut output = Frame::new(first.width, first.height)?;
    output
        .pixels
        .par_chunks_mut(first.width as usize * 4)
        .enumerate()
        .try_for_each(|(y, row)| -> Result<()> {
            cancel.check()?;
            for x in 0..first.width {
                let analysis_x = x as f32 / gray_first.source_scale as f32;
                let analysis_y = y as f32 / gray_first.source_scale as f32;
                let fwd = forward.sample(analysis_x, analysis_y);
                let bwd = backward.sample(analysis_x, analysis_y);
                let scale = gray_first.source_scale as f32;
                let first_x = x as f32 - fraction * fwd.dx * scale;
                let first_y = y as f32 - fraction * fwd.dy * scale;
                let second_x = x as f32 - (1.0 - fraction) * bwd.dx * scale;
                let second_y = y as f32 - (1.0 - fraction) * bwd.dy * scale;
                let a = sample_rgba(first, first_x, first_y);
                let b = sample_rgba(second, second_x, second_y);
                let offset = x as usize * 4;
                blend_linear_premultiplied(a, b, fraction, &mut row[offset..offset + 4]);
            }
            Ok(())
        })?;

    Ok(InterpolationResult {
        frame: output,
        mode: InterpolationMode::MotionCompensated,
        scene_difference,
    })
}

fn validate_frame(frame: &Frame) -> Result<()> {
    if frame.width == 0 || frame.height == 0 {
        return Err(VisionError::Invalid("kare boyutu sıfır olamaz".into()));
    }
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| VisionError::Limit("kare boyutu taşma oluşturdu".into()))?;
    if expected as u64 / 4 > MAX_OUTPUT_PIXELS {
        return Err(VisionError::Limit(
            "interpolasyon karesi 20 megapiksel sınırını aşıyor".into(),
        ));
    }
    if frame.pixels.len() != expected {
        return Err(VisionError::Invalid(
            "kare piksel arabelleği boyutlarla eşleşmiyor".into(),
        ));
    }
    if frame
        .pixels
        .iter()
        .any(|component| !component.is_finite() || !(0.0..=1.0).contains(component))
    {
        return Err(VisionError::Invalid(
            "kare bileşenleri sonlu ve 0..1 aralığında olmalı".into(),
        ));
    }
    Ok(())
}

fn gray_pair(
    first: &Frame,
    second: &Frame,
    cancel: &CancelToken,
) -> Result<(GrayFrame, GrayFrame)> {
    let longest = first.width.max(first.height);
    let source_scale = longest.div_ceil(MAX_ANALYSIS_DIMENSION).max(1);
    let width = first.width.div_ceil(source_scale);
    let height = first.height.div_ceil(source_scale);
    let mut a = Vec::with_capacity((width * height) as usize);
    let mut b = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        cancel.check()?;
        for x in 0..width {
            let source_x = (x * source_scale + source_scale / 2).min(first.width - 1);
            let source_y = (y * source_scale + source_scale / 2).min(first.height - 1);
            a.push(luma_at(first, source_x, source_y));
            b.push(luma_at(second, source_x, source_y));
        }
    }
    Ok((
        GrayFrame {
            width,
            height,
            source_scale,
            pixels: a,
        },
        GrayFrame {
            width,
            height,
            source_scale,
            pixels: b,
        },
    ))
}

fn luma_at(frame: &Frame, x: u32, y: u32) -> f32 {
    let offset = ((y * frame.width + x) * 4) as usize;
    0.2126 * frame.pixels[offset]
        + 0.7152 * frame.pixels[offset + 1]
        + 0.0722 * frame.pixels[offset + 2]
}

fn mean_luma_difference(first: &GrayFrame, second: &GrayFrame) -> f32 {
    first
        .pixels
        .iter()
        .zip(&second.pixels)
        .map(|(a, b)| (a - b).abs())
        .sum::<f32>()
        / first.pixels.len() as f32
}

fn estimate_motion(
    source: &GrayFrame,
    target: &GrayFrame,
    cancel: &CancelToken,
) -> Result<MotionField> {
    let grid_width = source.width.div_ceil(FLOW_STRIDE);
    let grid_height = source.height.div_ceil(FLOW_STRIDE);
    let mut cells = vec![Motion::default(); (grid_width * grid_height) as usize];
    cells
        .par_chunks_mut(grid_width as usize)
        .enumerate()
        .try_for_each(|(gy, row)| -> Result<()> {
            cancel.check()?;
            for (gx, cell) in row.iter_mut().enumerate() {
                *cell = estimate_cell(source, target, gx as u32, gy as u32);
            }
            Ok(())
        })?;
    Ok(MotionField {
        width: grid_width,
        height: grid_height,
        cells,
    })
}

fn estimate_cell(source: &GrayFrame, target: &GrayFrame, gx: u32, gy: u32) -> Motion {
    let center_x = (gx * FLOW_STRIDE + FLOW_STRIDE / 2).min(source.width - 1) as i32;
    let center_y = (gy * FLOW_STRIDE + FLOW_STRIDE / 2).min(source.height - 1) as i32;
    let mut best = Motion::default();
    let mut best_score = f32::INFINITY;
    let mut best_magnitude = i32::MAX;
    for dy in -SEARCH_RADIUS..=SEARCH_RADIUS {
        for dx in -SEARCH_RADIUS..=SEARCH_RADIUS {
            let mut score = 0.0;
            for py in -PATCH_RADIUS..=PATCH_RADIUS {
                for px in -PATCH_RADIUS..=PATCH_RADIUS {
                    let sx = clamp_coord(center_x + px, source.width);
                    let sy = clamp_coord(center_y + py, source.height);
                    let tx = clamp_coord(center_x + dx + px, target.width);
                    let ty = clamp_coord(center_y + dy + py, target.height);
                    score += (source.pixels[(sy * source.width + sx) as usize]
                        - target.pixels[(ty * target.width + tx) as usize])
                        .abs();
                }
            }
            score /= ((PATCH_RADIUS * 2 + 1).pow(2)) as f32;
            let magnitude = dx.abs() + dy.abs();
            if score < best_score - 1e-6
                || ((score - best_score).abs() <= 1e-6 && magnitude < best_magnitude)
            {
                best_score = score;
                best_magnitude = magnitude;
                best = Motion {
                    dx: dx as f32,
                    dy: dy as f32,
                };
            }
        }
    }
    best
}

fn clamp_coord(value: i32, bound: u32) -> u32 {
    value.clamp(0, bound as i32 - 1) as u32
}

impl MotionField {
    fn sample(&self, x: f32, y: f32) -> Motion {
        let gx = ((x - FLOW_STRIDE as f32 / 2.0) / FLOW_STRIDE as f32)
            .clamp(0.0, self.width.saturating_sub(1) as f32);
        let gy = ((y - FLOW_STRIDE as f32 / 2.0) / FLOW_STRIDE as f32)
            .clamp(0.0, self.height.saturating_sub(1) as f32);
        let x0 = gx.floor() as u32;
        let y0 = gy.floor() as u32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = gx - x0 as f32;
        let ty = gy - y0 as f32;
        let at = |cx: u32, cy: u32| self.cells[(cy * self.width + cx) as usize];
        let top_left = at(x0, y0);
        let top_right = at(x1, y0);
        let bottom_left = at(x0, y1);
        let bottom_right = at(x1, y1);
        let mix = |a: f32, b: f32, amount: f32| a + (b - a) * amount;
        Motion {
            dx: mix(
                mix(top_left.dx, top_right.dx, tx),
                mix(bottom_left.dx, bottom_right.dx, tx),
                ty,
            ),
            dy: mix(
                mix(top_left.dy, top_right.dy, tx),
                mix(bottom_left.dy, bottom_right.dy, tx),
                ty,
            ),
        }
    }
}

fn sample_rgba(frame: &Frame, x: f32, y: f32) -> [f32; 4] {
    let x = x.clamp(0.0, frame.width.saturating_sub(1) as f32);
    let y = y.clamp(0.0, frame.height.saturating_sub(1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(frame.width - 1);
    let y1 = (y0 + 1).min(frame.height - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let mix = |a: f32, b: f32, amount: f32| a + (b - a) * amount;
    let mut result = [0.0; 4];
    for (channel, value) in result.iter_mut().enumerate() {
        let at = |px: u32, py: u32| frame.pixels[((py * frame.width + px) * 4) as usize + channel];
        *value = mix(
            mix(at(x0, y0), at(x1, y0), tx),
            mix(at(x0, y1), at(x1, y1), tx),
            ty,
        );
    }
    result
}

fn blend_linear_premultiplied(first: [f32; 4], second: [f32; 4], t: f32, output: &mut [f32]) {
    let a0 = first[3];
    let a1 = second[3];
    let alpha = a0 + (a1 - a0) * t;
    output[3] = alpha;
    if alpha <= f32::EPSILON {
        output[..3].fill(0.0);
        return;
    }
    for channel in 0..3 {
        let c0 = srgb_to_linear(first[channel]) * a0;
        let c1 = srgb_to_linear(second[channel]) * a1;
        let premultiplied = c0 + (c1 - c0) * t;
        output[channel] = linear_to_srgb((premultiplied / alpha).clamp(0.0, 1.0));
    }
}

fn srgb_to_linear(value: f32) -> f32 {
    lookup(&SRGB_TO_LINEAR_LUT, value)
}

fn srgb_to_linear_exact(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    lookup(&LINEAR_TO_SRGB_LUT, value)
}

fn linear_to_srgb_exact(value: f32) -> f32 {
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn lookup(table: &[f32; SRGB_LUT_SIZE + 1], value: f32) -> f32 {
    let scaled = value.clamp(0.0, 1.0) * SRGB_LUT_SIZE as f32;
    let lower = (scaled.floor() as usize).min(SRGB_LUT_SIZE);
    let upper = (lower + 1).min(SRGB_LUT_SIZE);
    let fraction = scaled - lower as f32;
    table[lower] + (table[upper] - table[lower]) * fraction
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle_frame(x: u32, color: [f32; 4]) -> Frame {
        let mut frame = Frame::solid(64, 48, [0.0, 0.0, 0.0, 1.0]);
        for y in 18..30 {
            for px in x..x + 12 {
                let offset = ((y * frame.width + px) * 4) as usize;
                frame.pixels[offset..offset + 4].copy_from_slice(&color);
            }
        }
        frame
    }

    fn mean_squared_error(a: &Frame, b: &Frame) -> f64 {
        a.pixels
            .iter()
            .zip(&b.pixels)
            .map(|(x, y)| f64::from((x - y) * (x - y)))
            .sum::<f64>()
            / a.pixels.len() as f64
    }

    #[test]
    fn identical_frames_remain_unchanged() {
        let input = rectangle_frame(20, [0.8, 0.6, 0.2, 1.0]);
        let output = interpolate(&input, &input, 0.5, &CancelToken::new()).unwrap();
        assert_eq!(output.mode, InterpolationMode::MotionCompensated);
        assert!(mean_squared_error(&input, &output.frame) < 1e-8);
    }

    #[test]
    fn translates_a_feature_without_simple_crossfade_ghosts() {
        let first = rectangle_frame(16, [1.0, 1.0, 1.0, 1.0]);
        let second = rectangle_frame(20, [1.0, 1.0, 1.0, 1.0]);
        let expected = rectangle_frame(18, [1.0, 1.0, 1.0, 1.0]);
        let result = interpolate(&first, &second, 0.5, &CancelToken::new()).unwrap();
        let crossfade = Frame {
            width: first.width,
            height: first.height,
            pixels: first
                .pixels
                .iter()
                .zip(&second.pixels)
                .map(|(a, b)| (a + b) * 0.5)
                .collect(),
        };
        assert_eq!(result.mode, InterpolationMode::MotionCompensated);
        assert!(
            mean_squared_error(&result.frame, &expected)
                < mean_squared_error(&crossfade, &expected)
        );
    }

    #[test]
    fn scene_cut_uses_nearest_source_frame_instead_of_blending() {
        let first = Frame::solid(32, 24, [0.0, 0.0, 0.0, 1.0]);
        let second = Frame::solid(32, 24, [1.0, 1.0, 1.0, 1.0]);
        let result = interpolate(&first, &second, 0.75, &CancelToken::new()).unwrap();
        assert_eq!(result.mode, InterpolationMode::SceneCutFallback);
        assert_eq!(result.frame.pixels, second.pixels);
        assert!(result.scene_difference >= SCENE_CUT_MEAN_DIFFERENCE);
    }

    #[test]
    fn rejects_mismatched_dimensions_and_invalid_fraction() {
        let a = Frame::solid(8, 8, [0.0, 0.0, 0.0, 1.0]);
        let b = Frame::solid(9, 8, [0.0, 0.0, 0.0, 1.0]);
        assert!(interpolate(&a, &b, 0.5, &CancelToken::new()).is_err());
        assert!(interpolate(&a, &a, 1.0, &CancelToken::new()).is_err());
    }

    #[test]
    fn honors_cancellation_before_analysis() {
        let frame = Frame::solid(32, 24, [0.0, 0.0, 0.0, 1.0]);
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            interpolate(&frame, &frame, 0.5, &cancel),
            Err(VisionError::Cancelled)
        ));
    }

    #[test]
    fn gamma_lookup_stays_close_to_exact_srgb_transfer() {
        let mut max_error = 0.0f32;
        for index in 0..=100_000 {
            let value = index as f32 / 100_000.0;
            max_error = max_error.max((srgb_to_linear(value) - srgb_to_linear_exact(value)).abs());
            max_error = max_error.max((linear_to_srgb(value) - linear_to_srgb_exact(value)).abs());
        }
        assert!(max_error < 4e-6, "gamma LUT maximum error {max_error}");
    }
}
