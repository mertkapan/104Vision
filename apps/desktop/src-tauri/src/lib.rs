use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{imageops::FilterType, ImageFormat, RgbaImage};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use vision_core::{CancelToken, Frame};
use vision_sr::Method;

const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 20_000_000;
const MAX_PREVIEW_WIDTH: u32 = 1440;
const MAX_PREVIEW_HEIGHT: u32 = 1000;

#[derive(Default)]
struct AppState {
    active: Mutex<HashMap<String, CancelToken>>,
    processed: Mutex<HashMap<String, ProcessedEntry>>,
    gpu: tokio::sync::OnceCell<Arc<vision_gpu::GpuContext>>,
}

impl AppState {
    async fn gpu(&self) -> Option<Arc<vision_gpu::GpuContext>> {
        self.gpu
            .get_or_try_init(|| async {
                vision_gpu::GpuContext::create()
                    .await
                    .map(Arc::new)
                    .ok_or(())
            })
            .await
            .ok()
            .cloned()
    }
}

#[derive(Clone)]
struct ProcessedEntry {
    output: PathBuf,
    source: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SystemStatus {
    gpu: Option<vision_gpu::GpuInfo>,
    cpu_threads: usize,
    ffmpeg: Option<String>,
    ffprobe: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImageInfo {
    name: String,
    width: u32,
    height: u32,
    size_bytes: u64,
    preview_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoInfo {
    name: String,
    width: u32,
    height: u32,
    fps: f64,
    duration_secs: f64,
    codec: String,
    pixel_format: String,
    color_transfer: String,
    bit_depth: u8,
    is_hdr: bool,
    bitrate_kbps: u64,
    has_audio: bool,
    playback_path: Option<String>,
    preview_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessReport {
    id: String,
    preview_url: String,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    content_kind: String,
    algorithms: Vec<String>,
    backend: String,
    elapsed_ms: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoProcessReport {
    id: String,
    preview_url: String,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    content_kind: String,
    algorithms: Vec<String>,
    backend: String,
    frames: u64,
    output_frames: u64,
    interpolated_frames: u64,
    scene_cut_fallback_frames: u64,
    profile_transitions: u32,
    profile_adjustments: u32,
    frame_generation_enabled: bool,
    fps: f64,
    processing_fps: f64,
    output_path: String,
    elapsed_ms: f64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoProgress {
    request_id: String,
    phase: String,
    frames: u64,
    estimated_frames: u64,
    elapsed_secs: f64,
    processing_fps: f64,
    estimated_remaining_secs: f64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LivePreviewFrame {
    request_id: String,
    frame_index: u64,
    fps: f64,
    jpeg_base64: String,
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("medya")
        .to_string()
}

fn validate_file(path: &Path) -> Result<u64, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("Dosya açılamadı: {error}"))?;
    if !metadata.is_file() {
        return Err("Seçilen yol bir dosya değil.".into());
    }
    if metadata.len() > MAX_INPUT_BYTES {
        return Err("Dosya sınırı aşıyor (en fazla 256 MB).".into());
    }
    Ok(metadata.len())
}

fn validate_video_file(path: &Path) -> Result<(), String> {
    let metadata = fs::metadata(path).map_err(|error| format!("Video açılamadı: {error}"))?;
    if !metadata.is_file() {
        return Err("Seçilen yol bir dosya değil.".into());
    }
    if metadata.len() == 0 || metadata.len() > MAX_VIDEO_BYTES {
        return Err("Video boş veya 100 GB sınırını aşıyor.".into());
    }
    Ok(())
}

fn load_bounded(path: &Path) -> Result<Frame, String> {
    validate_file(path)?;
    let (width, height) = image::image_dimensions(path)
        .map_err(|error| format!("Görsel başlığı okunamadı: {error}"))?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| "Görsel boyutları geçersiz.".to_string())?;
    if pixels == 0 || pixels > MAX_IMAGE_PIXELS {
        return Err("Görsel en fazla 20 megapiksel olabilir.".into());
    }
    vision_core::load(path).map_err(|error| error.to_string())
}

fn frame_to_png_url(frame: &Frame, max_width: u32, max_height: u32) -> Result<String, String> {
    let bytes = frame.to_rgba8();
    let image = RgbaImage::from_raw(frame.width, frame.height, bytes)
        .ok_or_else(|| "Görsel belleği boyutlarla uyuşmuyor.".to_string())?;
    let scale = (max_width as f64 / frame.width as f64)
        .min(max_height as f64 / frame.height as f64)
        .min(1.0);
    let preview = if scale < 1.0 {
        image::imageops::resize(
            &image,
            ((frame.width as f64 * scale).round() as u32).max(1),
            ((frame.height as f64 * scale).round() as u32).max(1),
            FilterType::Lanczos3,
        )
    } else {
        image
    };
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(preview)
        .write_to(&mut encoded, ImageFormat::Png)
        .map_err(|error| format!("Önizleme kodlanamadı: {error}"))?;
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(encoded.into_inner())
    ))
}

fn safe_id(value: &str) -> String {
    let value: String = value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(64)
        .collect();
    if value.is_empty() {
        "islem".into()
    } else {
        value
    }
}

fn method_label(method: Method) -> &'static str {
    match method {
        Method::Bicubic => "Bicubic",
        Method::Lanczos3 => "Lanczos3",
        Method::EdgeAdaptive => "EdgeAdaptive",
    }
}

#[tauri::command]
async fn system_status(state: State<'_, AppState>) -> Result<SystemStatus, String> {
    let gpu = state.gpu().await.map(|context| context.info().clone());
    let tools = vision_media::tool_status();
    Ok(SystemStatus {
        gpu,
        cpu_threads: std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1),
        ffmpeg: tools.ffmpeg,
        ffprobe: tools.ffprobe,
    })
}

