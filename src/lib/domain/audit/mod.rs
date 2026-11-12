//! Audit trail: who did what to which resource, and when.

pub mod actor;
pub mod audit_event;

pub use actor::Actor;
pub use audit_event::{AuditAction, AuditEvent, Resource};
