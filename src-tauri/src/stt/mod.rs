pub mod offline_whisper;
pub mod openai;

use std::sync::Arc;

use tokio::task::JoinSet;

pub use self::openai::OpenAiSttClient;
use crate::api::ApiError;

/// Ошибки STT-модуля.
#[derive(Debug, Clone, thiserror::Error)]
pub enum SttError {
    #[error(transparent)]
    Api(#[from] ApiError),

    #[error("transcription worker failed")]
    WorkerFailed,

    #[error("encoding failed: {0}")]
    EncodingFailed(String),
}

pub type Result<T> = std::result::Result<T, SttError>;

/// Контракт для провайдеров распознавания речи.
///
/// Позволяет подменять реализацию (online/offline) через generics.
pub trait SttProvider: Send + Sync {
    fn transcribe(
        &self,
        audio: &[u8],
        language: Option<&str>,
    ) -> impl std::future::Future<Output = Result<String>> + Send;
}

/// Один фрагмент аудио для отправки в STT.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub struct AudioChunk<'a> {
    pub samples: &'a [f32],
}

/// Overlap между чанками (секунды).
const CHUNK_OVERLAP_SEC: f32 = 1.5;

/// Остаток короче этого порога присоединяем к текущему фрагменту.
const MIN_CHUNK_SEC: f32 = 5.0;

/// Максимальная длительность одного чанка по умолчанию (секунды).
const DEFAULT_MAX_CHUNK_SEC: u32 = 30;

/// Максимальное количество параллельных запросов на одну диктовку.
const MAX_CONCURRENT_STT_CHUNKS: u32 = 3;

/// Начало зоны поиска тихого места для разреза (проценты от длины чанка).
/// Ищем тишину в последних (100 - QUIET_SEARCH_START_PERCENT)% чанка.
const QUIET_SEARCH_START_PERCENT: usize = 70;

/// Размер окна RMS-анализа энергии (миллисекунды).
const RMS_WINDOW_MS: u32 = 20;

/// Высокоуровневая функция: кодирует PCM в OGG/Opus и транскрибирует.
///
/// Если аудио укладывается в один чанк, кодирует и отправляет как есть.
/// Для длинных записей: разбивает на чанки, кодирует каждый последовательно,
/// транскрибирует до трёх одновременно и собирает текст в исходном порядке.
pub async fn transcribe_audio<P: SttProvider + 'static>(
    provider: Arc<P>,
    samples: &[f32],
    sample_rate: u32,
    language: Option<&str>,
    max_chunk_sec: Option<u32>,
    max_concurrent: Option<u32>,
) -> Result<String> {
    if sample_rate == 0 {
        return Err(SttError::EncodingFailed(
            "sample_rate must be > 0".to_string(),
        ));
    }

    let max_sec = max_chunk_sec.unwrap_or(DEFAULT_MAX_CHUNK_SEC).max(1);
    let max_chunk_samples = (max_sec as usize).saturating_mul(sample_rate as usize);

    // Короткое аудио: один чанк, без параллелизма
    if samples.len() <= max_chunk_samples {
        let encoded = crate::audio::encode::encode_ogg_opus(samples, sample_rate)
            .map_err(|e| SttError::EncodingFailed(e.to_string()))?;
        return provider.transcribe(&encoded, language).await;
    }

    tracing::info!(
        "Splitting {:.1}s of audio with a target window of {}s",
        samples.len() as f32 / sample_rate as f32,
        max_sec
    );

    let chunks = chunk_audio(samples, sample_rate, max_sec);
    let chunk_count = chunks.len();
    tracing::info!("Split into {chunk_count} chunks");

    // Кодирование чанков последовательно (CPU-bound, быстрое)
    let mut encoded_chunks = Vec::with_capacity(chunk_count);
    for (i, chunk) in chunks.iter().enumerate() {
        let encoded = crate::audio::encode::encode_ogg_opus(chunk.samples, sample_rate)
            .map_err(|e| SttError::EncodingFailed(e.to_string()))?;
        tracing::debug!(
            "Encoded chunk {}/{} ({:.1}s, {} bytes OGG)",
            i + 1,
            chunk_count,
            chunk.samples.len() as f32 / sample_rate as f32,
            encoded.len()
        );
        encoded_chunks.push(encoded);
    }

    transcribe_chunks(provider, encoded_chunks, language, max_concurrent).await
}