#[tauri::command]
async fn inspect_image(path: String) -> Result<ImageInfo, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_image_blocking(PathBuf::from(path)))
        .await
        .map_err(|error| format!("Görsel inceleme görevi tamamlanamadı: {error}"))?
}

fn inspect_image_blocking(path: PathBuf) -> Result<ImageInfo, String> {
    let size_bytes = validate_file(&path)?;
    let frame = load_bounded(&path)?;
    Ok(ImageInfo {
        name: file_name(&path),
        width: frame.width,
        height: frame.height,
        size_bytes,
        preview_url: frame_to_png_url(&frame, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT)?,
    })
}

#[tauri::command]
async fn inspect_video(path: String, app: AppHandle) -> Result<VideoInfo, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_video_blocking(PathBuf::from(path), app))
        .await
        .map_err(|error| format!("Video inceleme görevi tamamlanamadı: {error}"))?
}

#[tauri::command]
async fn stream_live_preview(
    request_id: String,
    path: String,
    start_secs: f64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<u64, String> {
    let key = safe_id(&request_id);
    let source = PathBuf::from(path);
    let token = CancelToken::new();
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key.clone(), token.clone());
    let worker_app = app.clone();
    let worker_token = token.clone();
    let worker_key = key.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        validate_video_file(&source)?;
        let info = vision_media::probe_cancellable(&source, &worker_token)
            .map_err(|error| error.to_string())?;
        if info.is_hdr {
            return Err("HDR canlı kare önizlemesi renk yönetimi olmadan açılamaz.".to_string());
        }
        let fps = if info.fps.is_finite() && info.fps >= 1.0 {
            info.fps.min(30.0)
        } else {
            24.0
        };
        vision_media::stream_live_preview_frames(
            &source,
            info.width,
            info.height,
            1280,
            720,
            fps,
            start_secs,
            &worker_token,
            |frame_index, jpeg| {
                worker_app
                    .emit(
                        "live-preview-frame",
                        LivePreviewFrame {
                            request_id: worker_key.clone(),
                            frame_index,
                            fps,
                            jpeg_base64: STANDARD.encode(jpeg),
                        },
                    )
                    .map_err(|error| {
                        vision_core::VisionError::Media(format!(
                            "canlı kare arayüze gönderilemedi: {error}"
                        ))
                    })
            },
        )
        .map_err(|error| error.to_string())
    })
    .await;
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&key);
    joined.map_err(|error| format!("Canlı kare önizlemesi tamamlanamadı: {error}"))?
}

