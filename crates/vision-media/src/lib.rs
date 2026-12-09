//! 104Vision Media — FFmpeg/FFprobe köprüsü.
//!
//! Kurallar:
//! - Hiçbir zaman kabuk (shell) kullanılmaz; tüm argümanlar `Command::arg` ile verilir.
//! - Araçlar yoksa özellik "kullanılamıyor" olarak raporlanır; sahte sonuç üretilmez.
//! - Medya işleme v1'de deneyseldir (bkz. ROADMAP.md).

use std::{
    fs::OpenOptions,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::mpsc::{self, SyncSender},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_VIDEO_TIMESTAMP_FRAMES: usize = 500_000;
const MAX_VIDEO_TIMESTAMP_BYTES: usize = 24 * 1024 * 1024;
const TIMESTAMP_TIME_BASE: i64 = 1_000_000;
const MAX_LIVE_PREVIEW_FRAME_BYTES: usize = 32 * 1024 * 1024;

struct TimestampFilterScript(PathBuf);

impl Drop for TimestampFilterScript {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn probe_video_timestamps(input: &Path, cancel: &CancelToken) -> Result<Vec<i64>> {
    const MAX_PROBE_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_frames",
            "-show_entries",
            "frame=best_effort_timestamp_time",
            "-of",
            "json",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            VisionError::Media(format!("ffprobe kare zamanları okunamadı: {error}"))
        })?;
    let (status, stdout, stderr) =
        wait_child_cancellable(&mut child, cancel, MAX_PROBE_OUTPUT_BYTES, "ffprobe")?;
    if !status.success() {
        return Err(VisionError::Media(format!(
            "ffprobe kare zamanları başarısız: {stderr}"
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&stdout).map_err(|error| {
        VisionError::Media(format!("ffprobe zamanları ayrıştırılamadı: {error}"))
    })?;
    let frames = json
        .get("frames")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| VisionError::Media("ffprobe kare zamanlarını vermedi".into()))?;
    if frames.len() > MAX_VIDEO_TIMESTAMP_FRAMES {
        return Err(VisionError::Media(format!(
            "video kare zaman damgası sınırını aşıyor ({MAX_VIDEO_TIMESTAMP_FRAMES}); dosyayı daha kısa bölümlere ayır"
        )));
    }
    let mut timestamps = Vec::with_capacity(frames.len());
    for frame in frames {
        let Some(text) = frame
            .get("best_effort_timestamp_time")
            .and_then(serde_json::Value::as_str)
        else {
            return Err(VisionError::Media(
                "ffprobe bir video karesinin sunum zamanını vermedi".into(),
            ));
        };
        let seconds = text.parse::<f64>().map_err(|_| {
            VisionError::Media(format!("ffprobe geçersiz kare zamanı döndürdü: {text}"))
        })?;
        let timestamp = (seconds * TIMESTAMP_TIME_BASE as f64).round();
        if !timestamp.is_finite() || timestamp < i64::MIN as f64 || timestamp > i64::MAX as f64 {
            return Err(VisionError::Media("video kare zamanı sınır dışında".into()));
        }
        timestamps.push(timestamp as i64);
    }
    if timestamps.is_empty() {
        return Err(VisionError::Media(
            "videoda zaman damgalı kare bulunamadı".into(),
        ));
    }
    if timestamps.windows(2).any(|pair| pair[1] <= pair[0]) {
        return Err(VisionError::Media(
            "video kare zamanları artan sırada değil; bu akış güvenle yeniden kodlanamıyor".into(),
        ));
    }
    Ok(timestamps)
}

fn timestamps_are_constant_rate(timestamps: &[i64], fps: f64) -> bool {
    if timestamps.len() < 2 || !fps.is_finite() || fps <= 0.0 {
        return false;
    }
    let expected = TIMESTAMP_TIME_BASE as f64 / fps;
    timestamps
        .windows(2)
        .all(|pair| ((pair[1] - pair[0]) as f64 - expected).abs() <= 2_000.0)
}

fn append_pts_expression(timestamps: &[i64], start: usize, out: &mut String) {
    if timestamps.len() == 1 {
        out.push_str(&timestamps[0].to_string());
        return;
    }
    let middle = timestamps.len() / 2;
    out.push_str("if(lt(N,");
    out.push_str(&(start + middle).to_string());
    out.push_str("),");
    append_pts_expression(&timestamps[..middle], start, out);
    out.push(',');
    append_pts_expression(&timestamps[middle..], start + middle, out);
    out.push(')');
}

fn create_timestamp_filter_script(
    output: &Path,
    timestamps: &[i64],
) -> Result<TimestampFilterScript> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let parent = output
        .parent()
        .ok_or_else(|| VisionError::Invalid("çıktı klasörü yok".into()))?;
    let path = loop {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".104vision-pts-{}-{id}.ffgraph",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                let mut expression = String::new();
                append_pts_expression(timestamps, 0, &mut expression);
                if expression.len() > MAX_VIDEO_TIMESTAMP_BYTES {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(VisionError::Media(
                        "video zaman damgası grafiği güvenli boyut sınırını aşıyor".into(),
                    ));
                }
                if let Err(error) = write!(
                    file,
                    "[0:v:0]settb=expr=1/{TIMESTAMP_TIME_BASE},setpts='{expression}'[timed_video]"
                ) {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(VisionError::Media(format!(
                        "video zaman grafiği yazılamadı: {error}"
                    )));
                }
                break candidate;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(VisionError::Media(format!(
                    "video zaman grafiği oluşturulamadı: {error}"
                )))
            }
        }
    };
    Ok(TimestampFilterScript(path))
}

use vision_core::{CancelToken, Frame, Result, VisionError};

/// Yerel FFmpeg araçlarının gerçek durumu.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ToolStatus {
    pub ffmpeg: Option<String>,
    pub ffprobe: Option<String>,
}

fn binary_version(bin: &str) -> Option<String> {
    let output = Command::new(bin).arg("-version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().next().map(|line| line.trim().to_string())
}

/// `ffmpeg` ve `ffprobe` PATH üzerinde var mı, sürümleri nedir?
pub fn tool_status() -> ToolStatus {
    static STATUS: OnceLock<Mutex<ToolStatus>> = OnceLock::new();
    let status = STATUS.get_or_init(|| Mutex::new(ToolStatus::default()));
    let mut status = status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if status.ffmpeg.is_none() {
        status.ffmpeg = binary_version("ffmpeg");
    }
    if status.ffprobe.is_none() {
        status.ffprobe = binary_version("ffprobe");
    }
    status.clone()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserPlaybackFormat {
    H264Mp4,
    Vp9Webm,
}

impl BrowserPlaybackFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::H264Mp4 => "mp4",
            Self::Vp9Webm => "webm",
        }
    }
}

