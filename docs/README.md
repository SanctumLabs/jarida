# Documentation

What is true now:

- [README](../README.md): what Jarida is, how to run it, and what production needs.
- [API reference](api/README.md): every route, setting and admin command. The
  [Yaak collection](api/collections/yaak/README.md) has ready-made requests for most routes.
- [CONTEXT.md](../CONTEXT.md): what each term means.
- [AGENTS.md](../AGENTS.md): architecture and conventions.

## Design records

`superpowers/` holds what was decided before each piece was built, and why. They are dated and not
kept up to date: where one disagrees with the code, the code is right.

| Subject | Design | Plan | State |
|---|---|---|---|
| HTTP client | [design](superpowers/specs/2026-11-08-http-client-design.md) | [plan](superpowers/plans/2026-11-08-http-client.md) | Built |
| Admin accounts and audit trail | [design](superpowers/specs/2026-11-12-admin-auth-design.md) | [plan](superpowers/plans/2026-11-12-admin-auth.md) | Built |
| Newsletters | [design](superpowers/specs/2026-11-14-newsletters-design.md), [brief](superpowers/specs/2026-11-12-newsletters-brief.md) | [plan](superpowers/plans/2026-11-14-newsletters.md) | Built |
| Unsubscribe and Removal | [design](superpowers/specs/2026-11-19-unsubscribe-and-removal-design.md), [brief](superpowers/specs/2026-11-12-unsubscribe-brief.md) | [plan](superpowers/plans/2026-11-20-unsubscribe-and-removal.md) | Built |
| Publisher accounts | [design](superpowers/specs/2026-11-24-publisher-accounts-design.md) | [plan](superpowers/plans/2026-11-25-publisher-accounts.md) | Built |
| Transactional outbox | [design](superpowers/specs/2026-11-30-outbox-design.md) | [plan](superpowers/plans/2026-12-02-outbox.md) | Built; operations are [#12](https://github.com/SanctumLabs/jarida/issues/12) |
| Issues | [design](superpowers/specs/2026-12-05-issues-design.md) | [plan](superpowers/plans/2026-12-05-issues.md) | Built |
| Subscriber accounts | [brief](superpowers/specs/2026-11-12-subscriber-accounts-brief.md) | | Not started, [#16](https://github.com/SanctumLabs/jarida/issues/16) |
