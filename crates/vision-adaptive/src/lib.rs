//! 104Vision Adaptive — içerik analizi ve otomatik profil seçimi.
//!
//! Tüm ölçümler doğrulanabilir matematiksel heuristiklerdir; hiçbiri "yapay zekâ modeli"
//! olarak sunulmaz. Model tabanlı sınıflandırma ileride opsiyonel olarak eklenecektir.

use serde::Serialize;
use vision_core::Frame;
use vision_sr::Method;

/// Tek bir çerçeveden (veya kare örnekleminden) çıkarılan içerik metrikleri.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ContentStats {
    /// Kenar yoğunluğu (0..1): Sobel gradyanının ortalaması.
    pub edge_density: f32,
    /// Doku karmaşıklığı (0..1): Laplacian enerjisi.
    pub texture_complexity: f32,
    /// Gürültü kestirimi (0..0.25): Laplacian tabanlı robust sigma.
    pub noise_sigma: f32,
    /// Düz alan oranı (0..1).
    pub flat_ratio: f32,
    /// Ortalama doygunluk (0..1).
    pub saturation: f32,
    /// Çizgi sanatı skoru (0..1): anime/animasyon göstergesi.
    pub line_art_score: f32,
    /// Ortalama parlaklık (0..1).
    pub mean_luma: f32,
    /// Ardışık kareler arasındaki ortalama fark (sahne geçişi göstergesi).
    pub motion_delta: f32,
}

/// İçerik türü. Belirsiz durumda güvenli genel profil kullanılır.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    LiveAction,
    Animation,
    Anime,
    Unknown,
}

impl ContentKind {
    pub fn label_tr(&self) -> &'static str {
        match self {
            ContentKind::LiveAction => "gerçek çekim",
            ContentKind::Animation => "animasyon",
            ContentKind::Anime => "anime",
            ContentKind::Unknown => "belirsiz",
        }
    }
}

/// Donanım bütçesi: profil seçimini sınırlar.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct HardwareBudget {
    pub vram_mb: u32,
    pub gpu: bool,
    pub fp16: bool,
}

/// Seçilen işleme profili.
#[derive(Clone, Debug, Serialize)]
pub struct Profile {
    pub kind: ContentKind,
    pub sr_method: String,
    pub sr_amount: f32,
    pub dr_amount: f32,
    /// Fractional chroma gain; the color stage bounds the result to display gamut.
    pub saturation_boost: f32,
    pub nr_strength: f32,
    pub preserve_grain: f32,
    pub deblock: bool,
    pub target_height: u32,
    pub reason: String,
}

impl Profile {
    pub fn sr(&self) -> Method {
        match self.sr_method.as_str() {
            "lanczos3" => Method::Lanczos3,
            "bicubic" => Method::Bicubic,
            _ => Method::EdgeAdaptive,
        }
    }
}

