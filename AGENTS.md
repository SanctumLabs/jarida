# Jarida

A newsletter service in Rust (actix-web, sqlx, Postgres), built with domain-driven design and ports & adapters.

## Domain language

Read [CONTEXT.md](CONTEXT.md) before naming anything in `src/lib/domain` or a public HTTP field. Use its terms (Subscriber, Subscription, Subscriber Name, Subscribe, Duplicate Subscription). When a new concept appears, or a term turns out fuzzy, update `CONTEXT.md` in the same change. Its "Flagged ambiguities" are open decisions for the user, so ask before building on one of them.

## Dependency direction

Each module under `src/lib/` has one job, and dependencies point inward to `domain`:

- `domain/<context>/`: entities, value objects, port traits (`ports/`), and the service that implements the service port. It depends only on std, `chrono`, `uuid`, `thiserror`, `anyhow` and validation crates. It never depends on actix or sqlx.
- `inbound/http/`: actix adapters. Handlers parse DTOs into domain requests and call a service port.
- `outbound/`: sqlx adapters that implement the datastore ports, plus the clients they use.
- `app/`: configuration and the composition root (`application.rs`), the one place where adapters are built and wired together.

A handler that names an outbound type (for example `SubscriptionDatastore`) is existing debt. Point new code at the port trait.

## Request path conventions

- **Value objects are always valid.** Their constructor is the only way to build one (`EmailAddress::new`, `SubscriptionName::new`). Parse raw input at the inbound edge in the DTO's `try_into_domain`; the domain receives only parsed types.
- **Each domain operation has its own error enum** (`CreateSubscriptionError`). Outbound adapters translate driver errors into it (a Postgres unique violation becomes `Duplicate`). Handlers return `Result<ApiSuccess<T>, ApiError>`, and the `From<DomainError> for ApiError` impls live next to the handler. The request path propagates errors with `?`.
- **App data must be registered as `web::Data::new(x)`.** Actix looks app data up by exact type, so `.app_data(x)` paired with a `web::Data<X>` extractor fails at request time with "Requested application data is not configured correctly". Register each shared value once, in `application.rs`.
- One folder per use case: `inbound/http/<resource>/handlers/<use_case>/{handler.rs, *_dto.rs}`.

## Building and testing

- **sqlx `query!` checks SQL at compile time.** With `DATABASE_URL` set (`.env` sets it), every build connects to Postgres. With no database running, build with `SQLX_OFFLINE=true` to use the cached query metadata in `.sqlx/`. After adding or changing a `query!`, start the database and run `make db.prepare` to refresh `.sqlx/`.
- **Integration tests start one Postgres container per test** through testcontainers, so Docker must be running. `tests/conf/spawn_app()` points the app at that container. Assert on persisted rows through `get_test_db().pool()`.
- Unit tests for value objects and entities go in a `#[cfg(test)]` module in the same file.
- `make ci.check` runs the CI gate: fmt, clippy with `-D warnings`, tests, and the CI script tests.
- Schema changes are new files in `migrations/`, created with `make db.migrate.add MIGRATION_NAME=<name>`. Never edit a migration that has already been applied.

## Configuration

Settings come from `configuration/base.yaml`, then `configuration/<APP_ENVIRONMENT>.yaml` (local, docker or production), then `APP_`-prefixed environment variables, with `__` for nesting (`APP_DATABASE__PORT`). A new setting needs a field in a struct under `app/config/`. YAML sections without a struct (`auth`, `redis`, `rate_limiter`) are ignored for now.

## Commits

Conventional Commits, scoped to the area, for example `feat(domain, subscription): ...`, `fix(subscriptions): ...`, `test: ...`.
