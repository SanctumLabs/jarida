//! Arranges the outbox message an Invite is stored with, as the access service builds it.

use jarida_lib::domain::access::outbox::AccessOutbox;
use jarida_lib::domain::access::values::InviteToken;
use jarida_lib::domain::outbox::ports::message_tokens::MessageTokensPort;
use jarida_lib::domain::outbox::values::outbox_message::OutboxMessage;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::outbound::tokens::hmac_message_tokens::HmacMessageTokens;
use secrecy::SecretString;

/// The key a test derives Invite Tokens with. Any 32 bytes do: the datastore stores only a
/// digest of what it is given.
const TOKEN_KEY: &str = "invite-test-key-0123456789abcdef";

/// The Admin Invite message owed for `account`'s Invite, and the Invite Token derived from the
/// message's id: what the access service hands the datastore together.
pub fn invite_message(account_id: AccountId) -> (OutboxMessage<AccessOutbox>, InviteToken) {
    let message = OutboxMessage::new(AccessOutbox::AdminInvite { account_id });
    let derived =
        HmacMessageTokens::new(SecretString::from(TOKEN_KEY.to_string())).derive(&message.id());
    let token = InviteToken::new(derived.as_str()).expect("a derived token is a valid token");
    (message, token)
}
