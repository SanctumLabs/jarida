#!/usr/bin/env bash
#
# Bootstraps the CockroachDB cluster and provisions one database per microservice.
#
# Run once by the `crdb-init` one-shot container after the crdb-1/2/3 nodes start:
#   1. `cockroach init` promotes the joined nodes into a live cluster (idempotent —
#      a second run against an initialized cluster is treated as success).
#
# Everything runs in --insecure mode, which is fine for local development. For
# staging/production, generate certificates and switch to --certs-dir instead.

set -euo pipefail

CRDB_HOST="${CRDB_HOST:-crdb-1}"
DATABASE="${CRDB_DATABASE:-jaridadb}"

echo "Waiting for ${CRDB_HOST} to accept connections..."
for _ in $(seq 1 30); do
	if cockroach sql --insecure --host="${CRDB_HOST}" -e "SELECT 1" >/dev/null 2>&1; then
		break
	fi
	# Cluster not initialized yet — try to initialize it, then retry the probe.
	cockroach init --insecure --host="${CRDB_HOST}" >/dev/null 2>&1 || true
	sleep 2
done

echo "Initializing cluster (no-op if already initialized)..."
cockroach init --insecure --host="${CRDB_HOST}" 2>&1 | grep -v "already been initialized" || true

echo "Creating database: ${DATABASE}"
db="$(echo "${DATABASE}" | xargs)" # trim whitespace
echo "  Creating database '${db}'"
cockroach sql --insecure --host="${CRDB_HOST}" -e "CREATE DATABASE IF NOT EXISTS ${db};"

echo "CockroachDB initialization complete"
cockroach sql --insecure --host="${CRDB_HOST}" -e "SHOW DATABASES;"
