//! 104Vision çekirdek tipleri: çerçeve gösterimi, hata modeli, iptal ve işlem hattı.
//!
//! Tasarım kuralı: tüm görüntü verisi f32 RGBA, 0.0..=1.0 aralığında ve görüntüleme uzayında
//! (sRGB kodlanmış) tutulur. Doğrusal çalışma gerektiren algoritmalar dönüşümü kendi içinde yapar.

pub mod color;
pub mod error;
pub mod geometry;
pub mod image;
pub mod pipeline;

pub use error::{Result, VisionError};
pub use geometry::{fit_within, Fit};
pub use image::{is_supported_image, load, save, ColorSpace, Frame, IMAGE_EXTENSIONS};
pub use pipeline::{CancelToken, Pipeline, Stage, StageTiming};
