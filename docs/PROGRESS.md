# ttyak — where things stand

The current state, in short. This page is rewritten when things change, never appended to; keep it near 100 lines.
What happened before is in [history/](history/README.md), the plans' ledgers and `git log`.

Last rewritten: 2026-12-14 (milestone 0.13.0 started).

## Latest release

- **0.12.3**, released 2026-10-29: [release page](https://github.com/dmytrobsp/ttyak/releases/tag/v0.12.3), the
  first release of a milestone run by the multi-agent workflow (below).
- What it brought: a conversation with more unread than a page loads back to the first of them (the "new" line in
  the right place, a note past five pages), and a link or notification lands on its message; the Huddles view's
  "1 h", names instead of ids, a start notice independent of event order, its short audio line translated; 307/308
  redirects followed only to Slack's own hosts; mouse buttons 10 and 11 read and ignored; timeouts in pages.yml.
- Before it: 0.12.2 (2026-10-26, Windows hardening, VIPs as in Slack, notification fixes), 0.12.1 and 0.12.0
  (2026-10-25, attention: notifications, the bell, the tab title, clicks).
- The wiki was published at the v0.12.3 tag; the README is the short front door, the
  [wiki](https://github.com/dmytrobsp/ttyak/wiki) is the manual.
- The whole `cargo test` passed at 0.12.3: in CI on Linux and macOS, and on Windows in throwaway Windows 11 clones
  (CI does not run the Windows tests: #61; the recipe in
  [live-testing.md](agents/live-testing.md#the-whole-cargo-test-in-a-clone)).
- How a release is made: [RELEASING.md](RELEASING.md) (its dry run is now skipped unless the release build's own
  inputs change).

## In flight

- **Milestone [0.13.0](https://github.com/dmytrobsp/ttyak/milestone/5)** (started 2026-12-14, from the maintainer's
  daily use): plan [2026-12-14-milestone-0.13.0.md](superpowers/plans/2026-12-14-milestone-0.13.0.md), ledger
  [2026-12-14-milestone-0.13.0.md](superpowers/ledgers/2026-12-14-milestone-0.13.0.md). Units:
  - `keys` — shortcuts in Russian and Ukrainian layouts ([#73](https://github.com/dmytrobsp/ttyak/issues/73)) and
    AltGr on Windows ([#76](https://github.com/dmytrobsp/ttyak/issues/76)); design
    [2026-12-14-keyboard-layouts-design.md](superpowers/specs/2026-12-14-keyboard-layouts-design.md);
  - `presence` — staying online while ttyak runs ([#74](https://github.com/dmytrobsp/ttyak/issues/74));
  - `rail` — the mention count in the workspace tile's corner ([#75](https://github.com/dmytrobsp/ttyak/issues/75));
  - `small` — the retired `macos-14` runner ([#77](https://github.com/dmytrobsp/ttyak/issues/77): the next release
    needs it) and the Hyprland 0.57 raise ([#72](https://github.com/dmytrobsp/ttyak/issues/72)).

  The smaller units' design: [2026-12-14-milestone-0.13.0-design.md](superpowers/specs/2026-12-14-milestone-0.13.0-design.md).
- Last done: milestone 0.12.3 (released 2026-10-29); before it the milestone workflow (#29) and the test machines
  (#30).

## Outside waits

- **Package registries** (winget, Chocolatey): submissions waiting for review — tracked in
  [#40](https://github.com/dmytrobsp/ttyak/issues/40), updated at each release.
- **The AUR**: publishing waits for its sign-up to reopen — [#4](https://github.com/dmytrobsp/ttyak/issues/4).
- **The Apple Developer ID certificate** expires 2027-11-22: renew it before then —
  [#62](https://github.com/dmytrobsp/ttyak/issues/62).

## Next topics

**How the next work is chosen:** with no milestone open, an agent does not pick from `later` on its own. It proposes
a milestone to the maintainer (a few related issues, and why they go together), and the maintainer decides.
`needs-user` issues wait for the maintainer.

The maintainer's next topics, about how the work gets done (`process`, `needs-user`):

- After 0.13.0: the navigation rework ([#2](https://github.com/dmytrobsp/ttyak/issues/2), the maintainer: "we will
  get to it soon"), and layout detection for shortcuts ([#78](https://github.com/dmytrobsp/ttyak/issues/78)).
- [#39](https://github.com/dmytrobsp/ttyak/issues/39) — maintenance: watch dependencies and Slack for changes,
  re-test when they change.

The rest of the queue: the [`later` milestone](https://github.com/dmytrobsp/ttyak/milestones), curated with
`-label:triage`.

- Recent filings (2026-10-27, from the housekeeping audit): [#43](https://github.com/dmytrobsp/ttyak/issues/43) — what
  ttyak doesn't do yet (the wiki's [Not supported yet](wiki/Not-supported-yet.md) page), and #44–#62 — the minors,
  known issues and checks that were never filed.
- Known issues: #1 (Windows: keys typed right after start are lost), #55, #58, #59.
- Bigger features waiting for the maintainer: #2 (navigation rework), #3 (signed Linux builds), #5 (Windows signing).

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
