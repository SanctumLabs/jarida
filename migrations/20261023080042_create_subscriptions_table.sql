-- Add migration script here
CREATE TABLE subscriptions(
    id uuid NOT NULL, PRIMARY KEY (id),
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    subscribed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL default now(),
    updated_at timestamptz NOT NULL default now(),
    deleted_at timestamptz NULL
);