/// Re-encode an SDR source into a common browser format when its original codec cannot play.
/// The source is read only. This compatibility copy is for playback, not enhanced export.
pub fn create_browser_playback_proxy(
    input: &Path,
    output: &Path,
    format: BrowserPlaybackFormat,
    cancel: &CancelToken,
) -> Result<()> {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(input)
        .args(["-map", "0:v:0", "-map", "0:a?"]);
    match format {
        BrowserPlaybackFormat::H264Mp4 => {
            command.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "160k",
                "-movflags",
                "+faststart",
            ]);
        }
        BrowserPlaybackFormat::Vp9Webm => {
            command.args([
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "realtime",
                "-cpu-used",
                "8",
                "-crf",
                "34",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "libopus",
                "-b:a",
                "128k",
            ]);
        }
    }
    let mut child = command
        .args(["-fps_mode", "passthrough"])
        .arg(output)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            VisionError::Media(format!(
                "WebView uyumluluk önizlemesi için FFmpeg başlatılamadı: {error}"
            ))
        })?;
    let result = wait_child_cancellable(&mut child, cancel, 1024, "ffmpeg");
    let (status, _, stderr) = match result {
        Ok(result) => result,
        Err(error) => {
            let _ = std::fs::remove_file(output);
            return Err(error);
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(output);
        return Err(VisionError::Media(format!(
            "WebView uyumluluk kopyası oluşturulamadı: {}",
            if stderr.is_empty() {
                format!("FFmpeg çıkış kodu {:?}", status.code())
            } else {
                stderr
            }
        )));
    }
    if std::fs::metadata(output)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
        == 0
    {
        let _ = std::fs::remove_file(output);
        return Err(VisionError::Media(
            "FFmpeg boş bir WebView uyumluluk kopyası üretti.".into(),
        ));
    }
    Ok(())
}

/// Decode a bounded, real-time sequence of JPEG preview frames from a local SDR video.
/// Frames are delivered one at a time; the caller controls backpressure and cancellation.
pub fn stream_live_preview_frames(
    input: &Path,
    input_width: u32,
    input_height: u32,
    max_width: u32,
    max_height: u32,
    fps: f64,
    start_secs: f64,
    cancel: &CancelToken,
    mut on_frame: impl FnMut(u64, Vec<u8>) -> Result<()>,
) -> Result<u64> {
    cancel.check()?;
    if input_width == 0 || input_height == 0 || max_width < 2 || max_height < 2 {
        return Err(VisionError::Media(
            "canlı önizleme kare boyutları geçersiz".into(),
        ));
    }
    if !fps.is_finite() || !(1.0..=30.0).contains(&fps) {
        return Err(VisionError::Media(
            "canlı önizleme kare hızı 1–30 FPS aralığında olmalı".into(),
        ));
    }
    if !start_secs.is_finite() || start_secs < 0.0 {
        return Err(VisionError::Media("başlangıç zamanı geçersiz".into()));
    }
    let scale = (max_width as f64 / input_width as f64)
        .min(max_height as f64 / input_height as f64)
        .min(1.0);
    let out_width = ((input_width as f64 * scale).floor() as u32).max(2) & !1;
    let out_height = ((input_height as f64 * scale).floor() as u32).max(2) & !1;
    let filter = format!(
        "scale={out_width}:{out_height}:force_original_aspect_ratio=decrease:force_divisible_by=2,fps={fps:.3}"
    );
    let seek = format!("{start_secs:.3}");
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-threads",
            "2",
            "-re",
            "-ss",
            &seek,
            "-i",
        ])
        .arg(input)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            &filter,
            "-fps_mode",
            "passthrough",
            "-f",
            "image2pipe",
            "-c:v",
            "mjpeg",
            "-q:v",
            "3",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Keep the local preview decoder from opening a console window beside the GUI.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|error| {
        VisionError::Media(format!(
            "FFmpeg canlı kare önizlemesi başlatılamadı: {error}"
        ))
    })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| VisionError::Media("FFmpeg canlı kare akışı açılamadı".into()))?;
    let (sender, receiver) = mpsc::sync_channel::<std::result::Result<Vec<u8>, String>>(2);
    let reader = thread::spawn(move || read_live_preview_jpegs(stdout, sender));
    let mut frames = 0u64;
    let mut exit_status = None;
    let mut stream_error = None;

    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(VisionError::Cancelled);
        }
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(jpeg)) => {
                frames += 1;
                if let Err(error) = on_frame(frames, jpeg) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(error);
                }
            }
            Ok(Err(error)) => {
                stream_error = Some(error);
                let _ = child.kill();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if exit_status.is_none() {
            match child.try_wait() {
                Ok(status) => exit_status = status,
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(VisionError::Media(format!(
                        "FFmpeg canlı önizleme durumu okunamadı: {error}"
                    )));
                }
            }
        }
    }

    let reader_result = reader.join().map_err(|_| {
        VisionError::Media("FFmpeg canlı kare okuyucusu beklenmedik biçimde durdu".into())
    })?;
    if let Some(error) = stream_error {
        return Err(VisionError::Media(error));
    }
    reader_result.map_err(VisionError::Media)?;
    let status = match exit_status {
        Some(status) => status,
        None => child.wait().map_err(|error| {
            VisionError::Media(format!("FFmpeg canlı önizlemesi tamamlanamadı: {error}"))
        })?,
    };
    if !status.success() {
        return Err(VisionError::Media(format!(
            "FFmpeg canlı önizlemesi çıkış kodu {:?} ile durdu",
            status.code()
        )));
    }
    if frames == 0 {
        return Err(VisionError::Media(
            "FFmpeg canlı önizlemede kare üretmedi".into(),
        ));
    }
    Ok(frames)
}

fn read_live_preview_jpegs(
    mut stdout: ChildStdout,
    sender: SyncSender<std::result::Result<Vec<u8>, String>>,
) -> std::result::Result<(), String> {
    let mut input = [0u8; 64 * 1024];
    let mut pending = Vec::new();
    loop {
        let count = stdout
            .read(&mut input)
            .map_err(|error| format!("FFmpeg canlı kareleri okunamadı: {error}"))?;
        if count == 0 {
            break;
        }
        pending.extend_from_slice(&input[..count]);
        loop {
            let Some(start) = pending.windows(2).position(|pair| pair == [0xff, 0xd8]) else {
                if pending.len() > 1 {
                    let last = *pending.last().unwrap_or(&0);
                    pending.clear();
                    if last == 0xff {
                        pending.push(last);
                    }
                }
                break;
            };
            if start > 0 {
                pending.drain(..start);
            }
            let end = pending
                .get(2..)
                .and_then(|data| data.windows(2).position(|pair| pair == [0xff, 0xd9]))
                .map(|offset| offset + 4);
            if let Some(end) = end {
                let jpeg: Vec<u8> = pending.drain(..end).collect();
                if sender.send(Ok(jpeg)).is_err() {
                    return Ok(());
                }
            } else {
                if pending.len() > MAX_LIVE_PREVIEW_FRAME_BYTES {
                    let error = format!(
                        "canlı önizleme JPEG karesi {} MiB sınırını aştı",
                        MAX_LIVE_PREVIEW_FRAME_BYTES / (1024 * 1024)
                    );
                    let _ = sender.send(Err(error.clone()));
                    return Err(error);
                }
                break;
            }
        }
    }
    if pending.len() > 1 {
        return Err("FFmpeg canlı önizlemesi eksik JPEG kare döndürdü".into());
    }
    Ok(())
}

/// ffprobe ile okunan video bilgileri.
#[derive(Clone, Debug, serde::Serialize)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_secs: f64,
    pub codec: String,
    pub pixel_format: String,
    pub color_transfer: String,
    pub bit_depth: u8,
    pub is_hdr: bool,
    pub bitrate_kbps: u64,
    pub has_audio: bool,
}

