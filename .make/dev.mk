####################################################
## Development utility commands
####################################################

.PHONY: update
update: ## Runs an update with the latest versions of all dependencies, e.g make update
	@echo "Updating all dependencies to latest versions"
	cargo update

# log level to use when running the application locally. Other options are info, trace, warn, error
LOG_LEVEL ?= debug

.PHONY: run
run: ## Runs the application, e.g make run LOG_LEVEL=debug, LOG_LEVEL is optional and defaults to debug
	@echo "Running application"
	RUST_LOG=$(LOG_LEVEL) cargo run

.PHONY: expand
expand: ## Expands the application's macros for inspection, e.g make expand
	@echo "Expanding macro output"
	cargo expand

.PHONY: build
build: ## Runs a build on the project, e.g make build
	@echo "Building project"
	cargo build

.PHONY: add.dep
add.dep: ## Adds a new dependency to the project, e.g. make add.dep DEP=anyhow
	@echo "Adding dependency $(DEP)"
	cargo add $(DEP)

.PHONY: add.dep.dev
add.dep.dev: ## Adds a new dev-dependency to the project, e.g. make add.dep.dev DEP=anyhow
	@echo "Adding dev-dependency $(DEP)"
	cargo add --dev $(DEP)

.PHONY: remove.dep
remove.dep: ## Adds a new dev-dependency to the project, e.g. make remove.dep DEP=anyhow
	@echo "Removing dependency $(DEP)"
	cargo remove $(DEP)

.PHONY: fmt
fmt: ## Formats the project, e.g. make fmt
	@echo "Formatting code"
	cargo fmt

.PHONY: check
check: ## Runs a check on the project, e.g. make check
	@echo "Running a check on the project"
	cargo check

.PHONY: watch.check
watch.check: ## Formats the project, e.g. make watch.check
	@echo "Setting up watch to run checks on code changes"
	cargo watch -x check

.PHONY: watch.test
watch.test: ## Watches the project, e.g. make watch.test
	@echo "Setting up watch to run tests on code changes"
	cargo watch -x test

.PHONY: watch.all
watch.all: ## Watches the project, e.g. make watch.all
	@echo "Setting up watch to run checks, test and run code on code changes"
	cargo watch -x check -x test -x run

# Ref: https://github.com/rust-lang/rust-clippy
.PHONY: lint
lint: ## Runs lints on the project, e.g. make lint
	@echo "Running linter with clippy"
	cargo clippy

.PHONY: clippy
clippy: ## Runs clippy, e.g. make clippy
	cargo clippy --locked --workspace --all-targets -- -D warnings
