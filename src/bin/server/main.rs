use jarida_lib::app::application::Application;
use jarida_lib::app::config::settings::get_configuration;
use jarida_lib::infra::telemetry::logging::setup_logging;

#[tokio::main]
async fn main() -> Result<(), std::io::Error> {
    let configuration = get_configuration().expect("Failed to read configuration");
    setup_logging(configuration.clone());

    let application = Application::build(configuration).await?;
    application.run().await?;
    Ok(())
}