/// Streaming CFR transcode summary. Source audio/subtitle streams are remuxed when supported.
#[derive(Clone, Debug)]
pub struct VideoProcessStats {
    /// Source frames decoded and transformed.
    pub frames: u64,
    /// Encoded frames, including inserted interpolation and final frame hold.
    pub output_frames: u64,
    /// Intermediate frames produced by motion-compensated interpolation.
    pub interpolated_frames: u64,
    /// Intermediate intervals where a likely scene cut used the nearest source frame.
    pub scene_cut_fallback_frames: u64,
    pub width: u32,
    pub height: u32,
    pub output_fps: f64,
    pub elapsed_secs: f64,
    pub processing_fps: f64,
}

fn drain_stderr(mut stderr: ChildStderr) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if kept.len() < 64 * 1024 {
                        let keep = n.min(64 * 1024 - kept.len());
                        kept.extend_from_slice(&chunk[..keep]);
                    }
                }
            }
        }
        String::from_utf8_lossy(&kept).trim().to_string()
    })
}

fn wait_stderr(reader: JoinHandle<String>) -> String {
    reader
        .join()
        .unwrap_or_else(|_| "ffmpeg hata çıktısı okunamadı".into())
}

fn probe_failure_message(status_code: Option<i32>, stderr: &[u8]) -> String {
    let detail = String::from_utf8_lossy(stderr);
    let detail = detail.trim();
    if detail.is_empty() {
        format!(
            "ffprobe başarısız oldu (çıkış kodu: {}). Araç ayrıntı vermedi.",
            status_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "bilinmiyor".into())
        )
    } else {
        format!("ffprobe hatası: {detail}")
    }
}

fn ffmpeg_failure_message(status_code: Option<i32>, stderr: &str) -> String {
    let detail = stderr.trim();
    if detail.is_empty() {
        format!(
            "ffmpeg başarısız oldu (çıkış kodu: {}). Araç ayrıntı vermedi.",
            status_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "bilinmiyor".into())
        )
    } else {
        format!("ffmpeg hatası: {detail}")
    }
}

