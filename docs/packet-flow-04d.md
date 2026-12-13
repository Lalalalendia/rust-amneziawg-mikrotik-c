# PACKET-FLOW-04D — mapped batch experiment

Parent #77 (113da1ba), native load driver. Its open-loop and dependency checks are still in progress at branch creation. Prior #74 measured a 22.5% increase in delivered 1400-byte outbound PPS for raw batch vs raw relay, but raw batch omits the AWG codec and does not establish a full-adapter result. This experiment addresses that gap, not production activation.

## Architecture and invariants

Optional mapped mode in the existing Linux localhost batch example. For each direction use two preallocated batches of eight 1501-byte slots (48,032 bytes of slot storage across four batches, excluding metadata and socket buffers). Receive up to eight datagrams, then convert each into a separate output slot using the real WireProfile encode/decode API. Publish the entire converted batch only after all conversions succeed; retire and wipe input slots after conversion. Never accept another batch while the output has an unsent suffix. Existing sendmmsg retires only the accepted prefix and wipes it; the remaining suffix retains the original converted bytes and admission time. Poll only when both output batches are empty and no progress was made. No forced wait to fill a batch. No in-place codec, new random generator, production queue or production dependency changes.

Only the fixed single normal profile with nonzero public inputs, without a junk/CPS prelude, is admitted. Conversion errors, prelude requirement, oversize/truncation, expiration or unexpected I/O error terminate the experimental owner; this is deliberately not the production per-packet rejection/recovery behavior. No fail-open path. The test binary uses connected localhost sockets, which are not authentication and do not implement dynamic peer authorization. Existing unsafe syscall wrappers remain confined to the example. Not a complete runtime or reverse/server integration.

Two new unit tests verify all eight transport conversions (4 to 400 and back, body unchanged), input wiping and partial output retirement, and an invalid second packet that prevents publication of the first. Existing raw batch tests remain. This is not exhaustive C parity, malformed or partial-send fault injection. Full lifecycle, bounds and parity acceptance are separate gates.

## Measurement

Native driver from #77, direct calibration retained. Same C SHA 299ed4f8, same static musl builds and logical CPU placement. Two independent cohorts:
- Identity H1–H4=1–4: C, mapped Rust busy, mapped Rust wait, raw batch wait, mapped batch wait.
- Fixed nonidentity H1–H4=100/200/300/400: C, mapped Rust busy, mapped Rust wait, mapped batch wait. Raw relay is excluded because it cannot convert the framing.

Both have zero padding, no HP, no junk and no optional extensions; independent startup verifies the expected transformed initiation, then byte-exact transport exchange. Each group uses 64 and 1400-byte packets, inbound/outbound separately, 80k and 350k target PPS, two alternating repeats. 80 identity rows + 64 nonidentity rows = 144 adapter samples. Validate the full key matrix and packet accounting, retain separate CSVs, direct calibration and host/build provenance. Offered PPS may miss target even with the native sender; compare matched actual rates and report drops, CPU per delivered packet and direct control, not maximum capacity. The identity raw vs mapped batch pair includes the aggregate costs of codec, separate slab layout and input wipe, not an isolated codec measurement. No simultaneous duplex, latency histogram, padded/HP/random profile benchmark or physical router measurement.

Acceptance pending: all CI and data checks at the current head; review functional differences from FixedAdapter before any library integration. Next evaluate measured mapped batch vs single packet wait; if justified, design safe shared batch ownership and separately measure in-place and protected profile costs. Do not select architecture or declare a winner merely on a raw-relay result.
