use crate::app::config::email_settings::EmailProvider;
use crate::app::config::publisher_settings::ClientIpHeader;
use crate::app::config::settings::Settings;
use crate::domain::access::ports::access_datastore::AccessDatastorePort;
use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::publisher_service::PublisherService;
use crate::domain::access::service::AccessService;
use crate::domain::access::values::{InviteExpiry, LoginRateLimit, RefreshTokenLifetime};
use crate::domain::newsletter::newsletter_service::NewsletterService;
use crate::domain::newsletter::service::SubscriptionService;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::publishers::sign_up_ip_limit::{ClientIpSource, SignUpIpLimit};
use crate::infra::clients::http::auth::Auth;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::clients::object_storage::s3::{S3Config, S3ObjectStorage};
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::access_datastore::AccessDatastore;
use crate::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use crate::outbound::email::email_sender::EmailSender;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;
use crate::outbound::security::argon2_password_hasher::Argon2PasswordHasher;
use crate::outbound::security::jwt_access_tokens::JwtAccessTokens;
use crate::outbound::storage::newsletter_images::ObjectStorageNewsletterImages;
use crate::outbound::tokens::hmac_unsubscribe_tokens::HmacUnsubscribeTokens;
use actix_web::{App, HttpServer, dev::Server, web};
use chrono::TimeDelta;
use secrecy::ExposeSecret;
use std::net::TcpListener;
use std::time::Duration;
use tracing_actix_web::TracingLogger;

pub struct Application {
    port: u16,
    server: Server,
    /// Background work that lives as long as the server; aborted once it is dropped.
    background: BackgroundTask,
}

/// A spawned background task that is aborted when this is dropped, so it lives no longer than
/// whatever holds it.
#[derive(Debug)]
struct BackgroundTask(tokio::task::JoinHandle<()>);

impl Drop for BackgroundTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Application {
    /// Builds the application from a [`Settings`] object.
    ///
    /// This method:
    /// 1. Initializes the database connection pool.
    /// 2. Binds a [`TcpListener`] to the configured host and port.
    /// 3. Returns a configured [`Application`] instance ready to run.
    ///
    /// # Errors
    /// Returns `std::io::Error` if binding to the address fails.
    pub async fn build(configuration: Settings) -> Result<Self, std::io::Error> {
        let address = format!(
            "{}:{}",
            configuration.application.host, configuration.application.port
        );

        let listener = TcpListener::bind(address)?;

        let port = listener.local_addr()?.port();
        let (server, background) = run(listener, &configuration)?;

        Ok(Self {
            port,
            server,
            background,
        })
    }

    /// Returns the port on which the application is running.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Runs the server until it stops. The background work stops with it.
    pub async fn run(self) -> Result<(), std::io::Error> {
        let _background = self.background;
        self.server.await
    }
}

/// How often the verification requests that no longer count towards any limit are deleted.
const FORGET_VERIFICATION_REQUESTS_EVERY: Duration = Duration::from_secs(15 * 60);

/// Starts the background task that deletes, every [`FORGET_VERIFICATION_REQUESTS_EVERY`] and
/// once at startup, the verification requests from before the limit's period, so the request
/// log stays bounded. It runs until the returned [`BackgroundTask`] is dropped, which
/// [`Application::run`] does when the server stops; a failed run is logged and the next one tries
/// again.
fn forget_old_verification_requests<D, H, N>(
    publishers: web::Data<PublisherService<D, H, N>>,
) -> BackgroundTask
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    N: PublisherNotifierPort,
{
    BackgroundTask(tokio::spawn(async move {
        let mut every = tokio::time::interval(FORGET_VERIFICATION_REQUESTS_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            match publishers
                .forget_old_verification_requests(chrono::Utc::now())
                .await
            {
                Ok(forgotten) => tracing::debug!(forgotten, "forgot old verification requests"),
                Err(e) => tracing::warn!(error = ?e, "could not forget old verification requests"),
            }
        }
    }))
}

