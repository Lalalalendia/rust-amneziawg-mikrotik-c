# M07A and part of M07B — endpoint resolution

The resolver takes a parsed remote endpoint, an explicitly selected port from its set, an optional current IP and the keep/advance policy. Literal addresses bypass system lookup. For hostnames, a single worker uses the system resolver. One IPv4 and one IPv6 record are selected independently, comparing IP without port. If listed, the current address is preferred for keep. Advance takes the following record of the same family, wrapping to the first. Duplicate answers retain their original ordering.

The C harness includes pinned proxy.c and runs its real pick_rec and sa_addr_eq over synthetic lists. The ordered corpus has 112 rows, including missing families, duplicates, withdrawn current IPs and list wrap. CI regenerates and compares the fixture. The Rust suite uses those same rows and separately exercises literals, localhost, IPv6 scope, bad input, a stalled worker and late results. No public DNS service is required by tests.

## Bounds and remaining differences

Reuse a resolver for the service lifetime. A timeout ends the caller's wait. It cannot interrupt libc. The worker stays occupied until that call returns. Repeated hostname requests return Busy meanwhile, literals still work, and a late answer is discarded. Dropping the owner disconnects the channel. The worker can exit only when the system lookup returns. This does not guarantee synchronous OS thread termination. No automatic retries or per-timeout replacement threads.

Selection uses constant space and rejects more than 256 supplied records without publishing a partial answer. The cap applies after system resolution. The system library can allocate its own list, and Rust's platform resolver can order/filter records differently from getaddrinfo with SOCK_DGRAM. The fixture establishes parity for identical ordered inputs. Custom AWG_DNS, periodic refresh, concurrent family reachability probes, failover, persistence and application to an active session remain separate work. There is no CLI activation.