async fn transcribe_chunks<P: SttProvider + 'static>(
    provider: Arc<P>,
    encoded_chunks: Vec<Vec<u8>>,
    language: Option<&str>,
    max_concurrent: Option<u32>,
) -> Result<String> {
    let concurrent = max_concurrent
        .unwrap_or(MAX_CONCURRENT_STT_CHUNKS)
        .clamp(1, MAX_CONCURRENT_STT_CHUNKS) as usize;
    let chunk_count = encoded_chunks.len();
    let mut pending = encoded_chunks.into_iter().enumerate();
    let mut texts = vec![String::new(); chunk_count];
    let mut join_set = JoinSet::new();
    loop {
        // Следующий фрагмент уходит лишь после успешного ответа. При ошибке
        // выход из функции уничтожает JoinSet и отменяет оставшиеся запросы.
        for (idx, encoded) in pending.by_ref().take(concurrent - join_set.len()) {
            let provider = Arc::clone(&provider);
            let lang = language.map(str::to_owned);
            join_set.spawn(async move {
                tracing::debug!("chunk {idx} started upload");
                let start = std::time::Instant::now();
                let text = provider.transcribe(&encoded, lang.as_deref()).await?;
                tracing::debug!(
                    "chunk {idx} transcribed in {}ms",
                    start.elapsed().as_millis()
                );
                Ok::<_, SttError>((idx, text.trim().to_owned()))
            });
        }

        let Some(result) = join_set.join_next().await else {
            break;
        };
        let (idx, text) = result.map_err(|_| SttError::WorkerFailed)??;
        texts[idx] = text;
    }

    texts.retain(|text| !text.is_empty());
    tracing::info!(
        "all {chunk_count} chunks complete, {} non-empty texts",
        texts.len()
    );

    Ok(deduplicate_overlap_texts(&texts))
}

/// Разбивает аудио на чанки подходящего размера.
///
/// Пытается резать по тихим местам (минимум энергии).
/// Если тихих мест нет, режет по таймеру с overlap.
pub fn chunk_audio(samples: &[f32], sample_rate: u32, max_chunk_sec: u32) -> Vec<AudioChunk<'_>> {
    if sample_rate == 0 || max_chunk_sec == 0 {
        tracing::warn!(
            "Invalid chunking params (sample_rate={sample_rate}, max_chunk_sec={max_chunk_sec}), \
             returning audio as single chunk"
        );
        return vec![AudioChunk { samples }];
    }

    let max_chunk_samples = (max_chunk_sec as usize).saturating_mul(sample_rate as usize);

    if samples.len() <= max_chunk_samples {
        return vec![AudioChunk { samples }];
    }

    let overlap_samples = (CHUNK_OVERLAP_SEC * sample_rate as f32) as usize;
    let min_chunk_samples = (MIN_CHUNK_SEC * sample_rate as f32) as usize;
    let mut chunks = Vec::new();
    let mut offset = 0;

    while offset < samples.len() {
        let remaining = samples.len() - offset;

        if remaining <= max_chunk_samples {
            chunks.push(AudioChunk {
                samples: &samples[offset..],
            });
            break;
        }

        // Ищем тихое место в последних 30% окна чанка
        let search_start = offset + max_chunk_samples * QUIET_SEARCH_START_PERCENT / 100;
        let search_end = offset + max_chunk_samples;

        let split_point = find_quiet_split_point(&samples[search_start..search_end], sample_rate)
            .map(|p| search_start + p)
            .unwrap_or(search_end);

        // Не создаем слишком маленький хвостик
        let actual_end = if samples.len() - split_point < min_chunk_samples {
            samples.len()
        } else {
            split_point
        };

        chunks.push(AudioChunk {
            samples: &samples[offset..actual_end],
        });

        if actual_end >= samples.len() {
            break;
        }

        // При коротких окнах даже найденная граница может быть ближе 1,5 с.
        // Оставляем минимум половину фрагмента для продвижения вперёд.
        let overlap = overlap_samples.min((actual_end - offset) / 2);
        let next_offset = actual_end - overlap;
        debug_assert!(next_offset > offset);
        offset = next_offset;
    }

    chunks
}

