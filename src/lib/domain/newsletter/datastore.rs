use std::future::Future;

/// `NewsletterDatastorePort` is the public API for the newsletter datastore. It represents a store for newsletters
///
/// This defines the contract that adapters must implement in order to handle storage and retrieval of newsletters.
pub trait NewsletterDatastorePort: Send + Sync + 'static {

}
