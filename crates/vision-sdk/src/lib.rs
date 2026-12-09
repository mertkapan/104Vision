//! Rust integration API for applications that own their media or render loop.
//!
//! The host supplies bounded RGBA frames, chooses output dimensions, and presents the result.
//! This crate does not hook other processes, capture a desktop, or promise a frame-rate increase.

use vision_adaptive::{HardwareBudget, Profile, ProfileTracker, ProfileUpdate};
use vision_core::{CancelToken, Frame, Result, VisionError};
use vision_engine::{process_frame_at_height, FrameStageTimings, ProcessedFrame, SrBackend};
use vision_gpu::{GpuContext, GpuInfo};

const MAX_INPUT_PIXELS: u64 = 20_000_000;

fn validate_frame(frame: &Frame) -> Result<()> {
    if frame.width == 0 || frame.height == 0 {
        return Err(VisionError::Invalid(
            "SDK karesi sıfır boyutlu olamaz".into(),
        ));
    }
    let pixels = u64::from(frame.width) * u64::from(frame.height);
    if pixels > MAX_INPUT_PIXELS {
        return Err(VisionError::Limit(
            "SDK girdi karesi 20 megapiksel sınırını aşıyor".into(),
        ));
    }
    let expected = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| VisionError::Limit("SDK kare belleği taştı".into()))?;
    if frame.pixels.len() != expected {
        return Err(VisionError::Invalid(format!(
            "SDK kare tamponu uyuşmuyor: beklenen {expected}, gelen {}",
            frame.pixels.len()
        )));
    }
    Ok(())
}

/// Controls how frequently the session re-evaluates a scene and how it blends profile changes.
#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    /// Requested output height. Set this to the source height for a low-latency same-size pass.
    /// The engine preserves aspect ratio, never downscales, and enforces its 20 MP budget.
    pub output_height: u32,
    /// Analyze one frame after this many source frames have passed.
    pub profile_sample_interval: u32,
    /// Consecutive analysis samples required before changing the active profile.
    pub profile_required_samples: u8,
    /// Frames used to blend numeric profile controls between scenes.
    pub transition_frames: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            output_height: 2160,
            profile_sample_interval: 24,
            profile_required_samples: 3,
            transition_frames: 12,
        }
    }
}

/// Stateful frame processor for a host-owned playback or rendering loop.
///
/// Calls must be made in source-frame order on one thread. Memory use is bounded by the current
/// input/output frames and the engine's 20 MP limit; the session does not queue frames.
pub struct VisionSession {
    config: SessionConfig,
    hardware: HardwareBudget,
    gpu: Option<GpuContext>,
    tracker: ProfileTracker,
    processed_frames: u64,
    last_update: ProfileUpdate,
}

impl VisionSession {
    /// Creates an optional-GPU session. If adapter discovery or initialization fails, processing
    /// uses the engine's real CPU path. Supply representative startup frames from the host.
    pub async fn auto(samples: &[Frame], config: SessionConfig) -> Result<Self> {
        let gpu = GpuContext::create().await;
        Self::with_gpu(samples, config, gpu)
    }

    /// Creates an explicit CPU session, useful for deterministic fallback and compatibility.
    pub fn cpu(samples: &[Frame], config: SessionConfig) -> Result<Self> {
        Self::with_gpu(samples, config, None)
    }

    /// Creates a session with a caller-selected optional GPU context.
    pub fn with_gpu(
        samples: &[Frame],
        config: SessionConfig,
        gpu: Option<GpuContext>,
    ) -> Result<Self> {
        if samples.is_empty() {
            return Err(VisionError::Invalid(
                "uyarlamalı oturum için en az bir analiz karesi gerekli".into(),
            ));
        }
        for sample in samples {
            validate_frame(sample)?;
        }
        if config.output_height == 0
            || config.profile_sample_interval == 0
            || config.profile_required_samples == 0
            || config.transition_frames == 0
        {
            return Err(VisionError::Invalid(
                "oturum çözünürlük ve kare aralıkları sıfır olamaz".into(),
            ));
        }

        let hardware = gpu
            .as_ref()
            .map_or(HardwareBudget::default(), |context| HardwareBudget {
                vram_mb: context.info().vram_mb,
                gpu: true,
                fp16: context.info().fp16,
            });
        let (_, mut initial_profile) = vision_adaptive::plan(samples, hardware);
        initial_profile.target_height = config.output_height;
        let tracker = ProfileTracker::with_transition_frames(
            initial_profile,
            config.profile_required_samples,
            config.transition_frames,
        );

        Ok(Self {
            config,
            hardware,
            gpu,
            tracker,
            processed_frames: 0,
            last_update: ProfileUpdate::None,
        })
    }

