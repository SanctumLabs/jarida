# Jarida

A newsletter service in Rust (actix-web, sqlx, Postgres), built with domain-driven design and ports & adapters.

## Domain language

Read [CONTEXT.md](CONTEXT.md) before naming anything in `src/lib/domain` or a public HTTP field. Use its terms in code, in the same words: `Subscriber`, `SubscriberName`, `Subscription`, `SubscriptionStatus::Pending`, `subscribe`, `SubscribeError::Duplicate`. When a new concept appears, or a term turns out fuzzy, update `CONTEXT.md` in the same change. Its "Flagged ambiguities" are open decisions for the user, so ask before building on one of them.

## Dependency direction

Each module under `src/lib/` has one job, and dependencies point inward to `domain`:

- `domain/<context>/`: entities, value objects, port traits (`ports/`), and the service that implements the service port. Domain rules live here: the service builds entities (identity, status, timestamps) and the datastore only stores them. It depends only on std, `chrono`, `uuid`, `thiserror`, `anyhow` and validation crates. It never depends on actix or sqlx.
- `inbound/http/`: actix adapters. Handlers are generic over a service port (`subscribe<S: SubscriptionServicePort>`), parse DTOs into domain requests, and call the port.
- `outbound/`: sqlx adapters that implement the datastore ports, plus the clients they use, and the email adapters (`outbound/email/`) that implement the mailer ports, such as `ConfirmationMailerPort`.
- `infra/`: shared technical clients (Postgres, `HttpClient`, telemetry). It depends on nothing in `domain`, `inbound` or `outbound`, and outbound adapters receive their configured clients from `app/`. `HttpClient` (`infra/clients/http/`) owns auth, the per-attempt timeout and an optional total deadline, error mapping, retries, the retry budget, the circuit breaker and pool tuning, so an API client only knows its paths and payloads. It retries a `POST` or `PATCH` after a timeout or 5xx only when the request carries an `Idempotency-Key`.
- `app/`: configuration and the composition root (`application.rs`), the one place where concrete adapters are built and named.

## Request path conventions

- **Value objects are always valid.** Their constructor is the only way to build one (`EmailAddress::new`, `SubscriberName::new`), and its error says why the input was rejected. Parse raw input at the inbound edge in the DTO's `try_into_domain`; the domain receives only parsed types.
- **Each domain operation has its own error enum** (`SubscribeError`). Outbound adapters translate driver errors into it (a Postgres unique violation becomes `Duplicate`). Handlers return `Result<ApiSuccess<T>, ApiError>`, and the `From<DomainError> for ApiError` impls live next to the handler. The request path propagates errors with `?`.
- **Services reach handlers through `ApiV1::scope(web::Data<S>)`**, which registers the app data and the routes that extract it under the same type parameter. Actix looks app data up by exact type, and a mismatch fails only at request time ("Requested application data is not configured correctly"), so add a new service as another argument to that scope.
- One folder per use case: `inbound/http/<resource>/handlers/<use_case>/{handler.rs, *_dto.rs}`.

## Tests

Test each module through its interface, and pick the cheapest seam that exercises the behaviour:

- **Domain services**: `#[cfg(test)]` module next to the service, using an in-memory adapter for the datastore port.
- **Handlers**: `#[cfg(test)]` module next to the handler, mounting `ApiV1::scope` with a stub service in `actix_web::test`. Request validation and status-code mapping belong here.
- **Value objects and entities**: `#[cfg(test)]` module in the same file.
- **Integration** (`tests/integration.rs`): only what needs real Postgres, such as persistence and database constraints. Each test starts its own Postgres container through testcontainers, so Docker must be running. `tests/conf/spawn_app()` points the app at that container; assert on rows through `get_test_db().pool()`.

`make test.unit` runs everything except integration, `make test.integration` runs the Docker-backed suite, and `make ci.check` runs the full CI gate (fmt, clippy with `-D warnings`, both suites).

## Database

- **sqlx `query!` checks SQL at compile time.** With `DATABASE_URL` set (`.env` sets it; it is not committed, `make create.envfile` copies it from `.env.example`), every build connects to Postgres. With no database running, build with `SQLX_OFFLINE=true` to use the committed query metadata in `.sqlx/`; CI always builds this way. After adding or changing a `query!`, start the database, run the migrations, run `make db.prepare`, and commit the updated `.sqlx/`.
- **Two database roles.** The owner (`DATABASE_URL`, the Postgres user in `compose.yaml`) runs migrations and owns every table. The server connects as `jarida_app` (`database.username`), which owns nothing and cannot run DDL. Provisioning (`scripts/database/postgres/init-db.sh`, and the integration harness) creates the role; migrations never do. Each migration that adds a table grants to `jarida_app` explicitly (`GRANT SELECT, INSERT ON ...`, no `ALTER DEFAULT PRIVILEGES`), and a new table without a grant fails the integration tests, which run the app as `jarida_app`.
- **Migrations that change rows in an audited table** (`accounts`, `credentials`, `invites`, `audit_events`, `newsletters`, `newsletter_images`, `subscriptions`, `subscribers`, `publisher_profiles`, `verification_tokens`, `issues`) start with `SELECT set_config('jarida.actor', 'migration:<name>', true);`, so `make db.audit.unmatched` does not report them.
- **`outbox_messages` is deliberately unaudited** (no `record_change()` trigger). Its rows reference audited rows, and each owed email follows the Audit Event of the change that caused it.
- **`issue_fanouts` is deliberately unaudited** for the same reason: it holds a fan-out worker's cursor and lease, which change with no Actor. The one audited write a fan-out makes, marking its Issue Sent, records an `issue.finished_sending` Audit Event from `Actor::System { process: "issue_fanout" }` (`actor_kind = 'system'`).
- Schema changes are new files in `migrations/`, created with `make db.migrate.add MIGRATION_NAME=<name>`. Never edit a migration that has already been applied. A migration that reshapes existing tables must carry their existing rows forward.

## Running locally

1. `make create.envfile` writes `.env` from `.env.example`.
2. `docker compose up -d postgres` starts Postgres and, on first boot, creates the `jarida_app` role. `make docker.up.d PROFILES=database` also starts it, but with a three-node CockroachDB cluster the app does not use.
3. `make tools.install.slqxcli` once, then `make db.migrate.run` applies `migrations/` as the owner. The server never migrates on start.
4. `make run` serves the API on `127.0.0.1:8900` with `configuration/local.yaml`. `email.provider` is `log` there, so emails are logged with their links (the confirmation link included) instead of sent.
5. `cargo run --bin jarida_server -- admin create-owner --email <email>` creates the first Owner, who logs in at `POST /api/v1/auth/login`. `docs/api/README.md` describes every route.

## Configuration

Settings come from `configuration/base.yaml`, then `configuration/<APP_ENVIRONMENT>.yaml` (local, docker or production), then `APP_`-prefixed environment variables, with `__` for nesting (`APP_DATABASE__PORT`). A new setting needs a field in a struct under `app/config/`. YAML sections without a struct (`redis`, `rate_limiter`) are ignored for now.

## Commits

Conventional Commits, scoped to the area, for example `feat(domain, subscription): ...`, `fix(subscriptions): ...`, `test: ...`.
