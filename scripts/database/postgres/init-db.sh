#!/usr/bin/env bash

# Creates the database inside the Postgres container.
#
# Docker's official postgres image runs every executable script placed in
# /docker-entrypoint-initdb.d/ exactly once, on first boot, while the data
# directory is still empty. The database will be created and owned by POSTGRES_USER.
#
# Re-provisioning: because init scripts only run on an empty data volume, run
# `make docker.reset` to wipe the volumes of every service in compose.yaml, then start Postgres
# again to re-create the database from scratch.

set -x
set -eo pipefail

# Check if a custom user has been set, otherwise default to 'postgres'
DATABASE_USER="${POSTGRES_USER:=postgres}"
# Check if a custom password has been set, otherwise default to 'password'
DATABASE_PASSWORD="${POSTGRES_PASSWORD:=password}"
# Check if a custom database name has been set, otherwise default to 'jaridadb'
DATABASE_NAME="${POSTGRES_DB:=jaridadb}"
# Check if a custom port has been set, otherwise default to '5432'
DATABASE_PORT="${POSTGRES_PORT:=5432}"
# Check if a custom host has been set, otherwise default to 'localhost'
DATABASE_HOST="${POSTGRES_HOST:=localhost}"

# Create the runtime role the application connects as. It owns nothing; migrations grant it
# the privileges it needs. psql connects over the local socket, as the init phase has no TCP listener. Migrations never create it, so provisioning must.
RUNTIME_DATABASE_PASSWORD="${RUNTIME_DATABASE_PASSWORD:=jarida-app-pass}"

psql -v ON_ERROR_STOP=1 \
  -v runtime_password="${RUNTIME_DATABASE_PASSWORD}" \
  -U "${DATABASE_USER}" -d "${DATABASE_NAME}" <<'SQL'
SELECT 'CREATE ROLE jarida_app LOGIN PASSWORD ' || quote_literal(:'runtime_password')
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'jarida_app')
\gexec
SQL