fn kill_and_wait(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_child_cancellable(
    child: &mut Child,
    cancel: &CancelToken,
    stdout_limit: usize,
    tool: &str,
) -> Result<(ExitStatus, Vec<u8>, String)> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| VisionError::Media(format!("{tool} stdout bağlantısı açılamadı")))?;
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::with_capacity(stdout_limit.min(16 * 1024 * 1024));
        stdout
            .take(stdout_limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| VisionError::Media(format!("{tool} stderr bağlantısı açılamadı")))?;
    let stderr_reader = drain_stderr(stderr);

    let status = loop {
        if cancel.is_cancelled() {
            kill_and_wait(child);
            let _ = stdout_reader.join();
            let _ = wait_stderr(stderr_reader);
            return Err(VisionError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(std::time::Duration::from_millis(10)),
            Err(error) => {
                kill_and_wait(child);
                let _ = stdout_reader.join();
                let _ = wait_stderr(stderr_reader);
                return Err(VisionError::Media(format!(
                    "{tool} durumu okunamadı: {error}"
                )));
            }
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| VisionError::Media(format!("{tool} stdout okuyucusu çöktü")))?
        .map_err(|error| VisionError::Media(format!("{tool} çıktısı okunamadı: {error}")))?;
    let stderr = wait_stderr(stderr_reader);
    if stdout.len() > stdout_limit {
        return Err(VisionError::Media(format!(
            "{tool} çıktısı izin verilen {} bayt sınırını aşıyor",
            stdout_limit
        )));
    }
    Ok((status, stdout, stderr))
}

/// Streams decoded RGBA frames through a caller-supplied transform and encodes MKV.
///
/// Video frames are assigned their probed source presentation timestamps on a microsecond
/// filter/encoder clock. The Matroska muxer may quantize timestamps to its selected track time
/// base (1 ms on the verified host). Audio and subtitle tracks are copied from the source when
/// Matroska and their codecs support stream-copy. The bounded FFprobe timestamp prepass rejects
/// inputs above its documented frame/output limits. No shell is used and only one raw frame is
/// held by the transform loop.
#[allow(clippy::too_many_arguments)]
pub fn process_video_frames<F, P>(
    input: &Path,
    output: &Path,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    fps: f64,
    cancel: &CancelToken,
    transform: F,
    progress: P,
) -> Result<VideoProcessStats>
where
    F: FnMut(&Frame, u64) -> Result<Frame>,
    P: FnMut(u64, f64, f64),
{
    process_video_frames_with_interpolation(
        input,
        output,
        source_width,
        source_height,
        output_width,
        output_height,
        fps,
        false,
        cancel,
        transform,
        progress,
    )
}

/// Optional experimental frame-generation path for constant-rate frame input.
///
/// When enabled, one intermediate frame is inserted between each transformed source frame,
/// and the last frame is held for half an interval to keep the total CFR duration aligned.
/// VFR sources are rejected by this experimental mode.
#[allow(clippy::too_many_arguments)]
pub fn process_video_frames_with_interpolation<F, P>(
    input: &Path,
    output: &Path,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    fps: f64,
    frame_generation: bool,
    cancel: &CancelToken,
    mut transform: F,
    mut progress: P,
) -> Result<VideoProcessStats>
where
    F: FnMut(&Frame, u64) -> Result<Frame>,
    P: FnMut(u64, f64, f64),
{
    if !input.is_file() {
        return Err(VisionError::NotFound(input.to_path_buf()));
    }
    if input.canonicalize().ok() == output.canonicalize().ok() {
        return Err(VisionError::Invalid(
            "video kaynağının üzerine yazılamaz".into(),
        ));
    }
    if output.exists() {
        return Err(VisionError::Invalid(
            "video hedefi zaten var; başka bir hedef seç".into(),
        ));
    }
    if source_width == 0
        || source_height == 0
        || output_width == 0
        || output_height == 0
        || !fps.is_finite()
        || !(1.0..=240.0).contains(&fps)
    {
        return Err(VisionError::Invalid(
            "video boyutu veya kare hızı geçersiz".into(),
        ));
    }
    if frame_generation && fps > 120.0 {
        return Err(VisionError::Invalid(
            "deneysel kare üretimi için kaynak kare hızı en fazla 120 FPS olmalı".into(),
        ));
    }
    let frame_bytes = (source_width as usize)
        .checked_mul(source_height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| VisionError::Invalid("video karesi çok büyük".into()))?;
    let output_frame_bytes = (output_width as usize)
        .checked_mul(output_height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| VisionError::Invalid("video çıkış karesi çok büyük".into()))?;
    if frame_bytes > 80_000_000 || output_frame_bytes > 80_000_000 {
        return Err(VisionError::Invalid(
            "video karesi 20 MP sınırını aşıyor".into(),
        ));
    }
    let parent = output
        .parent()
        .ok_or_else(|| VisionError::Invalid("çıktı klasörü yok".into()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| VisionError::Media(format!("çıktı klasörü oluşturulamadı: {error}")))?;
    let result = process_video_inner(
        input,
        output,
        source_width,
        source_height,
        output_width,
        output_height,
        fps,
        frame_generation,
        frame_bytes,
        output_frame_bytes,
        cancel,
        &mut transform,
        &mut progress,
    );
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn process_video_inner<F, P>(
    input: &Path,
    output: &Path,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    fps: f64,
    frame_generation: bool,
    frame_bytes: usize,
    output_frame_bytes: usize,
    cancel: &CancelToken,
    transform: &mut F,
    progress: &mut P,
) -> Result<VideoProcessStats>
where
    F: FnMut(&Frame, u64) -> Result<Frame>,
    P: FnMut(u64, f64, f64),
{
    let timestamps = probe_video_timestamps(input, cancel)?;
    let constant_rate = timestamps_are_constant_rate(&timestamps, fps);
    if frame_generation && !constant_rate {
        return Err(VisionError::Invalid(
            "deneysel kare üretimi şu an yalnızca sabit kare hızlı kaynaklarda kullanılabilir"
                .into(),
        ));
    }
    let timestamp_script = if frame_generation {
        None
    } else {
        Some(create_timestamp_filter_script(output, &timestamps)?)
    };
    let mut decoder = Command::new("ffmpeg")
        .args(["-v", "error", "-noautorotate", "-i"])
        .arg(input)
        .args([
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| VisionError::Media(format!("ffmpeg decoder açılamadı: {error}")))?;
    let mut decoder_stdout = decoder
        .stdout
        .take()
        .ok_or_else(|| VisionError::Media("decoder stdout bağlantısı açılamadı".into()))?;
    let decoder_stderr = drain_stderr(
        decoder
            .stderr
            .take()
            .ok_or_else(|| VisionError::Media("decoder stderr bağlantısı açılamadı".into()))?,
    );

    let size = format!("{output_width}x{output_height}");
    let output_fps = fps * if frame_generation { 2.0 } else { 1.0 };
    let rate = if frame_generation {
        format!("{output_fps:.8}")
    } else {
        format!("{fps:.8}")
    };
    let mut encoder_command = Command::new("ffmpeg");
    encoder_command
        .args([
            "-n",
            "-v",
            "error",
            "-copyts",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &size,
            "-framerate",
            &rate,
            "-i",
            "pipe:0",
            "-i",
        ])
        .arg(input);
    if let Some(script) = &timestamp_script {
        encoder_command
            .args(["-/filter_complex"])
            .arg(&script.0)
            .args(["-map", "[timed_video]"]);
    } else {
        encoder_command.args(["-map", "0:v:0"]);
    }
    let mut encoder = match encoder_command
        .args([
            "-map",
            "1:a?",
            "-map",
            "1:s?",
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:1000000",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "copy",
            "-c:s",
            "copy",
            "-f",
            "matroska",
        ])
        .arg(output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            kill_and_wait(&mut decoder);
            let _ = wait_stderr(decoder_stderr);
            return Err(VisionError::Media(format!(
                "ffmpeg encoder açılamadı: {error}"
            )));
        }
    };
    let encoder_stderr = drain_stderr(
        encoder
            .stderr
            .take()
            .ok_or_else(|| VisionError::Media("encoder stderr bağlantısı açılamadı".into()))?,
    );
    let mut encoder_stdin = encoder
        .stdin
        .take()
        .ok_or_else(|| VisionError::Media("encoder stdin bağlantısı açılamadı".into()))?;

    let started = Instant::now();
    let mut last_progress = std::time::Duration::ZERO;
    let mut index = 0u64;
    let mut output_index = 0u64;
    let mut interpolated_frames = 0u64;
    let mut scene_cut_fallback_frames = 0u64;
    let mut previous_frame: Option<Frame> = None;
    let mut source_frame = vec![0u8; frame_bytes];
    let mut output_error = None;
    loop {
        if cancel.is_cancelled() {
            output_error = Some(VisionError::Cancelled);
            break;
        }
        let first = match decoder_stdout.read(&mut source_frame[..1]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) => {
                output_error = Some(VisionError::Media(format!(
                    "video karesi okunamadı: {error}"
                )));
                break;
            }
        };
        if let Err(error) = decoder_stdout.read_exact(&mut source_frame[first..]) {
            output_error = Some(VisionError::Media(format!("video karesi eksik: {error}")));
            break;
        }
        let frame = match Frame::from_rgba8(source_width, source_height, &source_frame) {
            Ok(frame) => frame,
            Err(error) => {
                output_error = Some(error);
                break;
            }
        };
        let transformed = match transform(&frame, index) {
            Ok(frame) if frame.width == output_width && frame.height == output_height => frame,
            Ok(_) => {
                output_error = Some(VisionError::Invalid(
                    "video işlemcisi kare boyutunu değiştirdi".into(),
                ));
                break;
            }
            Err(error) => {
                output_error = Some(error);
                break;
            }
        };
        if frame_generation {
            if let Some(previous) = previous_frame.as_ref() {
                let intermediate = match vision_fg::interpolate(previous, &transformed, 0.5, cancel)
                {
                    Ok(result) => result,
                    Err(error) => {
                        output_error = Some(error);
                        break;
                    }
                };
                match intermediate.mode {
                    vision_fg::InterpolationMode::MotionCompensated => {
                        interpolated_frames += 1;
                    }
                    vision_fg::InterpolationMode::SceneCutFallback => {
                        scene_cut_fallback_frames += 1;
                    }
                }
                if let Err(error) =
                    write_video_frame(&mut encoder_stdin, &intermediate.frame, output_frame_bytes)
                {
                    output_error = Some(error);
                    break;
                }
                output_index += 1;
            }
        }
        if let Err(error) = write_video_frame(&mut encoder_stdin, &transformed, output_frame_bytes)
        {
            output_error = Some(error);
            break;
        }
        output_index += 1;
        if frame_generation {
            previous_frame = Some(transformed);
        }
        index += 1;
        let elapsed = started.elapsed();
        if elapsed.saturating_sub(last_progress).as_millis() >= 250 {
            let elapsed_secs = elapsed.as_secs_f64();
            progress(index, elapsed_secs, index as f64 / elapsed_secs.max(0.001));
            last_progress = elapsed;
        }
    }
    if output_error.is_none() && frame_generation {
        if cancel.is_cancelled() {
            output_error = Some(VisionError::Cancelled);
        } else if let Some(last) = previous_frame.as_ref() {
            if let Err(error) = write_video_frame(&mut encoder_stdin, last, output_frame_bytes) {
                output_error = Some(error);
            } else {
                output_index += 1;
            }
        }
    }
    drop(encoder_stdin);

    if output_error.is_some() {
        kill_and_wait(&mut decoder);
        kill_and_wait(&mut encoder);
    }
    let decoder_status = decoder
        .wait()
        .map_err(|error| VisionError::Media(format!("decoder kapatılamadı: {error}")))?;
    let encoder_status = encoder
        .wait()
        .map_err(|error| VisionError::Media(format!("encoder kapatılamadı: {error}")))?;
    let decoder_message = wait_stderr(decoder_stderr);
    let encoder_message = wait_stderr(encoder_stderr);

    if let Some(error) = output_error {
        if matches!(error, VisionError::Media(ref message) if message.contains("encoder yazılamadı"))
            && !encoder_message.is_empty()
        {
            return Err(VisionError::Media(format!(
                "{error}; ffmpeg encoder: {encoder_message}"
            )));
        }
        return Err(error);
    }
    if !decoder_status.success() {
        return Err(VisionError::Media(format!(
            "ffmpeg decoder hatası: {decoder_message}"
        )));
    }
    if !encoder_status.success() {
        return Err(VisionError::Media(format!(
            "ffmpeg encoder hatası: {encoder_message}"
        )));
    }
    if index == 0 {
        return Err(VisionError::Media("videodan kare okunamadı".into()));
    }
    if index as usize != timestamps.len() {
        return Err(VisionError::Media(format!(
            "ffprobe {} kare zamanı buldu ancak decoder {} kare verdi; zaman uyumu doğrulanamadı",
            timestamps.len(),
            index
        )));
    }
    let elapsed_secs = started.elapsed().as_secs_f64();
    progress(index, elapsed_secs, index as f64 / elapsed_secs.max(0.001));
    Ok(VideoProcessStats {
        frames: index,
        output_frames: output_index,
        interpolated_frames,
        scene_cut_fallback_frames,
        width: output_width,
        height: output_height,
        output_fps,
        elapsed_secs,
        processing_fps: index as f64 / elapsed_secs.max(0.001),
    })
}

fn write_video_frame(stdin: &mut ChildStdin, frame: &Frame, expected_bytes: usize) -> Result<()> {
    let pixels = frame.to_rgba8();
    if pixels.len() != expected_bytes {
        return Err(VisionError::Invalid(
            "video çıktı karesi boyutu hatalı".into(),
        ));
    }
    stdin
        .write_all(&pixels)
        .map_err(|error| VisionError::Media(format!("video encoder yazılamadı: {error}")))
}

/// "30000/1001" biçimindeki kare hızını çözer.
fn parse_rate(text: &str) -> f64 {
    let mut parts = text.split('/');
    let num = parts
        .next()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    let den = parts
        .next()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(1.0);
    if den <= 0.0 {
        0.0
    } else {
        num / den
    }
}

fn select_frame_rate(average: f64, nominal: f64) -> f64 {
    const MAX_SUPPORTED_FPS: f64 = 240.0;
    if average.is_finite() && (0.0..=MAX_SUPPORTED_FPS).contains(&average) && average > 0.0 {
        average
    } else if nominal.is_finite() && (0.0..=MAX_SUPPORTED_FPS).contains(&nominal) {
        nominal
    } else {
        0.0
    }
}

/// ffprobe JSON çıktısını ayrıştırır.
fn parse_probe(json: &str) -> Result<MediaInfo> {
    let root: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| VisionError::Media(format!("ffprobe çıktısı okunamadı: {e}")))?;

    let streams = root
        .get("streams")
        .and_then(|s| s.as_array())
        .ok_or_else(|| VisionError::Media("ffprobe çıktısında akış yok".into()))?;

    let video = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("video"))
        .ok_or_else(|| VisionError::Media("video akışı bulunamadı".into()))?;

    let num = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let width = num(video.get("width"));
    let height = num(video.get("height"));
    if width == 0 || height == 0 {
        return Err(VisionError::Media("video boyutu okunamadı".into()));
    }

    let average_fps = video
        .get("avg_frame_rate")
        .and_then(|r| r.as_str())
        .map(parse_rate)
        .filter(|v| *v > 0.0)
        .unwrap_or(0.0);
    let nominal_fps = video
        .get("r_frame_rate")
        .and_then(|r| r.as_str())
        .map(parse_rate)
        .unwrap_or(0.0);
    let fps = select_frame_rate(average_fps, nominal_fps);

    let parse_duration = |value: Option<&serde_json::Value>| {
        value
            .and_then(|duration| duration.as_str().and_then(|text| text.parse::<f64>().ok()))
            .filter(|duration| duration.is_finite() && *duration >= 0.0)
    };
    // Container duration can include longer audio/subtitle streams. Prefer the
    // video stream duration for preview seeking and frame-count estimates.
    let duration_secs = parse_duration(video.get("duration"))
        .or_else(|| parse_duration(root.get("format").and_then(|format| format.get("duration"))))
        .unwrap_or(0.0);

    let bitrate_kbps = root
        .get("format")
        .and_then(|f| f.get("bit_rate"))
        .and_then(|b| b.as_str())
        .and_then(|b| b.parse::<u64>().ok())
        .map(|b| b / 1000)
        .unwrap_or(0);

    let pixel_format = video
        .get("pix_fmt")
        .and_then(|p| p.as_str())
        .unwrap_or("bilinmiyor")
        .to_string();
    let bits_per_raw_sample = video
        .get("bits_per_raw_sample")
        .and_then(|b| b.as_str())
        .and_then(|b| b.parse::<u8>().ok())
        .unwrap_or(0);
    let inferred_pixel_depth = pixel_format
        .split(|ch: char| !ch.is_ascii_digit())
        .filter_map(|part| part.parse::<u8>().ok())
        .find(|bits| (9..=16).contains(bits))
        .unwrap_or(8);
    let bit_depth = bits_per_raw_sample.max(inferred_pixel_depth);
    let color_transfer = video
        .get("color_transfer")
        .and_then(|value| value.as_str())
        .unwrap_or("bilinmiyor")
        .to_string();
    let color_primaries = video
        .get("color_primaries")
        .and_then(|value| value.as_str())
        .unwrap_or("bilinmiyor");
    let is_hdr = matches!(
        color_transfer.as_str(),
        "smpte2084" | "arib-std-b67" | "smpte428"
    ) || (color_primaries == "bt2020" && bit_depth > 8 && color_transfer != "bt709");

    Ok(MediaInfo {
        width,
        height,
        fps,
        duration_secs,
        codec: video
            .get("codec_name")
            .and_then(|c| c.as_str())
            .unwrap_or("bilinmiyor")
            .to_string(),
        pixel_format,
        color_transfer,
        bit_depth,
        is_hdr,
        bitrate_kbps,
        has_audio: streams
            .iter()
            .any(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("audio")),
    })
}

