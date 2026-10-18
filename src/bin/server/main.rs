use newsletter_lib::app::application::Application;
use newsletter_lib::app::config::settings::get_configuration;

#[tokio::main]
async fn main() -> Result<(), std::io::Error> {
    let configuration = get_configuration().expect("Failed to read configuration");
    let application = Application::build(configuration).await?;
    application.run().await?;
    Ok(())
}
