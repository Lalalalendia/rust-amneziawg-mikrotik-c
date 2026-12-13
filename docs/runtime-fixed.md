# M05C / M06A — fixed-peer integration

FixedAdapter binds two explicit UDP endpoints with the approved profile and a caller-supplied payload ceiling. In normal mode listener traffic is native and remote traffic is encoded. Reverse mode swaps the conversion directions. There is no address learning. Connected peer filtering is not authentication. Crypto and model validation remain separate from native WireGuard processing.

A poll consumes at most one packet per direction, converts into the queue's free slot and submits at most the head of that queue. A deferred write retains the already converted bytes. No raw datagram is relayed after a conversion rejection. One reusable 1501-byte input buffer (1500 plus a sentinel) is cleared on use and on release. The bridge owns both sockets. Explicit stop cancels pending data, drops the bridge and codec, retires the two socket reservations and then completes the lifecycle. The caller drives timeouts. No blocking worker or signal handler runs here.

The supported subset is one fixed profile with both public inputs, without a junk or CPS prelude. Server mode, missing keys and unsupported preludes are rejected before binding. See tests/fixed_adapter.rs for two live owners in opposite modes, synthetic handshakes, cookie, minimum and maximum payload, both directions, malformed admission, cleanup and repeated stop. The test passes encrypted wire datagrams between the owners through two test sockets. It is not a real WireGuard handshake or an independent AWG peer.

No production entry point, router changes, permanent service or dynamic recovery are enabled by this step.

## M08 remote replacement under one owner

The listener, fixed local peer and codec stay in place. The owner can replace
the remote socket for the same profile. Take a RemoteEpoch before observing
the remote or starting a lookup. Pass it back with an independently authorized
endpoint. Old tickets cannot redirect a restarted adapter or supersede a
successful change. A control-plane Arc allocation per generation supplies
identity. Tickets keep only that identity alive. Release obsolete tickets.

The new connected UDP socket must open before the previous one is dropped.
Two steady reservations become three temporarily, including failed attempts.
A busy source port fails without changing either queue or the current remote.
No fallback to closing the old socket first. Success clears both admitted
queues in place and reports their packet counts. The old remote receive
queue is dropped with its socket. A nonempty user queue costs one full
slab clear at publication. The listener remains open, so a datagram still in
its kernel buffer belongs to the generation active when polled. Already
submitted UDP packets cannot be recalled.

This implements the retirement rule studied in CONCURRENCY-05 using exclusive
mutable ownership. It covers the replacement part of dial_remote and port
retry in the pinned C proxy. Synthetic watchdog ticks, an explicit port set,
literal resolution and 32 live changes exercise the handoff in tests.
Blocked sends are injected in the queue tests. No autonomous service,
profile switch, reachability proof or authorization from received traffic.

## M08 supervised handoff

Supervised owns a FixedAdapter and a single-profile watchdog for the
lifetime of the sockets. The controlling loop calls step for forwarding,
captures a ticket before observing an interval and supplies one Activity
sample with monotonic time. The owner checks the ticket before counting
the sample. Duplicate, backward and sub-five-second samples cannot force
another attempt. A long pause consumes just the reported interval.

A retry or reconnect asks the caller for one already resolved, approved
endpoint. Selection must be nonblocking. If none is available or a bind
fails, the old pair remains live and the request is retained. The next
full observation permits one retry or cancels it on a reply. Stopping
cancels the request. The caller must enforce trust and identify which
observations represent a reply. No visible header grants peer identity.

Tests combine synthetic intervals with live UDP delivery, failed bind,
reply cancellation, recovery, stale and late events, and terminal shutdown.
Periodic system DNS refresh is available through step_with_dns. A fresh
normal profile can use [dual-stack startup](dns-m07ab.md) before transferring
the winning pair to Supervised. For live changes step_with_verified_dns
keeps both old directions active during a bounded comparison. Service
activation, multi-profile fallback and device acceptance remain open.
