use std::path::PathBuf;

/// 104Vision'ın tek hata tipi. Kullanıcıya gösterilecek metinler Türkçedir.
#[derive(Debug, thiserror::Error)]
pub enum VisionError {
    #[error("dosya bulunamadı: {0}")]
    NotFound(PathBuf),

    #[error("desteklenmeyen biçim: {0}")]
    Unsupported(String),

    #[error("geçersiz veri: {0}")]
    Invalid(String),

    #[error("görüntü çözülemedi: {0}")]
    Decode(String),

    #[error("görüntü yazılamadı: {0}")]
    Encode(String),

    #[error("medya hatası: {0}")]
    Media(String),

    #[error("işlem iptal edildi")]
    Cancelled,

    #[error("GPU kullanılamıyor: {0}")]
    GpuUnavailable(String),

    #[error("GPU hatası: {0}")]
    Gpu(String),

    #[error("girdi sınırı aşıldı: {0}")]
    Limit(String),

    #[error("g/ç hatası: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, VisionError>;
