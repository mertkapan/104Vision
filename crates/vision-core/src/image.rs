use std::path::Path;

use crate::{Result, VisionError};

/// Görüntünün hangi renk uzayında yorumlanacağı.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Srgb,
    Linear,
}

/// Bir görüntü çerçevesi: f32 RGBA, 0.0..=1.0, satır-major, alfa düz.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<f32>,
}

impl Frame {
    /// Boş bir çerçeve ayırır. Boyutlar 1..=32768 aralığında olmalıdır.
    pub fn new(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(VisionError::Invalid("görüntü boyutu sıfır olamaz".into()));
        }
        if width > 32768 || height > 32768 {
            return Err(VisionError::Limit(
                "görüntü boyutu 32768 sınırını aşıyor".into(),
            ));
        }
        let count = (width as usize)
            .checked_mul(height as usize)
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| VisionError::Limit("görüntü bellek boyutu taştı".into()))?;
        Ok(Self {
            width,
            height,
            pixels: vec![0.0; count],
        })
    }

    pub fn solid(width: u32, height: u32, rgba: [f32; 4]) -> Self {
        let mut frame = Self::new(width, height).expect("geçerli boyut");
        for px in frame.pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&rgba);
        }
        frame
    }

    pub fn from_rgba8(width: u32, height: u32, bytes: &[u8]) -> Result<Self> {
        let expected = width as usize * height as usize * 4;
        if bytes.len() != expected {
            return Err(VisionError::Invalid(format!(
                "RGBA8 veri boyutu uyuşmuyor: beklenen {expected}, gelen {}",
                bytes.len()
            )));
        }
        let mut frame = Self::new(width, height)?;
        for (dst, src) in frame.pixels.iter_mut().zip(bytes.iter()) {
            *dst = *src as f32 / 255.0;
        }
        Ok(frame)
    }

    pub fn to_rgba8(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect()
    }

    #[inline]
    pub fn idx(&self, x: u32, y: u32) -> usize {
        ((y as usize) * (self.width as usize) + (x as usize)) * 4
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [f32; 4] {
        let i = self.idx(x, y);
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    #[inline]
    pub fn set(&mut self, x: u32, y: u32, v: [f32; 4]) {
        let i = self.idx(x, y);
        self.pixels[i..i + 4].copy_from_slice(&v);
    }

    /// BT.709 katsayılarıyla parlaklık (0.0..=1.0).
    #[inline]
    pub fn luma(&self, x: u32, y: u32) -> f32 {
        let p = self.get(x, y);
        0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
    }

    /// Kenarlara kırpılmış (clamp) en yakın örnek.
    #[inline]
    pub fn sample_clamped(&self, x: i64, y: i64) -> [f32; 4] {
        let x = x.clamp(0, self.width as i64 - 1) as u32;
        let y = y.clamp(0, self.height as i64 - 1) as u32;
        self.get(x, y)
    }

    pub fn pixel_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }
}

/// Desteklenen görsel uzantıları.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"];

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Görseli çözer.
pub fn load(path: &Path) -> Result<Frame> {
    if !path.is_file() {
        return Err(VisionError::NotFound(path.to_path_buf()));
    }
    if !is_supported_image(path) {
        return Err(VisionError::Unsupported(format!(
            "görsel uzantısı desteklenmiyor: {}",
            path.display()
        )));
    }
    let decoded = image::open(path).map_err(|e| VisionError::Decode(e.to_string()))?;
    let rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    Frame::from_rgba8(w, h, rgba.as_raw())
}

/// Görseli yazar. JPEG için kalite, diğer biçimler kayıpsızdır.
pub fn save(path: &Path, frame: &Frame, quality: u8) -> Result<()> {
    let bytes = frame.to_rgba8();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "jpg" || ext == "jpeg" {
        let file = std::fs::File::create(path)?;
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(file, quality.clamp(1, 100));
        encoder
            .encode(
                &bytes,
                frame.width,
                frame.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| VisionError::Encode(e.to_string()))?;
        return Ok(());
    }

    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, bytes)
        .ok_or_else(|| VisionError::Encode("görüntü boyutu veriyle uyuşmuyor".into()))?;
    buffer
        .save(path)
        .map_err(|e| VisionError::Encode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_roundtrip_is_exact() {
        let bytes: Vec<u8> = (0..=255u8).cycle().take(100).collect();
        let frame = Frame::from_rgba8(5, 5, &bytes).unwrap();
        assert_eq!(frame.to_rgba8(), bytes);
    }

    #[test]
    fn rejects_wrong_buffer_size() {
        assert!(Frame::from_rgba8(4, 4, &[0u8; 8]).is_err());
    }

    #[test]
    fn solid_fills_every_pixel() {
        let frame = Frame::solid(3, 2, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(frame.pixel_count(), 6);
        assert_eq!(frame.get(2, 1), [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn clamped_sampling_stays_inside() {
        let frame = Frame::solid(4, 4, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(frame.sample_clamped(-5, 99)[0], 1.0);
    }
}
