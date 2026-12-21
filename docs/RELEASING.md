# Releasing ttyak

The release itself is automated: pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`, which builds every
platform, signs and notarizes the macOS builds, creates the GitHub Release and publishes to the Homebrew tap, the Scoop
bucket, winget, Chocolatey (and the AUR, once it is set up), then the site's Pages run serves the new
`https://ttyak.sh/latest.json`. This page is everything around it, in order. Accounts and secrets:
[distribution/accounts.md](distribution/accounts.md).

A tag is pushed only with the maintainer's word.

## 1. Decide what goes in

- The release's milestone on GitHub (`X.Y.Z`) lists what it should contain:
  `gh issue list -R dmytrobsp/ttyak -m X.Y.Z --state all`.
- Every issue in it is closed, or moved to `later` with a note why. Only release blockers hold a tag up; polish waits
  for the next milestone.
- Fixes on master are reviewed and CI is green on the commit to be tagged.
- **macOS left out on purpose?** `packaging/held_back.json` names the platforms this release does not build, each with
  the newest version that has it: `{}` for a full release, which is the rule. Only macOS can be held back (Apple's
  notarization can be out of reach: an agreement only the account holder can accept). Then macOS is neither built nor
  notarized, the Homebrew tap keeps the last full release (one formula for macOS and Linux), `latest.json` passes the
  list on as `held_back`, and on a Mac install.sh and the site's zips give that version; a Mac's own update check
  finds nothing new. **Back to `{}` as soon as macOS can be built again.**

## 2. Bump the version

- `Cargo.toml` (`[workspace.package] version`) and `crates/ttyak/Cargo.toml` (the `slack-core` dependency's version),
  then `cargo build` to update `Cargo.lock`. Check: `./target/debug/ttyak --version`.
- The attestation example in `docs/wiki/Verifying-downloads.md` names X.Y.Z (see step 7).
- The whole `cargo test`, then one commit `release: X.Y.Z — <one line>` with those four files, pushed to master.
- Wait for CI on it (one waiter: `gh run watch <id> --exit-status`).

## 3. Dry run (usually skipped)

- `gh workflow run release.yml -R dmytrobsp/ttyak --ref master -f sign=false`: the same optimised builds for all five
  platforms plus the packaging and winget's dry run; it publishes nothing. It costs about 15 minutes, and the tag's run
  builds everything again (its zips must be built from the tag for their attestations, and signed).
- **Skip it by default** (the maintainer, 2026-10-29: a dry run for a small release "added 15 minutes of CI"). Run
  it only when the release changes what the release build depends on: dependencies (`Cargo.lock` beyond the version
  bump), `release.yml` or the packaging recipes, the Rust toolchain, or the build setup (`Cargo.toml` profiles,
  `build.rs`, linker settings). Code changes, platform code included, are covered by CI's builds on every push.
- When one is run, say so to the maintainer first, with its reason and the 15 minutes; when unsure, ask.
- Look at the packaging step's output: the zips hold `ttyak` (`ttyak.exe`) and the two licences, no README (true from
  the release after 0.12.1; the first one that ships this is the check that `release.yml` really stopped adding it).
- Typical times (0.12.1): Windows 4.6 min, aarch64 Linux 4.9, x86_64 Linux 8.0, x86_64 macOS 8.2, aarch64 macOS 9.5.

## 4. Release notes

- Draft them before the tag: what users notice first, grouped (clicks, do-not-disturb, platforms, Also), a
  **Known issue** line for open `known-issue`s that matter, and **Tried for this release** — only what was checked
  live (README and notes never state something untried as tried).
- End with the install line: "Install or update as before: https://ttyak.sh — installed with the script, ttyak offers
  the update itself (F6 → Updates)." and the Full Changelog link.

## 5. Tag

- **Sync the winget fork first** (the maintainer: its **Sync fork** button on github.com/dmytrobsp/winget-pkgs, or
  `gh repo sync dmytrobsp/winget-pkgs`): komac branches from Microsoft's newest commit, and when the fork is behind
  commits that touch `.github/workflows`, GitHub refuses it without the `workflow` scope, which `WINGET_TOKEN` does not
  have ("does not have the correct permissions to execute `CreateRef`"; 0.13.0). A 502 from GitHub mid-submit is
  passing: re-run the failed job; komac's half-made branch is harmless.
