/// What an outbox row is for. A closed set, constrained twice: here and by the `CHECK` on
/// `outbox_messages.kind`. Adding a kind is a migration widening the `CHECK`, a payload variant
/// and its delivery rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutboxKind {
    ConfirmationRequest,
    AdminInvite,
    PublisherVerification,
    PublisherAlreadyRegistered,
    PublisherVerified,
    PublisherRejected,
    PublisherSuspended,
    PublisherReinstated,
}

impl OutboxKind {
    pub const ALL: [OutboxKind; 8] = [
        OutboxKind::ConfirmationRequest,
        OutboxKind::AdminInvite,
        OutboxKind::PublisherVerification,
        OutboxKind::PublisherAlreadyRegistered,
        OutboxKind::PublisherVerified,
        OutboxKind::PublisherRejected,
        OutboxKind::PublisherSuspended,
        OutboxKind::PublisherReinstated,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            OutboxKind::ConfirmationRequest => "confirmation_request",
            OutboxKind::AdminInvite => "admin_invite",
            OutboxKind::PublisherVerification => "publisher_verification",
            OutboxKind::PublisherAlreadyRegistered => "publisher_already_registered",
            OutboxKind::PublisherVerified => "publisher_verified",
            OutboxKind::PublisherRejected => "publisher_rejected",
            OutboxKind::PublisherSuspended => "publisher_suspended",
            OutboxKind::PublisherReinstated => "publisher_reinstated",
        }
    }

    pub fn parse(s: &str) -> Option<OutboxKind> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == s)
    }

    /// Lower is sooner. Every kind is transactional (0); 10 is reserved for bulk Issues.
    pub fn priority(&self) -> i16 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_name() {
        for kind in OutboxKind::ALL {
            assert_eq!(OutboxKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(OutboxKind::parse("newsletter_issue"), None);
    }

    #[test]
    fn kind_names_match_the_migration() {
        let names: Vec<_> = OutboxKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "confirmation_request",
                "admin_invite",
                "publisher_verification",
                "publisher_already_registered",
                "publisher_verified",
                "publisher_rejected",
                "publisher_suspended",
                "publisher_reinstated"
            ]
        );
    }

    #[test]
    fn every_kind_is_transactional_priority() {
        for kind in OutboxKind::ALL {
            assert_eq!(kind.priority(), 0);
        }
    }
}