/// Video/medya dosyasını ffprobe ile inceler.
pub fn probe(path: &Path) -> Result<MediaInfo> {
    probe_cancellable(path, &CancelToken::new())
}

/// Probe media while allowing a running FFprobe child process to be cancelled.
pub fn probe_cancellable(path: &Path, cancel: &CancelToken) -> Result<MediaInfo> {
    cancel.check()?;
    if !path.is_file() {
        return Err(VisionError::NotFound(path.to_path_buf()));
    }
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VisionError::Media(format!("ffprobe çalıştırılamadı: {e}")))?;
    let (status, stdout, stderr) =
        wait_child_cancellable(&mut child, cancel, 16 * 1024 * 1024, "ffprobe")?;

    if !status.success() {
        return Err(VisionError::Media(probe_failure_message(
            status.code(),
            stderr.as_bytes(),
        )));
    }

    let text = String::from_utf8_lossy(&stdout);
    parse_probe(&text)
}

/// Belirtilen saniyeden tek kare çıkarır (önizleme için).
pub fn thumbnail(path: &Path, at_secs: f64, max_width: u32) -> Result<Frame> {
    thumbnail_cancellable(path, at_secs, max_width, &CancelToken::new())
}

/// Uses already probed metadata to avoid invoking FFprobe for each analysis sample.
pub fn thumbnail_with_info(
    path: &Path,
    at_secs: f64,
    max_width: u32,
    info: &MediaInfo,
) -> Result<Frame> {
    thumbnail_with_info_inner(path, at_secs, max_width, info, &CancelToken::new())
}

