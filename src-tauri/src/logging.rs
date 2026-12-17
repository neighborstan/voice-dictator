use tracing_appender::rolling;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::fmt;
use tracing_subscriber::prelude::*;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::EnvFilter;

/// Сторонние HTTP/IPC-библиотеки могут выводить заголовки и сырые данные
/// до обработки нашим кодом. Этот фильтр действует и при RUST_LOG=trace.
fn application_log(metadata: &tracing::Metadata<'_>) -> bool {
    let target = metadata.target();
    target == env!("CARGO_CRATE_NAME")
        || target.starts_with(concat!(env!("CARGO_CRATE_NAME"), "::"))
}

fn registry(filter: EnvFilter) -> impl tracing::Subscriber + for<'a> LookupSpan<'a> + Send + Sync {
    tracing_subscriber::registry()
        .with(filter_fn(application_log))
        .with(filter)
}

/// Инициализирует систему логирования.
///
/// Настраивает tracing-subscriber с выводом в файл (ротация по дням)
/// и в stdout (только в debug-сборке).
/// Уровень по умолчанию: info, переопределяется через RUST_LOG.
pub fn init_logging() {
    let app_name = "voicedictator";

    let log_dir = dirs::data_local_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(app_name)
        .join("logs");

    let file_appender = rolling::daily(&log_dir, "voicedictator.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    // _guard must be kept alive for the lifetime of the application.
    // We leak it intentionally to avoid dropping the writer.
    std::mem::forget(_guard);

    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let file_layer = fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true)
        .with_thread_ids(false);

    let registry = registry(env_filter).with(file_layer);

    #[cfg(debug_assertions)]
    {
        let stdout_layer = fmt::layer().with_target(true).with_thread_ids(false);
        registry.with(stdout_layer).init();
    }

    #[cfg(not(debug_assertions))]
    {
        registry.init();
    }
}

#[cfg(test)]
mod tests;
