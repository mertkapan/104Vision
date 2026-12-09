use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use serde::Serialize;
use vision_adaptive::HardwareBudget;
use vision_core::CancelToken;
use vision_engine::{process_frame, SrBackend};
use vision_gpu::GpuContext;

const MAX_PIXELS: u64 = 20_000_000;
const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024 * 1024;

#[derive(Serialize)]
struct ImageReport<'a> {
    input: String,
    output: String,
    input_width: u32,
    input_height: u32,
    output_width: u32,
    output_height: u32,
    content_kind: &'a str,
    profile_analysis: vision_adaptive::ContentStats,
    stage_timings: StageTimingsReport,
    gpu_dr_fused_into_sr_wall: bool,
    algorithms: Vec<&'static str>,
    sr_backend: &'static str,
    elapsed_ms: f64,
    gpu: Option<GpuReport>,
}

#[derive(Serialize)]
struct GpuReport {
    name: String,
    backend: String,
    device_type: String,
}

#[derive(Serialize)]
struct VideoReport {
    input: String,
    output: String,
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    content_kind: String,
    profile_analysis: vision_adaptive::ContentStats,
    algorithms: Vec<String>,
    backend: String,
    source_frames: u64,
    output_frames: u64,
    interpolated_frames: u64,
    scene_cut_fallback_frames: u64,
    profile_transitions: u32,
    profile_adjustments: u32,
    frame_generation_enabled: bool,
    average_output_fps: f64,
    processing_fps: f64,
    media_processing_ms: f64,
    stage_timings: StageTimingsReport,
    gpu_dr_fused_into_sr_wall: bool,
    total_elapsed_ms: f64,
    gpu: Option<GpuReport>,
}

#[derive(Serialize)]
struct StageTimingsReport {
    frame_count: u64,
    mean_total_ms: f64,
    mean_nr_ms: f64,
    mean_sr_wall_ms: f64,
    mean_dr_ms: f64,
    mean_color_ms: f64,
}