    /// Processes one source frame through the shared adaptive NR → SR → DR pipeline.
    pub fn process(&mut self, input: &Frame, cancel: &CancelToken) -> Result<ProcessedFrame> {
        cancel.check()?;
        validate_frame(input)?;
        if self.processed_frames % u64::from(self.config.profile_sample_interval) == 0 {
            self.last_update = self.tracker.observe(input, self.hardware);
        } else {
            self.last_update = ProfileUpdate::None;
        }
        self.tracker.advance();
        let result = process_frame_at_height(
            input,
            self.tracker.profile(),
            self.gpu.as_ref(),
            cancel,
            self.config.output_height,
        )?;
        self.processed_frames += 1;
        Ok(result)
    }

    /// Current adaptive profile selected for the next source frame.
    pub fn profile(&self) -> &Profile {
        self.tracker.profile()
    }

    /// Scene/profile change detected on the most recently processed frame.
    pub fn last_profile_update(&self) -> ProfileUpdate {
        self.last_update
    }

    pub fn processed_frames(&self) -> u64 {
        self.processed_frames
    }

    pub fn profile_transitions(&self) -> u32 {
        self.tracker.transitions()
    }

    pub fn profile_adjustments(&self) -> u32 {
        self.tracker.adjustments()
    }

    pub fn gpu_info(&self) -> Option<&GpuInfo> {
        self.gpu.as_ref().map(GpuContext::info)
    }
}

/// Compact processing data that downstream hosts can log without inventing metrics.
#[derive(Clone, Copy, Debug)]
pub struct FrameReport {
    pub width: u32,
    pub height: u32,
    pub backend: SrBackend,
    pub gpu_dr_fused: bool,
    pub timings: FrameStageTimings,
}

impl From<&ProcessedFrame> for FrameReport {
    fn from(frame: &ProcessedFrame) -> Self {
        Self {
            width: frame.frame.width,
            height: frame.frame.height,
            backend: frame.sr_backend,
            gpu_dr_fused: frame.gpu_dr_fused,
            timings: frame.stage_timings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> SessionConfig {
        SessionConfig {
            output_height: 12,
            profile_sample_interval: 1,
            profile_required_samples: 2,
            transition_frames: 2,
        }
    }

    #[test]
    fn cpu_session_processes_frames_in_order_and_reports_real_backend() {
        let sample = Frame::solid(16, 12, [0.25, 0.4, 0.7, 1.0]);
        let mut session = VisionSession::cpu(std::slice::from_ref(&sample), config()).unwrap();
        let first = session.process(&sample, &CancelToken::new()).unwrap();
        let second = session.process(&sample, &CancelToken::new()).unwrap();

        assert_eq!((first.frame.width, first.frame.height), (16, 12));
        assert_eq!(first.sr_backend, SrBackend::Cpu);
        assert_eq!(second.sr_backend, SrBackend::Cpu);
        assert_eq!(session.processed_frames(), 2);
        assert!(session.gpu_info().is_none());
    }

    #[test]
    fn rejects_missing_samples_invalid_config_and_cancelled_frames() {
        assert!(VisionSession::cpu(&[], config()).is_err());
        let sample = Frame::solid(4, 4, [0.2, 0.2, 0.2, 1.0]);
        let malformed = Frame {
            width: 4,
            height: 4,
            pixels: vec![],
        };
        assert!(VisionSession::cpu(std::slice::from_ref(&malformed), config()).is_err());
        let too_large = Frame {
            width: 10_000,
            height: 10_000,
            pixels: vec![],
        };
        assert!(VisionSession::cpu(std::slice::from_ref(&too_large), config()).is_err());
        let invalid = SessionConfig {
            output_height: 0,
            ..config()
        };
        assert!(VisionSession::cpu(std::slice::from_ref(&sample), invalid).is_err());
        let mut session = VisionSession::cpu(std::slice::from_ref(&sample), config()).unwrap();
        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert!(matches!(
            session.process(&sample, &cancelled),
            Err(VisionError::Cancelled)
        ));
        assert_eq!(session.processed_frames(), 0);
    }

    #[test]
    fn auto_constructor_processes_with_optional_real_adapter() {
        let sample = Frame::solid(4, 4, [0.2, 0.2, 0.2, 1.0]);
        let mut session =
            pollster::block_on(VisionSession::auto(std::slice::from_ref(&sample), config()))
                .unwrap();
        let result = session.process(&sample, &CancelToken::new()).unwrap();
        assert_eq!((result.frame.width, result.frame.height), (12, 12));
        assert_eq!(session.processed_frames(), 1);
        assert!(result.stage_timings.total_ms >= result.stage_timings.sr_ms);
    }
}
