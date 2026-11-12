/*!
The `admin` command line: creating the first Owner and resetting a password. Each command is
built from the same configuration and composition root as the server ([`access_service`]), so it
connects with the same settings and calls the same domain service.

Passwords never come from an argument, because arguments land in shell history and process
lists: they are read with [`read_password`] from a no-echo prompt or from stdin. They are never
printed or logged.
*/

use crate::app::application::access_service;
use crate::app::config::settings::Settings;
use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::dto::admin::{
    CreateOwnerError, CreateOwnerRequest, ResetPasswordError, ResetPasswordRequest,
};
use crate::domain::access::values::Password;
use crate::domain::shared::values::email::EmailAddress;
use crate::infra::database::postgres_client::PostgresClient;
use anyhow::{Context, anyhow};
use std::io::BufRead;

/// Creates an Active Owner with `email` and `password`, audited with the command line and
/// `os_user` as Actor.
///
/// # Errors
/// Returns a message saying why when the email or password is invalid, an Account with the email
/// exists, or the database cannot be reached.
pub async fn create_owner(
    configuration: Settings,
    email: &str,
    password: &str,
    os_user: &str,
) -> anyhow::Result<()> {
    let (email, password) = parse(email, password)?;
    let service = service(&configuration)?;
    let request = CreateOwnerRequest::new(email, password, os_user.to_string());
    service
        .create_owner(&request)
        .await
        .map(|_| ())
        .map_err(|error| match error {
            CreateOwnerError::AccountExists => {
                anyhow!("an account with this email already exists")
            }
            CreateOwnerError::Unknown(error) => error.context("failed to create the owner"),
        })
}

/// Gives the Active Account with `email` the new `password` and ends all its Sessions, audited
/// with the command line and `os_user` as Actor.
///
/// # Errors
/// Returns a message saying why when the email or password is invalid, there is no Active
/// Account with the email, or the database cannot be reached.
pub async fn reset_password(
    configuration: Settings,
    email: &str,
    password: &str,
    os_user: &str,
) -> anyhow::Result<()> {
    let (email, password) = parse(email, password)?;
    let service = service(&configuration)?;
    let request = ResetPasswordRequest::new(email, password, os_user.to_string());
    service
        .reset_password(&request)
        .await
        .map_err(|error| match error {
            ResetPasswordError::NoActiveAccount => anyhow!("no active account with this email"),
            ResetPasswordError::Unknown(error) => error.context("failed to reset the password"),
        })
}

/// Reads a password: one line from `stdin` when `from_stdin` is set (for scripts), otherwise from
/// a no-echo prompt, asked twice.
///
/// # Errors
/// Returns an error if the two prompted passwords differ or nothing can be read.
pub fn read_password(from_stdin: bool) -> anyhow::Result<String> {
    if from_stdin {
        return password_from_line(std::io::stdin().lock());
    }
    let password =
        rpassword::prompt_password("Password: ").context("failed to read the password")?;
    let again =
        rpassword::prompt_password("Password again: ").context("failed to read the password")?;
    if password != again {
        anyhow::bail!("the passwords do not match");
    }
    Ok(password)
}

/// The first line of `input`, without its line ending. Nothing else is removed: passwords are
/// never trimmed.
fn password_from_line(mut input: impl BufRead) -> anyhow::Result<String> {
    let mut line = String::new();
    input
        .read_line(&mut line)
        .context("failed to read the password from stdin")?;
    if let Some(stripped) = line.strip_suffix('\n') {
        line.truncate(stripped.strip_suffix('\r').unwrap_or(stripped).len());
    }
    Ok(line)
}

/// The OS user who runs the command, for the Audit Event: `$USER`, else `unknown`.
pub fn os_user() -> String {
    std::env::var("USER")
        .ok()
        .filter(|user| !user.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn parse(email: &str, password: &str) -> anyhow::Result<(EmailAddress, Password)> {
    Ok((EmailAddress::new(email)?, Password::new(password)?))
}

fn service(configuration: &Settings) -> anyhow::Result<impl AdminServicePort> {
    let postgres = PostgresClient::new(&configuration.database)?;
    access_service(configuration, postgres)
}

#[cfg(test)]
mod tests {
    use super::{parse, password_from_line};

    #[test]
    fn a_password_from_stdin_loses_only_its_line_ending() {
        for (input, expected) in [
            (
                "  a passphrase with spaces  \n",
                "  a passphrase with spaces  ",
            ),
            ("windows line ending\r\n", "windows line ending"),
            ("no line ending", "no line ending"),
            ("first line\nsecond line\n", "first line"),
            ("\ttabbed\t\n", "\ttabbed\t"),
        ] {
            assert_eq!(password_from_line(input.as_bytes()).unwrap(), expected);
        }
    }

    #[test]
    fn a_short_password_is_refused_with_the_reason() {
        let err = parse("owner@example.com", "eleven char").unwrap_err();

        assert_eq!(err.to_string(), "password must be at least 12 characters");
    }

    #[test]
    fn an_invalid_email_is_refused_with_the_reason() {
        let err = parse("not-an-email", "correct horse battery").unwrap_err();

        assert_eq!(err.to_string(), "not-an-email is not a valid email address");
    }
}
