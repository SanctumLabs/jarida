####################################################
## CI utility commands
####################################################

.PHONY: audit
audit: ## Runs an audit on the dependency tree of the project, e.g. make audit
	cargo audit

# Mirrors the check jobs in .github/workflows/ci.yml and .gitlab-ci.yml, so a green run here means
# a green pipeline. Unlike `make test.check`, clippy warnings fail the run.
.PHONY: ci.check
ci.check: ## Runs the same checks as CI (format, clippy with warnings as errors, unit and integration tests, CI scripts). Docker must be running, e.g. make ci.check
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	cargo test --locked --workspace --lib --bins
	cargo test --locked --workspace --doc
	cargo test --locked --workspace --test integration
	scripts/ci/test-image-tags.sh
