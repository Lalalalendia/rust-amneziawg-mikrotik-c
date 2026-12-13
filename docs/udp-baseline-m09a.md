# M09A — portable UDP baseline

Run cargo run --release --locked --example udp_baseline on a host with both loopback families. The workflow pins Rust 1.100.1, records the actual checkout, compiler, host, CPU description and process resources, and collects 30 sample rows. Each family/size pair has five samples with 128 warmup rounds and 4096 measured rounds. Sizes are 64, 512 and 1400 bytes. The IP family running first alternates each sample.

Every round injects two opposite datagrams, drives the production UdpBridge until both sends complete and checks both source addresses, sequence numbers and payloads at the recipients. Eight preallocated slots per direction, 1400-byte admission limit, two-second timeout. Any short send, expiry, corrupt payload, wrong sender or duplicate fails the run. Both directions together deliver 245760 measured datagrams when the full run passes.

Rate is total datagrams verified per second including the test sockets. Latency is elapsed time for an entire pair, including both injections, polling and both receives, with nearest-rank percentiles. It is not one-way network latency or maximum sustainable throughput. No packet conversion, independent AWG peer, C comparison or router is involved. Keep this baseline for matched portable versus batch experiments. CI gates integrity and completeness only. Compare performance on controlled hardware.
