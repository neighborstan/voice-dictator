use super::*;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::audio::CaptureFormat;
use crate::config::schema::AppConfig;
use crate::pipeline::{process_audio, ProcessingOutcome};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Default, Clone)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buffer {
    fn writer(&self) -> impl Fn() -> Self {
        let buffer = self.clone();
        move || buffer.clone()
    }

    fn contents(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

const KEY: &str = "PRIVATE-MARKER-KEY";
const RAW: &str = "PRIVATE-MARKER-RAW";
const EDIT: &str = "PRIVATE-MARKER-EDIT";

async fn process(server: &MockServer) -> ProcessingOutcome {
    let format = CaptureFormat {
        sample_rate: 16000,
        channels: 1,
    };
    let config = AppConfig {
        api_base_url: server.uri(),
        vad_trim_silence: false,
        enhance_enabled: true,
        retry_count: 1,
        ..AppConfig::default()
    };
    process_audio(
        &[0.2; 16000],
        &format,
        &config,
        KEY,
        &AtomicBool::new(false),
        || {},
    )
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn trace_should_keep_status_and_metrics_but_exclude_secrets_from_both_outputs() {
    // Собираем оба потока локально на текущем потоке, не затрагивая рабочий каталог журналов.
    let file = Buffer::default();
    let console = Buffer::default();
    let subscriber = registry(EnvFilter::new("trace"))
        .with(fmt::layer().with_ansi(false).with_writer(file.writer()))
        .with(fmt::layer().with_ansi(false).with_writer(console.writer()));
    // В параллельном прогоне первое событие может прийти с другого потока.
    // Учитываем и потоки без подписчика при регистрации точек трассировки,
    // чтобы tracing не кешировал их как выключенные для всей программы.
    let _other_threads = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing::trace!(target: "h2::codec", "PRIVATE-MARKER-TRANSPORT");
    tracing::trace!(target: "tauri::ipc", "PRIVATE-MARKER-IPC");

    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(400).set_body_string(format!("PRIVATE-MARKER-ECHO-400 {KEY}")),
        )
        .mount(&server)
        .await;
    let message = crate::check_key(&server.uri(), KEY).await.unwrap_err();
    assert!(message.contains("HTTP 400"));
    assert!(!message.contains("PRIVATE-MARKER"));

    Mock::given(path("/v1/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "text": RAW })))
        .mount(&server)
        .await;
    Mock::given(path("/v1/responses"))
        .respond_with(
            ResponseTemplate::new(500)
                .set_body_string(format!("PRIVATE-MARKER-ECHO-500 {RAW} {KEY}")),
        )
        .expect(2)
        .mount(&server)
        .await;
    assert!(matches!(process(&server).await,
        ProcessingOutcome::Text { original, edited: None, warning: Some(crate::api::ApiError::Http { status: 500 }) } if original == RAW));
    server.verify().await;
    server.reset().await;

    Mock::given(path("/v1/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "text": RAW })))
        .mount(&server)
        .await;
    Mock::given(path("/v1/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "output": [
                {"type":"PRIVATE-MARKER-TYPE", "status":"PRIVATE-MARKER-STATUS"},
                {"type":"message", "content":[{"type":"output_text","text":EDIT}]}
            ]
        })))
        .mount(&server)
        .await;
    assert!(
        matches!(process(&server).await, ProcessingOutcome::Text { original, edited: Some(edited), warning: None } if original == RAW && edited == EDIT)
    );

    for output in [file.contents(), console.contents()] {
        for expected in [
            "API key check failed",
            "HTTP 400",
            "HTTP 500",
            "Enhance request failed",
            "returning raw text",
            "STT complete",
            "enhance API response received",
            "samples=",
            "ms=",
        ] {
            assert!(output.contains(expected), "missing diagnostic: {expected}");
        }
        assert!(!output.contains("PRIVATE-MARKER"));
    }
}

#[tokio::test]
async fn transcription_error_for_notifications_should_include_stage_and_observed_status_only() {
    for status in [400, 200] {
        let server = MockServer::start().await;
        Mock::given(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_string(format!("PRIVATE-MARKER {RAW} {KEY}")),
            )
            .expect(1)
            .mount(&server)
            .await;
        let ProcessingOutcome::Error(issue) = process(&server).await else {
            panic!("expected failed transcription")
        };
        let message = issue.message();
        assert!(message.contains("Transcription failed"));
        assert!(message.contains(&format!("HTTP {status}")));
        assert!(!message.contains("PRIVATE-MARKER"));
    }
}