fn thumbnail_with_info_inner(
    path: &Path,
    at_secs: f64,
    max_width: u32,
    info: &MediaInfo,
    cancel: &CancelToken,
) -> Result<Frame> {
    cancel.check()?;
    if !path.is_file() {
        return Err(VisionError::NotFound(path.to_path_buf()));
    }
    if info.width == 0 || info.height == 0 {
        return Err(VisionError::Invalid("video boyutu geçersiz".into()));
    }
    let at = at_secs.max(0.0);
    if info.duration_secs > 0.0 && at >= info.duration_secs {
        return Err(VisionError::Invalid(
            "zaman damgası video süresini aşıyor".into(),
        ));
    }

    let max_w = max_width.clamp(64, 4096);
    let scale = (max_w as f64 / info.width as f64).min(1.0);
    let w = ((info.width as f64 * scale).round() as u32).max(2) & !1;
    let h = ((info.height as f64 * scale).round() as u32).max(2) & !1;
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|bytes| *bytes <= 80_000_000)
        .ok_or_else(|| {
            VisionError::Invalid("video önizleme karesi 20 MP sınırını aşıyor".into())
        })?;

    let filter = format!("scale={w}:{h}");
    let seconds = format!("{at:.3}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &seconds, "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VisionError::Media(format!("ffmpeg çalıştırılamadı: {e}")))?;
    let (status, stdout, stderr) = wait_child_cancellable(&mut child, cancel, expected, "ffmpeg")?;

    if !status.success() {
        return Err(VisionError::Media(ffmpeg_failure_message(
            status.code(),
            &stderr,
        )));
    }

    if stdout.len() < expected {
        if stdout.is_empty() && info.fps.is_finite() && info.fps > 0.0 && info.duration_secs > 0.0 {
            let last_nominal_frame = (info.duration_secs - 1.0 / info.fps).max(0.0);
            if last_nominal_frame + 1e-6 < at {
                return thumbnail_with_info_inner(
                    path,
                    last_nominal_frame,
                    max_width,
                    info,
                    cancel,
                );
            }
        }
        return Err(VisionError::Media(format!(
            "beklenen {expected} bayt ham kare, gelen {}",
            stdout.len()
        )));
    }
    if stdout.len() > expected {
        return Err(VisionError::Media(
            "ffmpeg beklenenden fazla kare verisi üretti".into(),
        ));
    }
    Frame::from_rgba8(w, h, &stdout)
}

/// Uzun sürebilecek işler için iptal edilebilir kare çıkarma.
pub fn thumbnail_cancellable(
    path: &Path,
    at_secs: f64,
    max_width: u32,
    cancel: &CancelToken,
) -> Result<Frame> {
    let info = probe_cancellable(path, cancel)?;
    thumbnail_with_info_inner(path, at_secs, max_width, &info, cancel)
}