/// Çerçevelerden içerik metriklerini çıkarır. Boş dilimde varsayılanları döner.
pub fn analyze(frames: &[Frame]) -> ContentStats {
    if frames.is_empty() {
        return ContentStats::default();
    }
    let mut edge_sum = 0f64;
    let mut lap_sum = 0f64;
    let mut flat = 0u64;
    let mut count = 0u64;
    let mut sat_sum = 0f64;
    let mut lum_sum = 0f64;
    let mut lap_samples: Vec<f32> = Vec::new();

    for frame in frames {
        if frame.width < 3 || frame.height < 3 {
            continue;
        }
        let step = ((frame.pixel_count() as f64 / 40_000.0).sqrt().ceil() as u32).max(1);
        let mut y = 1u32;
        while y + 1 < frame.height {
            let mut x = 1u32;
            while x + 1 < frame.width {
                let c = frame.luma(x, y);
                let gx = frame.luma(x + 1, y) - frame.luma(x - 1, y);
                let gy = frame.luma(x, y + 1) - frame.luma(x, y - 1);
                let g = (gx * gx + gy * gy).sqrt() * 0.5;
                edge_sum += g as f64;

                let lap = (4.0 * c
                    - frame.luma(x - 1, y)
                    - frame.luma(x + 1, y)
                    - frame.luma(x, y - 1)
                    - frame.luma(x, y + 1))
                .abs()
                    * 0.25;
                lap_sum += lap as f64;
                lap_samples.push(lap);

                if g < 0.004 {
                    flat += 1;
                }
                let p = frame.get(x, y);
                let maxc = p[0].max(p[1]).max(p[2]);
                let minc = p[0].min(p[1]).min(p[2]);
                if maxc > 0.001 {
                    sat_sum += ((maxc - minc) / maxc) as f64;
                }
                lum_sum += c as f64;
                count += 1;
                x += step;
            }
            y += step;
        }
    }

    if count == 0 {
        return ContentStats::default();
    }

    let n = count as f64;
    let edge_density = (edge_sum / n / 0.15).clamp(0.0, 1.0) as f32;
    let texture_complexity = (lap_sum / n / 0.06).clamp(0.0, 1.0) as f32;
    lap_samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_lap = lap_samples[lap_samples.len() / 2] as f64;
    let noise_sigma = ((median_lap * 1.4826) as f32).clamp(0.0, 0.25);
    let flat_ratio = (flat as f64 / n) as f32;
    let saturation = (sat_sum / n) as f32;
    let mean_luma = (lum_sum / n) as f32;

    let mut motion_sum = 0f64;
    let mut motion_count = 0u64;
    for pair in frames.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a.width != b.width || a.height != b.height {
            continue;
        }
        let step = ((a.pixel_count() as f64 / 8000.0).sqrt().ceil() as u32).max(1);
        let mut y = 0u32;
        while y < a.height {
            let mut x = 0u32;
            while x < a.width {
                motion_sum += (a.luma(x, y) - b.luma(x, y)).abs() as f64;
                motion_count += 1;
                x += step;
            }
            y += step;
        }
    }
    let motion_delta = if motion_count > 0 {
        (motion_sum / motion_count as f64) as f32
    } else {
        0.0
    };

    let line_art_score = (flat_ratio * (0.55 + 0.45 * (1.0 - texture_complexity))
        + edge_density * 0.25)
        .clamp(0.0, 1.0);

    ContentStats {
        edge_density,
        texture_complexity,
        noise_sigma,
        flat_ratio,
        saturation,
        line_art_score,
        mean_luma,
        motion_delta,
    }
}

/// Heuristik içerik sınıflandırması.
pub fn classify(stats: &ContentStats) -> ContentKind {
    if stats.mean_luma < 0.02 || (stats.edge_density < 0.01 && stats.texture_complexity < 0.01) {
        return ContentKind::Unknown;
    }
    // Flat, low-texture photographs (for example distant city scenes) can
    // resemble cel art. Saturated animation can also exceed the low-chroma
    // gate, so require a stronger edge density for that branch.
    let saturated_line_art = stats.edge_density > 0.18
        && stats.texture_complexity < 0.18
        && stats.flat_ratio > 0.40
        && stats.line_art_score > 0.42;
    if stats.line_art_score > 0.42
        && stats.flat_ratio > 0.40
        && (stats.saturation < 0.28
            || (stats.line_art_score > 0.60 && stats.flat_ratio > 0.60)
            || saturated_line_art)
    {
        return ContentKind::Anime;
    }
    if stats.texture_complexity < 0.22
        && stats.flat_ratio > 0.30
        && (stats.flat_ratio > 0.60
            || (stats.line_art_score > 0.48
                && stats.flat_ratio > 0.48
                && stats.texture_complexity < 0.18
                && stats.saturation < 0.36))
    {
        return ContentKind::Animation;
    }
    // Dense, high-frequency grayscale artwork is hard to distinguish from
    // monochrome photography with these inexpensive metrics. Avoid a false
    // LiveAction claim and let the safe general profile handle it.
    if stats.saturation < 0.18 && stats.edge_density > 0.15 && stats.texture_complexity > 0.25 {
        return ContentKind::Unknown;
    }
    if stats.edge_density > 0.05 || stats.texture_complexity > 0.25 {
        return ContentKind::LiveAction;
    }
    ContentKind::Unknown
}

