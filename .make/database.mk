####################################################
## Database utility commands
####################################################

.PHONY: db.up
db.up: ## Starts the local Postgres (PostGIS) container and waits until it is healthy, e.g. make db.up
	docker compose up -d --wait postgres

.PHONY: db.down
db.down: ## Stops the local Postgres container, keeping its data, e.g. make db.down
	docker compose down

.PHONY: db.reset
db.reset: confirm ## Deletes the local Postgres container AND its data volume, e.g. make db.reset
	docker compose down -v

.PHONY: db.shell
db.shell: ## Opens psql inside the local Postgres container, e.g. make db.shell
	docker compose exec postgres psql -U $${POSTGRES_USER:-events} -d $${POSTGRES_DB:-events}

DATABASE_USER ?= jarida-user
DATABASE_PASSWORD ?= jarida-pass
DATABASE_HOST ?= localhost
DATABASE_PORT ?= localhost
DATABASE_NAME ?= jaridadb
DATABASE_URL ?= postgres://${DATABASE_USER}:${DATABASE_PASSWORD}@${DATABASE_HOST}:${DATABASE_PORT}/${DATABASE_NAME}

.PHONY: db.create
db.create: ## Creates database. If DATABASE_URL is not provided. this is defaulted. e.g. make db.create DATABASE_URL=postgres://${DB_USER}:${DB_PASSWORD}@${DB_HOST}:${DB_PORT}/${DB_NAME}
	@echo "Creating database"
	sqlx database create -D $(DATABASE_URL)

.PHONY: db.migrate.add
db.migrate.add: ## Adds a new migration. e.g make db.migrate.add MIGRATION_NAME=create_subscriptions
	@echo "Creating migration $(MIGRATION_NAME)"
	sqlx migrate add $(MIGRATION_NAME)

.PHONY: db.migrate.run
db.migrate.run: ## Runs migration. e.g make db.migrate.run
	@echo "Running migration"
	sqlx migrate run
