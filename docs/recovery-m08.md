# M08A/B/C — recovery decisions and rotation scheduling

The policy consumes caller-supplied five-second observations. It never dials, selects a socket, alters a route or restarts a worker. Integrate with a single owner and discard observations for old endpoints. Recreate the policy on restart. A stopped watchdog cannot be revived by old events.

| Reference at 299ed4f8 | Covered behavior |
|---|---|
| proxy.c portset_pick | Ordered weighted ranges with at most one redraw |
| proxy.c fallback and silence watchdog | Only normal mode rotates profiles, reply resets, idle activity distinction, 15-second multi-port retry cadence |
| proxy.c periodic DNS refresh | Two successful absences, errors inconclusive, present clears |
| proxy.c rot_cfg_make, rot_sched_reset, rot_is_due, rot_window and rot_main_tick | Five-second scheduling, timer and volume, retry, quiet and forced windows |
| test_rotate.c and test_dns.c | Rust tests mirror boundary scenarios including tick wrap and maximum volume |

On a profile switch this policy emits one decision and starts the next observation period with cleared counters. The C loop can continue counting the same sample after switching. The Rust decision avoids a second immediate reconnect. The policy uses bounded arithmetic for seconds and saturates byte counts instead of wrapping. Each configured interval must be observed using a monotonic wrapping tick with less than half a clock cycle between updates. Rebuild the schedule after a confirmed change.

Run cargo test --locked --test recovery_policy. Caller-supplied draws make the tests deterministic. No real random stream, simultaneous port transition, DNS timer or live reconnect is implemented here. Those need independent integration and failure tests.
