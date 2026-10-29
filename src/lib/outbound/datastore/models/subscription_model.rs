use crate::domain::newsletter::entities::subscription::Subscription;
use sqlx::FromRow;
use sqlx::types::chrono::{DateTime, Utc};
use uuid::Uuid;

/// Represents the database schema for the `subscriptions` table in PostgreSQL.
///
/// This struct serves as a Data Transfer Object (DTO) between the database and
/// the application's domain layer. It implements [`FromRow`] for seamless
/// mapping from SQL query results.
#[derive(Debug, FromRow)]
pub struct SubscriptionModel {
    /// Unique identifier for the user (Primary Key).
    pub id: Uuid,
    /// Display name for the user.
    pub name: String,
    /// Verified email address.
    pub email: String,
    /// Timestamp of the subscription record modification.
    pub subscribed_at: DateTime<Utc>,
    /// Timestamp of account creation.
    pub created_at: DateTime<Utc>,
    /// Timestamp of the update.
    pub updated_at: DateTime<Utc>,
    /// Timestamp of the deletion.
    pub deleted_at: Option<DateTime<Utc>>,
}

impl From<&Subscription> for SubscriptionModel {
    /// Converts a domain [`Subscription`] reference into a database-ready [`SubscriptionModel`].
    ///
    /// This is typically used when inserting or updating records in the database.
    fn from(subscription: &Subscription) -> Self {
        Self {
            id: subscription.id().as_uuid(),
            name: subscription.name().to_string(),
            email: subscription.email().to_string(),
            subscribed_at: *subscription.subscribed_at(),
            created_at: *subscription.created_at(),
            updated_at: *subscription.updated_at(),
            deleted_at: *subscription.deleted_at(),
        }
    }
}

impl TryFrom<SubscriptionModel> for Subscription {
    type Error = Box<dyn std::error::Error + Send + Sync>;
    /// Attempts to convert a [`SubscriptionModel`] into a domain [`Subscription`].
    ///
    /// # Errors
    ///
    /// Returns an `Err` if the values the database do not
    /// match any valid variants.
    fn try_from(subscription_model: SubscriptionModel) -> Result<Self, Self::Error> {
        Ok(Subscription::from(
            subscription_model.id,
            subscription_model.name,
            subscription_model.email,
            subscription_model.subscribed_at,
            subscription_model.created_at,
            subscription_model.updated_at,
            subscription_model.deleted_at,
        )?)
    }
}
