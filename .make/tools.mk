####################################################
## Tool commands
## Used for tooling that is used for the application
####################################################

SQLX_CLI_VERSION ?= 0.9.0

.PHONY: tools.install.slqxcli
tools.install.slqxcli: ## Installs sqlx-cli tooling if SQLX_CLI_VERSION is not provided, it defaults to 0.9.0, e.g. make tools.install.slqxcli SQLX_CLI_VERSION=0.9.0
	@echo "Installing sqlx-cli tool"
	cargo install --version="~$(SQLX_CLI_VERSION)" sqlx-cli --no-default-features --features rustls,postgres

.PHONY: tools.install.slqxcli
tools.check.slqxcli: ## Checks if sqlx-cli tooling is installed locally.
	@if ! command -v sqlx >/dev/null 2>&1; then \
		echo "${RED} sqlx is not installed. Install the sqlx-cli${RESET}"; \
		echo "${YELLOW}  cargo install --version="~$(SQLX_CLI_VERSION)" sqlx-cli --no-default-features --features rustls,postgres${RESET}"; \
		exit 1; \
	fi

.PHONY: admin.create.owner
admin.create.owner: ## Creates a new admin owner. e.g. make admin.create.owner EMAIL=test@example.com
	cargo run --bin jarida_server -- admin create-owner --email $(EMAIL)

.PHONY: admin.reset.pass
admin.reset.pass: ## Resets an account password
	cargo run --bin jarida_server -- admin reset-password --email $(EMAIL)