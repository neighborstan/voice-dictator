pub mod silero;

use std::time::Duration;

pub use self::silero::SileroVad;

const VAD_SAMPLE_RATE: u32 = crate::audio::preprocess::TARGET_SAMPLE_RATE;

/// Размер кадра для Silero VAD v5 при 16kHz (32ms).
pub const VAD_FRAME_SIZE: usize = 512;

/// Ошибки VAD-модуля.
#[derive(Debug, thiserror::Error)]
pub enum VadError {
    #[error("failed to load VAD model: {0}")]
    ModelLoadFailed(String),

    #[error("VAD inference failed: {0}")]
    InferenceFailed(String),

    #[error("invalid frame size: expected {expected}, got {got}")]
    InvalidFrameSize { expected: usize, got: usize },
}

pub type Result<T> = std::result::Result<T, VadError>;

/// Трейт для детекции голосовой активности.
///
/// Позволяет подменять реализацию (например, стабом) в тестах.
pub trait VoiceDetector {
    /// Определяет, содержит ли кадр аудио речь.
    fn is_speech(&mut self, frame: &[f32]) -> Result<bool>;

    /// Сбрасывает внутреннее состояние для нового аудио.
    fn reset(&mut self);
}

/// Результат обработки кадра детектором тишины.
#[derive(Debug, Clone, PartialEq)]
pub enum SilenceStatus {
    /// Обнаружена речь.
    Speech,
    /// Тишина, указана длительность с начала паузы.
    Silence(Duration),
    /// Порог тишины достигнут - нужно остановить запись.
    SilenceTimeout,
}

/// Детектор тишины для auto-stop в toggle-режиме.
///
/// Считает отсчёты тишины в аудио. Задержки обработки не влияют на длительность паузы.
pub struct SilenceDetector<V: VoiceDetector> {
    vad: V,
    silence_samples: u64,
    threshold_samples: u64,
}

impl<V: VoiceDetector> SilenceDetector<V> {
    /// Создает детектор тишины с заданным порогом в секундах.
    ///
    /// Невалидные значения (`NaN`, `inf`, отрицательные) заменяются дефолтом (10 сек).
    pub fn new(vad: V, threshold_sec: f32) -> Self {
        let samples = threshold_sec * VAD_SAMPLE_RATE as f32;
        let threshold_samples = if samples.is_finite() && samples >= 0.0 {
            // Например, 4.064 с в f32 дают 65_024.004 вместо 65_024 отсчётов.
            // Округление вверх сдвинуло бы срабатывание на целый кадр.
            samples.round() as u64
        } else {
            10 * u64::from(VAD_SAMPLE_RATE)
        };

        Self {
            vad,
            silence_samples: 0,
            threshold_samples,
        }
    }

    /// Обрабатывает один кадр аудио и возвращает статус.
    pub fn process_frame(&mut self, frame: &[f32]) -> Result<SilenceStatus> {
        if frame.len() != VAD_FRAME_SIZE {
            return Err(VadError::InvalidFrameSize {
                expected: VAD_FRAME_SIZE,
                got: frame.len(),
            });
        }
        if self.vad.is_speech(frame)? {
            self.silence_samples = 0;
            return Ok(SilenceStatus::Speech);
        }

        self.silence_samples = self.silence_samples.saturating_add(frame.len() as u64);
        if self.silence_samples >= self.threshold_samples {
            Ok(SilenceStatus::SilenceTimeout)
        } else {
            Ok(SilenceStatus::Silence(Duration::from_secs_f64(
                self.silence_samples as f64 / f64::from(VAD_SAMPLE_RATE),
            )))
        }
    }

    /// Хвост последнего кадра сверх порога тишины, в моноотсчётах 16 кГц.
    pub(crate) fn excess_samples(&self) -> u64 {
        self.silence_samples.saturating_sub(self.threshold_samples)
    }

