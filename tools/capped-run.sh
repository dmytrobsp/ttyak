#!/bin/sh
# Cargo's runner on Linux (.cargo/config.toml): every test binary and `cargo run` starts in a systemd scope with a
# memory cap, so a runaway allocation kills that program alone and not the rest of the machine (2026-12-21: a fuzz
# test grew to 45 GB and the kernel also killed an unrelated program). Without a user systemd (CI, containers) the
# program runs as before.
#
#   TTYAK_MEMORY_MAX  the cap (default 4G; `infinity` lifts it), as systemd's MemoryMax takes it.
#
# The test suite peaks at about 0.6 GB (2026-12-21); a huddle or a big conversation under `cargo run` stays well below.
cap=${TTYAK_MEMORY_MAX:-4G}
# (Probed by starting an empty scope: `systemctl --user is-system-running` says "degraded" on many working desktops.)
if [ "$cap" != infinity ] && command -v systemd-run >/dev/null 2>&1 && systemd-run --user --scope --quiet --collect true >/dev/null 2>&1; then
    exec systemd-run --user --scope --quiet --collect -p MemoryMax="$cap" -p MemorySwapMax=0 -- "$@"
fi
exec "$@"
