use newsletter_lib::app::config::settings::get_configuration;
use uuid::Uuid;
use newsletter_lib::app::application::Application;

#[derive(Debug)]
pub struct TestApp {
    pub address: String,
}

impl TestApp {
    pub fn get_address(&self) -> String {
        self.address.clone()
    }
}

pub async fn spawn_app() -> TestApp {
    let configuration = {
        let mut c = get_configuration().expect("Failed to read configuration.");
        c.database.database_name = Uuid::new_v4().to_string();
        c.application.port = 0;
        c
    };

    let application:Application = Application::build(configuration.clone())
        .await
        .expect("Failed to build application.");

    let address = format!("http://127.0.0.1:{}", application.port());

    let _ = tokio::spawn(application.run());

    // Wait for the server to be ready before proceeding
    let client = reqwest::Client::new();
    for _ in 0..50 {
        if let Ok(resp) = client
            .get(&format!("{}/health", &address))
            .send()
            .await
        {
            if resp.status().is_success() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    TestApp { address }
}