use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Rules for Subscriptions.
#[derive(Debug, Deserialize, Clone)]
pub struct SubscriptionSettings {
    /// How long a Pending Subscription can wait to be Confirmed before it is Expired.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_window_hours: u32,
    /// How many Confirmation Requests a Subscriber can be sent per period.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_requests_per_period: u32,
    /// The rolling period of the Confirmation Request Limit.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_request_period_minutes: u32,
}
