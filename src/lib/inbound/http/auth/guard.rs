//! Who may enter a scope. A guarded scope authenticates every request before any of its routes
//! runs and refuses a caller whose role does not belong there, so no route inside it can forget
//! the check. Its handlers take the [`Caller`] the guard found.

use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::values::Role;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::body::{EitherBody, MessageBody};
use actix_web::dev::{Payload, ServiceRequest, ServiceResponse};
use actix_web::middleware::Next;
use actix_web::{FromRequest, HttpMessage, HttpRequest, web};
use std::future::{Ready, ready};

const STAFF_ONLY: &str = "only an owner or admin can do this";
const PUBLISHERS_ONLY: &str = "only a publisher can do this";

/// The Account a guarded scope authenticated for this request.
///
/// Only a guard puts it on a request. A route outside every guarded scope that asks for it
/// answers `500` rather than run unauthenticated.
#[derive(Debug, Clone)]
pub struct Caller(pub AuthenticatedAccount);

impl FromRequest for Caller {
    type Error = ApiError;
    type Future = Ready<Result<Self, ApiError>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let caller = req
            .extensions()
            .get::<AuthenticatedAccount>()
            .cloned()
            .map(Caller)
            .ok_or_else(|| {
                ApiError::from(anyhow::anyhow!(
                    "{} asks for a caller, but no guard authenticated it",
                    req.path()
                ))
            });
        ready(caller)
    }
}

/// Lets only Owners and Admins in: anyone else who is signed in gets `403`.
pub async fn staff_only<A: AuthenticationServicePort, B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, actix_web::Error> {
    guard::<A, B>(
        req,
        next,
        |caller| caller.account.role().is_staff(),
        STAFF_ONLY,
    )
    .await
}

/// Lets only Publishers in: anyone else who is signed in gets `403`.
pub async fn publishers_only<A: AuthenticationServicePort, B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, actix_web::Error> {
    guard::<A, B>(
        req,
        next,
        |caller| caller.account.role() == Role::Publisher,
        PUBLISHERS_ONLY,
    )
    .await
}

/// Authenticates the bearer token (`401` without a valid one), refuses a caller `allowed`
/// rejects with `403` and `refusal`, and hands the rest on with their [`Caller`].
async fn guard<A: AuthenticationServicePort, B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
    allowed: fn(&AuthenticatedAccount) -> bool,
    refusal: &str,
) -> Result<ServiceResponse<EitherBody<B>>, actix_web::Error> {
    match admit::<A>(&req, allowed, refusal).await {
        Ok(caller) => {
            req.extensions_mut().insert(caller);
            Ok(next.call(req).await?.map_into_left_body())
        }
        Err(refused) => Ok(req.error_response(refused).map_into_right_body()),
    }
}

/// The caller, if the bearer token authenticates one and `allowed` lets them in.
async fn admit<A: AuthenticationServicePort>(
    req: &ServiceRequest,
    allowed: fn(&AuthenticatedAccount) -> bool,
    refusal: &str,
) -> Result<AuthenticatedAccount, ApiError> {
    let token = BearerToken::from_request(req.request(), &mut Payload::None).await?;
    let service = req.app_data::<web::Data<A>>().cloned().ok_or_else(|| {
        ApiError::from(anyhow::anyhow!(
            "the access service is not registered for {}",
            req.path()
        ))
    })?;
    let caller = service.authenticate(token.as_str()).await?;
    if !allowed(&caller) {
        return Err(ApiError::Forbidden(refusal.to_string()));
    }
    Ok(caller)
}

#[cfg(test)]
mod tests {
    use super::Caller;
    use actix_web::{App, HttpResponse, test, web};

    async fn needs_a_caller(_: Caller) -> HttpResponse {
        HttpResponse::Ok().finish()
    }

    #[actix_web::test]
    async fn a_route_outside_every_guard_never_runs_unauthenticated() {
        let app =
            test::init_service(App::new().route("/open", web::get().to(needs_a_caller))).await;

        let response =
            test::call_service(&app, test::TestRequest::get().uri("/open").to_request()).await;

        assert_eq!(response.status().as_u16(), 500);
    }
}
