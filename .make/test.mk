####################################################
## Testing utility commands
####################################################

.PHONY: test
test: ## Runs tests on the project, e.g. make test
	@echo "Running tests"
	cargo test

# Ref: https://github.com/xd009642/tarpaulin
.PHONY: test.coverage
test.coverage: ## Runs coverage checks with tarpaulin (e.g make coverage)
	docker run --rm --security-opt seccomp=unconfined -v "${PWD}:/volume" xd009642/tarpaulin

.PHONY: test.check
test.check: ## Runs format check, clippy and tests, the same gate CI should run, e.g. make check
	cargo fmt --check
	cargo clippy --all-targets
	cargo test
