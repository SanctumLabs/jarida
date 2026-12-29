# Subscriber accounts: brief

Status: not started.

Tracked in https://github.com/SanctumLabs/jarida/issues/16.

Project 4 of 4. Not a design yet. Context: `docs/superpowers/specs/2026-11-12-admin-auth-design.md`.

**Depends on:** Admin authentication (reuses the Account and Credential model).

## Decided

- Subscribers who log in reuse the Account and Credential model from project 1.
- Changing a Subscriber Name lives here, because it needs a known Subscriber (project 2 makes the first name given win).

## Open

- How a Subscriber Account relates to a Subscriber identified by Email Address.
- Which login methods (password, magic link, OAuth), and account linking only on verified email.
