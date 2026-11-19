use crate::domain::shared::ids::{AccountId, SubscriberId};

/// Who performed an audited action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    /// An Admin acting through the API.
    Account(AccountId),
    /// The operator running the command line tool, identified by their OS user.
    Cli { os_user: String },
    /// A Subscriber acting through Subscribe or Confirm.
    Subscriber(SubscriberId),
}

impl Actor {
    /// `"account"`, `"cli"` or `"subscriber"`, as stored in `audit_events.actor_kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Actor::Account(_) => "account",
            Actor::Cli { .. } => "cli",
            Actor::Subscriber(_) => "subscriber",
        }
    }

    /// The acting account, when the actor is an Account.
    pub fn account_id(&self) -> Option<&AccountId> {
        match self {
            Actor::Account(id) => Some(id),
            Actor::Cli { .. } | Actor::Subscriber(_) => None,
        }
    }

    /// The acting Subscriber, when the actor is a Subscriber.
    pub fn subscriber_id(&self) -> Option<&SubscriberId> {
        match self {
            Actor::Subscriber(id) => Some(id),
            Actor::Account(_) | Actor::Cli { .. } => None,
        }
    }

    /// The OS user, when the actor is the CLI.
    pub fn os_user(&self) -> Option<&str> {
        match self {
            Actor::Account(_) | Actor::Subscriber(_) => None,
            Actor::Cli { os_user } => Some(os_user),
        }
    }

    /// `account:<uuid>`, `cli:<os_user>` or `subscriber:<uuid>`, the value of the `jarida.actor` setting.
    pub fn as_setting(&self) -> String {
        match self {
            Actor::Account(id) => format!("account:{}", id.as_uuid()),
            Actor::Cli { os_user } => format!("cli:{os_user}"),
            Actor::Subscriber(id) => format!("subscriber:{}", id.as_uuid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn actor_settings_name_the_kind_and_id() {
        let uuid = Uuid::new_v4();
        let account = Actor::Account(AccountId::from(uuid));
        let cli = Actor::Cli {
            os_user: "deploy".to_string(),
        };

        assert_eq!(account.kind(), "account");
        assert_eq!(account.as_setting(), format!("account:{uuid}"));
        assert_eq!(account.account_id().map(|id| id.as_uuid()), Some(uuid));
        assert_eq!(account.os_user(), None);

        assert_eq!(cli.kind(), "cli");
        assert_eq!(cli.as_setting(), "cli:deploy");
        assert_eq!(cli.account_id(), None);
        assert_eq!(cli.os_user(), Some("deploy"));
    }

    #[test]
    fn subscriber_actor_setting_names_the_kind_and_id() {
        let uuid = Uuid::new_v4();
        let subscriber = Actor::Subscriber(SubscriberId::from(uuid));

        assert_eq!(subscriber.kind(), "subscriber");
        assert_eq!(subscriber.as_setting(), format!("subscriber:{uuid}"));
        assert_eq!(
            subscriber.subscriber_id().map(|id| id.as_uuid()),
            Some(uuid)
        );
        assert_eq!(subscriber.account_id(), None);
        assert_eq!(subscriber.os_user(), None);
    }
}
