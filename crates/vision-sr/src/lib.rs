//! 104Vision SR — spatial çözünürlük yükseltme.
//!
//! Üç gerçek yöntem vardır ve hiçbiri "yapay zekâ" olarak sunulmaz:
//! - `Bicubic`: Catmull-Rom çekirdeği, ayrılabilir (separable) yeniden örnekleme.
//! - `Lanczos3`: sinc tabanlı Lanczos-3 çekirdeği.
//! - `EdgeAdaptive`: bicubic taban + yerel min/max ile sınırlandırılmış adaptif kenar
//!   iyileştirme (ringing ve halo kontrolü). Bu, 104Vision'ın ilk özgün SR yöntemidir.
//!
//! Tüm yöntemler en-boy oranını korumaz; hedef boyutu çağıran belirler (vision-core::fit_within).

use rayon::prelude::*;
use vision_core::{CancelToken, Frame, Result, VisionError};

/// SR yöntemi.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Bicubic,
    Lanczos3,
    EdgeAdaptive,
}

impl Method {
    pub fn name(&self) -> &'static str {
        match self {
            Method::Bicubic => "bicubic",
            Method::Lanczos3 => "lanczos3",
            Method::EdgeAdaptive => "edge-adaptive",
        }
    }
}

/// Yükseltme ayarları. `amount` yalnızca `EdgeAdaptive` için kullanılır.
#[derive(Clone, Copy, Debug)]
pub struct SrParams {
    pub method: Method,
    /// 0.0 = yalnızca yeniden örnekleme, 1.0 = güçlü kenar iyileştirme.
    pub amount: f32,
    /// Yerel min/max sınırının gevşekliği (0.0 = sıkı, 0.5 = gevşek).
    pub ring_tolerance: f32,
}

impl Default for SrParams {
    fn default() -> Self {
        Self {
            method: Method::EdgeAdaptive,
            amount: 0.35,
            ring_tolerance: 0.02,
        }
    }
}

/// Catmull-Rom çekirdeği (a = -0.5).
#[inline]
fn catmull_rom(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        1.5 * x * x * x - 2.5 * x * x + 1.0
    } else if x < 2.0 {
        -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
    } else {
        0.0
    }
}

#[inline]
fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let p = std::f32::consts::PI * x;
        p.sin() / p
    }
}

#[inline]
fn lanczos3(x: f32) -> f32 {
    let x = x.abs();
    if x < 3.0 {
        sinc(x) * sinc(x / 3.0)
    } else {
        0.0
    }
}

/// Çekirdek + yarıçap.
fn kernel(method: Method) -> (fn(f32) -> f32, i32) {
    match method {
        Method::Bicubic | Method::EdgeAdaptive => (catmull_rom, 2),
        Method::Lanczos3 => (lanczos3, 3),
    }
}

/// Tek eksende örnekleme ağırlıkları ve başlangıç indeksi.
fn axis_weights(
    src_len: u32,
    dst_len: u32,
    kernel: fn(f32) -> f32,
    radius: i32,
) -> Vec<(i64, Vec<f32>)> {
    let scale = src_len as f32 / dst_len as f32;
    (0..dst_len)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale - 0.5;
            let base = center.floor() as i64;
            let mut w = Vec::with_capacity((2 * radius) as usize);
            let mut sum = 0.0f32;
            for k in -radius + 1..=radius {
                let weight = kernel(center - (base + k as i64) as f32);
                w.push(weight);
                sum += weight;
            }
            if sum.abs() > 1e-8 {
                for v in w.iter_mut() {
                    *v /= sum;
                }
            }
            (base - radius as i64 + 1, w)
        })
        .collect()
}

/// Ayrılabilir yeniden örnekleme (yatay + dikey geçiş).
fn resample(
    input: &Frame,
    dw: u32,
    dh: u32,
    method: Method,
    cancel: &CancelToken,
) -> Result<Frame> {
    cancel.check()?;
    let (k, radius) = kernel(method);
    let xw = axis_weights(input.width, dw, k, radius);
    let yw = axis_weights(input.height, dh, k, radius);
    let sw = input.width as i64 - 1;
    let sh = input.height as i64 - 1;

    let mut tmp = vec![0f32; dw as usize * input.height as usize * 4];
    tmp.par_chunks_mut(dw as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, (start, weights)) in xw.iter().enumerate() {
                let mut acc = [0f32; 4];
                for (i, weight) in weights.iter().enumerate() {
                    let sx = (*start + i as i64).clamp(0, sw) as u32;
                    let p = input.get(sx, y as u32);
                    for c in 0..4 {
                        acc[c] += weight * p[c];
                    }
                }
                row[x * 4..x * 4 + 4].copy_from_slice(&acc);
            }
        });
    cancel.check()?;

    let mut out = Frame::new(dw, dh)?;
    let row_len = dw as usize * 4;
    out.pixels
        .par_chunks_mut(row_len)
        .enumerate()
        .for_each(|(y, row)| {
            let (start, weights) = &yw[y];
            for x in 0..dw as usize {
                let mut acc = [0f32; 4];
                for (i, weight) in weights.iter().enumerate() {
                    let sy = (*start + i as i64).clamp(0, sh) as usize;
                    let base = sy * row_len + x * 4;
                    for c in 0..4 {
                        acc[c] += weight * tmp[base + c];
                    }
                }
                row[x * 4..x * 4 + 4].copy_from_slice(&acc);
            }
        });
    cancel.check()?;
    Ok(out)
}