    /// Сбрасывает состояние детектора и внутреннего VAD.
    pub fn reset(&mut self) {
        self.silence_samples = 0;
        self.vad.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubVad {
        responses: Vec<bool>,
        index: usize,
    }

    impl StubVad {
        fn new(responses: Vec<bool>) -> Self {
            Self {
                responses,
                index: 0,
            }
        }
    }

    impl VoiceDetector for StubVad {
        fn is_speech(&mut self, _frame: &[f32]) -> Result<bool> {
            let result = self.responses.get(self.index).copied().unwrap_or(false);
            self.index += 1;
            Ok(result)
        }

        fn reset(&mut self) {
            self.index = 0;
        }
    }

    #[test]
    fn silence_detector_should_return_speech_when_vad_detects_voice() {
        // Given
        let vad = StubVad::new(vec![true]);
        let mut detector = SilenceDetector::new(vad, 5.0);
        let frame = vec![0.0; VAD_FRAME_SIZE];

        // When
        let status = detector.process_frame(&frame).unwrap();

        // Then
        assert_eq!(status, SilenceStatus::Speech);
    }

    #[test]
    fn silence_detector_should_return_silence_when_no_speech() {
        // Given
        let vad = StubVad::new(vec![false]);
        let mut detector = SilenceDetector::new(vad, 5.0);
        let frame = vec![0.0; VAD_FRAME_SIZE];

        // When
        let status = detector.process_frame(&frame).unwrap();

        // Then
        assert_eq!(status, SilenceStatus::Silence(Duration::from_millis(32)));
    }

    #[test]
    fn silence_detector_should_reset_timer_on_speech() {
        // Given: silence then speech then silence
        let vad = StubVad::new(vec![false, true, false]);
        let mut detector = SilenceDetector::new(vad, 0.064);
        let frame = vec![0.0; VAD_FRAME_SIZE];

        // When
        let _ = detector.process_frame(&frame).unwrap();
        let speech = detector.process_frame(&frame).unwrap();
        let after_speech = detector.process_frame(&frame).unwrap();

        // Then
        assert_eq!(speech, SilenceStatus::Speech);
        assert_eq!(
            after_speech,
            SilenceStatus::Silence(Duration::from_millis(32))
        );
        assert_eq!(
            detector.process_frame(&frame).unwrap(),
            SilenceStatus::SilenceTimeout
        );
    }

    #[test]
    fn silence_detector_should_count_audio_until_exact_threshold() {
        let mut detector = SilenceDetector::new(StubVad::new(vec![]), 4.064);
        let frame = [0.0; VAD_FRAME_SIZE];
        for i in 1..127 {
            assert_eq!(
                detector.process_frame(&frame).unwrap(),
                SilenceStatus::Silence(Duration::from_millis(i * 32))
            );
        }
        assert_eq!(
            detector.process_frame(&frame).unwrap(),
            SilenceStatus::SilenceTimeout
        );
    }

    #[test]
    fn silence_detector_should_timeout_in_frame_crossing_threshold() {
        let mut detector = SilenceDetector::new(StubVad::new(vec![]), 1.0);
        let frame = [0.0; VAD_FRAME_SIZE];
        for _ in 0..31 {
            assert!(matches!(
                detector.process_frame(&frame).unwrap(),
                SilenceStatus::Silence(_)
            ));
        }
        // 31 кадр содержит 992 мс, 32-й пересекает границу в 1 секунду.
        assert_eq!(
            detector.process_frame(&frame).unwrap(),
            SilenceStatus::SilenceTimeout
        );
    }

    #[test]
    fn silence_detector_should_reset_state() {
        // Given
        let vad = StubVad::new(vec![false, true]);
        let mut detector = SilenceDetector::new(vad, 0.064);
        let frame = vec![0.0; VAD_FRAME_SIZE];

        // When
        let _ = detector.process_frame(&frame).unwrap();
        detector.reset();
        let status = detector.process_frame(&frame).unwrap();

        // Then
        assert_eq!(status, SilenceStatus::Silence(Duration::from_millis(32)));
        assert_eq!(
            detector.process_frame(&frame).unwrap(),
            SilenceStatus::Speech
        );
    }

    #[test]
    fn silence_detector_should_reject_partial_frame_before_inference() {
        let mut detector = SilenceDetector::new(StubVad::new(vec![true]), 1.0);
        assert!(matches!(
            detector.process_frame(&[0.0; 256]),
            Err(VadError::InvalidFrameSize {
                expected: VAD_FRAME_SIZE,
                got: 256
            })
        ));
        assert_eq!(
            detector.process_frame(&[0.0; VAD_FRAME_SIZE]).unwrap(),
            SilenceStatus::Speech
        );
    }

    #[test]
    fn silence_detector_should_propagate_inference_failure_without_counting_silence() {
        struct FailedVad;
        impl VoiceDetector for FailedVad {
            fn is_speech(&mut self, _: &[f32]) -> Result<bool> {
                Err(VadError::InferenceFailed("synthetic failure".into()))
            }

            fn reset(&mut self) {}
        }
        let mut detector = SilenceDetector::new(FailedVad, 0.0);
        assert!(matches!(
            detector.process_frame(&[0.0; VAD_FRAME_SIZE]),
            Err(VadError::InferenceFailed(_))
        ));
        assert_eq!(detector.silence_samples, 0);
    }

    #[test]
    fn vad_error_should_display_model_load_message() {
        // Given
        let error = VadError::ModelLoadFailed("file not found".to_string());

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "failed to load VAD model: file not found");
    }

    #[test]
    fn vad_error_should_display_inference_message() {
        // Given
        let error = VadError::InferenceFailed("tensor mismatch".to_string());

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "VAD inference failed: tensor mismatch");
    }

    #[test]
    fn vad_error_should_display_invalid_frame_size() {
        // Given
        let error = VadError::InvalidFrameSize {
            expected: 512,
            got: 256,
        };

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "invalid frame size: expected 512, got 256");
    }

    #[test]
    fn silence_detector_should_use_default_threshold_for_nan() {
        // Given
        let vad = StubVad::new(vec![false]);

        // When
        let detector = SilenceDetector::new(vad, f32::NAN);

        // Then: should not panic, threshold = 10.0 sec default
        assert_eq!(detector.threshold_samples, 160_000);
    }

    #[test]
    fn silence_detector_should_use_default_threshold_for_negative() {
        // Given
        let vad = StubVad::new(vec![false]);

        // When
        let detector = SilenceDetector::new(vad, -1.0);

        // Then
        assert_eq!(detector.threshold_samples, 160_000);
    }

    #[test]
    fn silence_detector_should_use_default_threshold_for_infinity() {
        // Given
        let vad = StubVad::new(vec![false]);

        // When
        let detector = SilenceDetector::new(vad, f32::INFINITY);

        // Then
        assert_eq!(detector.threshold_samples, 160_000);
    }

    #[test]
    fn silence_detector_should_accept_zero_threshold() {
        // Given
        let vad = StubVad::new(vec![false]);

        // When
        let mut detector = SilenceDetector::new(vad, 0.0);

        // Then: zero is a valid threshold (immediate timeout)
        assert_eq!(
            detector.process_frame(&[0.0; VAD_FRAME_SIZE]).unwrap(),
            SilenceStatus::SilenceTimeout
        );
    }
}
