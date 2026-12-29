# SQLx Query Cache

What sqlx learned from the database about each `query!`, so that CI and the Docker image can check the
SQL at compile time with no database (`SQLX_OFFLINE=true`).

After changing a query, run `make db.prepare` against a migrated database and commit the result.
