# PACKET-FLOW-INT — research evidence integration

This is a research-only consolidation on main 21b1cfe71702a8af1ec1676dd1228c5702d57176. It carries the verified #64 codec probe (0517e413) and the #66→#71→#73→#74→#77→#80 stack (e725b59a). The individual heads, comparisons and historical run URLs remain the source of historical results. They are not evidence of fresh acceptance of this combined commit.

| PR | Historical checks | Role |
|---|---:|---|
| #64 | 7/7 | Cost ledger and paired codec experiment |
| #66 | 7/7 | Independent offered load |
| #71 | 7/7 | Codec-free control and drop attribution |
| #73 | 11/11 | Readiness vs busy poll |
| #74 | 7/7 | Raw batch controls |
| #77 | 7/7 | Native load driver and direct calibration |
| #80 | 7/7 | Mapped batch with real codec |

Preserve all newer main behavior, including the M05C7 controlled driver, fixed-pair probe and lifecycle changes. Only the two Linux borrowed-readiness accessors are carried into library files; fixed.rs is merged additively, not replaced by the historical implementation. No production service activation, no C modifications, no change to default step, stop channel, remote generation, queue or codec behavior. libc remains the already locked Linux development dependency used by examples. Earlier stages are documented and reproducible by historical refs; the current research workflow is the mapped-batch matrix from #80. Run both cost and open-loop workflows on the new base. Require repository gates, current main integration and unchanged fail-closed executable; do not close historical PRs before this consolidation is accepted.

The results establish host-local candidate improvements in idle CPU and throughput at particular offered loads, not a general C/Rust ranking or hardware readiness. Frozen C remains the optimized reference. Include the current portable driver in future scheduler comparison: it waits up to 1 ms on the bounded stop channel, rather than readiness, and is not the old busy-poll pilot. PR #81 in-place is explicitly excluded until its own tests and performance data pass; after that port only its verified changes to the consolidated base. Remaining gates: protected/ranged/padded profiles, fault/lifecycle and parity, batch depth, offload capability, concurrent duplex, latency, sustained load and physical hAP ax2/ax3 acceptance. Main roadmap status is not advanced by this documentation integration.
