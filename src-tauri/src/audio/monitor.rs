use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::capture_cpal::{CaptureControl, Input};
use super::preprocess::TARGET_SAMPLE_RATE;
use super::{AudioError, CaptureFormat, Result};
use crate::config::schema::{AppConfig, RecordingMode};
use crate::vad::{SilenceDetector, SilenceStatus, SileroVad, VoiceDetector, VAD_FRAME_SIZE};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StopReason {
    Manual,
    Limit,
    Silence,
}

/// Результат единственного завершения захвата.
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Captured {
    pub samples: Vec<f32>,
    pub format: CaptureFormat,
    pub reason: StopReason,
}

pub(super) fn record(
    receiver: &Receiver<Input>,
    control: &CaptureControl,
    format: CaptureFormat,
    started: Instant,
    config: &AppConfig,
) -> Result<Captured> {
    let detector = if config.recording_mode == RecordingMode::Toggle && config.vad_auto_stop {
        let seconds = config.vad_silence_threshold_sec;
        if !(1.0..=30.0).contains(&seconds) {
            return Err(AudioError::CaptureFailed(
                "Invalid silence threshold (1-30 seconds)".into(),
            ));
        }
        Some(SilenceDetector::new(SileroVad::new(0.5)?, seconds))
    } else {
        None
    };
    let limit = Duration::from_secs(config.max_recording_duration_sec.clamp(10, 120).into());
    collect(receiver, control, format, started, limit, detector)
}

// Один потребитель принимает звук и команду Stop в порядке поступления.
// Срок проверяется и при пустой очереди, и при непрерывном захвате.
fn collect<V: VoiceDetector>(
    receiver: &Receiver<Input>,
    control: &CaptureControl,
    format: CaptureFormat,
    started: Instant,
    limit: Duration,
    detector: Option<SilenceDetector<V>>,
) -> Result<Captured> {
    let mut samples = Vec::new();
    let mut monitor = detector.map(SpeechMonitor::new);
    let sample_limit =
        (limit.as_secs() * u64::from(format.sample_rate) * u64::from(format.channels)) as usize;
    let reason = loop {
        control.check()?;
        let Some(remaining) = limit.checked_sub(started.elapsed()) else {
            break StopReason::Limit;
        };
        match receiver.recv_timeout(remaining) {
            Ok(Input::Stop) => break StopReason::Manual,
            Ok(Input::Samples(chunk)) => {
                let count = chunk.len().min(sample_limit - samples.len());
                control.observe(&chunk[..count]);
                samples.extend_from_slice(&chunk[..count]);
                if let Some(monitor) = &mut monitor {
                    if let Some(end) = monitor.advance(&samples, &format)? {
                        // В одном колбэке могут оказаться и конец паузы, и следующая фраза.
                        samples.truncate(end);
                        break StopReason::Silence;
                    }
                }
                if samples.len() == sample_limit {
                    break StopReason::Limit;
                }
            }
            Err(RecvTimeoutError::Timeout) => break StopReason::Limit,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(AudioError::CaptureFailed("Microphone disconnected".into()))
            }
        }
    };
    control.check()?;
    // Лимит записи может совпасть с порогом тишины посреди кадра VAD.
    if reason == StopReason::Limit && monitor.is_some_and(|vad| !vad.heard_speech) {
        return Err(AudioError::NoSpeech);
    }
    Ok(Captured {
        samples,
        format,
        reason,
    })
}

struct SpeechMonitor<V: VoiceDetector> {
    detector: SilenceDetector<V>,
    processed: u64,
    heard_speech: bool,
}

impl<V: VoiceDetector> SpeechMonitor<V> {
    fn new(detector: SilenceDetector<V>) -> Self {
        Self {
            detector,
            processed: 0,
            heard_speech: false,
        }
    }

