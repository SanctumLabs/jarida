pub mod confirm_image;
pub mod create_newsletter;
pub mod delete_newsletter;
pub(crate) mod dto;
pub mod get_newsletter;
pub mod list_newsletters;
pub mod publish_newsletter;
pub mod remove_image;
pub mod restore_newsletter;
pub mod start_image_upload;
pub mod unpublish_newsletter;
pub mod update_newsletter;

use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::inbound::http::responses::api_error::ApiError;

/// The `{icon|banner}` in a path. Anything else names no image, so it is a `404`.
pub(crate) fn image_kind(raw: &str) -> Result<ImageKind, ApiError> {
    ImageKind::try_from(raw).map_err(|e| ApiError::NotFound(e.to_string()))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{StubNewsletterService, send_newsletters};
    use actix_web::test::TestRequest;

    #[actix_web::test]
    async fn every_admin_route_without_a_token_is_401() {
        let id = uuid::Uuid::new_v4();
        let service = StubNewsletterService::new(Vec::new());
        let base = "/api/v1/admin/newsletters";
        let routes = [
            ("GET", base.to_string()),
            ("GET", format!("{base}/{id}")),
            ("POST", base.to_string()),
            ("PATCH", format!("{base}/{id}")),
            ("POST", format!("{base}/{id}/publish")),
            ("DELETE", format!("{base}/{id}")),
            ("POST", format!("{base}/{id}/restore")),
            ("POST", format!("{base}/{id}/images/icon/uploads")),
            ("POST", format!("{base}/{id}/images/icon")),
            ("DELETE", format!("{base}/{id}/images/icon")),
        ];

        for (method, uri) in routes {
            let request = TestRequest::default()
                .method(method.parse().unwrap())
                .uri(&uri)
                .insert_header(("Content-Type", "application/json"))
                .set_payload("{}");

            let (status, _) = send_newsletters(&service, request).await;

            assert_eq!(status, 401, "{method} {uri}");
        }
        assert!(service.calls().is_empty());
    }
}