/// Configures and starts the [`HttpServer`].
///
/// This is the composition root: the one place where outbound adapters are built and handed to
/// the domain, and where domain services are handed to the inbound adapters.
///
/// # Arguments
/// * `listener`: The pre-bound TCP listener.
/// * `configuration`: Settings for the database the datastores connect to, the email provider,
///   the access service (see [`access_service`]) and the Publisher service (see
///   [`publisher_service`]).
fn run(
    listener: TcpListener,
    configuration: &Settings,
) -> Result<(Server, BackgroundTask), std::io::Error> {
    let postgres_client =
        PostgresClient::new(&configuration.database).map_err(std::io::Error::other)?;
    let health_check = web::Data::new(postgres_client.clone());
    let subscription_datastore = SubscriptionDatastore::new(postgres_client.clone());
    let email_sender = email_sender(configuration).map_err(std::io::Error::other)?;
    let confirmation_window =
        ConfirmationWindow::from_hours(configuration.subscriptions.confirmation_window_hours)
            .map_err(std::io::Error::other)?;
    let confirmation_request_limit = ConfirmationRequestLimit::new(
        configuration.subscriptions.confirmation_requests_per_period,
        configuration
            .subscriptions
            .confirmation_request_period_minutes,
    )
    .map_err(std::io::Error::other)?;
    let unsubscribe_tokens = HmacUnsubscribeTokens::new(
        configuration
            .subscriptions
            .validated_unsubscribe_secret()
            .map_err(std::io::Error::other)?,
    );
    let unsubscribe_url = configuration
        .subscriptions
        .validated_unsubscribe_url(configuration.environment)
        .map_err(std::io::Error::other)?;
    // Built once, outside the worker factory, so every worker shares the same service.
    let subscription_service = web::Data::new(SubscriptionService::new(
        subscription_datastore,
        email_sender.clone(),
        unsubscribe_tokens,
        unsubscribe_url,
        confirmation_window,
        confirmation_request_limit,
    ));

    // One hasher for both services, so its limit on concurrent hashes holds across them.
    let hasher = password_hasher(configuration).map_err(std::io::Error::other)?;
    let access_service = web::Data::new(
        access_service_with(configuration, postgres_client.clone(), hasher.clone())
            .map_err(std::io::Error::other)?,
    );
    let publisher_service = web::Data::new(
        publisher_service(
            configuration,
            postgres_client.clone(),
            hasher,
            email_sender.clone(),
        )
        .map_err(std::io::Error::other)?,
    );
    let newsletter_service = web::Data::new(
        newsletter_service(configuration, postgres_client).map_err(std::io::Error::other)?,
    );
    // One cap for every worker, shared by sign-up and resend.
    let pending_sign_ups = web::Data::new(PendingSignUps::new(
        configuration
            .publishers
            .max_pending_sign_ups()
            .map_err(std::io::Error::other)?,
    ));

    // The verification request log only matters over the limit's period; forget the rest.
    // Dropped (and so stopped) with the server, or here if the setup below fails.
    let background = forget_old_verification_requests(publisher_service.clone());

    // One per-IP limit for every worker, shared by sign-up and resend.
    let (sign_up_requests_per_ip, sign_up_ip_period) = configuration
        .publishers
        .sign_up_ip_limit()
        .map_err(std::io::Error::other)?;
    let publishers = &configuration.publishers;
    let hops = publishers
        .trusted_proxy_hops()
        .map_err(std::io::Error::other)?;
    let client_ip = match publishers.client_ip_header {
        ClientIpHeader::None => ClientIpSource::Peer,
        ClientIpHeader::XForwardedFor => ClientIpSource::XForwardedFor { hops },
        ClientIpHeader::Forwarded => ClientIpSource::Forwarded { hops },
    };
    let sign_up_ip_limit = web::Data::new(SignUpIpLimit::new(
        sign_up_requests_per_ip,
        sign_up_ip_period,
        publishers
            .max_sign_up_clients()
            .map_err(std::io::Error::other)?,
        client_ip,
    ));

    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new(move || {
        App::new()
            .wrap(TracingLogger::default())
            // .wrap(cors_settings.build_cors())
            // .app_data(token_service.clone())
            // .app_data(redis_cache.clone())
            // .app_data(rate_limiter.clone())
            // .wrap(RefreshTokenMiddleware::new())
            .service(api::ApiV1::scope(
                subscription_service.clone(),
                access_service.clone(),
                newsletter_service.clone(),
                publisher_service.clone(),
                pending_sign_ups.clone(),
                sign_up_ip_limit.clone(),
            ))
            .service(monitoring_api::MonitoringApi::scope(health_check.clone()))
        // .service(SwaggerUi::new("/swagger-ui/{_:.*}")
        //     .url("/api-docs/openapi.json", openapi.clone())
        // )
    })
    .listen(listener)?
    .run();

    Ok((server, background))
}