/// İçerik ve donanıma göre uygulanacak profili seçer.
pub fn choose(stats: &ContentStats, hw: HardwareBudget) -> Profile {
    let kind = classify(stats);

    let (sr_method, sr_amount, dr_amount, saturation_boost) = match kind {
        ContentKind::Anime => ("edge-adaptive", 0.30, 0.28, 0.10),
        ContentKind::Animation => ("edge-adaptive", 0.28, 0.26, 0.06),
        ContentKind::LiveAction => ("edge-adaptive", 0.38, 0.42, 0.0),
        ContentKind::Unknown => ("bicubic", 0.0, 0.15, 0.0),
    };

    let target_height = if !hw.gpu {
        1080
    } else if hw.vram_mb >= 6000 {
        2160
    } else if hw.vram_mb >= 3000 {
        1440
    } else {
        1080
    };

    let nr_strength = (stats.noise_sigma * 5.0).clamp(0.0, 0.7);
    let preserve_grain = match kind {
        ContentKind::LiveAction => 0.65,
        ContentKind::Animation | ContentKind::Anime => 0.20,
        ContentKind::Unknown => 0.5,
    };
    let deblock = stats.noise_sigma > 0.015;

    let vram = if hw.vram_mb == 0 {
        "bilinmiyor".to_string()
    } else {
        format!("{} MB", hw.vram_mb)
    };
    let reason = format!(
        "{} içerik; kenar {:.2}, doku {:.2}, gürültü {:.3}, VRAM {}",
        kind.label_tr(),
        stats.edge_density,
        stats.texture_complexity,
        stats.noise_sigma,
        vram
    );

    Profile {
        kind,
        sr_method: sr_method.to_string(),
        sr_amount,
        dr_amount,
        saturation_boost,
        nr_strength,
        preserve_grain,
        deblock,
        target_height,
        reason,
    }
}

/// Analiz + profil seçimini tek çağrıda yapar.
pub fn plan(frames: &[Frame], hw: HardwareBudget) -> (ContentStats, Profile) {
    let stats = analyze(frames);
    (stats, choose(&stats, hw))
}

/// Debounces scene profile changes so borderline frames do not make processing oscillate.
/// Call `observe` only for periodic video samples (for example, once per second).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileUpdate {
    None,
    SceneTransition,
    ParameterAdjustment,
}

pub struct ProfileTracker {
    current: Profile,
    target: Profile,
    transition_from: Profile,
    transition_frame: u32,
    transition_frames: u32,
    candidate: Option<Profile>,
    candidate_samples: u8,
    required_samples: u8,
    transitions: u32,
    adjustments: u32,
}

impl ProfileTracker {
    pub fn new(initial: Profile, required_samples: u8) -> Self {
        Self::with_transition_frames(initial, required_samples, 24)
    }

    pub fn with_transition_frames(
        initial: Profile,
        required_samples: u8,
        transition_frames: u32,
    ) -> Self {
        Self {
            current: initial.clone(),
            target: initial.clone(),
            transition_from: initial,
            transition_frame: 0,
            transition_frames: transition_frames.max(1),
            candidate: None,
            candidate_samples: 0,
            required_samples: required_samples.max(1),
            transitions: 0,
            adjustments: 0,
        }
    }

    /// Analyze a sampled frame and report a debounced class change or noise-control update.
    pub fn observe(&mut self, frame: &Frame, hw: HardwareBudget) -> ProfileUpdate {
        self.observe_stats(&analyze(std::slice::from_ref(frame)), hw)
    }

    pub fn profile(&self) -> &Profile {
        &self.current
    }

    pub fn target_profile(&self) -> &Profile {
        &self.target
    }

    /// Advance the parameter blend by one source frame after observing that frame.
    pub fn advance(&mut self) {
        if self.transition_frame >= self.transition_frames {
            return;
        }
        self.transition_frame += 1;
        let amount = self.transition_frame as f32 / self.transition_frames as f32;
        self.current = blend_profiles(&self.transition_from, &self.target, amount);
    }

    pub fn transitions(&self) -> u32 {
        self.transitions
    }

    pub fn adjustments(&self) -> u32 {
        self.adjustments
    }

