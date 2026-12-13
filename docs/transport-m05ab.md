# M05A/B — fixed-peer UDP and bounded queues

This library component transfers opaque datagrams between two explicitly provisioned connected UDP sockets. The CLI stays unavailable. No WireGuard or AWG conversion, listener learning, endpoint migration, DNS, authentication or route installation is implied. A connected socket filters sources but cannot authenticate a peer.

## Reference boundary

At 299ed4f8, src/proxy.c uses create_udp_socket, send_packet, send_packet_to and separate receive paths. The portable baseline keeps UDP message boundaries, source isolation and nonblocking sends. Unlike the full C adapter, both peers are fixed at bind, reception is nonblocking on both sides, and no threads, batching, offloads or ICMP recovery are enabled. Closing the owner discards all pending traffic, avoiding transfer to any replacement. This is a local component contract, not protocol parity.

## Cost and failure policy

Each direction reserves one byte slab of slots × (max_payload + 1) and one fixed metadata vector of slots × size_of(Entry). Limits are 1–4096 slots, 1–65507 payload bytes and at most 16 MiB of requested slab per direction. These engineering caps are not C defaults. Kernel buffers, allocator overhead and metadata are separate. On setup failure acquired sockets and storage are dropped. No heap growth or payload cloning is required per step. Retirement zeroes the active payload, oversized reads clear their slot and drop clears the entire slab.

One step attempts at most one read and one write in each direction. Full queues leave unread packets in the kernel, where overload can cause loss. A sentinel byte rejects truncated inputs even on systems that silently truncate. The caller must keep polling while data is pending. Expiry is measured from user-space admission at a poll boundary, not from kernel arrival. Retryable errors retain the head. Expired, hard-error and short-write heads are retired once without sending a suffix. Every outcome is reported independently, with no addresses or payloads in diagnostics.

## Evidence

Run cargo test --locked --test udp_bridge and cargo test --locked --lib transport. Tests cover two-way loopback across all IPv4/IPv6 family combinations, foreign sender, exact/over limit, empty datagrams, idle, failed setup, release, injected retry/expiry/failure, 500 FIFO cycles and byte accounting. Real kernel queue saturation, sustained throughput, worker shutdown, independent interop and router acceptance remain separate gates.
