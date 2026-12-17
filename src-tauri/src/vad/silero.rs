use ndarray::Array3;
use ort::session::Session;
use ort::value::TensorRef;

use super::{VadError, VoiceDetector, VAD_FRAME_SIZE, VAD_SAMPLE_RATE};

/// Размер LSTM-состояния в Silero VAD v5.
const STATE_DIM: usize = 128;

/// Для 16 кГц Silero ожидает перед 512 новыми отсчётами хвост прошлого кадра.
const CONTEXT_SIZE: usize = 64;

/// Модель Silero VAD v5 вшита в бинарник.
static MODEL_BYTES: &[u8] = include_bytes!("../../resources/silero_vad.onnx");

/// Silero VAD через ONNX Runtime.
///
/// Выполняет инференс модели Silero VAD v5 для детекции речи/тишины
/// по кадрам аудио (512 samples = 32ms при 16kHz).
pub struct SileroVad {
    session: Session,
    state: Array3<f32>,
    context: [f32; CONTEXT_SIZE],
    threshold: f32,
}

impl SileroVad {
    /// Инициализирует VAD с заданным порогом вероятности речи.
    ///
    /// Модель вшита в бинарник — внешние файлы не нужны.
    /// `threshold` - порог вероятности (0.0..1.0), стандарт: 0.5.
    pub fn new(threshold: f32) -> super::Result<Self> {
        let session = Session::builder()
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?
            .with_intra_threads(1)
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?
            .commit_from_memory(MODEL_BYTES)
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?;

        Ok(Self {
            session,
            state: Array3::<f32>::zeros((2, 1, STATE_DIM)),
            context: [0.0; CONTEXT_SIZE],
            threshold,
        })
    }

    /// Возвращает вероятность речи для кадра (0.0..1.0).
    pub fn speech_probability(&mut self, frame: &[f32]) -> super::Result<f32> {
        if frame.len() != VAD_FRAME_SIZE {
            return Err(VadError::InvalidFrameSize {
                expected: VAD_FRAME_SIZE,
                got: frame.len(),
            });
        }

        if !frame.iter().all(|sample| sample.is_finite()) {
            return Err(VadError::InferenceFailed("non-finite audio sample".into()));
        }

        let mut samples = [0.0; CONTEXT_SIZE + VAD_FRAME_SIZE];
        samples[..CONTEXT_SIZE].copy_from_slice(&self.context);
        samples[CONTEXT_SIZE..].copy_from_slice(frame);
        let input = TensorRef::from_array_view(([1_usize, samples.len()], samples.as_slice()))
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;

        // Встроенная модель объявляет sr скаляром типа int64.
        let sample_rate = [i64::from(VAD_SAMPLE_RATE)];
        let sr = TensorRef::from_array_view(((), sample_rate.as_slice()))
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;

        let state_view = TensorRef::from_array_view(self.state.view())
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs! {
                "input" => input,
                "sr" => sr,
                "state" => state_view
            })
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;

        let (_, probabilities) = outputs
            .get("output")
            .ok_or_else(|| VadError::InferenceFailed("missing output".into()))?
            .try_extract_tensor::<f32>()
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;
        let &[speech_prob] = probabilities else {
            return Err(VadError::InferenceFailed(
                "expected one speech probability".into(),
            ));
        };
        if !(0.0..=1.0).contains(&speech_prob) {
            return Err(VadError::InferenceFailed(
                "invalid speech probability".into(),
            ));
        }

        let new_state = outputs
            .get("stateN")
            .ok_or_else(|| VadError::InferenceFailed("missing stateN".into()))?
            .try_extract_array::<f32>()
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?
            .into_dimensionality::<ndarray::Ix3>()
            .map_err(|e| VadError::InferenceFailed(e.to_string()))?;
        if new_state.dim() != self.state.dim() || !new_state.iter().all(|v| v.is_finite()) {
            return Err(VadError::InferenceFailed("invalid recurrent state".into()));
        }

        self.state.assign(&new_state);
        self.context
            .copy_from_slice(&frame[VAD_FRAME_SIZE - CONTEXT_SIZE..]);
        Ok(speech_prob)
    }
}

impl VoiceDetector for SileroVad {
    fn is_speech(&mut self, frame: &[f32]) -> super::Result<bool> {
        let prob = self.speech_probability(frame)?;
        Ok(prob >= self.threshold)
    }

    fn reset(&mut self) {
        self.state.fill(0.0);
        self.context.fill(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_model_should_process_silence_and_tone_and_reset_context() {
        let mut vad = SileroVad::new(0.5).unwrap();
        let silence = [0.0; VAD_FRAME_SIZE];
        let first = vad.speech_probability(&silence).unwrap();
        assert!(first < 0.5);

        // Синус проверяет непрерывность ввода без предположений о классификации тона.
        let tone: [f32; VAD_FRAME_SIZE] = std::array::from_fn(|i| {
            0.25 * (std::f32::consts::TAU * 440.0 * i as f32 / VAD_SAMPLE_RATE as f32).sin()
        });
        let probability = vad.speech_probability(&tone).unwrap();
        assert!((0.0..=1.0).contains(&probability));
        assert_eq!(vad.context, tone[VAD_FRAME_SIZE - CONTEXT_SIZE..]);
        assert!(vad.speech_probability(&silence).unwrap().is_finite());

        vad.speech_probability(&tone).unwrap();
        vad.reset();
        assert_eq!(vad.context, [0.0; CONTEXT_SIZE]);
        assert!(vad.state.iter().all(|&value| value == 0.0));
        assert!((vad.speech_probability(&silence).unwrap() - first).abs() < 1e-6);
    }

    #[test]
    fn embedded_model_should_reject_bad_frames_without_changing_state() {
        let mut vad = SileroVad::new(0.5).unwrap();
        assert!(matches!(
            vad.speech_probability(&[0.0; 16]),
            Err(VadError::InvalidFrameSize { .. })
        ));
        assert!(matches!(
            vad.speech_probability(&[f32::NAN; VAD_FRAME_SIZE]),
            Err(VadError::InferenceFailed(_))
        ));
        assert_eq!(vad.context, [0.0; CONTEXT_SIZE]);
        assert!(vad.state.iter().all(|&value| value == 0.0));
    }
}
