use crate::app::config::email_settings::EmailProvider;
use crate::app::config::issue_settings::IssueSettings;
use crate::app::config::newsletter_settings::NewsletterSettings;
use crate::app::config::outbox_settings::OutboxSettings;
use crate::app::config::publisher_settings::ClientIpHeader;
use crate::app::config::settings::Settings;
use crate::app::email_delivery::EmailDelivery;
use crate::domain::access::delivery_handler::AccessDelivery;
use crate::domain::access::ports::access_datastore::AccessDatastorePort;
use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::publisher_service::PublisherService;
use crate::domain::access::service::AccessService;
use crate::domain::access::values::{InviteExpiry, LoginRateLimit, RefreshTokenLifetime};
use crate::domain::newsletter::delivery_handler::NewsletterDelivery;
use crate::domain::newsletter::issue_delivery::IssueDelivery;
use crate::domain::newsletter::issue_fanout::IssueFanout;
use crate::domain::newsletter::issue_service::IssueService;
use crate::domain::newsletter::newsletter_purge::NewsletterPurge;
use crate::domain::newsletter::newsletter_service::NewsletterService;
use crate::domain::newsletter::service::SubscriptionService;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::outbox::dead_message_service::DeadMessageService;
use crate::domain::outbox::ports::delivery_handler::{
    BatchDeliveryHandlerPort, DeliveryHandlerPort, Serial,
};
use crate::domain::outbox::ports::message_tokens::MessageTokensPort;
use crate::domain::outbox::service::OutboxService;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::handlers::metrics::MetricsToken;
use crate::inbound::http::monitoring::monitoring_api;
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::publishers::sign_up_ip_limit::{ClientIpSource, SignUpIpLimit};
use crate::inbound::http::request_span::RedactingRootSpanBuilder;
use crate::inbound::worker::issue_fanout::run_issue_fanout;
use crate::inbound::worker::newsletter_purge::run_newsletter_purge;
use crate::inbound::worker::outbox_monitor::run_outbox_monitor;
use crate::inbound::worker::outbox_relay::{PanicIsolated, PanicIsolatedBatch, run_outbox_relay};
use crate::infra::clients::http::auth::Auth;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::database::postgres_client::PostgresClient;
use crate::infra::storage::s3::{S3Config, S3ObjectStorage};
use crate::outbound::datastore::access_datastore::AccessDatastore;
use crate::outbound::datastore::cached_issue_delivery_reads::CachedIssueDeliveryReads;
use crate::outbound::datastore::issue_datastore::IssueDatastore;
use crate::outbound::datastore::issue_delivery_datastore::IssueDeliveryDatastore;
use crate::outbound::datastore::issue_fanout_datastore::IssueFanoutDatastore;
use crate::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use crate::outbound::datastore::outbox_datastore::OutboxDatastore;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use crate::outbound::email::concurrent_issue_mailer::ConcurrentIssueMailer;
use crate::outbound::email::email_sender::EmailSender;
use crate::outbound::email::issue_email::IssueLinks;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;
use crate::outbound::outbox::access_codec::JsonAccessCodec;
use crate::outbound::outbox::newsletter_codec::JsonNewsletterCodec;
use crate::outbound::rendering::markdown_renderer::MarkdownRenderer;
use crate::outbound::security::argon2_password_hasher::Argon2PasswordHasher;
use crate::outbound::security::jwt_access_tokens::JwtAccessTokens;
use crate::outbound::storage::newsletter_images::ObjectStorageNewsletterImages;
use crate::outbound::tokens::hmac_message_tokens::HmacMessageTokens;
use crate::outbound::tokens::hmac_unsubscribe_tokens::HmacUnsubscribeTokens;
use actix_web::{App, HttpServer, dev::Server, web};
use chrono::TimeDelta;
use secrecy::ExposeSecret;
use std::net::TcpListener;
use std::num::NonZeroU32;
use std::time::Duration;
use tracing_actix_web::TracingLogger;

pub struct Application {
    port: u16,
    server: Server,
    /// Background work that lives as long as the server; aborted once it is dropped.
    background: Vec<BackgroundTask>,
    /// The outbox relay, when this instance runs one.
    relay: Option<Relay>,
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

/// The running outbox relay: its task, and the channel that tells it to stop.
#[derive(Debug)]
struct Relay {
    stop: tokio::sync::watch::Sender<bool>,
    task: BackgroundTask,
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
        let (server, background, relay) = run(listener, &configuration)?;

