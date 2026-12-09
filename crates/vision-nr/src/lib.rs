//! 104Vision NR — gürültü azaltma.
//!
//! Bileşenler:
//! - Parlaklıkta iki taraflı (bilateral) filtre: kenarları korur, düz gürültüyü azaltır.
//! - Kroma temizliği: renk gürültüsü ve sıkıştırma lekeleri için kutu filtre.
//! - 8x8 blok sınırı yumuşatma: MPEG/JPEG blok artefaktlarını azaltır.
//! - Film grain koruması: düşük genlikli ince dokuyu yumuşatmaz.

use rayon::prelude::*;
use vision_core::{CancelToken, Frame, Result};

/// NR ayarları.
#[derive(Clone, Copy, Debug)]
pub struct NrParams {
    /// 0.0 = kapalı, 1.0 = güçlü.
    pub strength: f32,
    /// 0.0 = grain tamamen yumuşatılır, 1.0 = grain korunur.
    pub preserve_grain: f32,
    /// Blok sınırı yumuşatma.
    pub deblock: bool,
}

impl Default for NrParams {
    fn default() -> Self {
        Self {
            strength: 0.35,
            preserve_grain: 0.5,
            deblock: true,
        }
    }
}

#[inline]
fn to_ycbcr(p: [f32; 4]) -> (f32, f32, f32) {
    let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let cb = (p[2] - y) / 1.8556;
    let cr = (p[0] - y) / 1.5748;
    (y, cb, cr)
}

#[inline]
fn from_ycbcr(y: f32, cb: f32, cr: f32, a: f32) -> [f32; 4] {
    [
        (y + 1.5748 * cr).clamp(0.0, 1.0),
        (y - 0.1873 * cb - 0.4681 * cr).clamp(0.0, 1.0),
        (y + 1.8556 * cb).clamp(0.0, 1.0),
        a,
    ]
}

/// Parlaklık düzleminde ayrılabilir kutu filtre.
fn box_blur(plane: &[f32], w: usize, h: usize, radius: i32) -> Vec<f32> {
    let mut tmp = vec![0f32; plane.len()];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            let mut n = 0.0;
            for d in -radius..=radius {
                let sx = (x as i32 + d).clamp(0, w as i32 - 1) as usize;
                acc += plane[y * w + sx];
                n += 1.0;
            }
            *pixel = acc / n;
        }
    });
    let mut out = vec![0f32; plane.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut acc = 0.0;
            let mut n = 0.0;
            for d in -radius..=radius {
                let sy = (y as i32 + d).clamp(0, h as i32 - 1) as usize;
                acc += tmp[sy * w + x];
                n += 1.0;
            }
            row[x] = acc / n;
        }
    });
    out
}

/// Kenar koruyan iki taraflı filtre.
fn bilateral(
    plane: &[f32],
    w: usize,
    h: usize,
    radius: i32,
    sigma_r: f32,
    grain_keep: f32,
) -> Vec<f32> {
    let mut out = vec![0f32; plane.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let center = plane[y * w + x];
            let mut acc = 0.0;
            let mut wsum = 0.0;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    let v = plane[sy * w + sx];
                    let diff = (v - center).abs();
                    let spatial = (-((dx * dx + dy * dy) as f32) / (2.0 * 1.2 * 1.2)).exp();
                    let range = (-(diff * diff) / (2.0 * sigma_r * sigma_r)).exp();
                    let mut weight = spatial * range;
                    if grain_keep > 0.0 && diff < 0.012 {
                        weight *= 1.0 - grain_keep * 0.85;
                    }
                    acc += v * weight;
                    wsum += weight;
                }
            }
            row[x] = acc / wsum.max(1e-6);
        }
    });
    out
}

/// Tekil parlak/koyu impulsları 3x3 yerel medyanla onarır.
/// Bilateral filtre impuls merkezinde komşulara düşük ağırlık verdiği için salt-pepper
/// gürültüsünü olduğu gibi bırakabilir; eşik film grain'ini ve güçlü kenarları korur.
fn remove_impulses(plane: &[f32], w: usize, h: usize, strength: f32, grain_keep: f32) -> Vec<f32> {
    let mut out = vec![0.0; plane.len()];
    let threshold = 0.06 + 0.16 * grain_keep.clamp(0.0, 1.0);
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, result) in row.iter_mut().enumerate() {
            let mut neighborhood = [0.0; 9];
            let mut i = 0;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    neighborhood[i] = plane[sy * w + sx];
                    i += 1;
                }
            }
            neighborhood.sort_by(f32::total_cmp);
            let center = plane[y * w + x];
            let median = neighborhood[4];
            let delta = median - center;
            *result = if delta.abs() > threshold {
                center + delta * strength.clamp(0.0, 1.0)
            } else {
                center
            };
        }
    });
    out
}

