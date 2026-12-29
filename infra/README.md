# Infrastructure

Set-up scripts for services the local [`compose.yaml`](../compose.yaml) runs.

- `ministack/init-storage.sh` creates the bucket for Newsletter images when Ministack, the local S3,
  starts. Development only: it makes every object public.

The database's set-up scripts are in [`scripts/database`](../scripts/database).
