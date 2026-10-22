####################################################
## Tool commands
## Used for tooling that is used for the application
####################################################

SQLX_CLI_VERSION ?= 0.9.0

.PHONY: tools.install.slqxcli
tools.install.slqxcli: ## Installs sqlx-cli tooling if SQLX_CLI_VERSION is not provided, it defaults to 0.9.0, e.g. make tools.install.slqxcli SQLX_CLI_VERSION=0.9.0
	@echo "Installing sqlx-cli tool"
	cargo install --version="~$(SQLX_CLI_VERSION)" sqlx-cli --no-default-features --features rustls,postgres

