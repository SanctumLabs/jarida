//! Outbox: the record of every message the application owes, delivered after the change that
//! caused it has committed. Every row leaves the application. This context knows nothing of
//! Subscriptions, Accounts or Invites; payloads are opaque to it.

pub mod alerts;
pub mod dead_message_service;
pub mod ports;
pub mod retry_schedule;
pub mod service;
pub mod values;