        Ok(Self {
            port,
            server,
            background,
            relay,
        })
    }

    /// Returns the port on which the application is running.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Runs the server, and the outbox relay beside it, until the server stops. The background
    /// work stops with it.
    ///
    /// When the server ends, the relay is told to stop and finishes its tick in hand before this
    /// returns the server's result. The relay never ends on its own; if it does (it panicked),
    /// this returns an error so the process exits and its orchestrator restarts it.
    pub async fn run(self) -> Result<(), std::io::Error> {
        let _background = self.background;
        run_with_relay(self.server, self.relay).await
    }
}

/// Awaits `server`, and `relay` beside it, as [`Application::run`] describes.
async fn run_with_relay(
    server: impl std::future::Future<Output = Result<(), std::io::Error>>,
    relay: Option<Relay>,
) -> Result<(), std::io::Error> {
    let Some(mut relay) = relay else {
        return server.await;
    };
    tokio::select! {
        result = server => {
            // A send fails only when the relay has already gone, which is what we wait for.
            let _ = relay.stop.send(true);
            if let Err(error) = (&mut relay.task.0).await {
                tracing::error!(error = ?error, "the outbox relay ended abnormally while stopping");
            }
            result
        }
        ended = &mut relay.task.0 => {
            tracing::error!(result = ?ended, "the outbox relay stopped; shutting down");
            Err(std::io::Error::other("the outbox relay stopped"))
        }
    }
}

/// How long one outbox delivery may run before it is aborted and retried: twice the send timeout,
/// which leaves room for the handler's database reads beside its send. The lease check requires
/// `lease >= 2 * batch_size * send_timeout`, so a whole batch of deliveries cut off at this deadline
/// still ends inside its lease.
fn delivery_deadline(send_timeout: Duration) -> Duration {
    send_timeout * 2
}

/// How long the log provider's send is assumed to take, for sizing the outbox lease.
const LOG_SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether this instance runs the outbox relay, warning at startup when it does not.
fn announce_relay(outbox: &OutboxSettings) -> bool {
    if !outbox.relay_enabled {
        tracing::warn!(
            "outbox relay disabled on this instance; emails will queue until an instance with the relay enabled picks them up"
        );
    }
    outbox.relay_enabled
}

/// Starts the outbox relay when `outbox.relay_enabled`: the transactional lane, and the bulk
/// lane beside it when `outbox.bulk.enabled` too. Both lanes stop on the same signal. The
/// settings of both are validated either way, so a bad lease or schedule fails startup on every
/// instance.
///
/// # Errors
/// Returns an error if a retry schedule is invalid, `outbox.poll_interval_milliseconds`,
/// `outbox.batch_size`, `outbox.bulk.batch_size` or `outbox.bulk.concurrency` is 0, a lane's
/// lease is shorter than its batch's deadline, or `outbox.token_key` is missing or shorter than
/// 32 bytes.
fn start_outbox_relay(
    configuration: &Settings,
    postgres: PostgresClient,
    email_sender: EmailSender,
    confirmation_window: ConfirmationWindow,
    unsubscribe_tokens: HmacUnsubscribeTokens,
) -> anyhow::Result<Option<Relay>> {
    let outbox = &configuration.outbox;
    let send_timeout = match configuration.email.provider {
        EmailProvider::Resend => {
            let resend = configuration.email.resend.as_ref().ok_or_else(|| {
                anyhow::anyhow!("email.provider is resend but email.resend is not set")
            })?;
            Duration::from_millis(resend.timeout_milliseconds)
        }
        EmailProvider::Log => LOG_SEND_TIMEOUT,
    };
    let schedule = outbox.retry_schedule()?;
    let lease = outbox.validated_lease(send_timeout)?;
    let bulk = &outbox.bulk;
    let bulk_schedule = outbox.bulk_retry_schedule()?;
    let bulk_lease = bulk.validated_lease(send_timeout)?;
    let poll = outbox.poll_interval()?;
    let token_key = outbox.validated_token_key()?;
    if !announce_relay(outbox) {
        return Ok(None);
    }
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let mut lanes = Vec::with_capacity(2);

    let handler = email_delivery(
        &postgres,
        email_sender.clone(),
        confirmation_window,
        token_key,
    );
    let transactional = OutboxService::new(
        OutboxDatastore::new(postgres.clone()),
        Serial(PanicIsolated::new(handler, delivery_deadline(send_timeout))),
        schedule,
        outbox.batch_size,
        lease,
    );
    lanes.push(BackgroundTask(tokio::spawn(run_outbox_relay(
        "transactional",
        transactional,
        poll,
        stopped.clone(),
    ))));

    if announce_bulk_lane(outbox) {
        let issues = issue_delivery(&postgres, email_sender, unsubscribe_tokens, outbox);
        let service = OutboxService::new(
            OutboxDatastore::new(postgres),
            PanicIsolatedBatch::new(issues, bulk.deadline(send_timeout)),
            bulk_schedule,
            bulk.batch_size,
            bulk_lease,
        )
        .refunding_throttles();
        lanes.push(BackgroundTask(tokio::spawn(run_outbox_relay(
            "bulk",
            service,
            poll,
            stopped.clone(),
        ))));
    }

    let task = BackgroundTask(tokio::spawn(supervise_lanes(lanes, stopped)));
    Ok(Some(Relay { stop, task }))
}

