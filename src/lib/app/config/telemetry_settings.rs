use serde::Deserialize;

/// Telemetry settings.
#[derive(Debug, Deserialize, Clone)]
pub struct TelemetrySettings {
    /// The log level to use for telemetry.
    pub level: String,
    /// The sink to use for telemetry. e.g. stdout
    pub sink: String,
    /// The format to use for telemetry. e.g. json
    pub format: String,
}
