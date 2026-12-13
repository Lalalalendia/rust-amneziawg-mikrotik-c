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
priority and stop. No public DNS, router or live VPN is involved. The live check below
adds independent approval of a candidate response. Real peers remain open.

## M07B — dual-stack startup before supervision

FamilyDial owns the listener, primary and at most one alternate. Use a fresh
normal profile, a pair of independently authorized endpoints from the same
Candidates and the configured destination port. The caller chooses the order
and both bind addresses. A failed alternate bind leaves the primary available.
A local address conflict or unreachable primary can fall back to the other
family. Neither case establishes that the remote answered.

Call poll with monotonic time and a nonblocking approval callback. The first
native initiation is encoded once and sent through the preferred socket.
After AWG_HE_DELAY the alternate gets the same bytes. With zero delay the
first copy is immediate and retries are at least 250 ms apart. Later polls
send at most one copy each. An unrelated first datagram remains queued for
normal processing. With bind, further local traffic waits in the kernel during startup.
The trial uses one zeroized 1500-byte replay buffer and temporary 1501-byte
wire and 92-byte native buffers when examining a reply. No background loop.

Only a decoded response or cookie with the expected receiver index, approved
by the caller, can win. The index is correlation, not authentication. An
unapproved reply is consumed. The winning reply remains on the original
socket for the next ordinary poll. A tie favors the primary. After a
terminal status, take the pair with into_adapter and pass it to Supervised.
Calling into_adapter early cancels the comparison. The third reservation
is retired on every exit. Dropping the owner closes all sockets.

The pinned C he_probe and he_finish routines supply the delay, retry,
15-second window and socket-retention model. The basic bind method ends the comparison after
one window, keeps the primary on silence, and records no preference. The C
loop can retry at a slower rate past the window and can use bare socket
errors. This implementation deliberately requires an approved response to
declare a winner and never duplicates ordinary data. A router, a native
peer validating an actual handshake, and persistent family preference
remain outside these startup tests.

### Recovery after a silent first window

Use FamilyDial::bind_recovering for the late-answer case from the pinned
test_he_late_answer_wins. The clock starts on bind. Idle startup still ends
after 15 seconds at most. A single port and an admitted initiation allow the
comparison to last up to the reconnect budget. Following the C watchdog,
AWG_TIMEOUT is rounded down to five-second ticks with a one-tick minimum.
A nonpositive value means 180 seconds. A port set leaves the next retry
to the owner after three ticks. Neither traffic nor retries move the deadline.

While both paths are silent, double the repeat interval every 15 seconds
up to five seconds. Never send a burst for missed polls. Continue forwarding
one local datagram per poll to the primary. A new initiation replaces the
buffered bytes and sender index and starts its own initial delay. Any other
payload stays on the primary. The caller must keep polling. A failed
primary send ends the comparison and leaves the unsent local input queued.
The extra temporary encoding buffer is 1500 bytes and is zeroized on exit.

The loopback suite advances a synthetic clock to 18 seconds, confirms an
IPv6 reply and requires all 40 later datagrams on IPv6 with none on IPv4.
It also covers late primary recovery, backoff saturation, stale receiver
indices, malformed client input, port retries and absolute deadlines. These
are real local sockets and synthetic frames. The C stress test uses transport
traffic as the signal. Rust requires approval of a correlated handshake
response or cookie. This is a behavioral comparison, not a timing benchmark.

## M07B — choosing a replacement on a running pair

Call Supervised::step_with_verified_dns throughout the comparison in normal
mode. Supply a nonblocking selector returning RouteChoice and an independent
approval callback. Two confirmed absences are required. The preferred and
optional alternate must match the candidates including the current port.
The caller owns both trust and source-bind policy. The selector may decline.

The pinned C refresh loop requests reconnect. Its he_probe compares both
new families after redial. This opt-in path retains the old connection
until a new address answers. The listener and old remote use two sockets,
leaving room for a single prospective socket. Only the current candidate
can win. At the family delay boundary, examine its reply before closing it
and trying the other address. A zero delay permits rotation on the next
poll. An unavailable preferred bind permits the authorized alternative.
A reply on the retired socket cannot win. Only one family change per trial.

A probe waits for a new client initiation. It copies at most 1500 already
encoded bytes into one zeroized buffer allocated with the trial. A new
initiation supersedes the last one. No user payload or malformed frame is
sent to an unconfirmed candidate. Probe retries are at least 250 ms apart.
Both original packet directions keep their normal queue and polling rules.
Pre-existing datagrams are drained one per poll before the first send.
A candidate needs a successful send, a matching decoded response or cookie
and caller approval. Correlation alone does not authenticate a peer.

The absolute limit is the shorter of 15 seconds and the DNS interval.
If no initiation arrives in time, no address can be confirmed. On success
publish the exact responding socket with the first reply still queued,
retire both old queues and invalidate old observation tickets. Silence,
failed binds and rejected replies cannot redirect traffic. Stop, watchdog
reconnect or switching to the older polling API cancels the comparison.
A failed trial requires two new absences.

The supervised tests run the resolver worker on controlled A and AAAA
records and actual loopback sockets. They cover one withheld IPv4 response,
late traffic, IPv6 acceptance, a 40-packet cutover, mismatched and queued
answers, policy refusal, resource cleanup and rollback. Timings are injected.
The original system lookup and immediate handoff remain available separately.
