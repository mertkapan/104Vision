use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::image::Frame;
use crate::{Result, VisionError};

/// İş parçacıkları arasında paylaşılabilen iptal bayrağı.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(VisionError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Bir işlem hattı aşamasının ölçülen süresi.
#[derive(Clone, Copy, Debug)]
pub struct StageTiming {
    pub name: &'static str,
    pub millis: f64,
}

/// Tek bir görüntü işleme adımı.
pub trait Stage: Send + Sync {
    fn name(&self) -> &'static str;
    fn apply(&self, input: &Frame, cancel: &CancelToken) -> Result<Frame>;
}

/// Aşamaları sırayla çalıştıran ve süreleri kaydeden hat.
#[derive(Default)]
pub struct Pipeline {
    stages: Vec<Box<dyn Stage>>,
    timings: Vec<StageTiming>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push<S: Stage + 'static>(mut self, stage: S) -> Self {
        self.stages.push(Box::new(stage));
        self
    }

    pub fn len(&self) -> usize {
        self.stages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    /// Aşamaları çalıştırır. Hat boşsa girdi aynen döner.
    pub fn run(&mut self, input: &Frame, cancel: &CancelToken) -> Result<Frame> {
        cancel.check()?;
        let mut current = input.clone();
        self.timings.clear();
        for stage in &self.stages {
            let started = std::time::Instant::now();
            current = stage.apply(&current, cancel)?;
            self.timings.push(StageTiming {
                name: stage.name(),
                millis: started.elapsed().as_secs_f64() * 1000.0,
            });
        }
        Ok(current)
    }

    pub fn timings(&self) -> &[StageTiming] {
        &self.timings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gain(f32);

    impl Stage for Gain {
        fn name(&self) -> &'static str {
            "gain"
        }

        fn apply(&self, input: &Frame, cancel: &CancelToken) -> Result<Frame> {
            cancel.check()?;
            let mut out = input.clone();
            for p in out.pixels.iter_mut() {
                *p = (*p * self.0).clamp(0.0, 1.0);
            }
            Ok(out)
        }
    }

    #[test]
    fn runs_stages_in_order() {
        let input = Frame::solid(4, 4, [0.5, 0.5, 0.5, 1.0]);
        let mut pipeline = Pipeline::new().push(Gain(2.0)).push(Gain(0.5));
        let out = pipeline.run(&input, &CancelToken::new()).unwrap();
        assert!((out.get(0, 0)[0] - 0.5).abs() < 1e-6);
        assert_eq!(pipeline.timings().len(), 2);
    }

    #[test]
    fn honours_cancellation() {
        let input = Frame::solid(2, 2, [0.0, 0.0, 0.0, 1.0]);
        let token = CancelToken::new();
        token.cancel();
        let mut pipeline = Pipeline::new().push(Gain(1.0));
        assert!(matches!(
            pipeline.run(&input, &token),
            Err(VisionError::Cancelled)
        ));
    }
}
