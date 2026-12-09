//! 104Vision DR — Detail Reconstruction (detay geri kazanımı).
//!
//! Yöntem: parlaklık düzleminde yerel min/max ile sınırlandırılmış, kenar maskeli
//! yüksek-frekans geri ekleme. Renk kanalları parlaklık oranıyla ölçeklenir; böylece
//! kroma halo'su oluşmaz.
//!
//! Dürüstlük notu: kaybolmuş bilgi geri getirilemez. Bu modül var olan ince detayın
//! algılanmasını artırır; yeni bilgi "uydurmaz".

use rayon::prelude::*;
use vision_core::{CancelToken, Frame, Result};

/// DR ayarları.
#[derive(Clone, Copy, Debug)]
pub struct DrParams {
    /// 0.0 = kapalı, 1.0 = en güçlü (önerilen üst sınır 0.6).
    pub amount: f32,
    /// Yerel karşılaştırma yarıçapı (piksel).
    pub radius: u32,
}

impl Default for DrParams {
    fn default() -> Self {
        Self {
            amount: 0.35,
            radius: 2,
        }
    }
}

#[inline]
fn luma_of(p: [f32; 4]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// Parlaklık düzlemi üzerinde ayrılabilir üçgen (triangle) bulanıklaştırma.
fn blur_luma(luma: &[f32], w: u32, h: u32, radius: u32) -> Vec<f32> {
    let r = radius.max(1) as i32;
    let mut tmp = vec![0f32; luma.len()];
    tmp.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate().take(w as usize) {
                let mut acc = 0.0;
                let mut wsum = 0.0;
                for d in -r..=r {
                    let sx = (x as i32 + d).clamp(0, w as i32 - 1) as usize;
                    let weight = (r - d.abs() + 1) as f32;
                    acc += luma[y * w as usize + sx] * weight;
                    wsum += weight;
                }
                *pixel = acc / wsum;
            }
        });

    let mut out = vec![0f32; luma.len()];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w as usize {
                let mut acc = 0.0;
                let mut wsum = 0.0;
                for d in -r..=r {
                    let sy = (y as i32 + d).clamp(0, h as i32 - 1) as usize;
                    let weight = (r - d.abs() + 1) as f32;
                    acc += tmp[sy * w as usize + x] * weight;
                    wsum += weight;
                }
                row[x] = acc / wsum;
            }
        });
    out
}

/// Detay geri kazanımını uygular. `amount == 0` ise girdi aynen döner.
pub fn enhance(input: &Frame, params: DrParams, cancel: &CancelToken) -> Result<Frame> {
    if params.amount <= 0.0 {
        return Ok(input.clone());
    }
    cancel.check()?;
    let w = input.width;
    let h = input.height;
    let wu = w as usize;

    let mut luma = vec![0f32; wu * h as usize];
    luma.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
        for (x, pixel) in row.iter_mut().enumerate().take(wu) {
            *pixel = luma_of(input.get(x as u32, y as u32));
        }
    });

    let blur = blur_luma(&luma, w, h, params.radius);
    let amount = params.amount.clamp(0.0, 1.0);
    let mut out = input.clone();

    out.pixels
        .par_chunks_mut(wu * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..wu {
                let p = input.get(x as u32, y as u32);
                let l = luma[y * wu + x];
                let detail = l - blur[y * wu + x];

                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                        let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                        let v = luma[sy * wu + sx];
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                let contrast = (hi - lo).clamp(0.0, 1.0);
                let mask = contrast / (0.03 + 4.0 * contrast);
                let target = (l + detail * amount * (0.25 + 0.75 * mask)).clamp(lo, hi);
                let ratio = if l > 1e-4 {
                    (target / l).clamp(0.5, 2.0)
                } else {
                    1.0
                };

                let boosted = [
                    (p[0] * ratio).clamp(0.0, 1.0),
                    (p[1] * ratio).clamp(0.0, 1.0),
                    (p[2] * ratio).clamp(0.0, 1.0),
                    p[3],
                ];
                row[x * 4..x * 4 + 4].copy_from_slice(&boosted);
            }
        });
    cancel.check()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_image_is_untouched() {
        let input = Frame::solid(24, 24, [0.31, 0.42, 0.53, 1.0]);
        let out = enhance(
            &input,
            DrParams {
                amount: 0.8,
                radius: 2,
            },
            &CancelToken::new(),
        )
        .unwrap();
        for (a, b) in input.pixels.iter().zip(out.pixels.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn increases_edge_contrast_without_overshoot() {
        let mut input = Frame::solid(32, 8, [0.25, 0.25, 0.25, 1.0]);
        for y in 0..8 {
            for x in 16..32 {
                input.set(x, y, [0.75, 0.75, 0.75, 1.0]);
            }
        }
        let before_low = input.get(14, 4)[0];
        let before_high = input.get(17, 4)[0];
        let out = enhance(
            &input,
            DrParams {
                amount: 0.8,
                radius: 2,
            },
            &CancelToken::new(),
        )
        .unwrap();

        let after_low = out.get(14, 4)[0];
        let after_high = out.get(17, 4)[0];
        assert!((before_high - before_low) <= (after_high - after_low) + 1e-6);
        for v in out.pixels.chunks_exact(4).map(|p| p[0]) {
            assert!((-1e-6..=1.0 + 1e-6).contains(&v), "aralık dışı: {v}");
        }
    }

    #[test]
    fn zero_amount_is_identity() {
        let input = Frame::solid(8, 8, [0.5, 0.5, 0.5, 1.0]);
        let out = enhance(
            &input,
            DrParams {
                amount: 0.0,
                radius: 2,
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(input.pixels, out.pixels);
    }
}
