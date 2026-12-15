# Presence: how the Slack clients keep you active

Source: static reading of the web client bundles served for `app.slack.com/client` (`client-boot.05aff833f3afb01b.min.js`,
`gantry-v2-async-client-boot-render.779e410d…`, `…-shared.41e38ec0…`, `…-vendors.f3be0cc7…`), downloaded 2026-12-14
from `a.slack-edge.com/bv1-13/` **without signing in** (the HTML of `app.slack.com/client` fetched with the desktop
app's user agent carries the `__cf` chunk map and the `client-boot.<hash>` name; a plain browser user agent gets a
smaller page without them). The desktop app's main process: Slack 4.52.178 for Linux (`app.asar`), read earlier.
Public docs: Slack's "User presence and status" page, the `users.setActive` reference, the 2018-01 changelog
"Presence present and future", the help article "Set your Slack status and availability". Offsets are byte offsets
into the decompressed bundles of that day (they change with every deploy; search for the quoted strings).
Labels: OBSERVED (seen in code or docs), INFERRED.

## What the clients send

- OBSERVED (client-boot `p4XQ`, `maybeTickleMS`, @2110449): the activity signal is a **websocket frame**
  `{"type":"tickle","reason":<string>,"id":<n>}` on the live connection — no Web API call:
  ```
  !(0,u.UJ)(a)||(0,l.E8)(h)===c.z2||Date.now()-(0,r.EP)(a)<19e3||e((0,o.tN)({type:"tickle",reason:n}))
  ```
  i.e. send only if the socket is connected (`isConnected`), the current member's `manual_presence` is not
  `away` (`getMemberManualPresence(getCurrentMember)` vs `Away`), and nothing that counts as activity was sent on
  this workspace's socket in the last **19 s**. A failed send is retried once after the next reconnect
  ("will try again the next time we get reconnected").
- OBSERVED (client-boot `SlackSocket.send`, @398992): the frame gets the usual `id` (`e.id=f+=1`), but a tickle is
  fire-and-forget — sent at once, no reply awaited (`if("tickle"===e.type){try{this._socket.send(t)}catch{}return
  Promise.resolve(...)}`). Whether the server answers with `reply_to` is unknown.
- OBSERVED (render, socket manager, @1939411 and @1945488): only these frame types count as activity and reset the
  19 s clock: `qi=["tickle","typing","user_typing"]` → `_updateLastSocketActivity()` (reducer
  `connectivity.lastSocketActivity`, action "Update the time we last sent a message over the socket").
  **`ping` does not count.**
- OBSERVED (client-boot @401092): pings are `{"type":"ping","id":n}` every **10 s**; the socket is closed (4998) after
  90 s without a pong. Pings are separate from tickles.
- OBSERVED: when tickles are sent (`reason` values):
  - `mousedown`, `keydown` — `window` listeners of the main window (render @2550558), dispatched to **all booted
    workspaces** (`dispatchActionToAllBootedTeams`, client-boot `c+K/`, @5649816). Child windows throttle `keydown`
    to one per 10 s (client-boot @~2005515, `onKeydown=(0,a.A)(…,1e4,{leading:!0,trailing:!1})`).
  - `focus` — the window gains focus: the focused workspace first, the others deferred (client-boot `MVQE`).
  - `polling` — desktop app only: the delegate `maybeTickleMS:(e={})=>bindDispatchToAllStores(_)({...e,
    reason:"polling"})` (render @2025894), to every workspace. Main process: every **10 s**
    `20 >= powerMonitor.getSystemIdleTime()` → active; when active and the session is not locked it sends IPC
    `TICKLE_MESSAGE_SERVER` to each loaded web app (main bundle ~73594–73626).
- So (INFERRED from the above): the desktop app tickles every ~20 s (10 s poll, 19 s gate) on every workspace for
  as long as the **OS** has seen input in the last 20 s, focused or not; a browser tab tickles only on clicks, keys
  and focus. Typing indicators (`typing`, `user_typing`) count as activity as well.
- OBSERVED: no `users.setActive` and no `users.setPresence` anywhere in these bundles. Setting oneself away/active
  is `presence.set` with `presence: "away" | "active"` (vendors `Dvsj`, fetcher `presenceSetFetcher`; shared `07us`
  `toggleMemberPresence` / `setCurrentMemberPresence`, `S/ZT` `toggleUserPresence`: "active" if the member is
  `always_active` or currently `away`, else "away"). The client updates `presence` and `manual_presence` locally
  first and reverts on failure.

