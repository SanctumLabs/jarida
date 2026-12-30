use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::dto::admin::ListAccountsError;
use crate::inbound::http::admin::handlers::dto::account_response_dto::ListedAccountResponseDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ListAccountsError> for ApiError {
    fn from(e: ListAccountsError) -> Self {
        match e {
            ListAccountsError::Forbidden => Self::Forbidden(e.to_string()),
            ListAccountsError::Unknown(cause) => cause.into(),
        }
    }
}

/// Every Account, for an Owner.
pub async fn list_accounts<A: AdminServicePort>(
    Caller(caller): Caller,
    access_service: web::Data<A>,
) -> Result<ApiSuccess<Vec<ListedAccountResponseDto>>, ApiError> {
    let accounts = access_service.list_accounts(&caller).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        accounts
            .iter()
            .map(ListedAccountResponseDto::from)
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::ports::dto::admin::ListedAccount;
    use crate::domain::access::values::Role;
    use crate::domain::outbox::values::enums::MessageStatus;
    use crate::domain::shared::values::email::EmailAddress;
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    fn get_accounts() -> TestRequest {
        TestRequest::get()
            .uri("/api/v1/admin/accounts")
            .insert_header(("Authorization", StubAccessService::TOKEN))
    }

    #[actix_web::test]
    async fn an_owner_gets_the_accounts() {
        let mut service = StubAccessService::owner(Outcome::Succeeds);
        service.listed = vec![
            ListedAccount {
                account: Account::owner(EmailAddress::new("owner@example.com").unwrap()),
                invite_email: None,
            },
            ListedAccount {
                account: Account::invited_admin(EmailAddress::new("new@example.com").unwrap()),
                invite_email: Some(MessageStatus::Dead),
            },
        ];

        let (status, body) = send(&service, get_accounts()).await;

        assert_eq!(status, 200);
        let data = body["data"].as_array().unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[1]["email"], "new@example.com");
        assert_eq!(data[1]["role"], "admin");
        assert_eq!(data[1]["status"], "invited");
        assert_eq!(data[1]["invite_email"], "dead");
        assert!(data[0]["invite_email"].is_null());
    }

    #[actix_web::test]
    async fn an_admin_listing_accounts_is_403() {
        let service = StubAccessService::new(Role::Admin, Outcome::Forbidden);

        let (status, _) = send(&service, get_accounts()).await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn listing_without_a_token_is_401_and_calls_nothing() {
        let service = StubAccessService::owner(Outcome::Succeeds);

        let (status, _) = send(&service, TestRequest::get().uri("/api/v1/admin/accounts")).await;

        assert_eq!(status, 401);
        assert!(service.calls().is_empty());
    }
}
