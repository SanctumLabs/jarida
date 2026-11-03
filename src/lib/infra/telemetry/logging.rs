use crate::app::config::settings::Settings;
use tracing::Subscriber;
use tracing::subscriber::set_global_default;
use tracing_bunyan_formatter::{BunyanFormattingLayer, JsonStorageLayer};
use tracing_log::LogTracer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{EnvFilter, Registry};

/// Composes a tracing subscriber from several layers.
///
/// This function sets up a "Registry" that combines:
/// 1. **EnvFilter**: To filter logs based on level (e.g., `info`, `debug`) via environment variables.
/// 2. **JsonStorageLayer**: To process and store contextual metadata for Bunyan formatting.
/// 3. **BunyanFormattingLayer**: To output logs in a JSON format compatible with the Bunyan CLI.
///
/// # Generic Parameters
/// * `Sink`: A type that implements [`MakeWriter`]. This determines where logs are sent
///   (e.g., `std::io::stdout` for production or `std::io::sink` for tests).
///
/// # Arguments
/// * `name`: The application name included in every log record.
/// * `env_filter`: The default log level if none is provided via the `RUST_LOG` environment variable.
/// * `sink`: The output destination for the logs.
pub fn get_logger_subscriber<Sink>(
    name: String,
    env_filter: String,
    sink: Sink,
) -> impl Subscriber + Send + Sync
where
    Sink: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    // Fallback to the provided default if RUST_LOG is not set
    let env_filter = EnvFilter::try_from_default_env().unwrap_or(EnvFilter::new(env_filter));

    let formatting_layer = BunyanFormattingLayer::new(name, sink);

    Registry::default()
        .with(env_filter)
        .with(JsonStorageLayer)
        .with(formatting_layer)
}

/// Initializes the global logging and tracing system.
///
/// This function should be called **only once**, early in the application's entry point
/// (usually at the start of `main`).
///
/// 1. Redirects all legacy `log` crate records to the `tracing` subscriber.
/// 2. Sets the provided subscriber as the global default for the application.
///
/// # Panics
/// Panics if a global subscriber or logger has already been initialized.
pub fn init_logger_subscriber(subscriber: impl Subscriber + Send + Sync) {
    // Redirect all standard 'log' events to our tracing stack
    LogTracer::init().expect("Failed to set logger");
    // Set the composed registry as the global default
    set_global_default(subscriber).expect("Failed to set subscriber");
}

/// Initializes logging for the server: JSON to stdout, filtered by `RUST_LOG` when set, otherwise
/// by `telemetry.level`. Tests set up their own subscriber (see `tests/conf/test_app.rs`).
pub fn setup_logging(configuration: &Settings) {
    let subscriber = get_logger_subscriber(
        configuration.application.name.clone(),
        configuration.telemetry.level.clone(),
        std::io::stdout,
    );
    init_logger_subscriber(subscriber);
}
