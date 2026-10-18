/// `NewsletterServicePort` is the public API for the newsletter domain.
///
/// External modules must conform to this contract - the domain is not concerned with how the
/// service is implemented.
pub trait NewsletterServicePort: Send + Sync + 'static {

}
