// ---------------------------------------------------------------------
// Identifiers — newtype wrappers so a SubscriberId can never be silently
// passed where a SubscriptionId is expected, even though both wrap a Uuid.
// ---------------------------------------------------------------------

macro_rules! define_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
        pub struct $name(::uuid::Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(::uuid::Uuid::new_v4())
            }

            pub fn as_uuid(&self) -> ::uuid::Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        /// An existing identity, rebuilt from storage.
        impl From<::uuid::Uuid> for $name {
            fn from(id: ::uuid::Uuid) -> Self {
                Self(id)
            }
        }
    };
}

pub(crate) use define_id;

define_id!(AccountId);
define_id!(SubscriberId);
define_id!(NewsletterId);
