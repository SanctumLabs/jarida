use serde::Deserialize;

/// The body of a refresh or a logout. Deliberately not `Debug`: it holds a refresh token.
#[derive(Deserialize)]
pub struct RefreshRequestDto {
    pub(super) refresh_token: String,
}
