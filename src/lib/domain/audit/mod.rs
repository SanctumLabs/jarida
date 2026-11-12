//! Audit trail: who did what to which resource, and when.

// Nothing outside this module uses these types yet; the access context and the
// Postgres adapter do. Remove this allowance once they do.
#![allow(dead_code, unused_imports)]

pub mod actor;
pub mod audit_event;

pub use actor::Actor;
pub use audit_event::{AuditAction, AuditEvent, Resource};
