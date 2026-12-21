# Privacy

ttyak is a Slack client that runs on your computer. It talks to Slack for you and to nobody else, except to check
for its own updates. It has no servers of its own, no accounts, no telemetry, no analytics and no crash reporting.

This page says what ttyak reads, keeps and sends. It describes the code as it is in this repository; when the code
changes what it does with your data, this page changes with it.

## Signing in

To act as you, ttyak needs your Slack session: the `d` cookie that a browser keeps once you sign in to Slack, and
the token Slack gives for it. You choose how ttyak gets it ([Signing in](https://github.com/dmytrobsp/ttyak/wiki/Signing-in)):

- **From a browser you are signed in with.** ttyak reads Firefox, and on Linux and macOS also Chrome, Chromium,
  Edge and Brave. From each browser it reads the list of profiles (Chrome's includes the Google account's email,
  shown as the profile's label) and, from each profile's cookie database, **only Slack's `d` cookie**. It never reads
  history, passwords, other cookies or other sites' data, and never writes to the browser: it reads a copy of the
  database in a private temporary folder and deletes the copy at once.
  - Chrome-family browsers encrypt their cookies with a key kept in your system's keyring (Secret Service on Linux,
    the Keychain on macOS). ttyak reads that browser's own key to decrypt the cookie, so your system may ask you to
    unlock the keyring or allow access.
  - The sign-in guide, which also starts on ttyak's first launch, looks at every browser at once. Each `d` cookie it
    finds is sent to Slack (`slack.com`) to ask which workspaces it belongs to, before you pick one. They go only to
    Slack.
- **With an emailed code.** Your email address goes to Slack, and ttyak keeps it with the session.
- **By pasting the cookie** yourself.

To Slack, ttyak presents itself as Slack's desktop app, which is how its web endpoints are used.

## What ttyak keeps on your computer

| What | Where | Notes |
|---|---|---|
| Your Slack sessions (token, `d` cookie, workspace names and ids) | `session.json` in ttyak's config folder | Readable only by your user (file permissions on Linux and macOS, an owner-only access list on Windows). **Not encrypted.** |
| Drafts of messages you haven't sent | ttyak's data folder | Owner-only. |
| Settings, key bindings, themes, which sidebar sections are folded, the last open conversation | ttyak's config and data folders | |
| A small status file (unread counts, workspace names) for status bars | `$XDG_RUNTIME_DIR/ttyak/` where it is set and is yours alone (Linux), else ttyak's cache folder | Owner-only. Never message text. |
| A log file | ttyak's cache folder | Events and errors. Never your token, cookie or what you type. |
| A video you play | `video/` in ttyak's cache folder | Owner-only. Deleted when the player closes. |

**Messages, files, pictures, snippets and canvases are not stored**: ttyak keeps them in memory while it runs. A file
you save yourself goes where you save it (by default your downloads folder, or a `ttyak` folder in your home folder).

`ttyak auth logout` removes a session from ttyak (it doesn't sign you out of Slack). `ttyak purge` deletes
everything ttyak wrote, and `ttyak uninstall` removes ttyak too
([Profiles and sessions](https://github.com/dmytrobsp/ttyak/wiki/Profiles-and-sessions),
[Install](https://github.com/dmytrobsp/ttyak/wiki/Install)).

## What ttyak sends, and where

- **Slack**: everything ttyak does for you: reading and sending messages, files, reactions, search, presence,
  huddles. Your session is sent only to Slack's own hosts (`slack.com` and its subdomains), and with a download only
  to the addresses Slack serves files from. Files, pictures, avatars and emoji are fetched only from Slack's servers
  and its CDN (`slack-edge.com`); a file that points anywhere else is not fetched, and its place names the host instead.
- **Huddles** go through Amazon Chime, the service Slack uses for them, by its relay servers. Your microphone is off
  when you join, your camera opens only when you turn it on, and your screen is shared only when you choose to share
  it. ttyak records nothing.
- **Update check**: once a day by default, ttyak downloads `https://ttyak.sh/latest.json`. The request carries only
  ttyak's name and version (`ttyak/<version>`) and no identifier. Turn it off with `check = false` under `[updates]`
  in the settings ([Updates](https://github.com/dmytrobsp/ttyak/wiki/Updates)). An update you choose to install is
  downloaded from this repository's releases on GitHub. Both go over https only, redirects included.
- **Nothing else.** ttyak fetches no link previews itself. A link you open goes to your browser or the system's
  opener. Notifications go to your system's notification service, or your terminal's, and show the author, the
  conversation and the beginning of the message.

## Security

How to report a security problem: [SECURITY.md](SECURITY.md). Fixed problems are published as
[security advisories](https://github.com/dmytrobsp/ttyak/security/advisories).