/// Çerçeveyi istenen boyuta yükseltir.
pub fn upscale(
    input: &Frame,
    dst_w: u32,
    dst_h: u32,
    params: SrParams,
    cancel: &CancelToken,
) -> Result<Frame> {
    if dst_w == 0 || dst_h == 0 {
        return Err(VisionError::Invalid("hedef boyut sıfır olamaz".into()));
    }
    if dst_w < input.width || dst_h < input.height {
        return Err(VisionError::Invalid(
            "SR küçültme yapmaz; hedef boyut kaynaktan büyük olmalı".into(),
        ));
    }
    let base = resample(input, dst_w, dst_h, params.method, cancel)?;
    if params.method == Method::EdgeAdaptive && params.amount > 0.0 {
        refine(&base, params, cancel)
    } else {
        Ok(base)
    }
}

/// Kenar-duyarlı iyileştirme: detayı yerel min/max aralığına sınırlar.
///
/// Amaç: keskinleştirirken halo ve ringing üretmemek. Katkı, 3x3 komşuluğun parlaklık
/// gradyanına göre ölçeklenir; düz bölgelerde etki sıfıra yaklaşır.
fn refine(base: &Frame, params: SrParams, cancel: &CancelToken) -> Result<Frame> {
    cancel.check()?;
    let w = base.width;
    let amount = params.amount.clamp(0.0, 1.0);
    let tol = params.ring_tolerance.clamp(0.0, 0.5);
    let mut out = base.clone();

    out.pixels
        .par_chunks_mut(w as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let yy = y as u32;
            for x in 0..w {
                let mut lo = [f32::INFINITY; 4];
                let mut hi = [f32::NEG_INFINITY; 4];
                let mut sum = [0f32; 4];
                let mut lmin = f32::INFINITY;
                let mut lmax = f32::NEG_INFINITY;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let p = base.sample_clamped(x as i64 + dx, yy as i64 + dy);
                        for c in 0..4 {
                            lo[c] = lo[c].min(p[c]);
                            hi[c] = hi[c].max(p[c]);
                            sum[c] += p[c];
                        }
                        let l = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                        lmin = lmin.min(l);
                        lmax = lmax.max(l);
                    }
                }
                let center = base.get(x, yy);
                let contrast = (lmax - lmin).clamp(0.0, 1.0);
                let mask = contrast / (0.02 + contrast * 4.0);
                let gain = amount * (0.15 + 0.85 * mask);
                for c in 0..4 {
                    let blur = sum[c] / 9.0;
                    let detail = center[c] - blur;
                    let lo_c = (lo[c] - tol).clamp(0.0, 1.0);
                    let hi_c = (hi[c] + tol).clamp(0.0, 1.0);
                    row[x as usize * 4 + c] = (center[c] + detail * gain).clamp(lo_c, hi_c);
                }
            }
        });
    cancel.check()?;
    Ok(out)
}

/// Hedef yüksekliğe göre oranı koruyan boyut hesabı.
pub fn size_to_height(input: &Frame, target_h: u32) -> (u32, u32) {
    let target_h = target_h.max(1);
    let scale = target_h as f64 / input.height.max(1) as f64;
    (
        ((input.width as f64 * scale).round() as u32).max(1),
        target_h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Frame {
        let mut f = Frame::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                let v = x as f32 / (w - 1).max(1) as f32;
                f.set(x, y, [v, v, v, 1.0]);
            }
        }
        f
    }

    #[test]
    fn constant_image_is_preserved() {
        let input = Frame::solid(16, 16, [0.4, 0.5, 0.6, 1.0]);
        for method in [Method::Bicubic, Method::Lanczos3, Method::EdgeAdaptive] {
            let params = SrParams {
                method,
                ..Default::default()
            };
            let out = upscale(&input, 64, 64, params, &CancelToken::new()).unwrap();
            for (i, v) in out.pixels.iter().enumerate() {
                let expect = [0.4, 0.5, 0.6, 1.0][i % 4];
                assert!(
                    (v - expect).abs() < 1e-3,
                    "{method:?} sabit görüntüyü bozdu"
                );
            }
        }
    }

    #[test]
    fn gradient_stays_monotonic() {
        let input = gradient(32, 8);
        let params = SrParams {
            method: Method::EdgeAdaptive,
            amount: 0.5,
            ring_tolerance: 0.02,
        };
        let out = upscale(&input, 96, 24, params, &CancelToken::new()).unwrap();
        for x in 1..out.width {
            assert!(out.get(x, 5)[0] >= out.get(x - 1, 5)[0] - 1e-3);
        }
    }

    #[test]
    fn refinement_never_overshoots_local_range() {
        let mut input = Frame::solid(16, 16, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..16 {
            for x in 8..16 {
                input.set(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        let params = SrParams {
            method: Method::EdgeAdaptive,
            amount: 1.0,
            ring_tolerance: 0.0,
        };
        let out = upscale(&input, 64, 64, params, &CancelToken::new()).unwrap();
        for v in out.pixels.chunks_exact(4).map(|p| p[0]) {
            assert!((-1e-4..=1.0 + 1e-4).contains(&v), "ringing: {v}");
        }
    }

    #[test]
    fn shrunken_target_is_rejected() {
        let input = Frame::solid(64, 64, [0.0, 0.0, 0.0, 1.0]);
        let params = SrParams::default();
        assert!(upscale(&input, 32, 32, params, &CancelToken::new()).is_err());
    }
}