/// The Newsletter service: Newsletters stored through `postgres`, their images in the bucket
/// `storage` describes, and a Restore Window of `newsletters.restore_window_days`.
///
/// Building it does not reach the store: a bucket that cannot be reached fails the first image
/// operation, not startup.
///
/// # Errors
/// Returns an error if `newsletters.restore_window_days` is 0, `storage.cdn_base_url` is not an
/// absolute `http` or `https` URL without a query or fragment, `storage.access_key_id` or
/// `storage.secret_access_key` is empty, or `storage.upload_expiry_minutes` is 0 or too long to
/// count.
pub fn newsletter_service(
    configuration: &Settings,
    postgres: PostgresClient,
) -> anyhow::Result<
    NewsletterService<NewsletterDatastore, ObjectStorageNewsletterImages<S3ObjectStorage>>,
> {
    let storage = &configuration.storage;
    let restore_window = configuration.newsletters.restore_window()?;
    let cdn_base_url = storage.validated_cdn_base_url()?;
    if storage.access_key_id.expose_secret().is_empty() {
        anyhow::bail!("storage.access_key_id must not be empty");
    }
    if storage.secret_access_key.expose_secret().is_empty() {
        anyhow::bail!("storage.secret_access_key must not be empty");
    }
    if storage.upload_expiry_minutes == 0 {
        anyhow::bail!("storage.upload_expiry_minutes must be at least 1");
    }
    let upload_expiry = TimeDelta::try_minutes(i64::from(storage.upload_expiry_minutes))
        .ok_or_else(|| anyhow::anyhow!("storage.upload_expiry_minutes is too long"))?;
    let object_storage = S3ObjectStorage::new(S3Config {
        endpoint: storage.endpoint.clone(),
        region: storage.region.clone(),
        bucket: storage.bucket.clone(),
        force_path_style: storage.force_path_style,
        access_key_id: storage.access_key_id.clone(),
        secret_access_key: storage.secret_access_key.clone(),
    });
    Ok(NewsletterService::new(
        NewsletterDatastore::new(postgres),
        ObjectStorageNewsletterImages::new(object_storage, cdn_base_url, upload_expiry),
        restore_window,
        configuration.publishers.max_unreviewed_newsletters()?,
    ))
}

/// The access service the server and the command line share: Accounts, Sessions and Invites
/// stored through `postgres`, passwords hashed with argon2id, Access Tokens signed with
/// `auth.secret_key`, and Invites sent by the configured `email.provider`.
///
/// # Errors
/// Returns an error if `auth.secret_key` is shorter than 32 bytes,
/// `auth.expiration_in_minutes` is 0, `auth.invite_url` or `publishers.verification_url` is not
/// an absolute `http` or `https` URL without a fragment, or any other `auth`,
/// `password_hashing` or `email` setting is out of range.
pub fn access_service(
    configuration: &Settings,
    postgres: PostgresClient,
) -> anyhow::Result<
    AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, EmailSender>,
> {
    access_service_with(configuration, postgres, password_hasher(configuration)?)
}

/// [`access_service`], hashing with `hasher`.
fn access_service_with(
    configuration: &Settings,
    postgres: PostgresClient,
    hasher: Argon2PasswordHasher,
) -> anyhow::Result<
    AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, EmailSender>,
> {
    let auth = &configuration.auth;
    Ok(AccessService::new(
        AccessDatastore::new(postgres),
        hasher,
        JwtAccessTokens::new(auth.validated_secret()?, auth.access_token_lifetime()?),
        email_sender(configuration)?,
        LoginRateLimit::new(
            auth.login_failures_per_period,
            auth.login_failure_period_minutes,
        )?,
        InviteExpiry::from_hours(auth.invite_expiry_hours)?,
        RefreshTokenLifetime::from_days(auth.refresh_expiration_in_days)?,
    ))
}

/// The Publisher service: Publisher Accounts and Profiles stored through `postgres`, passwords
/// hashed with `hasher`, and verification and review emails sent by `notifier`, with the
/// `publishers` verification rules.
///
/// # Errors
/// Returns an error if `publishers.verification_expiry_hours` is 0 or over 720, or
/// `publishers.verification_requests_per_period` is 0, or
/// `publishers.verification_request_period_minutes` is 0 or over 1440.
pub fn publisher_service(
    configuration: &Settings,
    postgres: PostgresClient,
    hasher: Argon2PasswordHasher,
    notifier: EmailSender,
) -> anyhow::Result<PublisherService<AccessDatastore, Argon2PasswordHasher, EmailSender>> {
    let publishers = &configuration.publishers;
    Ok(PublisherService::new(
        AccessDatastore::new(postgres),
        hasher,
        notifier,
        publishers.verification_request_limit()?,
        publishers.verification_expiry()?,
    ))
}

