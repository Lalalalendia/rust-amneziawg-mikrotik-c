# PACKET-FLOW-02 — cost ledger and isolated codec probe

Reference: C 299ed4f8fea83c85a96f3096c50a36eda74a0e95; Rust 42f56794aa0921817a2aed8d16a17debdb567ee6. This experimental package does not alter production runtime or the frozen C baseline. The design follows the packet-path mapping recorded in Notion SOCKET-OPT. It is not a WAN benchmark.

## Static costs: successful normal transport, no retry

| Stage | C, ordinary non-GRO fast path | Rust FixedAdapter mapped path |
|---|---|---|
| Receive | recvmmsg into preallocated slots with headroom; bounded spin, then wait | recv_from into one reusable 1501-byte scratch |
| Frame | mutate header and optional prefix in existing buffer, point iovec at active range | validate, copy body into output slot, rewrite header |
| Randomness | worker fastrand for outbound padding/range | OS entropy calls for nontrivial range and nonempty padding |
| Header protection, outbound | optional ChaCha20 on transport header | optional ChaCha20 on transport header |
| Header protection, inbound | hp_recv_ks caches keystream for mask and header XOR | type_mask then crypt; two stream preparations on general protected transport path |
| Output | sendmmsg or GSO; optional sender ring | single UDP send of queue head |
| Retirement | no full active-range wipe observed on examined C fast path | scratch input wipe plus output slot wipe |
| User-space full body copies | zero on ordinary examined path | one |
| Heap | preallocated batch storage | preallocated slabs and metadata; no per-packet heap required by this path |

C sources: [RX](https://github.com/timbrs/amneziawg-mikrotik-c/blob/299ed4f8fea83c85a96f3096c50a36eda74a0e95/src/proxy.c#L3028-L3156), [outbound](https://github.com/timbrs/amneziawg-mikrotik-c/blob/299ed4f8fea83c85a96f3096c50a36eda74a0e95/src/proxy.c#L3201-L3317), [inbound](https://github.com/timbrs/amneziawg-mikrotik-c/blob/299ed4f8fea83c85a96f3096c50a36eda74a0e95/src/proxy.c#L3509-L3588), [batch send](https://github.com/timbrs/amneziawg-mikrotik-c/blob/299ed4f8fea83c85a96f3096c50a36eda74a0e95/src/proxy.c#L2421-L2476). Rust sources: src/transport.rs, src/transport/queue.rs, src/protocol/wire/{outbound,inbound,profile}.rs, src/crypto/{entropy,stream}.rs.

For native length N and padded wire length W, outbound mapped writes include N body-copy bytes, N scratch wipe bytes and W output wipe bytes, plus header/padding writes. Inbound includes N copy bytes, W scratch wipe bytes and N output wipe bytes. At N=W=1400 and 100k forwarded datagrams/s this is 420 MB/s of logical buffer writes, not measured DRAM traffic. Kernel copies, cache behavior, zeroize code generation and contention are separate. No recommendation to remove secret clearing or alter RNG without review.

C GRO outbound adds segment copies; inbound GRO uses views in the examined branch. GSO/GRO, batching, handshake slow path, malformed and cookie paths, reverse/server routing, queue errors, partial sends and replacement have separate costs. C existing optimizations are not new Rust advantages. Entropy API calls are not assumed to be exactly one kernel syscall each. C/Rust functions have different coverage and validation, so equal behavior must be established before performance conclusions.

## Isolated codec probe

Run cargo test --locked --example packet_flow_cost and cargo run --release --locked --example packet_flow_cost. Four profiles (identity, fixed padded, fixed padded+HP, ranged padded+HP), four native sizes (64/512/1200/1400), two operations, five samples each. Pre-generate 64 distinct synthetic inputs and independently verify round-trip of all of them before timing; the decode corpus is generated outside the timer. Each sample repeats the corpus 256 times (16,384 operations), yielding 160 rows and 2,621,440 timed operations, plus warmup. No keys or packet contents in output. The corpus test checks 1,024 successful round trips. The CSV contains native/wire bytes, operation, repetition, packet count and elapsed wall ns; ns/op = elapsed_ns/packets.

The same actual codec is used, not a surrogate. The test only checks local round-trip and size, not independent C parity. Hot reusable corpus, repeated synthetic inputs, no timer for individual packets, no per-stage instrumentation, no CPU measurement and no saturation or network. Samples are not independent hardware measurements. Comparisons among profiles are diagnostic: fixed_pad adds prefix and entropy, fixed_hp adds header protection, range_hp adds header range and RNG. They do not perfectly isolate any one cost. Validate results and measure independently before changing code.

## Paired C probe (second iteration)

The first Rust-only CI run failed on omitted AWG_JMIN and AWG_JMAX and rustfmt. The fixture and formatting were corrected. The C helper in tests/reference/packet_flow_cost.c uses the real frozen transform_outbound / transform_inbound functions, with the same four profile shapes, sizes, 64 input frames, 256 rounds and five samples. Both probes now time 64-operation windows and sum them. C resets mutable inputs outside the timer; Rust reuses immutable inputs and its output scratch. Each C and Rust row contains 16,384 operations; total 320 rows / 5,242,880 timed transformations. Each implementation validates 1,024 synthetic round trips outside the timer. The workflow builds both on the same runner, pins execution to the same allowed logical CPU, checks the frozen SHA, validates CSV keys and emits per-group medians and raw CSVs. C is run before Rust; order effects, compiler/ABI differences, timer overhead, and hot-cache geometry are uncontrolled. C uses the generic transform API, NOT the specialized proxy fast path; encode includes a seeded fastrand draw while Rust uses system entropy when needed. Deterministic test seeds are not a production randomness proposal. No timing of queue wipes or network I/O; no C/Rust performance result until CI succeeds.

Next: verify paired CI, inspect raw CSVs, then add open-loop UDP relay F2/F4 and profiling. Quantify in-place and entropy/keystream candidates only after that. Keep the existing paired pilot, production and C reference unchanged.