#[tauri::command]
async fn prepare_browser_playback(
    request_id: String,
    path: String,
    format: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let key = safe_id(&request_id);
    let format = match format.as_str() {
        "h264" => vision_media::BrowserPlaybackFormat::H264Mp4,
        "vp9" => vision_media::BrowserPlaybackFormat::Vp9Webm,
        _ => return Err("Bilinmeyen oynatma uyumluluk biçimi.".into()),
    };
    let source = PathBuf::from(path);
    let output_dir = app
        .path()
        .app_cache_dir()
        .map_err(|error| format!("Önbellek klasörü açılamadı: {error}"))?
        .join("browser-playback");
    fs::create_dir_all(&output_dir)
        .map_err(|error| format!("Uyumluluk önizleme klasörü oluşturulamadı: {error}"))?;
    let output = output_dir.join(format!("{key}.{}", format.extension()));
    let token = CancelToken::new();
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key.clone(), token.clone());
    let worker_app = app.clone();
    let worker_token = token.clone();
    let worker_output = output.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        validate_video_file(&source)?;
        let info = vision_media::probe_cancellable(&source, &worker_token)
            .map_err(|error| error.to_string())?;
        if info.is_hdr {
            return Err(
                "HDR videolar için 8 bit H.264 önizlemesi oluşturulmadı; HDR kaynağı korundu."
                    .into(),
            );
        }
        vision_media::create_browser_playback_proxy(&source, &worker_output, format, &worker_token)
            .map_err(|error| error.to_string())?;
        let canonical = worker_output
            .canonicalize()
            .map_err(|error| format!("Uyumluluk kopyası yolu çözümlenemedi: {error}"))?;
        worker_app
            .asset_protocol_scope()
            .allow_file(&canonical)
            .map_err(|error| format!("Uyumluluk önizlemesine izin verilemedi: {error}"))?;
        Ok(canonical.to_string_lossy().into_owned())
    })
    .await;
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&key);
    let result =
        joined.map_err(|error| format!("Uyumluluk önizleme görevi tamamlanamadı: {error}"))?;
    if result.is_err() {
        let _ = fs::remove_file(&output);
    }
    result
}

fn inspect_video_blocking(path: PathBuf, app: AppHandle) -> Result<VideoInfo, String> {
    validate_video_file(&path)?;
    let info = vision_media::probe(&path).map_err(|error| error.to_string())?;
    let playback_path = if cfg!(target_os = "windows") {
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("Video yolu çözümlenemedi: {error}"))?;
        app.asset_protocol_scope()
            .allow_file(&canonical)
            .map_err(|error| format!("Video önizleme yetkisi verilemedi: {error}"))?;
        Some(canonical.to_string_lossy().into_owned())
    } else {
        None
    };
    let preview = vision_media::thumbnail(&path, 0.0, MAX_PREVIEW_WIDTH)
        .map_err(|error| error.to_string())?;
    Ok(VideoInfo {
        name: file_name(&path),
        width: info.width,
        height: info.height,
        fps: info.fps,
        duration_secs: info.duration_secs,
        codec: info.codec,
        pixel_format: info.pixel_format,
        color_transfer: info.color_transfer,
        bit_depth: info.bit_depth,
        is_hdr: info.is_hdr,
        bitrate_kbps: info.bitrate_kbps,
        has_audio: info.has_audio,
        playback_path,
        preview_url: frame_to_png_url(&preview, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT)?,
    })
}

#[tauri::command]
fn cancel_process(request_id: String, state: State<'_, AppState>) -> bool {
    let key = safe_id(&request_id);
    let active = state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(token) = active.get(&key) {
        token.cancel();
        true
    } else {
        false
    }
}

#[tauri::command]
async fn process_image(
    request_id: String,
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ProcessReport, String> {
    let key = safe_id(&request_id);
    let cache_dir = app
        .path()
        .app_cache_dir()
        .map_err(|error| format!("Önbellek klasörü açılamadı: {error}"))?
        .join("processed");
    let token = CancelToken::new();
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key.clone(), token.clone());
    let source = PathBuf::from(path);
    let gpu = state.gpu().await;
    let work_token = token.clone();
    let work_id = key.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        process_image_with_gpu(&source, &cache_dir, &work_id, &work_token, gpu)
    })
    .await;
    state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&key);

    let (report, entry) =
        joined.map_err(|error| format!("İşlem görevi tamamlanamadı: {error}"))??;
    state
        .processed
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(report.id.clone(), entry);
    Ok(report)
}