/// The argon2id hasher the `password_hashing` settings describe.
fn password_hasher(configuration: &Settings) -> anyhow::Result<Argon2PasswordHasher> {
    let hashing = &configuration.password_hashing;
    Argon2PasswordHasher::new(
        hashing.memory_cost,
        hashing.time_cost,
        hashing.parallelism,
        hashing.max_concurrent()?,
    )
}

/// Builds the [`EmailSender`] for the configured `email.provider`, with the links its emails
/// carry: `application.base_url`, `auth.invite_url` and `publishers.verification_url`.
///
/// # Errors
/// Returns an error if `auth.invite_url` or `publishers.verification_url` is not valid for the
/// environment, if the provider is `resend` but `email.resend` is missing, or if its HTTP client
/// cannot be built.
fn email_sender(configuration: &Settings) -> Result<EmailSender, anyhow::Error> {
    let settings = &configuration.email;
    let app_base_url = configuration.application.base_url.clone();
    let invite_url = configuration
        .auth
        .validated_invite_url(configuration.environment)?;
    let verification_url = configuration
        .publishers
        .validated_verification_url(configuration.environment)?;
    match settings.provider {
        EmailProvider::Log => Ok(EmailSender::Log(LogEmailSender::new(
            app_base_url,
            invite_url,
            verification_url,
        ))),
        EmailProvider::Resend => {
            let resend = settings.resend.as_ref().ok_or_else(|| {
                anyhow::anyhow!("email.provider is resend but email.resend is not set")
            })?;
            // `timeout_milliseconds` bounds the whole send, retries included, as it always has.
            let timeout = Duration::from_millis(resend.timeout_milliseconds);
            let http_client = HttpClient::builder(resend.base_url.clone())
                .auth(Auth::Bearer(resend.api_key.clone()))
                .timeout(timeout)
                .total_timeout(timeout)
                .build()?;
            Ok(EmailSender::Resend(ResendEmailSender::new(
                http_client,
                settings.sender.clone(),
                app_base_url,
                invite_url,
                verification_url,
                settings.max_pending_sends()?,
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newsletter_service;
    use crate::app::config::settings::{Settings, get_configuration};
    use crate::infra::database::postgres_client::PostgresClient;

    type Change = fn(&mut Settings);

    fn build(change: impl FnOnce(&mut Settings)) -> anyhow::Result<()> {
        let mut configuration = get_configuration().expect("the committed configuration loads");
        change(&mut configuration);
        let postgres = PostgresClient::new(&configuration.database)?;
        newsletter_service(&configuration, postgres).map(|_| ())
    }

    /// The cleanup task stops with whatever holds it, so it does not outlive the server.
    #[tokio::test]
    async fn a_background_task_is_aborted_when_dropped() {
        let (alive, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = super::BackgroundTask(tokio::spawn(async move {
            let _alive = alive;
            std::future::pending::<()>().await;
        }));

        drop(task);

        // The sender is dropped only once the task is aborted and its future dropped.
        tokio::time::timeout(std::time::Duration::from_secs(5), stopped)
            .await
            .expect("the background task was not aborted")
            .unwrap_err();
    }

    #[actix_web::test]
    async fn the_newsletter_service_builds_from_the_committed_settings() {
        build(|_| {}).unwrap();
    }

    #[actix_web::test]
    async fn the_newsletter_service_refuses_settings_that_would_fail_later() {
        let cases: [(&str, Change); 5] = [
            ("restore_window_days", |c| {
                c.newsletters.restore_window_days = 0
            }),
            ("cdn_base_url", |c| c.storage.cdn_base_url = "cdn".into()),
            ("access_key_id", |c| c.storage.access_key_id = "".into()),
            ("secret_access_key", |c| {
                c.storage.secret_access_key = "".into()
            }),
            ("upload_expiry_minutes", |c| {
                c.storage.upload_expiry_minutes = 0
            }),
        ];
        for (setting, change) in cases {
            let error = build(change).unwrap_err();
            assert!(error.to_string().contains(setting), "{setting}: {error}");
        }
    }
}
