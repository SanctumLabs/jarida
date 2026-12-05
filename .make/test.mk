####################################################
## Testing utility commands
####################################################

# default variables
TEST_LOG ?= true

.PHONY: test
test: test.unit test.integration ## Runs unit and integration tests, e.g. make test

.PHONY: check.tests
check.tests: ## Runs a check on the project tests, e.g. make check.tests
	@echo "Running a check on tests in the project"
	cargo check --tests

.PHONY: test.unit
test.unit: ## Runs the in-process tests (lib, bins and doc tests). Needs no database or Docker, e.g. make test.unit
	@echo "Running unit tests"
	cargo test --lib --bins
	cargo test --doc

.PHONY: test.integration
test.integration: ## Runs the integration tests in tests/. Each test starts a Postgres container, so Docker must be running, e.g. make test.integration TEST_LOG=false, TEST_LOG is defaulted to true
	@echo "Running integration tests"
	TEST_LOG=$(TEST_LOG) cargo test --test integration

# Ref: https://github.com/xd009642/tarpaulin
.PHONY: test.coverage
test.coverage: ## Runs coverage checks with tarpaulin (e.g make coverage)
	docker run --rm --security-opt seccomp=unconfined -v "${PWD}:/volume" xd009642/tarpaulin

.PHONY: test.check
test.check: ## Runs format check, clippy and tests, the same gate CI should run, e.g. make check
	cargo fmt --check
	cargo clippy --all-targets
	$(MAKE) test
