# M06B/C — bounded peer routing model

The reference is proxy.h at 299ed4f8, especially session_get_entry, session_put_prof, session_set_server_index, session_drop_moved_peer and session_follow_client. The Rust table has 4096 slots with four wrapping probes, a checked reverse index and explicit caller-selected inactivity duration. Sender index, server index, peer identity and profile are distinct. A ticket is valid only for its issuing table and generation, and must be checked before sending. The table has one mutable owner. Lookup is bounded to four probes. Handshake admission, peer lookup, migration and expiry can scan the full fixed table. Two preallocated vectors hold the records and reverse slots.

This API accepts only independently authorized events. Never treat a visible counter, socket address, header or MAC1 alone as peer authorization. There is no live server-mode caller. The caller must enforce monotonic event ordering.

Safety decisions differ from C. Reject a fifth live collision instead of evicting an unrelated live binding. Keep a same-address rekey, but only the latest can move. Retire older same-peer bindings on a move and leave other peers at the old address untouched. A conflicting live reverse slot fails without redirecting traffic. The maximum counter cannot roll back to zero. Lookup checks expiry even before a sweep.

Run cargo test --locked --test session_routing. This covers collisions, holes, late updates, co-located peers, IPv4/IPv6 moves, generations, counter boundaries and expiry. Live peer identification, multi-client traffic and throughput on hardware are not established by this model.