/// 8x8 blok sınırlarını yumuşatır (hem yatay hem dikey).
fn deblock(plane: &mut [f32], w: usize, h: usize, strength: f32) {
    let k = 0.5 * strength.clamp(0.0, 1.0);
    for y in 0..h {
        for x in (8..w).step_by(8) {
            let a = plane[y * w + x - 1];
            let b = plane[y * w + x];
            let inner = 0.5
                * ((plane[y * w + x - 2] - a).abs()
                    + (b - plane[y * w + (x + 1).min(w - 1)]).abs());
            if (b - a).abs() > 1.5 * inner + 0.002 {
                let avg = 0.5 * (a + b);
                plane[y * w + x - 1] = a + (avg - a) * k;
                plane[y * w + x] = b + (avg - b) * k;
            }
        }
    }
    for x in 0..w {
        for y in (8..h).step_by(8) {
            let a = plane[(y - 1) * w + x];
            let b = plane[y * w + x];
            let inner = 0.5
                * ((plane[(y - 2) * w + x] - a).abs()
                    + (b - plane[(y + 1).min(h - 1) * w + x]).abs());
            if (b - a).abs() > 1.5 * inner + 0.002 {
                let avg = 0.5 * (a + b);
                plane[(y - 1) * w + x] = a + (avg - a) * k;
                plane[y * w + x] = b + (avg - b) * k;
            }
        }
    }
}

/// Gürültü azaltmayı uygular. `strength == 0` ise girdi aynen döner.
pub fn denoise(input: &Frame, params: NrParams, cancel: &CancelToken) -> Result<Frame> {
    let strength = params.strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return Ok(input.clone());
    }
    cancel.check()?;

    let w = input.width as usize;
    let h = input.height as usize;
    let count = w * h;
    let mut planes_y = vec![0f32; count];
    let mut planes_cb = vec![0f32; count];
    let mut planes_cr = vec![0f32; count];

    planes_y
        .par_chunks_mut(w)
        .zip(planes_cb.par_chunks_mut(w))
        .zip(planes_cr.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, ((ry, rcb), rcr))| {
            for x in 0..w {
                let (l, cb, cr) = to_ycbcr(input.get(x as u32, y as u32));
                ry[x] = l;
                rcb[x] = cb;
                rcr[x] = cr;
            }
        });
    cancel.check()?;

    let radius = if strength > 0.6 { 2 } else { 1 };
    let sigma_r = 0.02 + 0.09 * strength;
    let grain_keep = params.preserve_grain.clamp(0.0, 1.0);
    let bilateral_y = bilateral(&planes_y, w, h, radius, sigma_r, grain_keep);
    let mut y_filtered = remove_impulses(&bilateral_y, w, h, strength, grain_keep);
    if params.deblock {
        deblock(&mut y_filtered, w, h, strength);
    }
    let chroma_radius = 1 + (strength * 2.0).round() as i32;
    let cb_filtered = box_blur(&planes_cb, w, h, chroma_radius);
    let cr_filtered = box_blur(&planes_cr, w, h, chroma_radius);
    cancel.check()?;

    let mut out = input.clone();
    out.pixels
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let src = input.get(x as u32, y as u32);
                let rgb = from_ycbcr(
                    y_filtered[y * w + x],
                    cb_filtered[y * w + x],
                    cr_filtered[y * w + x],
                    src[3],
                );
                row[x * 4..x * 4 + 4].copy_from_slice(&rgb);
            }
        });
    cancel.check()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variance(frame: &Frame) -> f32 {
        let values: Vec<f32> = frame.pixels.chunks_exact(4).map(|p| p[0]).collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32
    }

    #[test]
    fn flat_image_is_preserved() {
        let input = Frame::solid(24, 24, [0.4, 0.4, 0.4, 1.0]);
        let out = denoise(&input, NrParams::default(), &CancelToken::new()).unwrap();
        for (a, b) in input.pixels.iter().zip(out.pixels.iter()) {
            assert!((a - b).abs() < 0.02, "düz alan bozuldu: {a} vs {b}");
        }
    }

    #[test]
    fn reduces_salt_pepper_noise() {
        let mut input = Frame::solid(32, 32, [0.5, 0.5, 0.5, 1.0]);
        let mut seed = 12345u32;
        for y in 0..32 {
            for x in 0..32 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if (seed >> 24) % 7 == 0 {
                    let v = if (seed >> 20) & 1 == 0 { 0.0 } else { 1.0 };
                    input.set(x, y, [v, v, v, 1.0]);
                }
            }
        }
        let before = variance(&input);
        let out = denoise(
            &input,
            NrParams {
                strength: 0.8,
                preserve_grain: 0.0,
                deblock: false,
            },
            &CancelToken::new(),
        )
        .unwrap();
        let after = variance(&out);
        assert!(
            after < before * 0.6,
            "gürültü azalmadı: {before} -> {after}"
        );
    }

    #[test]
    fn keeps_strong_edges() {
        let mut input = Frame::solid(32, 16, [0.1, 0.1, 0.1, 1.0]);
        for y in 0..16 {
            for x in 16..32 {
                input.set(x, y, [0.9, 0.9, 0.9, 1.0]);
            }
        }
        let out = denoise(&input, NrParams::default(), &CancelToken::new()).unwrap();
        let left = out.get(15, 8)[0];
        let right = out.get(16, 8)[0];
        assert!(right - left > 0.5, "kenar kayboldu: {left} -> {right}");
    }
}
