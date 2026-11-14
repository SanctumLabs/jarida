use clap::{Args, Parser, Subcommand};
use jarida_lib::app::application::Application;
use jarida_lib::app::cli;
use jarida_lib::app::config::settings::{Settings, get_configuration};
use jarida_lib::infra::telemetry::logging::{
    get_logger_subscriber, init_logger_subscriber, setup_logging,
};
use std::process::ExitCode;

/// The Jarida newsletter server. With no command, it serves the API.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Manage Accounts from the command line.
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Create an Active Owner. Refused if an Account with the email exists.
    CreateOwner(AccountArgs),
    /// Set a new password on an Active Account and end all its Sessions.
    ResetPassword(AccountArgs),
}

#[derive(Args)]
struct AccountArgs {
    /// The Account's email address.
    #[arg(long)]
    email: String,
    /// Read the password from the first line of stdin instead of prompting for it.
    #[arg(long)]
    password_stdin: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let configuration = get_configuration().expect("Failed to read configuration");

    let Some(Command::Admin(command)) = cli.command else {
        setup_logging(&configuration);
        return match serve(configuration).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Error: {error}");
                ExitCode::FAILURE
            }
        };
    };

    // Logs go to stderr so stdout carries only the command's own output.
    init_logger_subscriber(get_logger_subscriber(
        configuration.application.name.clone(),
        configuration.telemetry.level.clone(),
        std::io::stderr,
    ));
    let result = admin(command, configuration).await;
    match result {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs an admin command and returns what to tell the operator. The password is read here and
/// never printed.
async fn admin(command: AdminCommand, configuration: Settings) -> anyhow::Result<String> {
    let os_user = cli::os_user();
    match command {
        AdminCommand::CreateOwner(args) => {
            let password = cli::read_password(args.password_stdin)?;
            cli::create_owner(configuration, &args.email, &password, &os_user).await?;
            Ok(format!("Created the owner {}", args.email))
        }
        AdminCommand::ResetPassword(args) => {
            let password = cli::read_password(args.password_stdin)?;
            cli::reset_password(configuration, &args.email, &password, &os_user).await?;
            Ok(format!("Reset the password of {}", args.email))
        }
    }
}

async fn serve(configuration: Settings) -> std::io::Result<()> {
    let application = Application::build(configuration).await?;
    application.run().await
}

#[cfg(test)]
mod tests {
    use super::{AdminCommand, Cli, Command};
    use clap::{CommandFactory, Parser};

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn no_command_serves() {
        assert!(Cli::parse_from(["jarida_server"]).command.is_none());
    }

    #[test]
    fn create_owner_takes_an_email_and_reads_the_password_from_stdin_on_request() {
        let cli = Cli::parse_from([
            "jarida_server",
            "admin",
            "create-owner",
            "--email",
            "owner@example.com",
            "--password-stdin",
        ]);

        let Some(Command::Admin(AdminCommand::CreateOwner(args))) = cli.command else {
            panic!("not create-owner");
        };
        assert_eq!(args.email, "owner@example.com");
        assert!(args.password_stdin);
    }

    #[test]
    fn a_password_is_never_an_argument() {
        assert!(
            Cli::try_parse_from([
                "jarida_server",
                "admin",
                "reset-password",
                "--email",
                "owner@example.com",
                "--password",
                "correct horse battery",
            ])
            .is_err()
        );
    }
}