    // Позицию считаем от начала записи. На 44,1 кГц длина кадра в исходных
    // отсчётах дробная, округление каждого блока по отдельности даёт дрейф.
    fn advance(&mut self, pcm: &[f32], format: &CaptureFormat) -> Result<Option<usize>> {
        let rate = u64::from(format.sample_rate);
        let target = u64::from(TARGET_SAMPLE_RATE);
        let channels = usize::from(format.channels);
        let mut frame = [0.0; VAD_FRAME_SIZE];
        loop {
            let next = self.processed + VAD_FRAME_SIZE as u64;
            let end = (next * rate).div_ceil(target) as usize * channels;
            if end > pcm.len() {
                return Ok(None);
            }
            let mono =
                |index: usize| pcm[index..index + channels].iter().sum::<f32>() / channels as f32;
            for (i, sample) in frame.iter_mut().enumerate() {
                let position = (self.processed + i as u64) * rate;
                let left = (position / target) as usize * channels;
                let fraction = (position % target) as f32 / target as f32;
                let a = mono(left);
                let b = mono((left + channels).min(end - channels));
                *sample = a + (b - a) * fraction;
            }
            self.processed = next;
            match self.detector.process_frame(&frame)? {
                SilenceStatus::Speech => self.heard_speech = true,
                SilenceStatus::Silence(_) => (),
                SilenceStatus::SilenceTimeout => {
                    if !self.heard_speech {
                        return Err(AudioError::NoSpeech);
                    }
                    // Порог может приходиться на середину последнего кадра.
                    let cutoff = next - self.detector.excess_samples();
                    return Ok(Some((cutoff * rate).div_ceil(target) as usize * channels));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vad::{self, VadError};

    struct Synthetic;

    impl VoiceDetector for Synthetic {
        fn is_speech(&mut self, frame: &[f32]) -> vad::Result<bool> {
            if frame.iter().any(|value| !value.is_finite()) {
                return Err(VadError::InferenceFailed("test".into()));
            }
            Ok(frame.iter().any(|value| *value > 0.1))
        }

        fn reset(&mut self) {}
    }

    fn mono() -> CaptureFormat {
        CaptureFormat {
            sample_rate: TARGET_SAMPLE_RATE,
            channels: 1,
        }
    }

    fn listen(packets: &[f32]) -> Result<Captured> {
        let (control, rx) = CaptureControl::channel();
        for level in packets {
            control.send(Input::Samples(vec![*level; VAD_FRAME_SIZE]));
        }
        control.stop();
        collect(
            &rx,
            &control,
            mono(),
            Instant::now(),
            Duration::from_secs(3),
            Some(SilenceDetector::new(Synthetic, 0.064)),
        )
    }

    #[test]
    fn display_level_is_bounded_for_each_capture_and_never_exposes_samples() {
        let (control, rx) = CaptureControl::channel();
        let ui = control.clone();
        assert_eq!(ui.level(), 0.0);
        control.send(Input::Samples(vec![0.01; 32]));
        control.stop();
        let capture = collect::<Synthetic>(
            &rx,
            &control,
            mono(),
            Instant::now(),
            Duration::from_secs(3),
            None,
        )
        .unwrap();
        assert_eq!(capture.samples, vec![0.01; 32]);
        let quiet = ui.level();
        assert!(quiet > 0.0 && quiet < 1.0);
        control.observe(&[0.3, -0.3]);
        assert!(ui.level() > quiet);
        control.observe(&[1.2]);
        assert_eq!(ui.level(), 1.0);
        assert_eq!(CaptureControl::for_test().level(), 0.0);
        for chunk in [&[0.0][..], &[f32::NAN], &[]] {
            control.observe(chunk);
            assert_eq!(ui.level(), 0.0);
        }
    }

    #[test]
    fn auto_stop_should_exclude_the_next_phrase_even_with_a_queued_manual_stop() {
        let captured = listen(&[0.5, 0.0, 0.0, 0.75]).unwrap();
        assert_eq!(captured.reason, StopReason::Silence);
        assert_eq!(captured.samples.len(), VAD_FRAME_SIZE * 3);
        assert!(!captured.samples.contains(&0.75));
    }

    #[test]
    fn auto_stop_should_cut_at_the_exact_threshold_inside_a_frame() {
        let mut monitor = SpeechMonitor::new(SilenceDetector::new(Synthetic, 1.0));
        let mut pcm = vec![0.5; VAD_FRAME_SIZE];
        pcm.extend(vec![0.0; 32 * VAD_FRAME_SIZE]);
        assert_eq!(
            monitor.advance(&pcm, &mono()).unwrap(),
            Some(VAD_FRAME_SIZE + 16_000)
        );
    }

    #[test]
    fn speech_should_restart_the_silence_count() {
        let captured = listen(&[0.5, 0.0, 0.75, 0.0]).unwrap();
        assert_eq!(captured.reason, StopReason::Manual);
        assert_eq!(captured.samples.len(), VAD_FRAME_SIZE * 4);
    }

    #[test]
    fn initial_silence_should_not_be_transcribed() {
        assert!(matches!(
            listen(&[0.0, 0.0, 0.75]),
            Err(AudioError::NoSpeech)
        ));
    }

    #[test]
    fn detector_failure_should_discard_all_samples() {
        assert!(matches!(
            listen(&[0.5, f32::NAN]),
            Err(AudioError::Detector(_))
        ));
    }

    #[test]
    fn stream_failure_should_take_priority_over_an_already_pending_stop() {
        let (control, rx) = CaptureControl::channel();
        control.send(Input::Samples(vec![0.5; 16_000]));
        control.stop();
        control.fail();
        let recording = collect::<Synthetic>(
            &rx,
            &control,
            mono(),
            Instant::now(),
            Duration::from_secs(3),
            None,
        );
        assert!(matches!(recording, Err(AudioError::CaptureFailed(_))));
    }

    #[test]
    fn full_input_queue_should_report_interruption_instead_of_truncating() {
        let (control, _rx) = CaptureControl::channel();
        for _ in 0..256 {
            control.send(Input::Samples(vec![0.5]));
        }
        assert!(control.check().is_err());
    }

    #[test]
    fn elapsed_limit_should_release_capture_even_if_no_frames_arrive() {
        let (control, rx) = CaptureControl::channel();
        let capture =
            collect::<Synthetic>(&rx, &control, mono(), Instant::now(), Duration::ZERO, None)
                .unwrap();
        assert_eq!(capture.reason, StopReason::Limit);
        assert!(capture.samples.is_empty());
    }

    #[test]
    fn time_limit_should_not_send_silence_when_both_thresholds_coincide() {
        let (control, rx) = CaptureControl::channel();
        control.send(Input::Samples(vec![0.0; 16_000]));
        let captured = collect(
            &rx,
            &control,
            mono(),
            Instant::now(),
            Duration::from_secs(1),
            Some(SilenceDetector::new(Synthetic, 1.0)),
        );
        assert!(matches!(captured, Err(AudioError::NoSpeech)));
    }

    #[test]
    fn sample_limit_should_also_stop_a_busy_stream() {
        let (control, rx) = CaptureControl::channel();
        control.send(Input::Samples(vec![0.25; 32_000]));
        control.stop();
        let capture = collect::<Synthetic>(
            &rx,
            &control,
            mono(),
            Instant::now(),
            Duration::from_secs(1),
            None,
        )
        .unwrap();
        assert_eq!(capture.reason, StopReason::Limit);
        assert_eq!(capture.samples.len(), 16_000);
    }

    #[test]
    fn stereo_capture_should_not_drift_across_irregular_callback_boundaries() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let format = CaptureFormat {
                sample_rate: rate,
                channels: 2,
            };
            let (control, rx) = CaptureControl::channel();
            let phrase_end = rate as usize * 2 * 4;
            let silence_end = phrase_end + rate as usize * 2 * 4;
            let mut pcm = vec![0.0; silence_end + 300];
            for index in (0..phrase_end).step_by(2) {
                pcm[index] = 0.5;
            }
            pcm[silence_end..].fill(0.75);
            for packet in pcm.chunks(7919) {
                control.send(Input::Samples(packet.to_vec()));
            }
            control.stop();
            let captured = collect(
                &rx,
                &control,
                format,
                Instant::now(),
                Duration::from_secs(10),
                Some(SilenceDetector::new(Synthetic, 4.0)),
            )
            .unwrap();
            assert_eq!(captured.reason, StopReason::Silence);
            assert_eq!(captured.samples, pcm[..silence_end]);
        }
    }

    #[test]
    fn hold_mode_and_disabled_auto_stop_should_ignore_long_silence() {
        for (recording_mode, vad_auto_stop) in [
            (RecordingMode::PushToTalk, true),
            (RecordingMode::Toggle, false),
        ] {
            let config = AppConfig {
                recording_mode,
                vad_auto_stop,
                vad_silence_threshold_sec: 1.0,
                ..AppConfig::default()
            };
            let (control, rx) = CaptureControl::channel();
            control.send(Input::Samples(vec![0.0; 32_000]));
            control.stop();
            let capture = record(&rx, &control, mono(), Instant::now(), &config).unwrap();
            assert_eq!(capture.reason, StopReason::Manual);
            assert_eq!(capture.samples.len(), 32_000);
        }
    }

    #[test]
    fn embedded_detector_should_stop_a_silent_toggle_recording_without_an_http_request() {
        let config = AppConfig {
            vad_auto_stop: true,
            vad_silence_threshold_sec: 1.0,
            vad_trim_silence: false,
            ..AppConfig::default()
        };
        let (control, rx) = CaptureControl::channel();
        control.send(Input::Samples(vec![0.0; 32_000]));
        control.stop();
        let captured = record(&rx, &control, mono(), Instant::now(), &config);
        assert!(matches!(captured, Err(AudioError::NoSpeech)));
    }
}