fn process_image_with_gpu(
    source: &Path,
    cache_dir: &Path,
    request_id: &str,
    cancel: &CancelToken,
    gpu: Option<Arc<vision_gpu::GpuContext>>,
) -> Result<(ProcessReport, ProcessedEntry), String> {
    let started = Instant::now();
    cancel.check().map_err(|error| error.to_string())?;
    let input = load_bounded(source)?;
    cancel.check().map_err(|error| error.to_string())?;

    let budget = vision_adaptive::HardwareBudget {
        vram_mb: gpu
            .as_ref()
            .map(|context| context.info().vram_mb)
            .unwrap_or(0),
        gpu: gpu.is_some(),
        fp16: gpu.as_ref().is_some_and(|context| context.info().fp16),
    };
    let (_stats, profile) = vision_adaptive::plan(std::slice::from_ref(&input), budget);
    let (_, target_height) =
        vision_engine::output_dimensions_for_height(input.width, input.height, 2160)
            .map_err(|error| error.to_string())?;
    cancel.check().map_err(|error| error.to_string())?;

    let (output, backend) = apply_profile(&input, &profile, gpu.as_deref(), cancel, target_height)?;
    let algorithms = profile_algorithms(&profile);

    fs::create_dir_all(cache_dir).map_err(|error| format!("Önbellek oluşturulamadı: {error}"))?;
    let id = format!("{}-{}", safe_id(request_id), started.elapsed().as_nanos());
    let output_path = cache_dir.join(format!("{id}.png"));
    vision_core::save(&output_path, &output, 95).map_err(|error| error.to_string())?;
    let preview_url = frame_to_png_url(&output, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT)?;
    let report = ProcessReport {
        id,
        preview_url,
        source_width: input.width,
        source_height: input.height,
        output_width: output.width,
        output_height: output.height,
        content_kind: profile.kind.label_tr().to_string(),
        algorithms,
        backend,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
    };
    let entry = ProcessedEntry {
        output: output_path,
        source: source
            .canonicalize()
            .unwrap_or_else(|_| source.to_path_buf()),
    };
    Ok((report, entry))
}

#[tauri::command]
async fn process_video(
    request_id: String,
    path: String,
    frame_generation: bool,
    target_height: Option<u32>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<VideoProcessReport, String> {
    let key = safe_id(&request_id);
    let cache_dir = app
        .path()
        .app_cache_dir()
        .map_err(|error| format!("Önbellek klasörü açılamadı: {error}"))?
        .join("processed");
    let token = CancelToken::new();
    state
        .active
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key.clone(), token.clone());
    let source = PathBuf::from(path);
    let gpu = state.gpu().await;
    let work_token = token.clone();
    let work_id = key.clone();
    let app_handle = app.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        process_video_with_gpu(
            &source,
            &cache_dir,
            &work_id,
            &work_token,
            gpu,
            frame_generation,
            target_height,
            app_handle,
        )
    })
    .await;
    state
        .active
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&key);
    let (report, entry) =
        joined.map_err(|error| format!("Video görevi tamamlanamadı: {error}"))??;
    state
        .processed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(report.id.clone(), entry);
    Ok(report)
}