## How Slack decides auto-away

- OBSERVED (docs, "User presence and status"): "A user is active if they have at least one client connected to
  Slack, and they are not marked as "away"." "After 10 minutes with no activity, the user is automatically marked
  as `away`." Bots are exempt (`always_active` profile field; an RTM-connected bot shows active while connected).
- OBSERVED (help article): "You're set to away after 10 minutes of desktop inactivity, or if you navigate away or
  close the app on your mobile device." Web/browser is not mentioned separately.
- INFERRED: activity is what the message server receives as activity frames — `tickle`, `typing`, `user_typing`
  (the client's own list), probably also sending messages / marking read. An open socket with pings alone does
  **not** keep a user active: this is ttyak's symptom today (pings every 20 s, nothing else, away after a while),
  and the reason the desktop app runs an idle poll at all.
- INFERRED: presence is per user, not per connection — `presence` and `manual_presence` are fields of the member,
  and docs speak of "at least one client". Activity on any client should keep the user active; so ttyak tickling
  while the official app sits idle should keep the user green, and an idle ttyak does not make an active official
  app go away. Needs the live check below.
- OBSERVED (client-boot `2RQ0` `getPresenceByMemberId`): the client shows *others* as away when its own connection
  has been offline > 10 s (`TP`), never itself; `always_active` members always active; invited/deleted always away.

## Manual away

- OBSERVED (docs): "A manual `away` status … overrides the automatic presence determined by the message server"
  and "will persist between connections". `users.setPresence presence=auto` returns to automatic presence;
  "There's no way to force a user status to `active`."
- OBSERVED (client): the client never tickles while `manual_presence === "away"`. INFERRED: a tickle does not clear
  a manual away (the docs' override rule); the gate just saves traffic. Not shown in code either way — check live.
- OBSERVED (render @1739143): `manual_presence_change {presence}` → `updateCurrentMemberPresence` sets both
  `manual_presence` and `presence` of the self member; `presence_change {presence, users[]}` (batched) updates
  others' and self's `presence`.
- INFERRED: `presence.set active` (web client) and `users.setPresence auto` (public, what ttyak uses) do the same
  thing — clear the manual away; the user is then active only if a client is connected and active.

## rtm.connect

- OBSERVED (earlier gateway notes): `rtm.connect` answers a legacy address (`…/websocket/LEGACY_BOT:…`), whatever
  its arguments; the web client never uses it, so no code shows a tickle on it.
- INFERRED: `typing` (an RTM frame type) is in the activity list, so the message server behind both sockets
  likely accepts activity frames on either; but `tickle` on `rtm.connect` is unverified — part of the live check.
- OBSERVED (2018 changelog): apps that used `users.setActive` were told to use "another approach, like opening a RTM
  connection or using `users.setPresence`" — written for bots (always active while connected); it says nothing
  of user tokens.

## Public docs vs the code

- `users.setActive`: "Deprecated and non-functional" — a no-op since early 2018, gone since 2018-05-08 (OBSERVED,
  method reference + changelog). The web client does not call it. Do not use it.
- `presence_change` only for users subscribed with `presence_sub` (needs `batch_presence_aware=1`); subscriptions
  last one socket session (OBSERVED, docs) — matches the client's PRESENCE-MANAGER (`presence_sub {ids}`, debounced
  100 ms, client-boot @~2205270) and ttyak's re-subscribe after each connect.
- The gateway's start args carry `no_presence: true` when the workspace has presence off (render @1938415,
  `getFlannelSpecificStartArgs`); ttyak leaves it out (correct for workspaces with presence on).
- `tickle` is not documented anywhere public (OBSERVED: no hit in the RTM docs or search).

## Recommendation for ttyak

1. **Send `{"type":"tickle","reason":"polling","id":n}`** on every live connection (one per signed-in workspace),
   on a fixed timer, with no keyboard detection. Interval: **every 60 s** is a 10× margin under the documented
   10-minute timeout (observed longer: see "What Slack answers to a tickle") and much rarer than the desktop app's
   20 s; anything up to ~5 min would do. Optionally skip a tick when a
   `typing`/`user_typing` frame went out in the last 19 s, as the client does (cosmetic).
