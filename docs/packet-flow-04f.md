# PACKET-FLOW-04F — protected profile baseline

The current consolidated #84 (8fb52469) is still under CI. This stacked research branch preserves its running checks rather than changing its head. No production runtime or codec modifications.

Compare the frozen C proxy, single-packet Rust wait, and mapped batch wait with the three profiles already used by the codec cost probe:

| Profile | S1–S4 | H1–H4 | Header protection |
|---|---|---|---|
| fixed_pad | 16 | 100,200,300,400 | off |
| fixed_hp | 16 | fixed | on |
| range_hp | 16 | 100..131,200..231,300..331,400..431 | on |

Only synthetic fixed localhost endpoints, normal mode, no junk, CPS or random trailers. The test-only reference fixture is linked from the pinned C commit 299ed4f8fea83c85a96f3096c50a36eda74a0e95. For wire-side traffic the native driver produces/decodes datagrams via the existing frozen C transform API, verifies the complete native packet type, receiver ID, sequence, body and source address/port, and rejects duplicate or malformed deliveries. The synthetic fixture uses nonsecret test inputs and a deterministic per-slot seed; it is not a proposed entropy implementation. Do not copy fixture randomness to runtime. Startup independently validates the rewritten initiation header and transmitted MAC1 before the C decoder restores the native message; a transport round trip verifies the endpoints before timing. No assertion of authentication of transport payloads: these are synthetic bytes, not real WireGuard traffic. A corrupt delivery fails the measurement rather than being silently counted as loss.

At each profile, 64/1400 native bytes (wire size +16), independent inbound/outbound, 80k/350k target PPS, two alternating repeats, three backends = 48 adapter samples, 144 total. Each profile separately runs a 1k PPS direct fixture self-test and four direct protected UDP controls (12 total) on the same sender/receiver logical CPUs. Direct control performs both fixture transforms, without adapter; it is not a subtractable adapter cost or an absolute ceiling. Timed generator/receiver overhead includes reference fixture operations where required. No comparison at mismatched offered rates or claim that target equals achieved PPS. Keep process CPU, delivered PPS, loss, tail and socket drop attribution. All result matrix keys and accounting equations are validated. Ordinary driver compilation without the opt-in macro remains supported and the existing open-loop cohort remains available.

This is the protected-profile baseline, not a ChaCha20/entropy optimization. After measurements compare the three backends inside the same runner. Only then evaluate eliminating duplicate packet-local stream preparation or combining OS entropy requests, preserving security and wire parity. No hardware, latency, simultaneous duplex or full-service acceptance. CI pending.