    fn observe_stats(&mut self, stats: &ContentStats, hw: HardwareBudget) -> ProfileUpdate {
        let mut next = choose(stats, hw);
        next.nr_strength = (next.nr_strength * 10.0).round() / 10.0;
        let scene_change = next.kind != self.target.kind;
        let parameter_change = (next.nr_strength - self.target.nr_strength).abs() >= 0.05
            || (next.saturation_boost - self.target.saturation_boost).abs() >= 0.03
            || next.deblock != self.target.deblock;
        if !scene_change && !parameter_change {
            self.candidate = None;
            self.candidate_samples = 0;
            return ProfileUpdate::None;
        }

        let matches_candidate = self.candidate.as_ref().is_some_and(|candidate| {
            candidate.kind == next.kind
                && (candidate.nr_strength - next.nr_strength).abs() < 0.001
                && (candidate.saturation_boost - next.saturation_boost).abs() < 0.001
                && candidate.deblock == next.deblock
        });
        if matches_candidate {
            self.candidate_samples = self.candidate_samples.saturating_add(1);
        } else {
            self.candidate = Some(next);
            self.candidate_samples = 1;
        }

        if self.candidate_samples < self.required_samples {
            return ProfileUpdate::None;
        }
        let Some(mut next) = self.candidate.take() else {
            return ProfileUpdate::None;
        };
        // Output dimensions are fixed for a video job. Keep the initial hardware-selected size.
        next.target_height = self.target.target_height;
        self.transition_from = self.current.clone();
        self.target = next;
        self.transition_frame = 0;
        self.candidate_samples = 0;
        if scene_change {
            self.transitions = self.transitions.saturating_add(1);
            ProfileUpdate::SceneTransition
        } else {
            self.adjustments = self.adjustments.saturating_add(1);
            ProfileUpdate::ParameterAdjustment
        }
    }
}