fn process_video_with_gpu(
    source: &Path,
    cache_dir: &Path,
    request_id: &str,
    cancel: &CancelToken,
    gpu: Option<Arc<vision_gpu::GpuContext>>,
    frame_generation: bool,
    requested_target_height: Option<u32>,
    app: AppHandle,
) -> Result<(VideoProcessReport, ProcessedEntry), String> {
    let started = Instant::now();
    validate_video_file(source)?;
    cancel.check().map_err(|e| e.to_string())?;
    let info = vision_media::probe_cancellable(source, cancel).map_err(|e| e.to_string())?;
    if info.is_hdr {
        return Err("HDR video tespit edildi. Bu sürüm HDR renklerini güvenle koruyamadığı için işleme durduruldu.".into());
    }
    if u64::from(info.width) * u64::from(info.height) > MAX_IMAGE_PIXELS {
        return Err("Video kareleri en fazla 20 megapiksel olabilir.".into());
    }
    let preview =
        vision_media::thumbnail_with_info_cancellable(source, 0.0, info.width, &info, cancel)
            .map_err(|e| e.to_string())?;
    if preview.width != info.width || preview.height != info.height {
        return Err("Döndürülmüş video kareleri bu prototipte işlenemiyor.".into());
    }
    let analysis_frames = profile_sample_times(info.duration_secs)
        .into_iter()
        .map(|at| {
            vision_media::thumbnail_with_info_cancellable(source, at, 512, &info, cancel)
                .map_err(|error| error.to_string())
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    let budget = vision_adaptive::HardwareBudget {
        vram_mb: gpu.as_ref().map(|g| g.info().vram_mb).unwrap_or(0),
        gpu: gpu.is_some(),
        fp16: gpu.as_ref().is_some_and(|g| g.info().fp16),
    };
    // Use evenly spaced, bounded-size frames so one opening shot does not define a whole clip.
    let (_stats, profile) = vision_adaptive::plan(&analysis_frames, budget);
    let initial_profile = profile.clone();
    let profile_transition_frames = (info.fps * 0.5).round().max(1.0) as u32;
    let mut profile_tracker = vision_adaptive::ProfileTracker::with_transition_frames(
        profile,
        3,
        profile_transition_frames,
    );
    let profile_sample_interval = info.fps.round().max(1.0) as u64;
    let mut applied_kinds = vec![initial_profile.kind.label_tr().to_string()];
    let mut applied_algorithms = profile_algorithms(&initial_profile);
    if requested_target_height.is_some_and(|height| ![1080, 1440, 2160].contains(&height)) {
        return Err("Video çıktı hedefi desteklenmiyor.".into());
    }
    let desired_height = requested_target_height.unwrap_or(profile_tracker.profile().target_height);
    let (output_width, output_height) =
        vision_engine::output_dimensions_for_height(info.width, info.height, desired_height)
            .map_err(|error| error.to_string())?;
    fs::create_dir_all(cache_dir).map_err(|e| format!("Önbellek oluşturulamadı: {e}"))?;
    let id = format!("{}-{}", safe_id(request_id), started.elapsed().as_nanos());
    let output = cache_dir.join(format!("{id}.mkv"));
    let output_path = output.to_string_lossy().into_owned();
    let estimated_frames = (info.duration_secs * info.fps).ceil().max(1.0) as u64;
    let mut first_output = None;
    let mut first_backend = None;
    let gpu_ref = gpu.as_deref();
    let _ = app.emit(
        "video-progress",
        VideoProgress {
            request_id: request_id.to_string(),
            phase: "timestamps".into(),
            frames: 0,
            estimated_frames,
            elapsed_secs: 0.0,
            processing_fps: 0.0,
            estimated_remaining_secs: 0.0,
        },
    );
    let stats = vision_media::process_video_frames_with_interpolation(
        source,
        &output,
        info.width,
        info.height,
        output_width,
        output_height,
        info.fps,
        frame_generation,
        cancel,
        |frame, index| {
            let update = if index % profile_sample_interval == 0 {
                profile_tracker.observe(frame, budget)
            } else {
                vision_adaptive::ProfileUpdate::None
            };
            if update != vision_adaptive::ProfileUpdate::None {
                let active_profile = profile_tracker.target_profile();
                if update == vision_adaptive::ProfileUpdate::SceneTransition {
                    applied_kinds.push(active_profile.kind.label_tr().to_string());
                }
                for algorithm in profile_algorithms(active_profile) {
                    if !applied_algorithms.contains(&algorithm) {
                        applied_algorithms.push(algorithm);
                    }
                }
            }
            profile_tracker.advance();
            let (processed, backend) = apply_profile(
                frame,
                profile_tracker.profile(),
                gpu_ref,
                cancel,
                output_height,
            )
            .map_err(vision_core::VisionError::Media)?;
            if first_output.is_none() {
                first_backend = Some(backend);
                first_output = Some(processed.clone());
            }
            Ok(processed)
        },
        |frames, elapsed_secs, processing_fps| {
            let _ = app.emit(
                "video-progress",
                VideoProgress {
                    request_id: request_id.to_string(),
                    phase: "processing".into(),
                    frames,
                    estimated_frames,
                    elapsed_secs,
                    processing_fps,
                    estimated_remaining_secs: estimated_frames.saturating_sub(frames) as f64
                        / processing_fps.max(0.001),
                },
            );
        },
    )
    .map_err(|e| e.to_string())?;
    let first_output = first_output.ok_or_else(|| "Video kare içermiyor.".to_string())?;
    let sr_backend = first_backend.ok_or_else(|| "Video profili oluşturulamadı.".to_string())?;
    let mut algorithms = applied_algorithms;
    if frame_generation {
        algorithms.push("CPU ara kare üretimi · deneysel".into());
    }
    let report = VideoProcessReport {
        id,
        preview_url: frame_to_png_url(&first_output, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT)?,
        source_width: info.width,
        source_height: info.height,
        output_width: stats.width,
        output_height: stats.height,
        content_kind: applied_kinds.join(" → "),
        algorithms,
        backend: sr_backend,
        frames: stats.frames,
        output_frames: stats.output_frames,
        interpolated_frames: stats.interpolated_frames,
        scene_cut_fallback_frames: stats.scene_cut_fallback_frames,
        profile_transitions: profile_tracker.transitions(),
        profile_adjustments: profile_tracker.adjustments(),
        frame_generation_enabled: frame_generation,
        fps: stats.output_fps,
        processing_fps: stats.processing_fps,
        output_path,
        elapsed_ms: stats.elapsed_secs * 1000.0,
    };
    let entry = ProcessedEntry {
        output,
        source: source
            .canonicalize()
            .unwrap_or_else(|_| source.to_path_buf()),
    };
    Ok((report, entry))
}

fn apply_profile(
    input: &Frame,
    profile: &vision_adaptive::Profile,
    gpu: Option<&vision_gpu::GpuContext>,
    cancel: &CancelToken,
    target_height: u32,
) -> Result<(Frame, String), String> {
    let processed =
        vision_engine::process_frame_at_height(input, profile, gpu, cancel, target_height)
            .map_err(|error| error.to_string())?;
    let backend = profile_backend(profile, processed.sr_backend.label().into());
    Ok((processed.frame, backend))
}

fn profile_sample_times(duration_secs: f64) -> Vec<f64> {
    const SAMPLES: usize = 5;
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return vec![0.0];
    }
    (0..SAMPLES)
        .map(|index| duration_secs * (index as f64 + 0.5) / SAMPLES as f64)
        .collect()
}

fn profile_algorithms(profile: &vision_adaptive::Profile) -> Vec<String> {
    let mut algorithms = Vec::new();
    if profile.nr_strength > 0.001 {
        algorithms.push("NR".to_string());
    }
    algorithms.push(method_label(profile.sr()).to_string());
    if profile.dr_amount > 0.001 {
        algorithms.push("DR".to_string());
    }
    if profile.saturation_boost > 0.001 {
        algorithms.push(format!(
            "gamut-bounded saturation +{:.0}%",
            profile.saturation_boost * 100.0
        ));
    }
    algorithms
}

fn profile_backend(profile: &vision_adaptive::Profile, sr_backend: String) -> String {
    let nr_applied = profile.nr_strength > 0.001;
    let dr_applied = profile.dr_amount > 0.001;
    match (nr_applied, dr_applied) {
        (true, true) => format!("{sr_backend} + CPU NR/DR"),
        (true, false) => format!("{sr_backend} + CPU NR"),
        (false, true) => format!("{sr_backend} + CPU DR"),
        (false, false) => sr_backend,
    }
}

fn normalized_destination(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        return path
            .canonicalize()
            .map_err(|error| format!("Hedef dosya yolu çözümlenemedi: {error}"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| "Dışa aktarma klasörü bulunamadı.".to_string())?
        .canonicalize()
        .map_err(|error| format!("Dışa aktarma klasörü açılamadı: {error}"))?;
    let name = path
        .file_name()
        .ok_or_else(|| "Dışa aktarma dosya adı geçersiz.".to_string())?;
    Ok(parent.join(name))
}

#[tauri::command]
async fn export_image(
    result_id: String,
    destination: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let id = safe_id(&result_id);
    let entry = state
        .processed
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&id)
        .map(|entry| ProcessedEntry {
            output: entry.output.clone(),
            source: entry.source.clone(),
        })
        .ok_or_else(|| "Dışa aktarılacak sonuç bulunamadı; görseli yeniden işleyin.".to_string())?;
    let destination = PathBuf::from(destination);
    tauri::async_runtime::spawn_blocking(move || export_processed(entry, destination))
        .await
        .map_err(|error| format!("Dışa aktarma görevi tamamlanamadı: {error}"))?
}

#[tauri::command]
async fn export_video(
    result_id: String,
    destination: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let id = safe_id(&result_id);
    let entry = state
        .processed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .map(|entry| ProcessedEntry {
            output: entry.output.clone(),
            source: entry.source.clone(),
        })
        .ok_or_else(|| "Dışa aktarılacak video bulunamadı; videoyu yeniden işleyin.".to_string())?;
    let destination = PathBuf::from(destination);
    tauri::async_runtime::spawn_blocking(move || {
        if destination
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            != Some("mkv".into())
        {
            return Err("Bu sürüm video için yalnızca MKV dışa aktarır.".into());
        }
        if normalized_destination(&destination)? == entry.source {
            return Err("Kaynak dosyanın üzerine yazılamaz.".into());
        }
        fs::copy(&entry.output, &destination)
            .map(|_| ())
            .map_err(|e| format!("Video dışa aktarma başarısız: {e}"))
    })
    .await
    .map_err(|error| format!("Dışa aktarma görevi tamamlanamadı: {error}"))?
}

fn export_processed(entry: ProcessedEntry, destination: PathBuf) -> Result<(), String> {
    if destination
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        != Some("png".into())
    {
        return Err("Bu sürüm yalnızca PNG dışa aktarır.".into());
    }
    if normalized_destination(&destination)? == entry.source {
        return Err("Kaynak dosyanın üzerine yazılamaz.".into());
    }
    fs::copy(&entry.output, &destination)
        .map(|_| ())
        .map_err(|error| format!("Dışa aktarma başarısız: {error}"))
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            if let Ok(cache_dir) = app.path().app_cache_dir() {
                for directory in ["processed", "browser-playback"] {
                    if let Ok(entries) = fs::read_dir(cache_dir.join(directory)) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            if path.is_file()
                                && matches!(
                                    path.extension().and_then(|ext| ext.to_str()),
                                    Some("png" | "mkv" | "mp4" | "webm")
                                )
                            {
                                let _ = fs::remove_file(path);
                            }
                        }
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            system_status,
            inspect_image,
            inspect_video,
            stream_live_preview,
            prepare_browser_playback,
            process_image,
            process_video,
            cancel_process,
            export_image,
            export_video
        ])
        .run(tauri::generate_context!())
        .expect("104Vision masaüstü uygulaması başlatılamadı");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("104vision-test-{}-{}", std::process::id(), nonce));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn video_profile_samples_are_evenly_spaced_and_before_eof() {
        let times = profile_sample_times(10.0);
        assert_eq!(times, vec![1.0, 3.0, 5.0, 7.0, 9.0]);
        assert!(times.iter().all(|time| *time >= 0.0 && *time < 10.0));
        assert_eq!(profile_sample_times(f64::NAN), vec![0.0]);
        assert_eq!(profile_sample_times(0.0), vec![0.0]);
    }

    #[test]
    fn image_processing_and_png_export_preserve_source() {
        let root = test_dir();
        let source = root.join("kaynak.png");
        let original_logo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../logo.png");
        let logo_bytes = fs::read(&original_logo).unwrap();
        let logo = image::open(&original_logo).unwrap().to_rgba8();
        let reduced = image::imageops::resize(&logo, 640, 640, FilterType::Lanczos3);
        reduced.save(&source).unwrap();
        let source_bytes = fs::read(&source).unwrap();
        let cache = root.join("cache");

        let gpu = pollster::block_on(vision_gpu::GpuContext::create()).map(Arc::new);
        let (report, entry) =
            process_image_with_gpu(&source, &cache, "engine-test", &CancelToken::new(), gpu)
                .unwrap();

        assert!(report.output_width > report.source_width);
        assert!(report.output_height > report.source_height);
        assert!(!report.algorithms.is_empty());
        assert!(entry.output.is_file());
        assert_eq!(
            image::image_dimensions(&entry.output).unwrap(),
            (report.output_width, report.output_height)
        );

        let destination = root.join("sonuc.png");
        export_processed(entry.clone(), destination.clone()).unwrap();
        assert_eq!(
            fs::read(&destination).unwrap(),
            fs::read(&entry.output).unwrap()
        );
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
        assert_eq!(fs::read(&original_logo).unwrap(), logo_bytes);
        assert!(export_processed(entry, source.clone()).is_err());
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
        assert!(report.algorithms.iter().any(|algorithm| {
            matches!(algorithm.as_str(), "Bicubic" | "Lanczos3" | "EdgeAdaptive")
        }));
        eprintln!(
            "photo pipeline: {:.1} ms, {}x{} -> {}x{}, {}, {}",
            report.elapsed_ms,
            report.source_width,
            report.source_height,
            report.output_width,
            report.output_height,
            report.algorithms.join(" + "),
            report.backend
        );

        fs::remove_dir_all(root).unwrap();
    }
}
