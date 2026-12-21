# ttyak — where things stand

The current state, in short. This page is rewritten when things change, never appended to; keep it near 100 lines.
What happened before is in [history/](history/README.md), the plans' ledgers and `git log`.

Last rewritten: 2026-12-21 (0.14.2 released — hardening and a security review — without macOS).

## Latest release

- **0.14.2**, released 2026-12-21: [release page](https://github.com/dmytrobsp/ttyak/releases/tag/v0.14.2), from
  milestone 0.14.2 (ledger [2026-12-21-milestone-0.14.2.md](superpowers/ledgers/2026-12-21-milestone-0.14.2.md), with
  the release's record): hardening, then a security review of the whole app in three parts, every finding fixed; six
  security advisories published with it (listed on the release page). What users notice: saved attachments get plain
  names and a `ttyak` folder when there is no Downloads folder; pictures only from Slack, size-limited, what is on
  screen first; `auth login --cookie -`; ttyak's own files owner-only.
- **0.14.1**, released 2026-12-18: [release page](https://github.com/dmytrobsp/ttyak/releases/tag/v0.14.1), an urgent
  fix (#100, its record in the issue; design [2026-12-18-canvases-design.md](superpowers/specs/2026-12-18-canvases-design.md)):
  a canvas in a message shows with its title and opens in ttyak, read-only; links to messages and unknown elements no
  longer vanish from the text; an edit keeps the message's links; the session goes only to Slack's own hosts.
- **0.14.0**, released 2026-12-16: [release page](https://github.com/dmytrobsp/ttyak/releases/tag/v0.14.0), from
  milestone 0.14.0, the navigation rework (design
  [2026-12-15-navigation-design.md](superpowers/specs/2026-12-15-navigation-design.md), ledger
  [2026-12-15-milestone-0.14.0.md](superpowers/ledgers/2026-12-15-milestone-0.14.0.md) with the release's record and
  the retro).
- What 0.14.0 brought: one shared viewport (`viewport.rs`) owns every view's position — eased 160 ms glides, never a
  snap or a second correction; ↑/↓ read through long messages with a two-line peek; Shift+↑/↓ one line; PgUp/PgDn
  half a page; long messages and snippets collapsed, `z` to expand in place; Enter focuses a conversation's messages,
  typing only with `i`; readable dim text on a selected row in the `terminal` theme (#2, #49, #86, #87). Two settings:
  `smooth_scrolling`, `collapse_lines`.
- **No macOS build since 0.12.3**: `packaging/held_back.json` holds macOS back at 0.12.3 — not built, the
  Homebrew tap at 0.12.3, install.sh and the site give 0.12.3 on a Mac
  ([#85](https://github.com/dmytrobsp/ttyak/issues/85), [RELEASING.md](RELEASING.md) step 1).
- Before it: 0.13.0 (2026-12-15), 0.12.3 (2026-10-29), 0.12.2, 0.12.1 and 0.12.0 (October).
- The wiki was published at the v0.14.2 tag; the README is the short front door, the
  [wiki](https://github.com/dmytrobsp/ttyak/wiki) is the manual.
- The whole `cargo test` passed for 0.14.2: in CI on Linux and macOS, and on Windows in a throwaway Windows 11 clone
  (CI does not run the Windows tests: #61; the recipe in
  [live-testing.md](agents/live-testing.md#the-whole-cargo-test-in-a-clone)).
- How a release is made: [RELEASING.md](RELEASING.md).

## In flight

- Nothing is being built. Tests and `cargo run` on Linux start under a memory cap (`tools/capped-run.sh`, AGENTS.md).
- Milestone [0.15.0](https://github.com/dmytrobsp/ttyak/milestone/7) is open with the rest of what canvases do
  ([#101](https://github.com/dmytrobsp/ttyak/issues/101), `size:l`: a start sitting and a design first).

## Outside waits

- **macOS builds** wait for the maintainer to accept Apple's agreement, and that waits on the sign-in: Apple does not
  send the account holder its two-factor code (2026-12-15) — [#85](https://github.com/dmytrobsp/ttyak/issues/85). Until
  then every release keeps macOS held back (`packaging/held_back.json`).
- **Package registries** (winget, Chocolatey): winget gets only the newest version — its 0.14.2 submission waits for
  the CLA and review; Chocolatey's 0.14.2 waits for moderation (it lists 0.14.0) — tracked in
  [#40](https://github.com/dmytrobsp/ttyak/issues/40), updated at each release.
- **The AUR**: publishing waits for its sign-up to reopen — [#4](https://github.com/dmytrobsp/ttyak/issues/4).
- **The Apple Developer ID certificate** expires 2027-11-22: renew it before then —
  [#62](https://github.com/dmytrobsp/ttyak/issues/62).

## Next topics

**How the next work is chosen:** with no milestone open, an agent does not pick from `later` on its own. It proposes
a milestone to the maintainer (a few related issues, and why they go together), and the maintainer decides.
`needs-user` issues wait for the maintainer.

The maintainer's next topics, about how the work gets done (`process`, `needs-user`):

- From the maintainer's try-out of 0.14.0: memory from scrolled-through history is never released
  ([#97](https://github.com/dmytrobsp/ttyak/issues/97), `needs-user`: the eviction criteria), image previews often
  draw blank ([#98](https://github.com/dmytrobsp/ttyak/issues/98)); and from its review, a selection far behind the
  view slows every draw ([#92](https://github.com/dmytrobsp/ttyak/issues/92)).
- Layout detection for shortcuts ([#78](https://github.com/dmytrobsp/ttyak/issues/78)).
- [#39](https://github.com/dmytrobsp/ttyak/issues/39) — maintenance: watch dependencies and Slack for changes,
  re-test when they change.

The rest of the queue: the [`later` milestone](https://github.com/dmytrobsp/ttyak/milestones), curated with
`-label:triage`.

- Recent filings (2026-10-27, from the housekeeping audit): [#43](https://github.com/dmytrobsp/ttyak/issues/43) — what
  ttyak doesn't do yet (the wiki's [Not supported yet](wiki/Not-supported-yet.md) page), and #44–#62 — the minors,
  known issues and checks that were never filed.
- Known issues: #1 (Windows: keys typed right after start are lost), #55, #58, #59.
- Bigger features waiting for the maintainer: #3 (signed Linux builds), #5 (Windows signing).

List them: `gh issue list -R dmytrobsp/ttyak -m later -S '-label:triage'`.

## Where things live

| What | Where |
|---|---|
| Agent instructions, hard rules | [AGENTS.md](../AGENTS.md) (start here); `AGENTS.local.md` for this machine's specifics |
| The workflow | [agents/workflow.md](agents/workflow.md): queue, planning, executing, commits, docs, releasing |
| Live checks | [agents/live-testing.md](agents/live-testing.md) — read before any live check |
| A new machine | [agents/setup.md](agents/setup.md), [agents/local-template.md](agents/local-template.md) |
| The queue | [GitHub Issues](https://github.com/dmytrobsp/ttyak/issues); registries in #40 |
| Designs, plans | [superpowers/specs/](superpowers/specs/), [superpowers/plans/](superpowers/plans/) |
| Plan ledgers | [superpowers/ledgers/](superpowers/ledgers/README.md) (committed); scratch in `.superpowers/sdd/` (ignored) |
| History | [history/](history/README.md): every step up to 0.12.2 with its LIVE/UNIT/NOT record and commit; the bug log |
| Architecture | [DESIGN.md](DESIGN.md); Slack's endpoints in [protocol/](protocol/) |
| Releasing | [RELEASING.md](RELEASING.md) |
| The user manual | the [wiki](https://github.com/dmytrobsp/ttyak/wiki), edited in [wiki/](wiki/Home.md), published at each release |
| The site | `site/` (ttyak.sh), built by `tools/site/fill.py` |

## Keeping this page

- Rewrite it when a release ships, a plan starts or ends, an outside wait changes or the next topics change.
- Short plain lines; links to issues, plans and ledgers instead of detail. What is done goes to the ledger and
  `git log`, not here.
- Nothing private: no workspace, account, machine or person names (`AGENTS.local.md` holds those).