2. **Once right after Slack's `hello`** (each connect and reconnect), then on the timer — a reconnect after a long
   network drop may have let the user go away.
3. **Not while manually away**: skip when the self user's manual presence is `away` (from `manual_presence_change`, and
   at start from the self member's `manual_presence` field — the client reads it off the member object; INFERRED that
   ttyak's boot/`users.info` answer carries it, else `users.getPresence` → `manual_away`). ttyak today folds manual and
   automatic presence into one bool (`ws.presence`); a separate `manual_away` flag is needed, so that an *auto*-away
   (`presence_change away` for self) does not stop the tickles — that is exactly the state they must get out of.
   `/away` must stay away; `/active` (`users.setPresence auto`) clears the flag and the next tick (send one at once)
   makes the dot green.
4. **DND**: no effect. The client's gate ignores DND; presence and DND are separate.
5. **No `users.setActive`, no periodic `users.setPresence auto`** (that would clear a manual away the user set
   elsewhere).
6. Fire-and-forget: don't wait for a reply; ignore a `reply_to` frame for a tickle id if one comes.
7. No setting: staying active while ttyak runs is how ttyak works (the maintainer, 2026-12-14).

## What Slack answers to a tickle (LIVE, 2026-12-15)

- LIVE: on Slack's gateway, after `hello`, one `{"type":"tickle","reason":"polling","id":n}` was sent with
  `ttyak ctl listen 25 --send …`. **Slack answered nothing**: no `reply_to` frame, no `ok`, no error, no event of
  any kind in the 25 s that followed, and the connection stayed up (no `goodbye`, no close). So a tickle is
  fire-and-forget as the web client's code says, and ttyak's code ignores replies (there are none to parse).
- LIVE: `users.getPresence` for the own user carries these keys: `ok` (bool), `presence` (string, `active` or
  `away`), `online` (bool), `auto_away` (bool), `manual_away` (bool), `connection_count` (number). `manual_away` is
  what ttyak reads after each hello for the manual-away flag. (A ctl connection that has ended is not counted: the check
  ran after `listen` quit, `connection_count` 0, `online` false.)

- LIVE (2026-12-15): `users.getPresence` also has `last_activity` (epoch seconds). With ttyak tickling every 60 s it
  advanced by about a minute at each tickle (and at a connection's start); pings do not move it. A manual `away`
  (`manual_away` true) stopped the tickles and `last_activity` stayed put; `/active` (`users.setPresence auto`) made
  the user active again within seconds (the `presence_change active` came 45 s after `/away`, because `/active` was
  sent then, and at once after it). Idle for 26 minutes with pings only, a test user stayed active; on a real
  account, 145 minutes after the last connect, the user was `auto_away` with `last_activity` at that connect: only a
  connect or a tickle counts.
  A tickle on the `rtm.connect` fallback was sent every 60 s and kept the connection; the effect on `last_activity`
  there was not read.

- LIVE (2026-12-15, watched by a call that does not tickle): `last_activity` stays at the connect time while only a
  watcher connection is open; with ttyak tickling it advances by exactly 60 s at each tickle. After `/away` and a
  restart of ttyak, its new connection sent no tickle and the user stayed `manual_away`.

## Live check (the plan; run 2026-12-14/15, the results are above)

- A on ttyak (fake home, test profile, settings with sounds off), B on `ttyak ctl` watching presence: B's
  connection subscribes to A (`presence_sub` with A's id) and logs every `presence_change` for A with a timestamp,
  plus `users.getPresence user=A` every 2 min. No official client of A signed in anywhere.
  1. Baseline (current build, or tickles disabled): A goes away after ~10 min of no typing (expected — reproduces
     the bug; note the exact time).
  2. With tickles, on the **gateway**: A stays active ≥ 40 min with no input to ttyak.
  3. Same on **`rtm.connect`** (force the fallback): answers question 4.
  4. Manual away: `/away` in A's ttyak → B sees away within seconds and it stays away ≥ 15 min while ttyak runs
     (tickles must be suppressed; also send one tickle by hand while away to see whether it clears manual away —
     expected not). Then `/active` → active within seconds.
  5. Optional: A also signed in on the web client in a hidden test browser, left idle — A stays active thanks to
     ttyak (per-user presence).
  6. Each run capped at ~10 min of observation per the live-wait rule unless the maintainer agrees to the 40-min run
     (it answers whether 60 s tickles suffice; 15 min would already be past the timeout).
