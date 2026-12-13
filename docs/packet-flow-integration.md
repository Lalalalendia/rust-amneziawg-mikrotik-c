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


## Second integration revision

The first consolidation head 782c3f99 passed all 15 workflows, including codec run 49134258189 and 144-row open-loop run 49134258117. Main then advanced to cf50f56e (M08A2 supervised profile handoff). Preserve all nine intervening commits; only fixed.rs overlaps, and the readiness accessor is inserted into the current implementation rather than replacing it. The original consolidation's results remain tied to its historical head.

PR #81 corrected head ff524a69 also passed 7/7 checks, including 96-row run 49134047424. For fixed nonidentity 1400-byte outbound at 350k target: C 152506 delivered PPS (0% loss), mapped batch 101817 (34.008%), in-place batch 106695 (30.861%). Owner CPU cost approximately 6524/9772/9302 ns per delivered packet respectively. In-place improves delivery by 4.8% and CPU cost by 4.8% relative to mapped batch on that runner; no universal C parity or low-load improvement. Direct calibration was limited to about 198447 PPS at 1400 bytes despite 350k target; actual offered adapter rates about 152–154k. Inbound in-place offered differed by more than 2% from mapped, so don't assert matched CPU superiority there. The #81 methods remain optional, constrained to fixed no-padding/no-HP transport, with unchanged fallback. No change to default runtime or protected-profile codec.

The combined matrix now retains every #80 control and adds in-place: six identity backends and five fixed-header backends; 2 sizes × 2 directions × 2 rates × 2 repeats = 176 adapter samples. The native direct calibration and exact key validation remain. Run triggers include wire codec, fixed runtime, transport and manifest changes; bounded job/cohort timeouts increased to accommodate the additional rows. This supersedes the earlier paragraph excluding #81, but does not imply fresh CI acceptance. Both original PRs and their historical evidence remain available. No production service activation. Recheck all new integration workflows before merging or closing superseded PRs.