/// Ищет точку с минимальной энергией (тихий момент) в сегменте.
///
/// Анализирует окна по 20ms с шагом 10ms. Возвращает смещение внутри `segment`.
fn find_quiet_split_point(segment: &[f32], sample_rate: u32) -> Option<usize> {
    let window_size = (u64::from(sample_rate) * u64::from(RMS_WINDOW_MS) / 1000) as usize;
    if window_size < 2 || segment.len() < window_size * 2 {
        return None;
    }

    let mut min_energy = f32::MAX;
    let mut min_pos = 0;
    let step = window_size / 2;

    for start in (0..segment.len().saturating_sub(window_size)).step_by(step) {
        let window = &segment[start..start + window_size];
        let energy: f32 = window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32;

        if energy < min_energy {
            min_energy = energy;
            min_pos = start + window_size / 2;
        }
    }

    Some(min_pos)
}

/// Склеивает тексты из overlapping чанков с простой дедупликацией.
///
/// Если последние N слов предыдущего текста совпадают с первыми N слов следующего,
/// дубликат удаляется (проверяет 2-5 слов, case-insensitive).
fn deduplicate_overlap_texts(texts: &[String]) -> String {
    if texts.is_empty() {
        return String::new();
    }
    if texts.len() == 1 {
        return texts[0].clone();
    }

    let mut result = texts[0].clone();

    for next in &texts[1..] {
        let overlap_words = find_text_overlap(&result, next);
        if overlap_words > 0 {
            let remaining: String = next
                .split_whitespace()
                .skip(overlap_words)
                .collect::<Vec<_>>()
                .join(" ");
            if !remaining.is_empty() {
                result.push(' ');
                result.push_str(&remaining);
            }
        } else {
            result.push(' ');
            result.push_str(next);
        }
    }

    result
}

