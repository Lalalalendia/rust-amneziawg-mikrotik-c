# M07A and part of M07B — endpoint resolution

The resolver takes a parsed remote endpoint, an explicitly selected port from its set, an optional current IP and the keep/advance policy. Literal addresses bypass system lookup. For hostnames, a single worker uses the system resolver. One IPv4 and one IPv6 record are selected independently, comparing IP without port. If listed, the current address is preferred for keep. Advance takes the following record of the same family, wrapping to the first. Duplicate answers retain their original ordering.

The C harness includes pinned proxy.c and runs its real pick_rec and sa_addr_eq over synthetic lists. The ordered corpus has 112 rows, including missing families, duplicates, withdrawn current IPs and list wrap. CI regenerates and compares the fixture. The Rust suite uses those same rows and separately exercises literals, localhost, IPv6 scope, bad input, a stalled worker and late results. No public DNS service is required by tests.

## Bounds and remaining differences

Reuse a resolver for the service lifetime. A timeout ends the caller's wait. It cannot interrupt libc. The worker stays occupied until that call returns. Repeated hostname requests return Busy meanwhile, literals still work, and a late answer is discarded. Dropping the owner disconnects the channel. The worker can exit only when the system lookup returns. This does not guarantee synchronous OS thread termination. No automatic retries or per-timeout replacement threads.

Selection uses constant space and rejects more than 256 supplied records without publishing a partial answer. The cap applies after system resolution. The system library can allocate its own list, and Rust's platform resolver can order/filter records differently from getaddrinfo with SOCK_DGRAM. The fixture establishes parity for identical ordered inputs. The basic lookup API does not schedule another request or change a live socket. The supervised integration below owns that policy. There is no CLI activation.

## M07B — nonblocking refresh of a supervised socket

The resolver limitations above still apply to libc. Supervised now offers
enable_dns and step_with_dns. Supply the active GeneralConfig and a positive
lookup timeout. Drive the latter method with a monotonic clock and a
nonblocking selector. A call progresses both packet directions even while
DNS is pending or unavailable. The older step method drives UDP only.

The reference is the periodic re-resolution loop in src/proxy.c at 299ed4f8.
A literal IP or a disabled interval creates no worker. Positive settings
use five-second ticks rounded down with a one-tick minimum. A missed interval
does not generate catch-up queries. DNS errors and expired replies preserve
the previous observation. A current address clears it. Two successful
absences allow one change. The port comes from the live socket and must
belong to the configured set.

The selector is responsible for trust, reachability and local bind policy.
It may decline or choose one exact SocketAddr returned by this lookup.
The runtime rejects a substituted address or port. A new UDP socket does
not prove the far end responds. The old socket and its queues survive a
failed bind. A successful change retires both queues and clears old silence
counters without recording a reply. Failed or declined changes require
fresh confirmation before another handoff.

Each service has at most one DNS job and a bounded reply channel. The
packet loop never waits for the resolver. A result polled at the deadline
is already too old. Cancellation invalidates the slot until the worker
returns. No new worker replaces a blocked system call. Watchdog reconnects
cancel DNS and take priority. A stopped service drops its worker handle
and discards outstanding replies. A custom resolver is rejected explicitly.

The worker test uses a gate to verify single-flight behavior, timeout,
cancellation and recovery. The socket tests use localhost and two separate
loopback addresses. They cover first absence, confirmation, both traffic
directions, a rejected substitute, a failed bind, stale activity, retry
priority and stop. No public DNS, router or live VPN is involved. Independent
family reachability probing and recovery against real peers are still open.
