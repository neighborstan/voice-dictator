use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

use super::monitor::{self, Captured};
use super::{AudioError, CaptureFormat, Result};
use crate::config::schema::AppConfig;

// Очередь ограничена. При перегрузке не выдаём запись с пропусками за целую.
const QUEUE_SIZE: usize = 128;

pub(super) enum Input {
    Samples(Vec<f32>),
    Stop,
}

/// Ручная остановка и ошибки относятся только к одному потоку микрофона.
#[derive(Clone)]
pub(crate) struct CaptureControl {
    sender: SyncSender<Input>,
    failed: Arc<AtomicBool>,
    // Уровень вычисляется потребителем вне аудиоколбэка. Никаких отсчётов для UI.
    level: Arc<AtomicU32>,
}

impl CaptureControl {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::channel().0
    }

    pub(super) fn channel() -> (Self, Receiver<Input>) {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_SIZE);
        let control = Self {
            sender,
            failed: Arc::new(AtomicBool::new(false)),
            level: Arc::new(AtomicU32::new(0)),
        };
        (control, receiver)
    }

    /// Отдаёт команду после уже записанных отсчётов, не блокируя UI.
    pub(crate) fn stop(&self) {
        self.send(Input::Stop);
    }

    pub(crate) fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub(super) fn observe(&self, samples: &[f32]) {
        // Среднеквадратичный уровень в диапазоне от –60 до 0 дБFS.
        // Последнее значение заменяет предыдущее независимо от частоты опроса окна.
        let power = samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32;
        let level = if power.is_finite() && power > 0.0 {
            (1.0 + power.log10() / 6.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    pub(super) fn send(&self, input: Input) {
        if let Err(mpsc::TrySendError::Full(_)) = self.sender.try_send(input) {
            self.failed.store(true, Ordering::Release);
        }
    }

    pub(super) fn fail(&self) {
        self.failed.store(true, Ordering::Release);
        self.stop();
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.failed.load(Ordering::Acquire) {
            Err(AudioError::CaptureFailed(
                "Microphone stream interrupted. Recording discarded.".into(),
            ))
        } else {
            Ok(())
        }
    }
}

/// Один открытый поток. Обработка и ожидание ведутся вне аудиоколбэка.
pub(crate) struct AudioCapture {
    stream: Stream,
    format: CaptureFormat,
    receiver: Receiver<Input>,
    control: CaptureControl,
    started: Instant,
}

impl AudioCapture {
    /// Открывает микрофон и возвращает независимую команду остановки.
    pub(crate) fn start() -> Result<(Self, CaptureControl)> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(AudioError::NoInputDevice)?;
        let config = device
            .default_input_config()
            .map_err(|e| AudioError::NoInputConfig(e.to_string()))?;
        let format = CaptureFormat {
            sample_rate: config.sample_rate(),
            channels: config.channels(),
        };
        if format.sample_rate == 0 || format.channels == 0 {
            return Err(AudioError::NoInputConfig("invalid audio format".into()));
        }
        let (control, receiver) = CaptureControl::channel();
        let stream = match config.sample_format() {
            SampleFormat::F32 => build_stream::<f32>(&device, &config.config(), &control),
            SampleFormat::I16 => build_stream::<i16>(&device, &config.config(), &control),
            SampleFormat::U16 => build_stream::<u16>(&device, &config.config(), &control),
            other => Err(AudioError::CaptureFailed(format!(
                "unsupported sample format: {other:?}"
            ))),
        }?;
        let started = Instant::now();
        stream
            .play()
            .map_err(|e| AudioError::CaptureFailed(e.to_string()))?;
        tracing::info!(?format, "audio recording started");
        Ok((
            Self {
                stream,
                format,
                receiver,
                control: control.clone(),
                started,
            },
            control,
        ))
    }

    /// Освобождает микрофон до передачи данных дальше. Ошибка потока
    /// имеет приоритет даже при одновременной ручной остановке.
    pub(crate) fn record(self, config: &AppConfig) -> Result<Captured> {
        let result = monitor::record(
            &self.receiver,
            &self.control,
            self.format,
            self.started,
            config,
        );
        drop(self.stream);
        self.control.check()?;
        result
    }
}

fn build_stream<T: SizedSample + Copy>(
    device: &Device,
    config: &StreamConfig,
    control: &CaptureControl,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let samples = control.clone();
    let errors = control.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let pcm = data.iter().copied().map(f32::from_sample).collect();
                samples.send(Input::Samples(pcm));
            },
            move |err| {
                errors.fail();
                tracing::error!(error = %err, "audio stream error");
            },
            None,
        )
        .map_err(|e| AudioError::CaptureFailed(e.to_string()))
}