/// Ищет overlap между концом `prev` и началом `next` (2-5 слов).
///
/// Возвращает количество совпавших слов (0 если overlap не найден).
fn find_text_overlap(prev: &str, next: &str) -> usize {
    let prev_words: Vec<&str> = prev.split_whitespace().collect();
    let next_words: Vec<&str> = next.split_whitespace().collect();

    let max_check = prev_words.len().min(next_words.len()).min(5);

    for n in (2..=max_check).rev() {
        let prev_tail = &prev_words[prev_words.len() - n..];
        let next_head = &next_words[..n];

        if prev_tail
            .iter()
            .zip(next_head.iter())
            .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
        {
            return n;
        }
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Тестовый провайдер STT, возвращает заданные тексты по порядку.
    struct StubSttProvider {
        responses: Vec<std::result::Result<String, SttError>>,
        call_count: Arc<AtomicUsize>,
    }

    impl StubSttProvider {
        fn with_responses(responses: Vec<std::result::Result<String, SttError>>) -> Self {
            Self {
                responses,
                call_count: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn call_count(&self) -> usize {
            self.call_count.load(Ordering::SeqCst)
        }
    }

    impl SttProvider for StubSttProvider {
        async fn transcribe(&self, _audio: &[u8], _language: Option<&str>) -> Result<String> {
            let idx = self.call_count.fetch_add(1, Ordering::SeqCst);
            if idx < self.responses.len() {
                self.responses[idx].clone()
            } else {
                Ok("default".to_string())
            }
        }
    }

    // -- chunk_audio --

    #[test]
    fn chunk_audio_should_return_single_chunk_when_audio_is_short() {
        // Given
        let sample_rate = 16_000u32;
        let samples: Vec<f32> = vec![0.1; sample_rate as usize * 10]; // 10s

        // When
        let chunks = chunk_audio(&samples, sample_rate, 25);

        // Then
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].samples.len(), samples.len());
    }

    #[test]
    fn chunk_audio_should_split_long_audio() {
        // Given
        let sample_rate = 16_000u32;
        let samples: Vec<f32> = vec![0.1; sample_rate as usize * 60]; // 60s

        // When
        let chunks = chunk_audio(&samples, sample_rate, 25);

        // Then
        assert!(
            chunks.len() >= 2,
            "expected >= 2 chunks, got {}",
            chunks.len()
        );
    }

    #[test]
    fn chunk_audio_should_return_single_chunk_for_empty_audio() {
        // Given / When
        let chunks = chunk_audio(&[], 16_000, 25);

        // Then
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].samples.is_empty());
    }

    #[test]
    fn chunk_audio_should_fold_in_only_tails_shorter_than_five_seconds() {
        // Одно тихое окно 20 мс с центром ровно на 28-й секунде.
        let split = 28 * 16_000;
        let mut samples = vec![0.5; split + 5 * 16_000];
        samples[split - 160..split + 160].fill(0.0);

        let shorter = &samples[..samples.len() - 1];
        let merged = chunk_audio(shorter, 16_000, 30);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].samples.len(), shorter.len());

        let separate = chunk_audio(&samples, 16_000, 30);
        assert_eq!(separate.len(), 2);
        assert_eq!(separate[0].samples.len(), split);
        assert_eq!(separate[1].samples.len(), 5 * 16_000 + 24_000);
    }

    #[test]
    fn chunk_audio_should_advance_and_cover_a_full_minute_even_for_small_windows() {
        // На ровном сигнале первая точка разреза для окон 1 и 2 с ближе
        // стандартного перекрытия. Проверяем позиции срезов в исходном буфере.
        let samples = vec![0.1; 16_000 * 60];
        let source = samples.as_ptr_range();
        for seconds in [0, 1, 2, 30] {
            let chunks = chunk_audio(&samples, 16_000, seconds);
            assert!(
                chunks.len() <= 180,
                "window {seconds}s made too many chunks"
            );
            if seconds == 0 {
                assert_eq!(chunks.len(), 1);
            } else {
                assert!(chunks.len() > 1);
            }
            assert_eq!(chunks[0].samples.as_ptr(), source.start);
            assert_eq!(
                chunks.last().unwrap().samples.as_ptr_range().end,
                source.end
            );
            for pair in chunks.windows(2) {
                let prev = pair[0].samples.as_ptr_range();
                let next = pair[1].samples.as_ptr_range();
                assert!(next.start > prev.start && next.start <= prev.end);
                assert!(next.end > prev.end);
                if seconds == 30 {
                    let overlap = &pair[0].samples[pair[0].samples.len() - 24_000..];
                    assert!(std::ptr::eq(overlap, &pair[1].samples[..24_000]));
                }
            }
        }
    }

    #[test]
    fn chunk_audio_should_use_timer_if_rms_step_would_be_zero() {
        for rate in [1, 49, 50, 99] {
            let samples = vec![0.0; 10 * rate as usize];
            let chunks = chunk_audio(&samples, rate, 1);
            assert_eq!(chunks[0].samples.len(), rate as usize);
            assert_eq!(
                chunks.last().unwrap().samples.as_ptr_range().end,
                samples.as_ptr_range().end
            );
        }
    }

    // -- find_quiet_split_point --

    #[test]
    fn find_quiet_split_point_should_find_silent_region() {
        // Given: loud - silent - loud
        let sample_rate = 16_000u32;
        let window = sample_rate as usize / 50; // 20ms = 320 samples
        let mut segment = vec![0.5f32; window * 10];
        for s in &mut segment[window * 4..window * 6] {
            *s = 0.001;
        }

        // When
        let split = find_quiet_split_point(&segment, sample_rate);

        // Then
        assert!(split.is_some());
        let pos = split.unwrap();
        assert!(
            pos >= window * 3 && pos <= window * 7,
            "split at {pos}, expected in [{}, {}]",
            window * 3,
            window * 7,
        );
    }

    #[test]
    fn find_quiet_split_point_should_return_none_for_short_segment() {
        // Given
        let segment = vec![0.1f32; 100];

        // When / Then
        assert!(find_quiet_split_point(&segment, 16_000).is_none());
    }

    // -- deduplicate_overlap_texts --

    #[test]
    fn deduplicate_should_return_empty_for_no_texts() {
        assert_eq!(deduplicate_overlap_texts(&[]), "");
    }

    #[test]
    fn deduplicate_should_return_single_text_as_is() {
        let texts = vec!["hello world".to_string()];
        assert_eq!(deduplicate_overlap_texts(&texts), "hello world");
    }

    #[test]
    fn deduplicate_should_concatenate_without_overlap() {
        let texts = vec!["hello world".to_string(), "foo bar".to_string()];
        assert_eq!(deduplicate_overlap_texts(&texts), "hello world foo bar");
    }

    #[test]
    fn deduplicate_should_remove_overlapping_words() {
        // Given
        let texts = vec![
            "the quick brown fox".to_string(),
            "brown fox jumps over".to_string(),
        ];

        // When / Then
        assert_eq!(
            deduplicate_overlap_texts(&texts),
            "the quick brown fox jumps over"
        );
    }

    #[test]
    fn deduplicate_should_be_case_insensitive() {
        let texts = vec!["Hello World".to_string(), "hello world again".to_string()];
        assert_eq!(deduplicate_overlap_texts(&texts), "Hello World again");
    }

    #[test]
    fn deduplicate_should_handle_three_chunks() {
        let texts = vec![
            "aaa bbb ccc ddd".to_string(),
            "ccc ddd eee fff".to_string(),
            "eee fff ggg hhh".to_string(),
        ];
        assert_eq!(
            deduplicate_overlap_texts(&texts),
            "aaa bbb ccc ddd eee fff ggg hhh"
        );
    }

    // -- find_text_overlap --

    #[test]
    fn find_overlap_should_return_zero_for_no_overlap() {
        assert_eq!(find_text_overlap("hello world", "foo bar"), 0);
    }

    #[test]
    fn find_overlap_should_detect_two_word_overlap() {
        assert_eq!(find_text_overlap("a b c d", "c d e f"), 2);
    }

    #[test]
    fn find_overlap_should_detect_three_word_overlap() {
        assert_eq!(find_text_overlap("a b c d e", "c d e f g"), 3);
    }

    #[test]
    fn find_overlap_should_not_detect_single_word() {
        assert_eq!(find_text_overlap("hello world", "world foo"), 0);
    }

    #[test]
    fn find_overlap_should_prefer_longer_match() {
        assert_eq!(find_text_overlap("x a b c", "a b c y"), 3);
    }

    // -- transcribe_audio --

    #[tokio::test]
    async fn transcribe_audio_should_use_single_request_for_short_audio() {
        // Given
        let provider = Arc::new(StubSttProvider::with_responses(vec![Ok(
            "hello world".to_string()
        )]));
        let samples = vec![0.1f32; 16_000 * 5]; // 5s

        // When
        let result = transcribe_audio(
            Arc::clone(&provider),
            &samples,
            16_000,
            None,
            Some(25),
            None,
        )
        .await;

        // Then
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "hello world");
        assert_eq!(provider.call_count(), 1);
    }

    #[tokio::test]
    async fn transcribe_audio_should_split_long_audio() {
        // Given
        let provider = Arc::new(StubSttProvider::with_responses(vec![
            Ok("first part".to_string()),
            Ok("second part".to_string()),
            Ok("third part".to_string()),
            Ok("fourth part".to_string()),
        ]));
        let samples = vec![0.1f32; 16_000 * 60]; // 60s

        // When
        let result = transcribe_audio(
            Arc::clone(&provider),
            &samples,
            16_000,
            None,
            Some(25),
            None,
        )
        .await;

        // Then
        let text = result.unwrap();
        assert_eq!(provider.call_count(), 4);
        for part in ["first part", "second part", "third part", "fourth part"] {
            assert_eq!(text.matches(part).count(), 1);
        }
    }

    #[tokio::test]
    async fn transcribe_audio_should_propagate_provider_error() {
        // Given
        let provider = Arc::new(StubSttProvider::with_responses(vec![Err(
            ApiError::AuthFailed.into(),
        )]));
        let samples = vec![0.1f32; 16_000 * 5];

        // When
        let result = transcribe_audio(
            Arc::clone(&provider),
            &samples,
            16_000,
            None,
            Some(25),
            None,
        )
        .await;

        // Then
        assert!(matches!(
            result.unwrap_err(),
            SttError::Api(ApiError::AuthFailed)
        ));
    }

    #[tokio::test]
    async fn transcribe_chunks_should_skip_empty_results_and_deduplicate_the_join() {
        let provider = Arc::new(StubSttProvider::with_responses(vec![
            Ok(" Наш план работ  ".to_string()),
            Ok(" \n\t ".to_string()),
            Ok("ПЛАН работ готов".to_string()),
            Ok("  к проверке. ".to_string()),
        ]));
        let text = transcribe_chunks(provider, vec![vec![0]; 4], None, Some(1))
            .await
            .unwrap();
        assert_eq!(text, "Наш план работ готов к проверке.");
    }

    // -- SttError --

    #[test]
    fn stt_error_should_display_correctly() {
        let error = ApiError::Http { status: 500 };
        assert_eq!(SttError::from(error).to_string(), error.to_string());
        assert_eq!(
            SttError::WorkerFailed.to_string(),
            "transcription worker failed"
        );
    }

    // -- guard: invalid params --

    #[test]
    fn chunk_audio_should_return_single_chunk_when_max_chunk_sec_is_zero() {
        // Given: invalid max_chunk_sec = 0
        let samples = vec![0.1f32; 16_000 * 10];

        // When
        let chunks = chunk_audio(&samples, 16_000, 0);

        // Then: returns all audio as one chunk (fallback, no infinite loop)
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].samples.len(), samples.len());
    }

    #[test]
    fn chunk_audio_should_return_single_chunk_when_sample_rate_is_zero() {
        // Given: invalid sample_rate = 0
        let samples = vec![0.1f32; 1000];

        // When
        let chunks = chunk_audio(&samples, 0, 25);

        // Then: returns all audio as one chunk (fallback, no infinite loop)
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].samples.len(), samples.len());
    }

    #[tokio::test]
    async fn transcribe_audio_should_fail_when_sample_rate_is_zero() {
        // Given
        let provider = Arc::new(StubSttProvider::with_responses(vec![Ok(
            "unused".to_string()
        )]));
        let samples = vec![0.1f32; 1000];

        // When
        let result = transcribe_audio(Arc::clone(&provider), &samples, 0, None, None, None).await;

        // Then
        assert!(matches!(result.unwrap_err(), SttError::EncodingFailed(_)));
    }

    #[tokio::test]
    async fn transcribe_audio_should_clamp_max_chunk_sec_zero_to_one() {
        // Given: max_chunk_sec = 0 should be clamped to 1, not cause infinite loop
        let provider = Arc::new(StubSttProvider::with_responses(vec![
            Ok("a".to_string()),
            Ok("b".to_string()),
        ]));
        // После первого разреза остаётся больше 5 с, срабатывает переход к следующему.
        let samples = vec![0.1f32; 16_000 * 6];

        // When
        let result = transcribe_audio(
            Arc::clone(&provider),
            &samples,
            16_000,
            None,
            Some(0),
            Some(1),
        )
        .await;

        // Then: should complete without hanging
        assert_eq!(result.unwrap(), "a b");
        assert_eq!(provider.call_count(), 2);
    }

    // -- parallel transcribe --

    /// Первым байтом тестового фрагмента задаём его индекс. Порядок запуска
    /// задач не влияет на то, какой ответ относится к какому фрагменту.
    struct OrderedReplies {
        order: [u8; 3],
        ready: [tokio::sync::Notify; 3],
    }

    impl SttProvider for OrderedReplies {
        async fn transcribe(&self, audio: &[u8], _language: Option<&str>) -> Result<String> {
            let idx = audio[0];
            let turn = self.order.iter().position(|&i| i == idx).unwrap();
            if turn > 0 {
                self.ready[turn - 1].notified().await;
            }
            self.ready[turn].notify_one();
            Ok(["Начало", "Середина", "Конец"][idx as usize].into())
        }
    }

    #[tokio::test]
    async fn transcribe_chunks_should_preserve_order_when_replies_arrive_out_of_order() {
        for order in [[2, 1, 0], [2, 0, 1]] {
            let provider = Arc::new(OrderedReplies {
                order,
                ready: Default::default(),
            });
            let work = transcribe_chunks(provider, vec![vec![0], vec![1], vec![2]], None, None);
            let text = tokio::time::timeout(std::time::Duration::from_secs(3), work)
                .await
                .expect("all three chunks should run concurrently")
                .unwrap();
            assert_eq!(text, "Начало Середина Конец");
        }
    }

    #[tokio::test]
    async fn transcribe_chunks_should_not_start_a_waiting_chunk_after_an_error() {
        struct FailingBatch {
            started: AtomicUsize,
            barrier: tokio::sync::Barrier,
        }
        impl SttProvider for FailingBatch {
            async fn transcribe(&self, audio: &[u8], _language: Option<&str>) -> Result<String> {
                self.started.fetch_add(1, Ordering::SeqCst);
                self.barrier.wait().await;
                if audio[0] == 0 {
                    return Err(ApiError::AuthFailed.into());
                }
                std::future::pending().await
            }
        }

        let provider = Arc::new(FailingBatch {
            started: AtomicUsize::new(0),
            barrier: tokio::sync::Barrier::new(3),
        });
        let work = transcribe_chunks(
            Arc::clone(&provider),
            vec![vec![0], vec![1], vec![2], vec![3]],
            None,
            Some(4),
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), work)
            .await
            .expect("a failed request should cancel pending work");
        assert!(matches!(result, Err(SttError::Api(ApiError::AuthFailed))));
        assert_eq!(provider.started.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn transcribe_audio_parallel_should_fail_fast_on_first_error() {
        // Given: один из чанков вернёт ошибку
        let provider = Arc::new(StubSttProvider::with_responses(vec![
            Ok("ok-1".to_string()),
            Err(ApiError::Http { status: 500 }.into()),
            Ok("ok-3".to_string()),
            Ok("ok-4".to_string()),
        ]));
        let samples = vec![0.1f32; 16_000 * 60]; // 60s

        // When
        let result = transcribe_audio(
            Arc::clone(&provider),
            &samples,
            16_000,
            None,
            Some(25),
            Some(3),
        )
        .await;

        // Then: ошибка проброшена, не partial success
        assert!(matches!(
            result,
            Err(SttError::Api(ApiError::Http { status: 500 }))
        ));
    }
}
