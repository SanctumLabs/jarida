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
    /// A background process finishing work an Actor started, such as the Issue fan-out
    /// marking an Issue Sent. `process` names it.
    System { process: &'static str },
}

impl Actor {
    /// `"account"`, `"cli"`, `"subscriber"` or `"system"`, as stored in `audit_events.actor_kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Actor::Account(_) => "account",
            Actor::Cli { .. } => "cli",
            Actor::Subscriber(_) => "subscriber",
            Actor::System { .. } => "system",
        }
    }

    /// The acting account, when the actor is an Account.
    pub fn account_id(&self) -> Option<&AccountId> {
        match self {
            Actor::Account(id) => Some(id),
            Actor::Cli { .. } | Actor::Subscriber(_) | Actor::System { .. } => None,
        }
    }

    /// The acting Subscriber, when the actor is a Subscriber.
    pub fn subscriber_id(&self) -> Option<&SubscriberId> {
        match self {
            Actor::Subscriber(id) => Some(id),
            Actor::Account(_) | Actor::Cli { .. } | Actor::System { .. } => None,
        }
    }

    /// The OS user, when the actor is the CLI.
    pub fn os_user(&self) -> Option<&str> {
        match self {
            Actor::Account(_) | Actor::Subscriber(_) | Actor::System { .. } => None,
            Actor::Cli { os_user } => Some(os_user),
        }
    }

    /// What `audit_events.actor_detail` holds: the OS user of the CLI, or the process of a
    /// System actor.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Actor::Account(_) | Actor::Subscriber(_) => None,
            Actor::Cli { os_user } => Some(os_user),
            Actor::System { process } => Some(process),
        }
    }

    /// `account:<uuid>`, `cli:<os_user>`, `subscriber:<uuid>` or `system:<process>`, the value of
    /// the `jarida.actor` setting.
    pub fn as_setting(&self) -> String {
        match self {
            Actor::Account(id) => format!("account:{}", id.as_uuid()),
            Actor::Cli { os_user } => format!("cli:{os_user}"),
            Actor::Subscriber(id) => format!("subscriber:{}", id.as_uuid()),
            Actor::System { process } => format!("system:{process}"),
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
        assert_eq!(cli.detail(), Some("deploy"));

        let system = Actor::System {
            process: "issue_fanout",
        };
        assert_eq!(system.kind(), "system");
        assert_eq!(system.as_setting(), "system:issue_fanout");
        assert_eq!(system.detail(), Some("issue_fanout"));
        assert_eq!(system.os_user(), None);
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