fn blend_profiles(from: &Profile, to: &Profile, amount: f32) -> Profile {
    let amount = amount.clamp(0.0, 1.0);
    let use_target = amount >= 0.5;
    Profile {
        kind: if use_target { to.kind } else { from.kind },
        sr_method: if use_target {
            to.sr_method.clone()
        } else {
            from.sr_method.clone()
        },
        sr_amount: from.sr_amount + (to.sr_amount - from.sr_amount) * amount,
        dr_amount: from.dr_amount + (to.dr_amount - from.dr_amount) * amount,
        saturation_boost: from.saturation_boost
            + (to.saturation_boost - from.saturation_boost) * amount,
        nr_strength: from.nr_strength + (to.nr_strength - from.nr_strength) * amount,
        preserve_grain: from.preserve_grain + (to.preserve_grain - from.preserve_grain) * amount,
        deblock: if use_target { to.deblock } else { from.deblock },
        target_height: to.target_height,
        reason: if use_target {
            to.reason.clone()
        } else {
            from.reason.clone()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo_stats() -> ContentStats {
        ContentStats {
            edge_density: 0.3,
            texture_complexity: 0.4,
            noise_sigma: 0.01,
            flat_ratio: 0.1,
            saturation: 0.4,
            line_art_score: 0.1,
            mean_luma: 0.5,
            motion_delta: 0.0,
        }
    }

    fn anime_stats() -> ContentStats {
        ContentStats {
            edge_density: 0.3,
            texture_complexity: 0.1,
            noise_sigma: 0.005,
            flat_ratio: 0.7,
            saturation: 0.2,
            line_art_score: 0.7,
            mean_luma: 0.5,
            motion_delta: 0.0,
        }
    }

    #[test]
    fn profile_tracker_requires_stable_samples_and_keeps_output_height() {
        let hardware = HardwareBudget {
            vram_mb: 4096,
            gpu: true,
            fp16: true,
        };
        let initial = choose(&photo_stats(), hardware);
        let initial_target_height = initial.target_height;
        let mut tracker = ProfileTracker::new(initial, 3);

        assert_eq!(
            tracker.observe_stats(&anime_stats(), hardware),
            ProfileUpdate::None
        );
        assert_eq!(
            tracker.observe_stats(&photo_stats(), hardware),
            ProfileUpdate::None
        );
        assert_eq!(tracker.profile().kind, ContentKind::LiveAction);
        assert_eq!(tracker.transitions(), 0);

        assert_eq!(
            tracker.observe_stats(&anime_stats(), hardware),
            ProfileUpdate::None
        );
        assert_eq!(
            tracker.observe_stats(&anime_stats(), hardware),
            ProfileUpdate::None
        );
        assert_eq!(
            tracker.observe_stats(&anime_stats(), hardware),
            ProfileUpdate::SceneTransition
        );
        assert_eq!(tracker.profile().kind, ContentKind::LiveAction);
        let initial_dr = tracker.profile().dr_amount;
        tracker.advance();
        assert!(tracker.profile().dr_amount < initial_dr);
        for _ in 1..24 {
            tracker.advance();
        }
        assert_eq!(tracker.profile().kind, ContentKind::Anime);
        assert_eq!(tracker.profile().target_height, initial_target_height);
        assert_eq!(tracker.transitions(), 1);
    }

    #[test]
    fn profile_tracker_observes_analyzed_video_frames() {
        let hardware = HardwareBudget {
            vram_mb: 2048,
            gpu: false,
            fp16: false,
        };
        let initial = choose(&photo_stats(), hardware);
        let mut tracker = ProfileTracker::with_transition_frames(initial, 3, 6);
        let mut line_art = Frame::solid(64, 64, [0.98, 0.98, 0.98, 1.0]);
        for y in 0..64 {
            for x in 28..36 {
                line_art.set(x, y, [0.02, 0.02, 0.02, 1.0]);
            }
        }

        assert_eq!(tracker.observe(&line_art, hardware), ProfileUpdate::None);
        assert_eq!(tracker.observe(&line_art, hardware), ProfileUpdate::None);
        assert_eq!(
            tracker.observe(&line_art, hardware),
            ProfileUpdate::SceneTransition
        );
        assert!(matches!(
            tracker.target_profile().kind,
            ContentKind::Anime | ContentKind::Animation
        ));
        for _ in 0..6 {
            tracker.advance();
        }
        assert_eq!(tracker.profile().kind, tracker.target_profile().kind);
    }

    #[test]
    fn profile_tracker_debounces_noise_changes_within_a_content_class() {
        let hardware = HardwareBudget {
            vram_mb: 4096,
            gpu: true,
            fp16: true,
        };
        let initial = choose(&photo_stats(), hardware);
        let initial_target_height = initial.target_height;
        let initial_nr = initial.nr_strength;
        let mut tracker = ProfileTracker::with_transition_frames(initial, 3, 10);
        let mut noisy = photo_stats();
        noisy.noise_sigma = 0.10;

        assert_eq!(tracker.observe_stats(&noisy, hardware), ProfileUpdate::None);
        assert_eq!(
            tracker.observe_stats(&photo_stats(), hardware),
            ProfileUpdate::None
        );
        assert_eq!(tracker.target_profile().nr_strength, initial_nr);
        assert_eq!(tracker.observe_stats(&noisy, hardware), ProfileUpdate::None);
        assert_eq!(tracker.observe_stats(&noisy, hardware), ProfileUpdate::None);
        assert_eq!(
            tracker.observe_stats(&noisy, hardware),
            ProfileUpdate::ParameterAdjustment
        );
        assert_eq!(tracker.transitions(), 0);
        assert_eq!(tracker.adjustments(), 1);
        tracker.advance();
        assert!(tracker.profile().nr_strength > initial_nr);
        assert_eq!(tracker.profile().target_height, initial_target_height);
        for _ in 1..10 {
            tracker.advance();
        }
        assert_eq!(
            tracker.profile().nr_strength,
            tracker.target_profile().nr_strength
        );
        assert!(tracker.target_profile().deblock);
    }

    #[test]
    fn flat_image_is_not_classified_as_live_action() {
        let frame = Frame::solid(64, 64, [0.5, 0.5, 0.5, 1.0]);
        let stats = analyze(&[frame]);
        assert!(stats.edge_density < 0.05);
        assert!(!matches!(classify(&stats), ContentKind::LiveAction));
    }

    #[test]
    fn hard_edges_look_like_line_art() {
        let mut frame = Frame::solid(64, 64, [0.98, 0.98, 0.98, 1.0]);
        for y in 0..64 {
            for x in 28..36 {
                frame.set(x, y, [0.02, 0.02, 0.02, 1.0]);
            }
        }
        let stats = analyze(&[frame]);
        assert!(stats.line_art_score > 0.3, "skor: {}", stats.line_art_score);
        assert!(matches!(
            classify(&stats),
            ContentKind::Anime | ContentKind::Animation
        ));
    }

    #[test]
    fn noise_is_detected() {
        let mut frame = Frame::solid(64, 64, [0.5, 0.5, 0.5, 1.0]);
        let mut seed = 7u32;
        for y in 0..64 {
            for x in 0..64 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = 0.5 + ((seed >> 24) as f32 / 255.0 - 0.5) * 0.2;
                frame.set(x, y, [v, v, v, 1.0]);
            }
        }
        let stats = analyze(&[frame]);
        assert!(stats.noise_sigma > 0.01, "gürültü: {}", stats.noise_sigma);
    }

    #[test]
    fn small_vram_lowers_target() {
        let stats = ContentStats {
            edge_density: 0.3,
            texture_complexity: 0.4,
            noise_sigma: 0.01,
            flat_ratio: 0.1,
            saturation: 0.4,
            line_art_score: 0.1,
            mean_luma: 0.5,
            motion_delta: 0.01,
        };
        let profile = choose(
            &stats,
            HardwareBudget {
                vram_mb: 2048,
                gpu: true,
                fp16: true,
            },
        );
        assert_eq!(profile.target_height, 1080);
        assert_eq!(profile.kind, ContentKind::LiveAction);
    }

    #[test]
    fn flat_moderately_saturated_scene_is_not_assumed_to_be_anime() {
        let stats = ContentStats {
            edge_density: 0.136,
            texture_complexity: 0.091,
            noise_sigma: 0.003,
            flat_ratio: 0.444,
            saturation: 0.383,
            line_art_score: 0.460,
            mean_luma: 0.337,
            motion_delta: 0.0,
        };
        assert_eq!(classify(&stats), ContentKind::LiveAction);
    }

    #[test]
    fn saturated_line_art_video_uses_anime_profile() {
        // Analysis values measured from the user's supplied 480x480 anime clip.
        let stats = ContentStats {
            edge_density: 0.21108024,
            texture_complexity: 0.16185926,
            noise_sigma: 0.0026896468,
            flat_ratio: 0.41977343,
            saturation: 0.44364542,
            line_art_score: 0.4419686,
            mean_luma: 0.30637035,
            motion_delta: 0.2630865,
        };
        assert_eq!(classify(&stats), ContentKind::Anime);
        assert!((choose(&stats, HardwareBudget::default()).saturation_boost - 0.10).abs() < 1e-6);
    }

    #[test]
    fn dense_grayscale_art_uses_safe_general_profile() {
        let stats = ContentStats {
            edge_density: 0.228,
            texture_complexity: 0.306,
            noise_sigma: 0.018,
            flat_ratio: 0.024,
            saturation: 0.104,
            line_art_score: 0.078,
            mean_luma: 0.682,
            motion_delta: 0.0,
        };
        assert_eq!(classify(&stats), ContentKind::Unknown);
    }

    #[test]
    fn moderately_saturated_stylized_animation_uses_animation_profile() {
        let stats = ContentStats {
            edge_density: 0.1287,
            texture_complexity: 0.1082,
            noise_sigma: 0.0024,
            flat_ratio: 0.5025,
            saturation: 0.3124,
            line_art_score: 0.5102,
            mean_luma: 0.6537,
            motion_delta: 0.0439,
        };
        assert_eq!(classify(&stats), ContentKind::Animation);
        assert!((choose(&stats, HardwareBudget::default()).saturation_boost - 0.06).abs() < 1e-6);
    }

    #[test]
    fn low_saturation_pedestrian_frame_does_not_become_animation() {
        let stats = ContentStats {
            edge_density: 0.12965399,
            texture_complexity: 0.119661495,
            noise_sigma: 0.004360588,
            flat_ratio: 0.36412364,
            saturation: 0.1865525,
            line_art_score: 0.37692994,
            mean_luma: 0.24783641,
            motion_delta: 0.0,
        };
        assert_eq!(classify(&stats), ContentKind::LiveAction);

        let hardware = HardwareBudget {
            vram_mb: 0,
            gpu: false,
            fp16: false,
        };
        let initial = choose(&photo_stats(), hardware);
        let mut tracker = ProfileTracker::with_transition_frames(initial, 3, 12);
        for _ in 0..5 {
            assert_eq!(tracker.observe_stats(&stats, hardware), ProfileUpdate::None);
        }
        assert_eq!(tracker.target_profile().kind, ContentKind::LiveAction);
        assert_eq!(tracker.transitions(), 0);
    }
}
