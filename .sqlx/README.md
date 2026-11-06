# SQLx Query Cache

This contains the SQLx query cache for the project. This includes SQLx query cache files that are used by SQLX to cache queries.
These files are committed with the project as well as the deployment.

To create these cache files run `make db.prepare`. If there are no changes to the queries used in the project, no changes 
are made to the cache files. Otherwise, always commit the changes to the cache files.
