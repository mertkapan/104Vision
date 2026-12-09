//! Display-referred color adjustments that keep source frames within gamut.

use crate::image::Frame;
use rayon::prelude::*;

/// Increases chroma around BT.709 luma while preserving luma, alpha, and gamut.
/// `amount` is a fractional chroma gain and is clamped to 25%.
pub fn boost_saturation(frame: &mut Frame, amount: f32) {
    let amount = amount.clamp(0.0, 0.25);
    if amount <= 0.0 {
        return;
    }

    frame.pixels.par_chunks_exact_mut(4).for_each(|pixel| {
        let r = pixel[0];
        let g = pixel[1];
        let b = pixel[2];
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let chroma = [r - y, g - y, b - y];

        let mut max_gain = f32::INFINITY;
        for delta in chroma {
            if delta > 1e-7 {
                max_gain = max_gain.min((1.0 - y) / delta);
            } else if delta < -1e-7 {
                max_gain = max_gain.min(y / -delta);
            }
        }
        let gain = (1.0 + amount).min(max_gain.max(1.0));
        for (channel, delta) in pixel[..3].iter_mut().zip(chroma) {
            *channel = (y + delta * gain).clamp(0.0, 1.0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma(pixel: [f32; 4]) -> f32 {
        0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2]
    }

    #[test]
    fn boosts_chroma_and_preserves_luma_alpha_and_gamut() {
        let mut frame = Frame::solid(1, 1, [0.68, 0.42, 0.23, 0.37]);
        let before = frame.get(0, 0);
        boost_saturation(&mut frame, 0.10);
        let after = frame.get(0, 0);

        assert!(after[0] > before[0]);
        assert!(after[1] < before[1]);
        assert!(after[2] < before[2]);
        assert!((luma(before) - luma(after)).abs() < 1e-6);
        assert_eq!(after[3], before[3]);
        assert!(after[..3].iter().all(|value| (0.0..=1.0).contains(value)));
    }

    #[test]
    fn leaves_neutral_and_disabled_pixels_unchanged() {
        let mut frame = Frame::solid(1, 1, [0.4, 0.4, 0.4, 0.7]);
        let before = frame.pixels.clone();
        boost_saturation(&mut frame, 0.10);
        assert_eq!(frame.pixels, before);
        boost_saturation(&mut frame, 0.0);
        assert_eq!(frame.pixels, before);
    }
}
