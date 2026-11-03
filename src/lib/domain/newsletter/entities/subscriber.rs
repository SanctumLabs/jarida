use crate::domain::newsletter::entities::id::SubscriberId;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use std::fmt::{Display, Formatter};

/// A person known to the Newsletter by their [`EmailAddress`] and [`SubscriberName`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Subscriber {
    id: SubscriberId,
    name: SubscriberName,
    email: EmailAddress,
}

impl Subscriber {
    /// A Subscriber seen for the first time, with a fresh identity.
    pub fn new(name: SubscriberName, email: EmailAddress) -> Self {
        Self::restore(SubscriberId::new(), name, email)
    }

    /// A Subscriber that already exists, rebuilt from storage.
    pub fn restore(id: SubscriberId, name: SubscriberName, email: EmailAddress) -> Self {
        Self { id, name, email }
    }

    /// A returning Subscriber who gives a different Subscriber Name is addressed by the new one.
    pub fn change_name(&mut self, name: SubscriberName) {
        self.name = name;
    }

    pub fn id(&self) -> &SubscriberId {
        &self.id
    }

    pub fn name(&self) -> &SubscriberName {
        &self.name
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }
}

impl Display for Subscriber {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "(id={}, name={}, email={})",
            self.id.as_uuid(),
            self.name,
            self.email
        )
    }
}
