# Architecture diagrams

The diagrams on jarida's project page (folio.brianlusina.com, through `.portfolio.md`) come from two tools:

- **Structure**: `jarida.c4` is a [LikeC4](https://likec4.dev) model, exported to PNG.
- **Flows**: each `*.sequence.json` is an [Archify](https://archify.si) sequence diagram whose participants and steps cite the code at a pinned commit, exported to SVG.

| Diagram | Source | File | Shows |
| --- | --- | --- | --- |
| `index` | `jarida.c4` | `docs/diagrams/index.png` | The binary's three ways in (HTTP adapters, the Issue fan-out worker, the outbox relay) calling the domain services, which use PostgreSQL, Resend and S3-compatible storage. Also the page's cover. |
| `send-issue` | `send-issue.sequence.json` | `docs/diagrams/send-issue.svg` | Sending an Issue: the Send request, the fan-out in chunks, and delivery on the relay's bulk lane with its checks, idempotency keys and retries |

## Tools

- **LikeC4** runs through `npx` (pinned in `.make/diagrams.mk`). Exporting PNGs needs Chromium; if Playwright can't find it, run `npx playwright install chromium`.
- **Archify** is a project-scoped agent skill, pinned to a release tag in `skills-lock.json`; its files are gitignored. Run `make diagrams.tools` once to restore it into `.claude/skills/archify`. Validating and exporting SVG need no browser.

## Changing a diagram

1. Edit the source:
   - Structure: `jarida.c4`. `npx likec4@1.62.0 start docs/architecture` previews it.
   - A flow: `<name>.sequence.json`. Follow the skill's `SKILL.md`, keep `meta.repository.revision` on the commit you read, and cite the file and line behind each participant and step. `node .claude/skills/archify/bin/archify.mjs finalize sequence docs/architecture/<name>.sequence.json <scratch>/<name>.html --repo-root . --quality showcase` checks the layout in a browser and builds an interactive viewer; don't commit the HTML.
2. Run `make diagrams` to validate both kinds of source and re-export.
3. Look at the output. Anything wider than about 3,000 px is unreadable on the project page, which is 1,200 px wide.
4. Commit the source and what it changed in `docs/diagrams/`.

The Diagrams workflow runs `make diagrams.check` on pull requests. It fails when a source is invalid, a sequence cites code that no longer exists, the `.c4` model changed without a re-export, a view's PNG is missing, or a sequence's SVG differs from a fresh export.

## Updating the project page

`.portfolio.md` at the repository root is the project's page on folio.brianlusina.com. Update it in the same pull request as a change that makes it untrue, such as a change to subscribing, sending an Issue, the fan-out, the outbox relay and its retries, the email headers, or the database roles and audit trail, and set `lastReviewed` to the day you checked the whole page. The Portfolio workflow fails once `lastReviewed` is more than 6 months old. The site reads the file from `develop`, and a push to `develop` that changes it refreshes the page.
