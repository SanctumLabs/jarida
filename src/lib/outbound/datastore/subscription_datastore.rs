use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::create_subscription_request::{
    CreateSubscriptionError, CreateSubscriptionRequest,
};
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::outbound::clients::postgres_client::PostgresClient;
use crate::outbound::datastore::models::subscription_model::SubscriptionModel;

/// A PostgreSQL-backed implementation of the [`SubscriptionDatastorePort`] trait.
///
/// This datastore handles the persistence logic for [`Subscription`] domain entities
/// using `sqlx` and a PostgreSQL connection pool via a transaction.
#[derive(Debug, Clone)]
pub struct SubscriptionDatastore {
    /// Reference to the database client used to communicate with the PostgreSQL database.
    client: PostgresClient,
}

impl SubscriptionDatastore {
    /// Creates a new instance of [`SubscriptionDatastore`].
    ///
    /// # Arguments
    /// * `client` - A configured [`PostgresClient`] instance.
    pub fn new(client: PostgresClient) -> Self {
        Self { client }
    }
}

impl SubscriptionDatastorePort for SubscriptionDatastore {
    async fn create_subscription(
        &self,
        req: &CreateSubscriptionRequest,
    ) -> Result<Subscription, CreateSubscriptionError> {
        let subscription_id = SubscriptionId::new();
        let subscription =
            Subscription::new(subscription_id, req.name().clone(), req.email().clone());
        let model = SubscriptionModel::from(&subscription);

        let result = sqlx::query!(
            r#"INSERT INTO subscriptions(id, email, name, subscribed_at) values ($1, $2, $3, $4)"#,
            model.id,
            model.email,
            model.name,
            model.subscribed_at
        )
        .bind(model.id)
        .execute(self.client.pool())
        .await;

        Ok(subscription)
    }
}
