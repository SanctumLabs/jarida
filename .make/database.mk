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
