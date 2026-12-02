use chrono::{DateTime, TimeDelta, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::access::entities::id::SessionId;
use crate::domain::access::ports::access_tokens::{
    AccessClaims, AccessTokensPort, InvalidAccessToken,
};
use crate::domain::access::values::{AccessToken, IssuedAccessToken};
use crate::domain::shared::ids::AccountId;

const ISSUER: &str = "jarida";
const AUDIENCE: &str = "jarida-admin";

#[derive(Serialize, Deserialize)]
struct Claims {
    sub: String,
    sid: String,
    iat: i64,
    exp: i64,
    iss: String,
    aud: String,
}

/// `JwtAccessTokens` issues and verifies Access Tokens as HS256 JWTs.
#[derive(Clone)]
pub struct JwtAccessTokens {
    secret: SecretString,
    lifetime: TimeDelta,
}

/// Redacted: the signing secret must never reach a log line.
impl std::fmt::Debug for JwtAccessTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtAccessTokens")
            .field("secret", &"<redacted>")
            .field("lifetime", &self.lifetime)
            .finish()
    }
}

impl JwtAccessTokens {
    pub fn new(secret: SecretString, lifetime: TimeDelta) -> Self {
        Self { secret, lifetime }
    }
}

impl AccessTokensPort for JwtAccessTokens {
    fn issue(
        &self,
        account_id: &AccountId,
        session_id: &SessionId,
        now: DateTime<Utc>,
    ) -> Result<IssuedAccessToken, anyhow::Error> {
        let iat = now.timestamp();
        let claims = Claims {
            sub: account_id.as_uuid().to_string(),
            sid: session_id.as_uuid().to_string(),
            iat,
            exp: iat + self.lifetime.num_seconds(),
            iss: ISSUER.to_string(),
            aud: AUDIENCE.to_string(),
        };
        let token = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(self.secret.expose_secret().as_bytes())?,
        )?;
        Ok(IssuedAccessToken {
            token: AccessToken::new(token),
            expires_in_seconds: self.lifetime.num_seconds().max(0) as u64,
        })
    }

    fn verify(&self, token: &str, now: DateTime<Utc>) -> Result<AccessClaims, InvalidAccessToken> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        // Expiry is checked against `now` below, never the system clock.
        validation.validate_exp = false;
        validation.validate_nbf = false;
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[AUDIENCE]);
        validation.set_required_spec_claims(&["sub", "exp", "iss", "aud"]);

        let data = jsonwebtoken::decode::<Claims>(
            token,
            &DecodingKey::from_secret(self.secret.expose_secret().as_bytes())
                .map_err(|_| InvalidAccessToken)?,
            &validation,
        )
        .map_err(|_| InvalidAccessToken)?;
        let claims = data.claims;

        if now.timestamp() >= claims.exp {
            return Err(InvalidAccessToken);
        }
        let account_id = Uuid::parse_str(&claims.sub).map_err(|_| InvalidAccessToken)?;
        let session_id = Uuid::parse_str(&claims.sid).map_err(|_| InvalidAccessToken)?;
        Ok(AccessClaims {
            account_id: account_id.into(),
            session_id: session_id.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn tokens(secret: &str) -> JwtAccessTokens {
        JwtAccessTokens::new(
            SecretString::from(secret.to_string()),
            TimeDelta::minutes(15),
        )
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 12, 10, 0, 0).unwrap()
    }

    const SECRET: &str = "a-secret-key-of-at-least-32-bytes!!";

    #[test]
    fn an_issued_token_verifies_to_its_claims() {
        let tokens = tokens(SECRET);
        let (account, session) = (AccountId::new(), SessionId::new());
        let issued = tokens.issue(&account, &session, now()).unwrap();
        let claims = tokens.verify(issued.token.as_ref(), now()).unwrap();
        assert_eq!(
            claims,
            AccessClaims {
                account_id: account,
                session_id: session
            }
        );
    }

    #[test]
    fn expires_in_is_the_lifetime_in_seconds() {
        let issued = tokens(SECRET)
            .issue(&AccountId::new(), &SessionId::new(), now())
            .unwrap();
        assert_eq!(issued.expires_in_seconds, 900);
    }

    #[test]
    fn a_token_signed_with_another_key_is_refused() {
        let issued = tokens("another-secret-key-of-32-bytes-or-more")
            .issue(&AccountId::new(), &SessionId::new(), now())
            .unwrap();
        assert_eq!(
            tokens(SECRET).verify(issued.token.as_ref(), now()),
            Err(InvalidAccessToken)
        );
    }

    #[test]
    fn an_unsigned_alg_none_token_is_refused() {
        // A validly signed token whose header is swapped for {"alg":"none"} and whose
        // signature is dropped.
        let tokens = tokens(SECRET);
        let signed = tokens
            .issue(&AccountId::new(), &SessionId::new(), now())
            .unwrap();
        let payload = signed.token.as_ref().split('.').nth(1).unwrap();
        let token = format!("eyJhbGciOiJub25lIn0.{payload}.");
        assert!(tokens.verify(signed.token.as_ref(), now()).is_ok());
        assert_eq!(tokens.verify(&token, now()), Err(InvalidAccessToken));
    }

    #[test]
    fn an_expired_token_is_refused() {
        let tokens = tokens(SECRET);
        let issued = tokens
            .issue(&AccountId::new(), &SessionId::new(), now())
            .unwrap();
        assert!(
            tokens
                .verify(issued.token.as_ref(), now() + TimeDelta::minutes(14))
                .is_ok()
        );
        assert_eq!(
            tokens.verify(issued.token.as_ref(), now() + TimeDelta::minutes(16)),
            Err(InvalidAccessToken)
        );
    }

    #[test]
    fn a_token_for_another_audience_is_refused() {
        let claims = Claims {
            sub: Uuid::new_v4().to_string(),
            sid: Uuid::new_v4().to_string(),
            iat: now().timestamp(),
            exp: now().timestamp() + 900,
            iss: ISSUER.to_string(),
            aud: "someone-else".to_string(),
        };
        let token = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(SECRET.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            tokens(SECRET).verify(&token, now()),
            Err(InvalidAccessToken)
        );
    }

    #[test]
    fn a_non_uuid_subject_is_refused() {
        let claims = Claims {
            sub: "not-a-uuid".to_string(),
            sid: Uuid::new_v4().to_string(),
            iat: now().timestamp(),
            exp: now().timestamp() + 900,
            iss: ISSUER.to_string(),
            aud: AUDIENCE.to_string(),
        };
        let token = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(SECRET.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            tokens(SECRET).verify(&token, now()),
            Err(InvalidAccessToken)
        );
    }

    #[test]
    fn garbage_is_refused() {
        assert_eq!(
            tokens(SECRET).verify("garbage", now()),
            Err(InvalidAccessToken)
        );
        assert_eq!(tokens(SECRET).verify("", now()), Err(InvalidAccessToken));
    }

    #[test]
    fn debug_does_not_reveal_the_secret() {
        assert!(!format!("{:?}", tokens(SECRET)).contains("a-secret-key"));
    }
}