/// Whether this instance runs the bulk lane, warning at startup when it does not.
fn announce_bulk_lane(outbox: &OutboxSettings) -> bool {
    if !outbox.bulk.enabled {
        tracing::warn!(
            "outbox bulk lane disabled on this instance; Issue Emails will queue until an instance with it enabled picks them up"
        );
    }
    outbox.bulk.enabled
}

/// Waits for the relay's lanes. Once told to stop, it waits for every lane to finish its tick
/// in hand. A lane that ends before that (it panicked) ends this at once, aborting the others,
/// so the relay is seen to have stopped and the process restarts rather than running on with a
/// lane missing.
async fn supervise_lanes(
    mut lanes: Vec<BackgroundTask>,
    stopped: tokio::sync::watch::Receiver<bool>,
) {
    if lanes.is_empty() {
        return;
    }
    let (ended, _, rest) =
        futures_util::future::select_all(lanes.iter_mut().map(|lane| &mut lane.0)).await;
    if !*stopped.borrow() {
        tracing::error!(result = ?ended, "an outbox relay lane stopped on its own");
        return;
    }
    for lane in rest {
        if let Err(error) = lane.await {
            tracing::error!(error = ?error, "an outbox relay lane ended abnormally while stopping");
        }
    }
}

/// The bulk lane's delivery handler: Issue Emails, read through the state cache and sent
/// concurrently.
fn issue_delivery(
    postgres: &PostgresClient,
    email_sender: EmailSender,
    unsubscribe_tokens: HmacUnsubscribeTokens,
    outbox: &OutboxSettings,
) -> impl BatchDeliveryHandlerPort {
    IssueDelivery::new(
        CachedIssueDeliveryReads::new(
            IssueDeliveryDatastore::new(postgres.clone()),
            outbox.bulk.state_ttl(),
        ),
        unsubscribe_tokens,
        ConcurrentIssueMailer::new(
            email_sender,
            usize::try_from(outbox.bulk.concurrency).unwrap_or(usize::MAX),
        ),
        JsonNewsletterCodec,
    )
}

/// The relay's delivery handler, with every context handler wired to its real adapters.
fn email_delivery(
    postgres: &PostgresClient,
    email_sender: EmailSender,
    confirmation_window: ConfirmationWindow,
    token_key: secrecy::SecretString,
) -> impl DeliveryHandlerPort {
    EmailDelivery::new(
        NewsletterDelivery::new(
            SubscriptionDatastore::new(postgres.clone()),
            email_sender.clone(),
            JsonNewsletterCodec,
            confirmation_window,
        ),
        AccessDelivery::new(
            AccessDatastore::new(postgres.clone()),
            email_sender,
            JsonAccessCodec,
            HmacMessageTokens::new(token_key),
            OutboxDatastore::new(postgres.clone()),
        ),
    )
}

