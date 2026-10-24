use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateSubscriptionRequestDto {
    name: String,
    email: String,
}
