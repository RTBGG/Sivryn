//! A short, memory-only A/B test. The capture thread only appends samples.
//! Both filters run on the same input on a worker, never in the mixer.
use super::*;

const FRAMES: usize = 500;

pub struct Recording {
    samples: Vec<f32>,
    levels: Vec<f32>,
    clipped: bool,
}

impl Recording {
    fn new() -> Self {
        Self { samples: Vec::with_capacity(FRAMES * FRAME), levels: Vec::with_capacity(FRAMES), clipped: false }
    }

    pub(super) fn push(&mut self, input: &[f32; FRAME], level: f32, clipped: bool) {
        if self.levels.len() < FRAMES {
            self.samples.extend_from_slice(input);
            self.levels.push(level);
            self.clipped |= clipped;
        }
    }

    pub(super) fn full(&self) -> bool {
        self.levels.len() == FRAMES
    }

    /// Use the processed levels seen by the gate, including the user's gain
    /// settings. A pause and a clear loud section are needed for calibration.
    fn recommendation(&self) -> Option<i32> {
        let mut levels = self.levels.clone();
        levels.sort_unstable_by(f32::total_cmp);
        let floor = levels[levels.len() / 5];
        let voice = levels[levels.len() * 9 / 10];
        if self.clipped || voice < -60.0 || voice - floor < 10.0 {
            return None;
        }
        Some((voice - 12.0).max(floor + 5.0).min(voice - 5.0).clamp(-80.0, -5.0).round() as i32)
    }

    pub fn compare(self) -> Comparison {
        let threshold = self.recommendation();
        let mut detector = dsp::SpeechDetector::new();
        let mut deep = dsp::Denoiser::new(NoiseSuppression::DeepFilter);
        let mut rn = Vec::with_capacity(self.samples.len());
        let mut df = Vec::with_capacity(self.samples.len());
        let delay = deep.delay_frames();
        let frames = self.samples.as_chunks::<FRAME>().0;
        for i in 0..frames.len() + delay.max(1) {
            let mut input = frames.get(i).copied().unwrap_or([0.0; FRAME]);
            detector.process(&input);
            deep.process(&mut input, detector.denoised());
            // Flush lookahead to keep all three clips aligned.
            if i >= 1 && i <= frames.len() {
                rn.extend_from_slice(detector.denoised())
            }
            if i >= delay && i < frames.len() + delay {
                df.extend_from_slice(&input)
            }
        }
        let quiet = self.samples.as_chunks::<FRAME>().0.iter().filter(|x| dsp::level_db(&x[..]) > -45.0).count() < 15;
        Comparison {
            original: self.samples.into(),
            rnnoise: rn.into(),
            deep_filter: matches!(deep, dsp::Denoiser::DeepFilter(_)).then(|| df.into()),
            threshold: if quiet { None } else { threshold },
            quiet,
            clipped: self.clipped,
        }
    }
}

pub struct Comparison {
    pub original: Arc<[f32]>,
    pub rnnoise: Arc<[f32]>,
    pub deep_filter: Option<Arc<[f32]>>,
    pub threshold: Option<i32>,
    pub quiet: bool,
    pub clipped: bool,
}

impl AudioEngine {
    pub fn input_level_db(&self) -> f32 {
        f32::from_bits(self.inner.input_level.load(Ordering::Relaxed))
    }
    pub fn clipping(&self) -> bool {
        lock(&self.inner.clipped_at).is_some_and(|t| t.elapsed() < Duration::from_secs(1))
    }

    pub fn start_recording(&self) -> bool {
        self.set_mic_test(false);
        self.cancel_comparison();
        let mut recording = lock(&self.inner.recording);
        if self.inner.in_call.load(Ordering::Acquire) {
            return false;
        }
        *recording = Some(Recording::new());
        drop(recording);
        self.ensure_threads();
        true
    }

    pub fn recording_progress(&self) -> Option<usize> {
        lock(&self.inner.recording).as_ref().map(|r| r.levels.len() * 100 / FRAMES)
    }

    pub fn take_recording(&self) -> Option<Recording> {
        lock(&self.inner.recording).take_if(|r| r.full())
    }

    pub fn play_sample(&self, samples: Arc<[f32]>) {
        let mut playback = lock(&self.inner.sample);
        if self.inner.in_call.load(Ordering::Acquire) {
            return;
        }
        *playback = Some((samples, 0));
        drop(playback);
        self.ensure_threads();
    }

    pub fn playing_sample(&self) -> bool {
        lock(&self.inner.sample).is_some()
    }

    pub fn cancel_comparison(&self) {
        lock(&self.inner.recording).take();
        lock(&self.inner.sample).take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_is_bounded_aligned_and_recommends_a_gate_between_noise_and_voice() {
        let mut r = Recording::new();
        let tone = std::array::from_fn(|i| (i as f32 * std::f32::consts::TAU / 240.0).sin() * 0.22);
        for i in 0..FRAMES + 50 {
            if i % 100 < 40 { r.push(&[0.0; FRAME], -70.0, false) } else { r.push(&tone, -25.0, false) }
        }
        let c = r.compare();
        assert_eq!(c.original.len(), 5 * RATE as usize);
        assert_eq!(c.threshold, Some(-37));
        assert!(!c.quiet && !c.clipped);
        for clip in [c.rnnoise, c.deep_filter.unwrap()] {
            assert_eq!(clip.len(), c.original.len());
            assert!(clip.iter().all(|v| v.is_finite()));
            assert_ne!(clip, c.original);
        }
    }

    #[test]
    fn silence_flat_noise_and_clipping_do_not_suggest_a_threshold() {
        let mut r = Recording::new();
        for _ in 0..FRAMES {
            r.push(&[0.0; FRAME], -100.0, false)
        }
        assert_eq!(r.recommendation(), None);
        r.levels.fill(-30.0);
        assert_eq!(r.recommendation(), None);
        r.levels[..200].fill(-70.0);
        r.clipped = true;
        assert_eq!(r.recommendation(), None);
    }

    #[test]
    fn local_sample_plays_once_and_can_be_cleared() {
        let cfg = AudioConfig::default();
        let e = AudioEngine::new(cfg.clone());
        *lock(&e.inner.sample) = Some((vec![0.4; FRAME].into(), 0));
        let mut mix = [0.0; FRAME * 2];
        mix_frame(&e.inner, &cfg, &mut mix);
        assert!(mix.iter().all(|v| *v > 0.0));
        assert!(!e.playing_sample());
        *lock(&e.inner.recording) = Some(Recording::new());
        assert!(e.inner.capture_wanted());
        e.cancel_comparison();
        assert!(!e.inner.capture_wanted());
        e.inner.in_call.store(true, Ordering::Release);
        e.play_sample(vec![0.3; FRAME].into());
        assert!(!e.playing_sample());
    }
}