/// Starts the Issue fan-out worker when `issues.fanout_enabled`. The settings are validated
/// either way, so a bad chunk size or lease fails startup on every instance.
///
/// # Errors
/// Returns an error if the chunk size, poll interval or lease is invalid.
fn start_issue_fanout(
    issues: &IssueSettings,
    postgres: PostgresClient,
) -> anyhow::Result<Option<BackgroundTask>> {
    let (chunk_size, poll, lease) = issues.fanout()?;
    if !issues.fanout_enabled {
        tracing::warn!(
            "issue fan-out disabled on this instance; sent issues stay sending until an instance with it enabled picks them up"
        );
        return Ok(None);
    }
    let fanout = IssueFanout::new(
        IssueFanoutDatastore::new(postgres, JsonNewsletterCodec),
        chunk_size,
        lease,
    );
    Ok(Some(BackgroundTask(tokio::spawn(run_issue_fanout(
        fanout, poll,
    )))))
}

/// How often Newsletters past their Restore Window are purged.
const PURGE_NEWSLETTERS_EVERY: Duration = Duration::from_secs(60 * 60);

/// Subscriptions Closed per purge transaction, which holds the Newsletter's row lock.
const PURGE_CHUNK_SIZE: NonZeroU32 = NonZeroU32::new(1000).unwrap();

/// Starts the worker that purges Permanently Deleted Newsletters and Closes their Subscriptions,
/// every [`PURGE_NEWSLETTERS_EVERY`] and once at startup, when `newsletters.purge_enabled`.
///
/// # Errors
/// Returns an error if `newsletters.restore_window_days` is out of range.
fn start_newsletter_purge(
    newsletters: &NewsletterSettings,
    postgres: PostgresClient,
) -> anyhow::Result<Option<BackgroundTask>> {
    let restore_window = newsletters.restore_window()?;
    if !newsletters.purge_enabled {
        tracing::warn!(
            "newsletter purge disabled on this instance; subscriptions to permanently deleted newsletters stay open until an instance with it enabled closes them"
        );
        return Ok(None);
    }
    let purge = NewsletterPurge::new(
        NewsletterDatastore::new(postgres),
        restore_window,
        PURGE_CHUNK_SIZE,
    );
    Ok(Some(BackgroundTask(tokio::spawn(run_newsletter_purge(
        purge,
        PURGE_NEWSLETTERS_EVERY,
    )))))
}

/// How often finished outbox messages past their retention are deleted.
const FORGET_FINISHED_OUTBOX_MESSAGES_EVERY: Duration = Duration::from_secs(60 * 60);

/// Starts the background task that deletes, every [`FORGET_FINISHED_OUTBOX_MESSAGES_EVERY`] and
/// once at startup, the finished outbox messages past `outbox.settled_retention_days` (Delivered
/// and Discarded; `outbox.bulk_retention_hours` for Issue Emails) or `outbox.dead_retention_days`
/// (Dead). It runs on every instance, whether or
/// not it runs the relay; concurrent deletes are harmless. A failed run is logged and the next
/// one tries again.
///
/// # Errors
/// Returns an error if a retention is invalid.
fn forget_finished_outbox_messages(
    outbox: &OutboxSettings,
    postgres: PostgresClient,
) -> anyhow::Result<BackgroundTask> {
    let (settled_for, issues_settled_for, dead_for) = outbox.retention()?;
    let store = OutboxDatastore::new(postgres);
    Ok(BackgroundTask(tokio::spawn(async move {
        let mut every = tokio::time::interval(FORGET_FINISHED_OUTBOX_MESSAGES_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            match store
                .forget_finished(settled_for, issues_settled_for, dead_for)
                .await
            {
                Ok(forgotten) => tracing::debug!(forgotten, "forgot finished outbox messages"),
                Err(e) => tracing::warn!(error = ?e, "could not forget finished outbox messages"),
            }
        }
    })))
}

/// How often the verification requests that no longer count towards any limit are deleted.
const FORGET_VERIFICATION_REQUESTS_EVERY: Duration = Duration::from_secs(15 * 60);