impl StageTimingsReport {
    fn from_totals(totals: vision_engine::FrameStageTimings, frame_count: u64) -> Self {
        let divisor = frame_count.max(1) as f64;
        Self {
            frame_count,
            mean_total_ms: totals.total_ms / divisor,
            mean_nr_ms: totals.nr_ms / divisor,
            mean_sr_wall_ms: totals.sr_ms / divisor,
            mean_dr_ms: totals.dr_ms / divisor,
            mean_color_ms: totals.color_ms / divisor,
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Hata: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("process-image") => process_image_command(&args[2..]),
        Some("process-video") => process_video_command(&args[2..]),
        Some("probe-video") if args.len() == 3 => probe_video(Path::new(&args[2])),
        Some("tools") if args.len() == 2 => {
            println!(
                "{}",
                serde_json::to_string_pretty(&vision_media::tool_status())?
            );
            Ok(())
        }
        Some("help" | "--help" | "-h") | None => {
            print_help();
            Ok(())
        }
        _ => {
            print_help();
            Err("geçersiz komut veya argüman sayısı".into())
        }
    }
}

fn process_image_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if !(2..=3).contains(&args.len()) || (args.len() == 3 && args[2] != "--cpu") {
        print_help();
        return Err("process-image kullanımı hatalı".into());
    }
    let input_path = PathBuf::from(&args[0]);
    let output_path = PathBuf::from(&args[1]);
    let force_cpu = args.get(2).is_some_and(|value| value == "--cpu");
    if output_path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("png"))
    {
        return Err("çıktı uzantısı .png olmalı".into());
    }
    if !input_path.is_file() {
        return Err(format!("girdi dosyası bulunamadı: {}", input_path.display()).into());
    }
    if !vision_core::is_supported_image(&input_path) {
        return Err("girdi biçimi desteklenmiyor".into());
    }
    if output_path.exists() {
        return Err(format!(
            "çıktı zaten var, üzerine yazılmadı: {}",
            output_path.display()
        )
        .into());
    }
    let input_absolute = input_path.canonicalize()?;
    let output_parent = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !output_parent.is_dir() {
        return Err(format!("çıktı klasörü bulunamadı: {}", output_parent.display()).into());
    }
    let output_absolute = output_parent
        .canonicalize()?
        .join(output_path.file_name().ok_or("çıktı dosya adı geçersiz")?);
    if input_absolute == output_absolute {
        return Err("kaynak görselin üzerine yazılamaz".into());
    }

    let (width, height) = image::image_dimensions(&input_absolute)?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or("görsel boyutları taşma oluşturuyor")?;
    if pixels == 0 || pixels > MAX_PIXELS {
        return Err("görsel 20 megapiksel sınırını aşıyor".into());
    }
    let input = vision_core::load(&input_absolute)?;
    let gpu = if force_cpu {
        None
    } else {
        pollster::block_on(GpuContext::create())
    };
    let budget = HardwareBudget {
        vram_mb: gpu
            .as_ref()
            .map(|context| context.info().vram_mb)
            .unwrap_or(0),
        gpu: gpu.is_some(),
        fp16: gpu.as_ref().is_some_and(|context| context.info().fp16),
    };
    let (profile_analysis, profile) = vision_adaptive::plan(std::slice::from_ref(&input), budget);
    let started = Instant::now();
    let processed = process_frame(&input, &profile, gpu.as_ref(), &CancelToken::new())?;
    if output_path.exists() {
        return Err(format!(
            "çıktı başka bir işlem tarafından oluşturuldu: {}",
            output_path.display()
        )
        .into());
    }
    vision_core::save(&output_path, &processed.frame, 100)?;

    let algorithms = [
        (profile.nr_strength > 0.001).then_some("NR"),
        Some(profile.sr().name()),
        (profile.dr_amount > 0.001).then_some("DR"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let report = ImageReport {
        input: input_absolute.to_string_lossy().into_owned(),
        output: output_path.to_string_lossy().into_owned(),
        input_width: input.width,
        input_height: input.height,
        output_width: processed.frame.width,
        output_height: processed.frame.height,
        content_kind: profile.kind.label_tr(),
        profile_analysis,
        stage_timings: StageTimingsReport::from_totals(processed.stage_timings, 1),
        gpu_dr_fused_into_sr_wall: processed.gpu_dr_fused,
        algorithms,
        sr_backend: backend_label(processed.sr_backend),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        gpu: gpu.map(|context| GpuReport {
            name: context.info().name.clone(),
            backend: context.info().backend.clone(),
            device_type: context.info().device_type.clone(),
        }),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn backend_label(backend: SrBackend) -> &'static str {
    backend.label()
}

fn probe_video(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let info = vision_media::probe(path)?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}

fn process_video_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if !(2..=4).contains(&args.len()) {
        print_help();
        return Err("process-video kullanımı hatalı".into());
    }
    let mut force_cpu = false;
    let mut frame_generation = false;
    for option in &args[2..] {
        match option.as_str() {
            "--cpu" if !force_cpu => force_cpu = true,
            "--frame-generation" if !frame_generation => frame_generation = true,
            _ => return Err(format!("bilinmeyen veya yinelenen seçenek: {option}").into()),
        }
    }

    let started = Instant::now();
    let input_path = PathBuf::from(&args[0]);
    let output_path = PathBuf::from(&args[1]);
    if output_path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("mkv"))
    {
        return Err("video çıktısının uzantısı .mkv olmalı".into());
    }
    let input_metadata = fs::metadata(&input_path)?;
    if !input_metadata.is_file()
        || input_metadata.len() == 0
        || input_metadata.len() > MAX_VIDEO_BYTES
    {
        return Err("video boş, dosya değil veya 100 GB sınırını aşıyor".into());
    }
    let input_absolute = input_path.canonicalize()?;
    let output_parent = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !output_parent.is_dir() {
        return Err(format!("çıktı klasörü bulunamadı: {}", output_parent.display()).into());
    }
    let output_absolute = output_parent
        .canonicalize()?
        .join(output_path.file_name().ok_or("çıktı dosya adı geçersiz")?);
    if input_absolute == output_absolute {
        return Err("kaynak videonun üzerine yazılamaz".into());
    }
    if output_path.exists() {
        return Err(format!(
            "çıktı zaten var, üzerine yazılmadı: {}",
            output_path.display()
        )
        .into());
    }

    let cancel = CancelToken::new();
    let signal_cancel = cancel.clone();
    ctrlc::set_handler(move || signal_cancel.cancel())?;
    let gpu = if force_cpu {
        None
    } else {
        pollster::block_on(GpuContext::create())
    };
    let info = vision_media::probe_cancellable(&input_absolute, &cancel)?;
    if info.is_hdr {
        return Err("HDR video bu sürümde güvenli biçimde işlenemiyor".into());
    }
    let source_pixels = u64::from(info.width) * u64::from(info.height);
    if source_pixels == 0 || source_pixels > MAX_PIXELS {
        return Err("video kareleri en fazla 20 megapiksel olabilir".into());
    }

    eprintln!("Video profili örnekleniyor...");
    let sample_times = profile_sample_times(info.duration_secs);
    let samples = sample_times
        .into_iter()
        .map(|at| {
            vision_media::thumbnail_with_info_cancellable(&input_absolute, at, 512, &info, &cancel)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let budget = HardwareBudget {
        vram_mb: gpu
            .as_ref()
            .map(|context| context.info().vram_mb)
            .unwrap_or(0),
        gpu: gpu.is_some(),
        fp16: gpu.as_ref().is_some_and(|context| context.info().fp16),
    };
    let (profile_analysis, profile) = vision_adaptive::plan(&samples, budget);
    let initial_profile = profile.clone();
    let profile_transition_frames = (info.fps * 0.5).round().max(1.0) as u32;
    let mut profile_tracker = vision_adaptive::ProfileTracker::with_transition_frames(
        profile,
        3,
        profile_transition_frames,
    );
    let profile_sample_interval = info.fps.round().max(1.0) as u64;
    let mut applied_kinds = vec![initial_profile.kind.label_tr().to_string()];
    let mut algorithms = profile_algorithms(&initial_profile);
    let output_height = info
        .height
        .max(profile_tracker.profile().target_height.max(1));
    let output_width =
        ((info.width as f64 * output_height as f64 / info.height as f64).round() as u32).max(1);
    if u64::from(output_width) * u64::from(output_height) > MAX_PIXELS {
        return Err("uyarlamalı video hedefi 20 megapiksel sınırını aşıyor".into());
    }
    if frame_generation && (info.fps > 120.0 || info.fps <= 0.0) {
        return Err("deneysel kare üretimi için kaynak kare hızı 1–120 FPS olmalı".into());
    }

    eprintln!("Kaynak kare zamanları taranıyor; iptal için Ctrl+C...");
    let estimated_frames = (info.duration_secs * info.fps).ceil().max(1.0) as u64;
    let mut backends = BTreeSet::new();
    let mut stage_totals = vision_engine::FrameStageTimings::default();
    let mut stage_frame_count = 0u64;
    let mut gpu_dr_fused_into_sr_wall = false;
    let stats = vision_media::process_video_frames_with_interpolation(
        &input_absolute,
        &output_path,
        info.width,
        info.height,
        output_width,
        output_height,
        info.fps,
        frame_generation,
        &cancel,
        |frame, index| {
            let update = if index % profile_sample_interval == 0 {
                profile_tracker.observe(frame, budget)
            } else {
                vision_adaptive::ProfileUpdate::None
            };
            if update != vision_adaptive::ProfileUpdate::None {
                let next_profile = profile_tracker.target_profile();
                if update == vision_adaptive::ProfileUpdate::SceneTransition {
                    applied_kinds.push(next_profile.kind.label_tr().to_string());
                }
                for algorithm in profile_algorithms(next_profile) {
                    if !algorithms.contains(&algorithm) {
                        algorithms.push(algorithm);
                    }
                }
            }
            profile_tracker.advance();
            let processed = process_frame(frame, profile_tracker.profile(), gpu.as_ref(), &cancel)?;
            gpu_dr_fused_into_sr_wall |= processed.gpu_dr_fused;
            backends.insert(processed.sr_backend.label());
            stage_totals.nr_ms += processed.stage_timings.nr_ms;
            stage_totals.sr_ms += processed.stage_timings.sr_ms;
            stage_totals.dr_ms += processed.stage_timings.dr_ms;
            stage_totals.color_ms += processed.stage_timings.color_ms;
            stage_totals.total_ms += processed.stage_timings.total_ms;
            stage_frame_count += 1;
            Ok(processed.frame)
        },
        |frames, elapsed_secs, processing_fps| {
            let remaining =
                estimated_frames.saturating_sub(frames) as f64 / processing_fps.max(0.001);
            eprint!("\rVideo işleniyor: {frames}/{estimated_frames} kare · {processing_fps:.1} işlem FPS · {elapsed_secs:.0}s geçti · ~{remaining:.0}s kaldı   ");
            let _ = io::stderr().flush();
        },
    );
    eprintln!();
    let stats = stats?;
    if frame_generation {
        algorithms.push("CPU ara kare üretimi · deneysel".into());
    }
    let report = VideoReport {
        input: input_absolute.to_string_lossy().into_owned(),
        output: output_absolute.to_string_lossy().into_owned(),
        source_width: info.width,
        source_height: info.height,
        output_width: stats.width,
        output_height: stats.height,
        content_kind: applied_kinds.join(" → "),
        profile_analysis,
        algorithms,
        backend: if backends.is_empty() {
            "bilinmiyor".into()
        } else {
            backends.into_iter().collect::<Vec<_>>().join(" + ")
        },
        source_frames: stats.frames,
        output_frames: stats.output_frames,
        interpolated_frames: stats.interpolated_frames,
        scene_cut_fallback_frames: stats.scene_cut_fallback_frames,
        profile_transitions: profile_tracker.transitions(),
        profile_adjustments: profile_tracker.adjustments(),
        frame_generation_enabled: frame_generation,
        average_output_fps: stats.output_fps,
        processing_fps: stats.processing_fps,
        media_processing_ms: stats.elapsed_secs * 1000.0,
        stage_timings: StageTimingsReport::from_totals(stage_totals, stage_frame_count),
        gpu_dr_fused_into_sr_wall,
        total_elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        gpu: gpu.map(|context| GpuReport {
            name: context.info().name.clone(),
            backend: context.info().backend.clone(),
            device_type: context.info().device_type.clone(),
        }),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn profile_sample_times(duration_secs: f64) -> Vec<f64> {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return vec![0.0];
    }
    (0..5)
        .map(|index| duration_secs * (index as f64 + 0.5) / 5.0)
        .collect()
}

fn profile_algorithms(profile: &vision_adaptive::Profile) -> Vec<String> {
    let mut algorithms = Vec::new();
    if profile.nr_strength > 0.001 {
        algorithms.push("NR".into());
    }
    algorithms.push(profile.sr().name().into());
    if profile.dr_amount > 0.001 {
        algorithms.push("DR".into());
    }
    if profile.saturation_boost > 0.001 {
        algorithms.push(format!(
            "gamut-bounded saturation +{:.0}%",
            profile.saturation_boost * 100.0
        ));
    }
    algorithms
}

fn print_help() {
    eprintln!("104Vision yerel medya araçları");
    eprintln!("  104vision process-image <girdi> <çıktı.png> [--cpu]");
    eprintln!("  104vision process-video <girdi> <çıktı.mkv> [--cpu] [--frame-generation]");
    eprintln!("  104vision probe-video <yerel-video>");
    eprintln!("  104vision tools");
}
