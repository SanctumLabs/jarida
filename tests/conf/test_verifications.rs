//! Arranges the outbox message a Verification Token is stored with, as the Publisher service
//! builds it.

use jarida_lib::domain::access::outbox::AccessOutbox;
use jarida_lib::domain::access::values::VerificationToken;
use jarida_lib::domain::outbox::ports::message_tokens::MessageTokensPort;
use jarida_lib::domain::outbox::values::outbox_message::OutboxMessage;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::outbound::tokens::hmac_message_tokens::HmacMessageTokens;
use secrecy::SecretString;

/// The key a test derives Verification Tokens with. Any 32 bytes do: the datastore stores only
/// a digest of what it is given.
const TOKEN_KEY: &str = "verification-test-key-0123456789";

/// The verification message owed to `account_id`, and the Verification Token derived from the
/// message's id: what the Publisher service hands the datastore together.
pub fn verification_message(
    account_id: AccountId,
) -> (OutboxMessage<AccessOutbox>, VerificationToken) {
    let message = OutboxMessage::new(AccessOutbox::PublisherVerification { account_id });
    let derived =
        HmacMessageTokens::new(SecretString::from(TOKEN_KEY.to_string())).derive(&message.id());
    let token = VerificationToken::new(derived.as_str()).expect("a derived token is a valid token");
    (message, token)
}