/// Starts the background task that deletes, every [`FORGET_VERIFICATION_REQUESTS_EVERY`] and
/// once at startup, the verification requests from before the limit's period, so the request
/// log stays bounded. It runs until the returned [`BackgroundTask`] is dropped, which
/// [`Application::run`] does when the server stops; a failed run is logged and the next one tries
/// again.
fn forget_old_verification_requests<D, H, K>(
    publishers: web::Data<PublisherService<D, H, K>>,
) -> BackgroundTask
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    K: MessageTokensPort,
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
) -> Result<(Server, Vec<BackgroundTask>, Option<Relay>), std::io::Error> {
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
        unsubscribe_tokens.clone(),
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
        publisher_service(configuration, postgres_client.clone(), hasher)
            .map_err(std::io::Error::other)?,
    );
    let issue_service = web::Data::new(IssueService::new(
        IssueDatastore::new(postgres_client.clone()),
        MarkdownRenderer::new(),
        configuration
            .issues
            .platform_postal_address()
            .map_err(std::io::Error::other)?,
    ));
    let dead_message_service = web::Data::new(DeadMessageService::new(
        OutboxDatastore::new(postgres_client.clone()),
        configuration
            .outbox
            .redrive_windows()
            .map_err(std::io::Error::other)?,
    ));
    let newsletter_service = web::Data::new(
        newsletter_service(configuration, postgres_client.clone())
            .map_err(std::io::Error::other)?,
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
    let mut background = vec![forget_old_verification_requests(publisher_service.clone())];

    // Finished outbox messages hold addresses; delete them once their retention passes.
    background.push(
        forget_finished_outbox_messages(&configuration.outbox, postgres_client.clone())
            .map_err(std::io::Error::other)?,
    );

    // Sent Issues' fan-outs record their Issue Emails for the relay to deliver.
    if let Some(fanout) = start_issue_fanout(&configuration.issues, postgres_client.clone())
        .map_err(std::io::Error::other)?
    {
        background.push(fanout);
    }

    // Newsletters past their Restore Window are purged, which Closes their Subscriptions.
    if let Some(purge) = start_newsletter_purge(&configuration.newsletters, postgres_client.clone())
        .map_err(std::io::Error::other)?
    {
        background.push(purge);
    }

    // Warn when the outbox backs up or its messages die, whether or not this instance relays.
    let (check_every, thresholds) = configuration
        .outbox
        .alerts
        .validated()
        .map_err(std::io::Error::other)?;
    background.push(BackgroundTask(tokio::spawn(run_outbox_monitor(
        OutboxDatastore::new(postgres_client.clone()),
        thresholds,
        check_every,
    ))));
    let outbox_stats = web::Data::new(OutboxDatastore::new(postgres_client.clone()));
    let metrics_token = web::Data::new(MetricsToken::new(
        configuration
            .monitoring
            .validated_metrics_token()
            .map_err(std::io::Error::other)?,
    ));

    // The outbox relay stops the same way, after finishing its tick in hand.
    let relay = start_outbox_relay(
        configuration,
        postgres_client,
        email_sender,
        confirmation_window,
        unsubscribe_tokens,
    )
    .map_err(std::io::Error::other)?;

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
            .wrap(TracingLogger::<RedactingRootSpanBuilder>::new())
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
                issue_service.clone(),
                dead_message_service.clone(),
                pending_sign_ups.clone(),
                sign_up_ip_limit.clone(),
            ))
            .service(monitoring_api::MonitoringApi::scope(
                health_check.clone(),
                outbox_stats.clone(),
                metrics_token.clone(),
            ))
        // .service(SwaggerUi::new("/swagger-ui/{_:.*}")
        //     .url("/api-docs/openapi.json", openapi.clone())
        // )
    })
    .listen(listener)?
    .run();

    Ok((server, background, relay))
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
/// `auth.secret_key`, and each Invite's token derived from its outbox message id with
/// `outbox.token_key`. The relay sends the Invite emails; this service only records them.
///
/// # Errors
/// Returns an error if `auth.secret_key` is shorter than 32 bytes, `outbox.token_key` is missing
/// or shorter than 32 bytes, `auth.expiration_in_minutes` is 0, or any other `auth` or
/// `password_hashing` setting is out of range.
pub fn access_service(
    configuration: &Settings,
    postgres: PostgresClient,
) -> anyhow::Result<
    AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, HmacMessageTokens>,
> {
    access_service_with(configuration, postgres, password_hasher(configuration)?)
}

/// [`access_service`], hashing with `hasher`.
fn access_service_with(
    configuration: &Settings,
    postgres: PostgresClient,
    hasher: Argon2PasswordHasher,
) -> anyhow::Result<
    AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, HmacMessageTokens>,
