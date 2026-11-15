use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use jarida_lib::infra::clients::object_storage::s3::{S3Config, S3ObjectStorage};
use secrecy::SecretString;
use std::sync::Arc;
use testcontainers_modules::minio::MinIO;
use testcontainers_modules::testcontainers::ContainerAsync;
use testcontainers_modules::testcontainers::runners::AsyncRunner;

/// The MinIO image's default root credentials.
const ACCESS_KEY: &str = "minioadmin";
const SECRET_KEY: &str = "minioadmin";
const REGION: &str = "us-east-1";
pub const BUCKET: &str = "jarida-test-media";

/// A MinIO container with one empty bucket. Each `TestStorage` owns its own container, so tests
/// are isolated; it stops when the last clone is dropped.
#[derive(Clone, Debug)]
pub struct TestStorage {
    endpoint: String,
    _container: Arc<ContainerAsync<MinIO>>,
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

/// Starts a MinIO container and creates the test bucket.
pub async fn spawn_storage() -> TestStorage {
    let container = MinIO::default()
        .start()
        .await
        .expect("Failed to start MinIO container");
    let host = container
        .get_host()
        .await
        .expect("Failed to get container host");
    let port = container
        .get_host_port_ipv4(9000)
        .await
        .expect("Failed to get container port");
    let endpoint = format!("http://{host}:{port}");

    admin_client(&endpoint)
        .create_bucket()
        .bucket(BUCKET)
        .send()
        .await
        .expect("Failed to create the test bucket");

    TestStorage {
        endpoint,
        _container: Arc::new(container),
    }
}
