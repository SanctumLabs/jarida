use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use jarida_lib::infra::storage::s3::{S3Config, S3ObjectStorage};
use secrecy::SecretString;
use std::sync::Arc;
use std::time::Duration;
use testcontainers_modules::testcontainers::core::{ContainerPort, WaitFor};
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, GenericImage, ImageExt};

/// Ministack, the AWS emulator `compose.yaml` runs for local development. Keep the tag in step
/// with it. Docker pulls it from Docker Hub the first time a test runs.
const IMAGE: &str = "ministackorg/ministack";
const IMAGE_TAG: &str = "1.5.43";
/// The port Ministack serves every AWS API on.
const PORT: u16 = 4566;
/// Ministack accepts any credentials; these match the ones in `configuration/local.yaml`.
const ACCESS_KEY: &str = "test";
const SECRET_KEY: &str = "test";
const REGION: &str = "us-east-1";
pub const BUCKET: &str = "jarida-test-media";

/// A Ministack container with one empty bucket. Each `TestStorage` owns its own container, so tests
/// are isolated; it stops when the last clone is dropped.
#[derive(Clone, Debug)]
pub struct TestStorage {
    endpoint: String,
    _container: Arc<ContainerAsync<GenericImage>>,
}

impl TestStorage {
    /// The settings the application under test connects with.
    pub fn config(&self) -> S3Config {
        S3Config {
            endpoint: Some(self.endpoint.clone()),
            region: REGION.to_string(),
            bucket: BUCKET.to_string(),
            force_path_style: true,
            access_key_id: SecretString::from(ACCESS_KEY),
            secret_access_key: SecretString::from(SECRET_KEY),
        }
    }

    /// The bucket's URL: what `storage.cdn_base_url` is set to, so an object is at
    /// `<public_base_url>/<key>`.
    pub fn public_base_url(&self) -> String {
        format!("{}/{BUCKET}", self.endpoint)
    }

    pub fn client(&self) -> S3ObjectStorage {
        S3ObjectStorage::new(self.config())
    }

    /// A raw SDK client with the root credentials, for arranging and asserting on objects
    /// without going through the code under test.
    pub fn admin(&self) -> aws_sdk_s3::Client {
        admin_client(&self.endpoint)
    }
}

fn admin_client(endpoint: &str) -> aws_sdk_s3::Client {
    let config = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(REGION))
        .endpoint_url(endpoint)
        .force_path_style(true)
        .credentials_provider(Credentials::new(ACCESS_KEY, SECRET_KEY, None, None, "test"))
        .build();
    aws_sdk_s3::Client::from_conf(config)
}

/// Starts a Ministack container and creates the test bucket.
pub async fn spawn_storage() -> TestStorage {
    let container = GenericImage::new(IMAGE, IMAGE_TAG)
        .with_exposed_port(ContainerPort::Tcp(PORT))
        // Ministack logs "Ready" a moment before its server accepts connections, and this line
        // (to stderr) after.
        .with_wait_for(WaitFor::message_on_stderr("Running on http"))
        // Only S3 is used, so skip starting the other services.
        .with_env_var("SERVICES", "s3")
        .start()
        .await
        .expect("Failed to start Ministack container");
    let host = container
        .get_host()
        .await
        .expect("Failed to get container host");
    let port = container
        .get_host_port_ipv4(PORT)
        .await
        .expect("Failed to get container port");
    let endpoint = format!("http://{host}:{port}");

    // The port is published before Ministack accepts on it, so the first calls can be reset.
    let admin = admin_client(&endpoint);
    let mut attempt = 0;
    loop {
        attempt += 1;
        match admin.create_bucket().bucket(BUCKET).send().await {
            Ok(_) => break,
            Err(e) if attempt < 20 => {
                tracing::debug!("Ministack is not ready for the test bucket yet: {e}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => panic!("Failed to create the test bucket: {e:?}"),
        }
    }

    TestStorage {
        endpoint,
        _container: Arc::new(container),
    }
}