/// Cancellable thumbnail extraction that reuses previously probed media metadata.
pub fn thumbnail_with_info_cancellable(
    path: &Path,
    at_secs: f64,
    max_width: u32,
    info: &MediaInfo,
    cancel: &CancelToken,
) -> Result<Frame> {
    thumbnail_with_info_inner(path, at_secs, max_width, info, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("vision-media-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_video(path: &Path) -> bool {
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=5:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    fn variable_rate_video(path: &Path) -> bool {
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-vf",
                "setpts='if(eq(N,0),0,if(eq(N,1),1,if(eq(N,2),4,if(eq(N,3),7,N))))'",
                "-fps_mode",
                "vfr",
                "-frames:v",
                "10",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "25",
                "-c:a",
                "aac",
                "-shortest",
                "-output_ts_offset",
                "2",
            ])
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    fn high_precision_vfr_video(path: &Path) -> bool {
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=24:duration=1",
                "-vf",
                "settb=expr=1/1000000,setpts='if(eq(N,0),0,if(eq(N,1),41667,if(eq(N,2),83333,if(eq(N,3),125100,if(eq(N,4),166667,if(eq(N,5),208333,if(eq(N,6),250100,if(eq(N,7),291667,if(eq(N,8),333333,375100)))))))))'",
                "-fps_mode",
                "vfr",
                "-frames:v",
                "10",
                "-enc_time_base",
                "1:1000000",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "25",
                "-video_track_timescale",
                "1000000",
            ])
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    fn moving_shape_video(path: &Path) -> bool {
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x48:r=5:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-vf",
                "drawbox=x='10+10*t':y=18:w=12:h=12:color=white:t=fill",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    fn video_frame_timestamps(path: &Path) -> Vec<f64> {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "frame=best_effort_timestamp_time",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim().trim_end_matches(',').parse().ok())
            .collect()
    }

    fn audio_video_start_times(path: &Path) -> Vec<(String, f64)> {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,start_time",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        json["streams"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|stream| {
                Some((
                    stream["codec_type"].as_str()?.to_string(),
                    stream["start_time"].as_str()?.parse::<f64>().ok()?,
                ))
            })
            .filter(|(kind, _)| kind == "audio" || kind == "video")
            .collect()
    }

    #[test]
    fn parses_fractional_frame_rate() {
        assert!((parse_rate("30000/1001") - 29.97).abs() < 0.01);
        assert!((parse_rate("25/1") - 25.0).abs() < 1e-6);
        assert_eq!(parse_rate("0/0"), 0.0);
        assert_eq!(select_frame_rate(1000.0, 30.0), 30.0);
        assert_eq!(select_frame_rate(29.97, 30.0), 29.97);
        assert_eq!(select_frame_rate(1000.0, 1000.0), 0.0);
    }

    #[test]
    fn timestamp_lookup_is_balanced_and_cfr_tolerates_tick_rounding() {
        let timestamps: Vec<i64> = (0..256).map(|index| index * 40_000).collect();
        let mut expression = String::new();
        append_pts_expression(&timestamps, 0, &mut expression);
        assert!(expression.starts_with("if(lt(N,128),"));
        assert!(expression.len() < timestamps.len() * 40);
        assert!(timestamps_are_constant_rate(
            &[0, 33_367, 66_733, 100_100],
            29.97
        ));
        assert!(!timestamps_are_constant_rate(
            &[0, 100_000, 400_000, 700_000],
            10.0
        ));
    }

    #[test]
    fn probe_failure_without_stderr_reports_exit_code() {
        assert_eq!(
            probe_failure_message(Some(2), b"  \r\n"),
            "ffprobe başarısız oldu (çıkış kodu: 2). Araç ayrıntı vermedi."
        );
        assert_eq!(
            probe_failure_message(Some(1), b"invalid input"),
            "ffprobe hatası: invalid input"
        );
        assert!(probe_failure_message(None, b"").contains("bilinmiyor"));
    }

    #[test]
    fn ffmpeg_failure_without_stderr_reports_exit_code() {
        assert_eq!(
            ffmpeg_failure_message(Some(-1073741515), " \r\n"),
            "ffmpeg başarısız oldu (çıkış kodu: -1073741515). Araç ayrıntı vermedi."
        );
        assert_eq!(
            ffmpeg_failure_message(Some(1), "invalid input"),
            "ffmpeg hatası: invalid input"
        );
        assert!(ffmpeg_failure_message(None, "").contains("bilinmiyor"));
    }

    #[test]
    fn parses_minimal_probe_json() {
        let json = r#"{
            "streams": [
                {"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "24/1",
                 "codec_name": "h264", "pix_fmt": "yuv420p", "duration": "12.5"},
                {"codec_type": "audio", "codec_name": "aac"}
            ],
            "format": {"duration": "12.5", "bit_rate": "8000000"}
        }"#;
        let info = parse_probe(json).unwrap();
        assert_eq!(info.width, 1920);
        assert_eq!(info.height, 1080);
        assert_eq!(info.fps, 24.0);
        assert!((info.duration_secs - 12.5).abs() < 1e-6);
        assert_eq!(info.bitrate_kbps, 8000);
        assert!(info.has_audio);
        assert!(!info.is_hdr);
        assert_eq!(info.bit_depth, 8);
    }

    #[test]
    fn prefers_video_stream_duration_when_audio_runs_longer() {
        let json = r#"{
            "streams": [
                {"codec_type":"video","width":480,"height":480,"avg_frame_rate":"30/1",
                 "codec_name":"h264","pix_fmt":"yuv420p","duration":"12.633333"},
                {"codec_type":"audio","codec_name":"aac","duration":"12.794195"}
            ],
            "format":{"duration":"12.794195"}
        }"#;
        let info = parse_probe(json).unwrap();
        assert!((info.duration_secs - 12.633333).abs() < 1e-6);
    }

    #[test]
    fn uses_nominal_rate_when_webm_average_rate_is_timebase_artifact() {
        let json = r#"{"streams":[{"codec_type":"video","width":1920,"height":1080,
            "avg_frame_rate":"1000/1","r_frame_rate":"30/1","codec_name":"vp8",
            "pix_fmt":"yuv420p"}],"format":{"duration":"23.118"}}"#;
        let info = parse_probe(json).unwrap();
        assert_eq!(info.fps, 30.0);
    }

    #[test]
    fn detects_hdr_transfer_and_ten_bit_pixel_format() {
        let json = r#"{"streams":[{"codec_type":"video","width":3840,"height":2160,
            "avg_frame_rate":"24/1","codec_name":"hevc","pix_fmt":"yuv420p10le",
            "color_transfer":"smpte2084","color_primaries":"bt2020"}],
            "format":{"duration":"1"}}"#;
        let info = parse_probe(json).unwrap();
        assert!(info.is_hdr);
        assert_eq!(info.bit_depth, 10);
        assert_eq!(info.color_transfer, "smpte2084");
    }

    #[test]
    fn rejects_json_without_video_stream() {
        let json = r#"{"streams": [{"codec_type": "audio"}], "format": {}}"#;
        assert!(parse_probe(json).is_err());
    }

    #[test]
    fn missing_file_is_reported() {
        assert!(matches!(
            probe(Path::new("yok-boyle-bir-dosya.mp4")),
            Err(VisionError::NotFound(_))
        ));
    }

    #[test]
    fn streams_transformed_video_and_copies_audio() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            eprintln!("ffmpeg/ffprobe unavailable; skipping process integration");
            return;
        }
        let root = test_dir();
        let input = root.join("source.mp4");
        let output = root.join("processed.mkv");
        if !sample_video(&input) {
            panic!("installed ffmpeg could not create the integration fixture");
        }
        let info = probe(&input).unwrap();
        let sample = thumbnail_with_info(&input, 0.5, 64, &info).unwrap();
        assert_eq!((sample.width, sample.height), (64, 48));
        let distinct_preview_colors: std::collections::HashSet<_> = sample
            .to_rgba8()
            .chunks_exact(4)
            .map(|pixel| (pixel[0], pixel[1], pixel[2]))
            .collect();
        assert!(
            distinct_preview_colors.len() > 8,
            "video preview should contain decoded source pixels, not a blank placeholder"
        );
        let near_end_sample = thumbnail_with_info(&input, 0.99, 64, &info).unwrap();
        assert_eq!((near_end_sample.width, near_end_sample.height), (64, 48));
        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert!(matches!(
            probe_cancellable(&input, &cancelled),
            Err(VisionError::Cancelled)
        ));
        assert!(matches!(
            thumbnail_with_info_cancellable(&input, 0.5, 64, &info, &cancelled),
            Err(VisionError::Cancelled)
        ));
        assert!(matches!(
            thumbnail_cancellable(&input, 0.5, 64, &cancelled),
            Err(VisionError::Cancelled)
        ));
        let mut observed_progress = 0;
        let stats = process_video_frames(
            &input,
            &output,
            info.width,
            info.height,
            128,
            96,
            info.fps,
            &CancelToken::new(),
            |frame, _| {
                let mut scaled = Frame::new(128, 96)?;
                for y in 0..96 {
                    for x in 0..128 {
                        scaled.set(x, y, frame.get(x / 2, y / 2));
                    }
                }
                Ok(scaled)
            },
            |frames, _, _| observed_progress = frames,
        )
        .unwrap();

        assert_eq!(stats.frames, 5);
        assert!(stats.elapsed_secs > 0.0);
        assert!(stats.processing_fps > 0.0);
        assert_eq!(stats.output_fps, info.fps);
        assert_eq!(observed_progress, stats.frames);
        let result = probe(&output).unwrap();
        assert_eq!((result.width, result.height), (128, 96));
        assert!(result.has_audio, "audio stream was not copied");

        // Existing output is never removed or overwritten, even if FFmpeg would reject it.
        let before = std::fs::read(&output).unwrap();
        let error = process_video_frames(
            &input,
            &output,
            info.width,
            info.height,
            128,
            96,
            info.fps,
            &CancelToken::new(),
            |frame, _| Ok(frame.clone()),
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains("zaten var"));
        assert_eq!(std::fs::read(&output).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_a_cancellable_browser_compatible_playback_copy() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            eprintln!("ffmpeg/ffprobe unavailable; skipping browser playback integration");
            return;
        }
        let root = test_dir();
        let input = root.join("source-mpeg4.mp4");
        let proxy = root.join("browser-h264.mp4");
        let webm_proxy = root.join("browser-vp9.webm");
        assert!(
            sample_video(&input),
            "ffmpeg could not create the MPEG-4 fixture"
        );
        create_browser_playback_proxy(
            &input,
            &proxy,
            BrowserPlaybackFormat::H264Mp4,
            &CancelToken::new(),
        )
        .unwrap();
        assert!(std::fs::metadata(&proxy).unwrap().len() > 0);
        let info = probe(&proxy).unwrap();
        assert_eq!(info.codec, "h264");
        assert_eq!((info.width, info.height), (64, 48));
        assert!(info.has_audio);

        create_browser_playback_proxy(
            &input,
            &webm_proxy,
            BrowserPlaybackFormat::Vp9Webm,
            &CancelToken::new(),
        )
        .unwrap();
        assert!(std::fs::metadata(&webm_proxy).unwrap().len() > 0);
        let webm_info = probe(&webm_proxy).unwrap();
        assert_eq!(webm_info.codec, "vp9");
        assert_eq!((webm_info.width, webm_info.height), (64, 48));
        assert!(webm_info.has_audio);

        let cancelled = CancelToken::new();
        cancelled.cancel();
        let cancelled_proxy = root.join("cancelled.mp4");
        assert!(matches!(
            create_browser_playback_proxy(
                &input,
                &cancelled_proxy,
                BrowserPlaybackFormat::H264Mp4,
                &cancelled,
            ),
            Err(VisionError::Cancelled)
        ));
        assert!(!cancelled_proxy.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn streams_live_preview_jpeg_frames_at_bounded_geometry() {
        if tool_status().ffmpeg.is_none() {
            eprintln!("ffmpeg unavailable; skipping live preview integration");
            return;
        }
        let root = test_dir();
        let input = root.join("source-mpeg4.mp4");
        assert!(
            sample_video(&input),
            "ffmpeg could not create the MPEG-4 fixture"
        );
        let mut frame_sizes = Vec::new();
        let frames = stream_live_preview_frames(
            &input,
            64,
            48,
            1280,
            720,
            5.0,
            0.0,
            &CancelToken::new(),
            |index, jpeg| {
                assert_eq!(index as usize, frame_sizes.len() + 1);
                assert!(jpeg.starts_with(&[0xff, 0xd8]));
                assert!(jpeg.ends_with(&[0xff, 0xd9]));
                frame_sizes.push(jpeg.len());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(frames, 5);
        assert!(frame_sizes.iter().all(|size| *size > 100));
        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert!(matches!(
            stream_live_preview_frames(&input, 64, 48, 1280, 720, 5.0, 0.0, &cancelled, |_, _| Ok(
                ()
            ),),
            Err(VisionError::Cancelled)
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preserves_vfr_timestamps_and_audio_timeline() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            eprintln!("ffmpeg/ffprobe unavailable; skipping process integration");
            return;
        }
        let root = test_dir();
        let input = root.join("source-vfr.mkv");
        let output = root.join("processed-cfr.mkv");
        assert!(variable_rate_video(&input), "could not create VFR fixture");

        let source_pts = video_frame_timestamps(&input);
        assert_eq!(source_pts.len(), 6);
        assert!((source_pts[0] - 2.0).abs() < 0.002);
        let source_deltas: Vec<f64> = source_pts
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect();
        assert!(source_deltas
            .iter()
            .any(|delta| (*delta - 0.1).abs() > 0.01));

        let info = probe(&input).unwrap();
        let stats = process_video_frames(
            &input,
            &output,
            info.width,
            info.height,
            info.width,
            info.height,
            info.fps,
            &CancelToken::new(),
            |frame, _| Ok(frame.clone()),
            |_, _, _| {},
        )
        .unwrap();
        let output_pts = video_frame_timestamps(&output);
        let output_info = probe(&output).unwrap();

        assert_eq!(stats.frames as usize, source_pts.len());
        assert_eq!(output_pts.len(), source_pts.len());
        assert!(source_pts
            .iter()
            .zip(&output_pts)
            .all(|(source, output)| (source - output).abs() < 0.002));
        assert!(output_info.has_audio);
        let source_end = source_pts.last().copied().unwrap();
        let output_end = output_pts.last().copied().unwrap();
        assert!((source_end - output_end).abs() < 0.002);
        assert!(output_info.duration_secs >= 1.0);
        let source_stream_starts = audio_video_start_times(&input);
        let output_stream_starts = audio_video_start_times(&output);
        assert_eq!(source_stream_starts.len(), 2);
        assert_eq!(output_stream_starts.len(), 2);
        for (kind, source_start) in source_stream_starts {
            let output_start = output_stream_starts
                .iter()
                .find(|(output_kind, _)| output_kind == &kind)
                .unwrap()
                .1;
            assert!(
                (source_start - output_start).abs() < 0.002,
                "{kind} start time changed: source {source_start}, output {output_start}"
            );
        }
        eprintln!(
            "VFR preserved: source PTS {source_pts:?}; output PTS {output_pts:?}; output duration {:.3}s",
            output_info.duration_secs
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn matroska_vfr_output_stays_within_half_a_millisecond() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            eprintln!("ffmpeg/ffprobe unavailable; skipping process integration");
            return;
        }
        let root = test_dir();
        let input = root.join("source-high-precision-vfr.mp4");
        let output = root.join("processed-high-precision-vfr.mkv");
        assert!(
            high_precision_vfr_video(&input),
            "could not create high-precision VFR fixture"
        );
        let source_pts = video_frame_timestamps(&input);
        assert_eq!(source_pts.len(), 10);
        assert!(source_pts
            .iter()
            .zip([
                0.0, 0.041667, 0.083333, 0.1251, 0.166667, 0.208333, 0.2501, 0.291667, 0.333333,
                0.3751
            ])
            .all(|(actual, expected)| (actual - expected).abs() < 0.000002));

        let info = probe(&input).unwrap();
        process_video_frames(
            &input,
            &output,
            info.width,
            info.height,
            info.width,
            info.height,
            info.fps,
            &CancelToken::new(),
            |frame, _| Ok(frame.clone()),
            |_, _, _| {},
        )
        .unwrap();
        let output_pts = video_frame_timestamps(&output);
        assert_eq!(output_pts.len(), source_pts.len());
        assert!(source_pts
            .iter()
            .zip(output_pts)
            .all(|(source, output)| (source - output).abs() <= 0.000501));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn experimental_frame_generation_doubles_cfr_output_and_copies_audio() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            eprintln!("ffmpeg/ffprobe unavailable; skipping process integration");
            return;
        }
        let root = test_dir();
        let input = root.join("moving-cfr.mkv");
        let output = root.join("moving-interpolated.mkv");
        assert!(
            moving_shape_video(&input),
            "could not create moving-shape fixture"
        );
        let info = probe(&input).unwrap();
        let stats = process_video_frames_with_interpolation(
            &input,
            &output,
            info.width,
            info.height,
            info.width,
            info.height,
            info.fps,
            true,
            &CancelToken::new(),
            |frame, _| Ok(frame.clone()),
            |_, _, _| {},
        )
        .unwrap();

        let output_pts = video_frame_timestamps(&output);
        let output_info = probe(&output).unwrap();
        assert_eq!(stats.frames, 5);
        assert_eq!(stats.output_frames, 10);
        assert_eq!(
            stats.interpolated_frames + stats.scene_cut_fallback_frames,
            4
        );
        assert!(stats.interpolated_frames > 0);
        assert!((stats.output_fps - info.fps * 2.0).abs() < 0.01);
        assert_eq!(output_pts.len(), 10);
        assert!(output_pts
            .windows(2)
            .all(|pair| { ((pair[1] - pair[0]) - 1.0 / stats.output_fps).abs() < 0.01 }));
        assert!(output_info.has_audio);
        assert!((output_info.duration_secs - info.duration_secs).abs() < 0.08);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_video_processing_removes_partial_output() {
        if tool_status().ffmpeg.is_none() || tool_status().ffprobe.is_none() {
            return;
        }
        let root = test_dir();
        let input = root.join("source.mp4");
        let output = root.join("cancelled.mkv");
        if !sample_video(&input) {
            panic!("installed ffmpeg could not create the integration fixture");
        }
        let info = probe(&input).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let result = process_video_frames(
            &input,
            &output,
            info.width,
            info.height,
            128,
            96,
            info.fps,
            &cancel,
            |frame, _| Ok(frame.clone()),
            |_, _, _| {},
        );
        assert!(result.is_err());
        assert!(!output.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
