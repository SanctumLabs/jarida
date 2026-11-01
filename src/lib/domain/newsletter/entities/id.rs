use uuid::Uuid;

// ---------------------------------------------------------------------
// Identifiers — newtype wrappers so a SubscriberId can never be silently
// passed where a SubscriptionId is expected, even though both wrap a Uuid.
// ---------------------------------------------------------------------

macro_rules! define_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        /// An existing identity, rebuilt from storage.
        impl From<Uuid> for $name {
            fn from(id: Uuid) -> Self {
                Self(id)
            }
        }
    };
}

define_id!(SubscriberId);
define_id!(SubscriptionId);