> {
    let auth = &configuration.auth;
    Ok(AccessService::new(
        AccessDatastore::new(postgres),
        hasher,
        JwtAccessTokens::new(auth.validated_secret()?, auth.access_token_lifetime()?),
        HmacMessageTokens::new(configuration.outbox.validated_token_key()?),
        LoginRateLimit::new(
            auth.login_failures_per_period,
            auth.login_failure_period_minutes,
        )?,
        InviteExpiry::from_hours(auth.invite_expiry_hours)?,
        RefreshTokenLifetime::from_days(auth.refresh_expiration_in_days)?,
    ))
}

/// The Publisher service: Publisher Accounts and Profiles stored through `postgres`, passwords
/// hashed with `hasher`, each Verification Token derived from its outbox message id with
/// `outbox.token_key`, and the `publishers` verification rules. The relay sends the verification
/// and review emails; this service only records them.
///
/// # Errors
/// Returns an error if `outbox.token_key` is missing or shorter than 32 bytes,
/// `publishers.verification_expiry_hours` is 0 or over 720, or
/// `publishers.verification_requests_per_period` is 0, or
/// `publishers.verification_request_period_minutes` is 0 or over 1440.
pub fn publisher_service(
    configuration: &Settings,
    postgres: PostgresClient,
    hasher: Argon2PasswordHasher,
) -> anyhow::Result<PublisherService<AccessDatastore, Argon2PasswordHasher, HmacMessageTokens>> {
    let publishers = &configuration.publishers;
    Ok(PublisherService::new(
        AccessDatastore::new(postgres),
        hasher,
        HmacMessageTokens::new(configuration.outbox.validated_token_key()?),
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
/// environment, if the provider is `log` in production, if the provider is `resend` but
/// `email.resend` is missing, or if its HTTP client cannot be built.
fn email_sender(configuration: &Settings) -> Result<EmailSender, anyhow::Error> {
    let settings = &configuration.email;
    let app_base_url = configuration.application.base_url.clone();
    let invite_url = configuration
        .auth
        .validated_invite_url(configuration.environment)?;
    let verification_url = configuration
        .publishers
        .validated_verification_url(configuration.environment)?;
    let issue_links = IssueLinks::new(
        &app_base_url,
        configuration
            .subscriptions
            .validated_unsubscribe_url(configuration.environment)?,
        &settings.sender,
    )?;
    match settings.validated_provider(configuration.environment)? {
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
            Ok(EmailSender::Resend(Box::new(ResendEmailSender::new(
                http_client,
                settings.sender.clone(),
                app_base_url,
                invite_url,
                verification_url,
                issue_links,
            ))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackgroundTask, Relay, announce_relay, newsletter_service, run_with_relay};
    use crate::app::config::settings::{Settings, get_configuration};
    use crate::infra::database::postgres_client::PostgresClient;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Captured {
        type Writer = Captured;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn outbox_with_relay(enabled: bool) -> crate::app::config::outbox_settings::OutboxSettings {
        let mut settings = get_configuration()
            .expect("the committed configuration loads")
            .outbox;
        settings.relay_enabled = enabled;
        settings
    }

    #[test]
    fn a_disabled_relay_warns_at_startup() {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        assert!(!announce_relay(&outbox_with_relay(false)));

        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("WARN"), "{logged}");
        assert!(
            logged.contains("outbox relay disabled on this instance; emails will queue"),
            "{logged}"
        );
    }

    #[test]
    fn an_enabled_relay_does_not_warn() {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        assert!(announce_relay(&outbox_with_relay(true)));

        assert!(captured.0.lock().unwrap().is_empty());
    }

    /// A relay stand-in that stops when told to, and says so.
    fn relay_that_stops_when_told() -> (Relay, tokio::sync::oneshot::Receiver<()>) {
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        let (done, was_stopped) = tokio::sync::oneshot::channel();
        let task = BackgroundTask(tokio::spawn(async move {
            let _ = stopped.changed().await;
            // The tick in hand takes a moment to finish.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let _ = done.send(());
        }));
        (Relay { stop, task }, was_stopped)
    }

    #[tokio::test]
    async fn when_the_server_ends_the_relay_is_stopped_and_awaited() {
        let (relay, was_stopped) = relay_that_stops_when_told();

        let result = run_with_relay(async { Ok(()) }, Some(relay)).await;

        assert!(result.is_ok());
        // `run` returned only after the relay finished, so its signal is already there.
        was_stopped.await.expect("the relay was not awaited");
    }

    #[tokio::test]
    async fn the_servers_error_is_returned_after_the_relay_stops() {
        let (relay, was_stopped) = relay_that_stops_when_told();

        let result = run_with_relay(
            async { Err(std::io::Error::other("the server failed")) },
            Some(relay),
        )
        .await;

        assert_eq!(result.unwrap_err().to_string(), "the server failed");
        was_stopped.await.expect("the relay was not awaited");
    }

    #[tokio::test]
    async fn a_relay_that_ends_on_its_own_ends_run_with_an_error() {
        let (stop, _stopped) = tokio::sync::watch::channel(false);
        let task = BackgroundTask(tokio::spawn(async { panic!("the relay broke") }));

        let result = run_with_relay(
            std::future::pending::<Result<(), std::io::Error>>(),
            Some(Relay { stop, task }),
        )
        .await;

        assert_eq!(result.unwrap_err().to_string(), "the outbox relay stopped");
    }

    #[tokio::test]
    async fn a_lane_that_ends_on_its_own_ends_the_relay_and_aborts_the_other() {
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        let (alive, other_gone) = tokio::sync::oneshot::channel::<()>();
        let broken = BackgroundTask(tokio::spawn(async { panic!("a lane broke") }));
        let other = BackgroundTask(tokio::spawn(async move {
            let _alive = alive;
            std::future::pending::<()>().await;
        }));

        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::supervise_lanes(vec![broken, other], stopped),
        )
        .await
        .expect("the supervisor waited on the healthy lane");
        other_gone.await.unwrap_err();
    }

    #[tokio::test]
    async fn once_stopped_the_relay_waits_for_every_lane() {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let (done, finished) = tokio::sync::oneshot::channel();
        let quick = {
            let mut stopped = stopped.clone();
            BackgroundTask(tokio::spawn(async move {
                let _ = stopped.changed().await;
            }))
        };
        let slow = {
            let mut stopped = stopped.clone();
            BackgroundTask(tokio::spawn(async move {
                let _ = stopped.changed().await;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let _ = done.send(());
            }))
        };
        let supervisor = tokio::spawn(super::supervise_lanes(vec![quick, slow], stopped));

        stop.send(true).unwrap();
        supervisor.await.unwrap();

        finished.await.expect("the slow lane was not awaited");
    }

    #[tokio::test]
    async fn without_a_relay_run_just_awaits_the_server() {
        assert!(run_with_relay(async { Ok(()) }, None).await.is_ok());
    }

    /// Each kind has exactly one handler across the two lanes: a kind owned twice would always go to the first, and a
    /// kind owned by none would never be claimed and would queue forever.
    #[tokio::test]
    async fn the_real_handlers_own_every_kind_exactly_once() {
        use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
        use crate::domain::outbox::ports::delivery_handler::{
            BatchDeliveryHandlerPort, DeliveryHandlerPort,
        };
        use crate::domain::outbox::values::outbox_kind::OutboxKind;

        let configuration = get_configuration().expect("the committed configuration loads");
        let postgres = PostgresClient::new(&configuration.database).unwrap();
        let sender = super::email_sender(&configuration).unwrap();
        let transactional = super::email_delivery(
            &postgres,
            sender.clone(),
            ConfirmationWindow::from_hours(24).unwrap(),
            secrecy::SecretString::from("k".repeat(32)),
        );
        let bulk = super::issue_delivery(
            &postgres,
            sender,
            super::HmacUnsubscribeTokens::new(secrecy::SecretString::from("u".repeat(32))),
            &configuration.outbox,
        );

        let mut owned = transactional.kinds();
        owned.extend(BatchDeliveryHandlerPort::kinds(&bulk));
        assert_eq!(
            BatchDeliveryHandlerPort::kinds(&bulk),
            vec![OutboxKind::NewsletterIssue],
            "the bulk lane carries Issue Emails only"
        );
        for kind in OutboxKind::ALL {
            let owners = owned.iter().filter(|k| **k == kind).count();
            assert_eq!(owners, 1, "{} is owned {owners} times", kind.as_str());
        }
        assert_eq!(owned.len(), OutboxKind::ALL.len(), "{owned:?}");
    }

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
