# M05C / M06A — fixed-peer integration

FixedAdapter binds two explicit UDP endpoints with the approved profile and a caller-supplied payload ceiling. In normal mode listener traffic is native and remote traffic is encoded. Reverse mode swaps the conversion directions. There is no address learning. Connected peer filtering is not authentication. Crypto and model validation remain separate from native WireGuard processing.

A poll consumes at most one packet per direction, converts into the queue's free slot and submits at most the head of that queue. A deferred write retains the already converted bytes. No raw datagram is relayed after a conversion rejection. One reusable 1501-byte input buffer (1500 plus a sentinel) is cleared on use and on release. The bridge owns both sockets. Explicit stop cancels pending data, drops the bridge and codec, retires the two socket reservations and then completes the lifecycle. The caller drives timeouts. No blocking worker or signal handler runs here.

The supported subset is one fixed profile with both public inputs, without a junk or CPS prelude. Server mode, missing keys and unsupported preludes are rejected before binding. See tests/fixed_adapter.rs for two live owners in opposite modes, synthetic handshakes, cookie, minimum and maximum payload, both directions, malformed admission, cleanup and repeated stop. The test passes encrypted wire datagrams between the owners through two test sockets. It is not a real WireGuard handshake or an independent AWG peer.

No production entry point, router changes, permanent service or dynamic recovery are enabled by this step.
