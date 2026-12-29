####################################################
## Database utility commands
####################################################

.PHONY: db.shell
db.shell: ## Opens psql inside the local Postgres container, e.g. make db.shell
	docker compose exec postgres psql -U $${POSTGRES_USER:-jarida-user} -d $${POSTGRES_DB:-jaridadb}

# DATABASE_URL (below) is the owner role: it runs migrations and owns the tables. The app runs as jarida_app.
DATABASE_USER ?= jarida-user
DATABASE_PASSWORD ?= jarida-pass
DATABASE_HOST ?= localhost
DATABASE_PORT ?= 5432
DATABASE_NAME ?= jaridadb
# The one in .env comes before the default, so that migrations reach the database the build checks queries against.
DATABASE_URL ?= $(or $(shell sed -n 's/^DATABASE_URL=//p' $(ROOT_DIR)/.env 2>/dev/null | tr -d '"'),postgres://${DATABASE_USER}:${DATABASE_PASSWORD}@${DATABASE_HOST}:${DATABASE_PORT}/${DATABASE_NAME})

.PHONY: db.create
db.create: tools.check.slqxcli ## Creates database. If DATABASE_URL is not provided. this is defaulted. e.g. make db.create DATABASE_URL=postgres://${DB_USER}:${DB_PASSWORD}@${DB_HOST}:${DB_PORT}/${DB_NAME}
	@echo "Creating database"
	sqlx database create -D $(DATABASE_URL)

.PHONY: db.prepare
db.prepare: ## Prepares the SQLX query cache.
	@echo "Preparing database query cache..."
	cargo sqlx prepare

.PHONY: db.drop
db.drop: tools.check.slqxcli confirm ## Drops the database to a clean slate. DATABASE_URL is optional and defaulted e.g. make db.drop DATABASE_URL=<DATABASE_URL>
	@echo "Dropping database to a clean slate..."
	sqlx database drop -D $(DATABASE_URL)

.PHONY: db.migrate.add
db.migrate.add: tools.check.slqxcli ## Adds a new migration. e.g make db.migrate.add MIGRATION_NAME=create_subscriptions
	@echo "Creating migration $(MIGRATION_NAME)"
	sqlx migrate add $(MIGRATION_NAME)

.PHONY: db.migrate.run
db.migrate.run: tools.check.slqxcli ## Runs migration. e.g make db.migrate.run DATABASE_URL=<database-ur>, DATABASE_URL is defaulted
	@echo "Running migration"
	sqlx migrate run --database-url $(DATABASE_URL)

.PHONY: db.audit.unmatched
db.audit.unmatched: ## Lists Change Records with no Audit Event in the same transaction. Run as the owner role, e.g. make db.audit.unmatched DATABASE_URL=<database-url>
	psql "$(DATABASE_URL)" -f scripts/database/audit/unmatched_changes.sql
