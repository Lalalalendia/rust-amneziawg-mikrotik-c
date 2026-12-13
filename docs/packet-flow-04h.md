# PACKET-FLOW-04H — bounded directional drain

## Motivation

#86 protected profile results and #84 second integration show that even unprotected profiles can have a large Rust/C gap under overload. In the current mapped batch owner every outer iteration tries both directions, including constructing descriptors and calling recvmmsg on an empty opposite socket. Optimize this independently of cryptography, entropy and buffer ownership.

## Candidate

Opt-in AWG_TEST_BATCH_DRAIN in the mapped-batch localhost example; no change to default runtime or C. For each direction repeat only if the previous step admitted all eight datagrams and transmitted all eight. At most four such steps (32 newly received datagrams) before returning to the outer scheduler and servicing the other direction. Stop immediately on a short receive, partial send, pending-only send, no progress, or error; the existing suffix retention and admission deadline still apply. The limit is a count bound, not a latency guarantee. No deliberate batch fill delay. Existing in-place path remains separate. Unit tests cover the count bound, partial/no progress, pending-only work and error propagation.

Idealized unidirectional full batches: 32 received packets previously required four active and four opposite-direction receive probes; the candidate needs four active and one opposite probe. Actual syscall reduction depends on occupancy and traffic. Low occupancy can make the candidate equivalent to the original. No measured improvement yet.

## Measurement

Preserve C, ordinary Rust, wait, mapped batch and in-place controls; add mapped_batch_drain to the ordinary and protected cohorts on each corresponding runner. Ordinary matrix 208 rows (seven identity, six fixed-header backends); protected matrix 192 rows (four backends for each of three profiles). Two repeats as in the historical matrix, not final-release statistical acceptance. Separate profiles, actual offered and delivered rates, drops, process CPU per delivery, and direct calibration. A full fixed-rate comparison must have sufficiently close actual offered rates; overload results are descriptive. No latency or duplex acceptance.

Topology-aware selection prefers three different reported guest cores. If only two are visible, separate sender and owner where possible and label the shared-core cohort; if topology is unavailable label it unknown. The native direct calibration uses the same placement. Record allowed CPU IDs, reported sibling groups, role mapping, lscpu extended topology, and before/after observable /proc/stat and cgroup data. The observed root cgroup files may not be the effective nested runner limits; do not infer physical placement or zero throttling from missing values. Four unit tests for placement. Rotation of sibling assignments, true isolated-core trials, longer repeated measurements, syscall/occupancy counters, and real hardware remain future work.

This research-only PR is based on the consolidated #84 head efe5b0a3, without disturbing that PR's CI. No production service activation, codec or entropy change. Acceptance requires fresh checks and analysis of the actual same-run A/B data.