- `git tag -a vX.Y.Z -m "ttyak X.Y.Z — <one line>" <bump commit>` and `git push origin vX.Y.Z`.
- Watch the release run (one waiter). macOS notarization: both builds should say `Accepted` in the Notarize step.
- When the GitHub Release exists, set the notes: `gh release edit vX.Y.Z -R dmytrobsp/ttyak --notes-file <file>`.
- If a publish job fails: fix, then re-run only the failed jobs (`gh run rerun <id> --failed`). Delete a partial
  GitHub Release before re-running the whole Publish.

## 6. Check every channel

- `https://ttyak.sh/latest.json` says X.Y.Z (after the Pages run).
- A fresh install from the live site into a throwaway home, never the maintainer's own copy:
  `env -i PATH=/usr/bin:/bin HOME=<tmp>/home sh install.sh --yes --dir <tmp>/bin --no-modify-path`, then
  `<tmp>/bin/ttyak --version`.
- Homebrew: `dmytrobsp/homebrew-ttyak` `Formula/ttyak.rb` points at the vX.Y.Z archives. Scoop:
  `dmytrobsp/scoop-ttyak` `bucket/ttyak.json` says X.Y.Z.
- winget: the release run opens a PR on `microsoft/winget-pkgs`. If the bot asks for the CLA, the maintainer (or the
  agent, with the maintainer's word) comments `@microsoft-github-policy-service agree`. Winget gets only the newest
  version (the maintainer, 2026-12-21): once the new PR is open, the older open ones get a note and are closed. The
  locale manifest carries `PrivacyUrl` (PRIVACY.md), which moderation requires. Then it waits for a volunteer
  moderator.
- Chocolatey: each version is moderated by hand; a new version is refused while an older one is still in moderation —
  skip a version rather than queue it behind the next.
- Update the tracking issue of registry submissions (#40): the new winget PR and Chocolatey version, and the state of the
  older ones.

## 7. Publish the wiki

- The wiki (https://github.com/dmytrobsp/ttyak/wiki) is the user manual; its pages live in `docs/wiki/`. With the
  maintainer's word, publish them at the new tag: `tools/wiki/publish.sh` (it defaults to the latest `v*` tag; it
  prints the identity it commits as and the wiki remote, and pushes nothing). Then `tools/wiki/publish.sh --push` —
  only with the maintainer's word.
- The attestation example in `docs/wiki/Verifying-downloads.md` names the new version (the "for version …" line, the
  zip name and `refs/tags/v…`, and the tag in the sentence below it). The wiki is published from the tag, so that
  edit is part of the bump (step 2). Before publishing, run the command on the new zip, and once with another tag,
  and check that the quoted failure wording ("expected SourceRepositoryRef to be refs/tags/…") still matches what
  `gh` prints; if it doesn't, fix the page on master (it goes out with the next publish).
- The first release without the README in its zips and packages: the zip sentence in `docs/wiki/Install.md` must read
  right ("0.12.1 and older: the README too" can stay).
- Once winget lists ttyak, the lines that state winget's status change to say it is listed: the winget row of the
  package table in `README.md` ("not listed yet …"), `docs/wiki/Install.md` ("winget has not listed ttyak yet …",
  under the package table), `docs/wiki/Troubleshooting.md` ("winget finds nothing": "winget has not listed ttyak
  yet …"), and on the site `tools/site/fill.py` (the winget item of the package list, "not listed yet (its first version is waiting for review)", and the
  note "Chocolatey reviews each new version: it can list it a few days after the release"; check both still read right),
  then `python3 tools/site/fill.py site`.

## 8. Close out

- Close the milestone: `gh api -X PATCH repos/dmytrobsp/ttyak/milestones/<number> -f state=closed`
  (`gh api repos/dmytrobsp/ttyak/milestones` lists the numbers). The next one is created when the maintainer agrees
  to it ([workflow.md](agents/workflow.md#the-queue-github-issues)).
- The release's record (runs, timings, what was checked live and what not): in the plan's ledger when the release
  has a plan; otherwise in a closing comment on the milestone's last issue (GitHub milestones take no comments),
  public wording.
- [docs/PROGRESS.md](PROGRESS.md): rewritten for the new latest release, what is in flight and the next topics.
- Outside waits (winget and Chocolatey moderation) go into issue #40 until they are done.
