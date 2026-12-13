# PACKET-FLOW-04I — packet-local protected header stream reuse

## Accepted scheduler evidence

#88 ced99bde passed 8/8 checks and all 208 ordinary plus 192 protected rows. Same-run 1400-byte outbound at 350k target: mapped batch vs bounded drain delivered PPS fixed 343006→344182 (+0.34%), fixed_pad 316381→318573 (+0.69%), fixed_hp 304908→306114 (+0.40%), range_hp 279886→280698 (+0.29%). At 1400 inbound protected, fixed_hp 321543→323946 and range_hp 328024→331056. Most differences are below 1%; no substantial scheduling win established with two repeats. Some CPU/low-load results worsen. Both runner topology records show guest siblings 0,2 and 1,3; sender=0, owner=1, receiver=2, so sender/receiver share a reported core. No physical placement claim. Retain Drain only as optional research control; merge #88 for the topology-aware harness and tested optional example, not production activation. Baseline for this step is main 85292d2d305d911a72fd588f5b1405b3250cec29.

## Narrow candidate

Previously the inbound classifier obtained the first four bytes of ChaCha20 at counter zero from the first twelve datagram bytes, then transport decryption prepared the identical stream again for its sixteen-byte header. Keep the classifier order, shape checks, trailer/MAC confirmation, key, nonce, counter and rewrite exactly as before. On protected input use one packet-local Zeroizing<[u8;16]> and derive the classifier mask from its first four bytes. After classification only the transport case with a valid twelve-byte prefix uses the sixteen-byte stream to XOR the copied header; other cases use the previous crypt operation. No stream state is shared between packets, profiles or threads. No change to outgoing randomness, payload authentication, parser policy, dependencies, unsafe code or default adapter scheduling. No HP key means no stream buffer; identity in-place still uses the existing classifier. Invalid short prefix continues the previous error path. This candidate changes the default decode implementation on the branch only; acceptance must precede integration.

Three differential tests: compare four-byte mask vs sixteen-byte prefix over 256 synthetic nonces; compare the former second crypt operation vs current decode across 16 combinations of HP, ranges, trailers and direction, all message kinds and boundary lengths, short output and truncated packets; preserve oversized and invalid short-prefix errors, including output bytes. These tests share the classifier; independent frozen C wire parity and protected open-loop remain necessary. No security proof or speedup claim.

## Same-host A/B

New gamma workflow builds both this candidate and frozen Rust at 85292d2d using identical locked dependencies, identical cost-probe source, Rust 1.100.1, static musl and same logical CPU. Alternate baseline/candidate/candidate/baseline. Two complete runs per implementation ×160 samples =640 samples, ten per profile/size/operation group. Each execution independently generates its synthetic corpus (same shapes and distribution, not identical ciphertext). Report medians and ranges; benchmark time is wall-clock operation time, not end-to-end throughput. Include identity and outbound controls to identify regressions. Preserve host/build/CPU provenance. Measure independently from the existing frozen C and protected loopback experiments. Require all functional, security and repository gates; candidate speedup and non-regression remain unmeasured. Follow with same-host matched protected adapter comparison if codec result is useful; no production capacity claim.


## First measurements and adapter A/B

Initial candidate d786fca8 passed the 640-row gamma A/B workflow (49150523005). Median ns/decode, baseline → candidate:

| Profile | 64 B | 512 B | 1200 B | 1400 B |
|---|---:|---:|---:|---:|
| fixed_hp | 306.05→170.67 | 316.94→184.44 | 331.92→196.24 | 335.06→199.04 |
| range_hp | 305.45→170.45 | 317.06→183.76 | 332.31→197.09 | 336.09→198.18 |

Protected decode cost decreased by 40.59–44.23% across all eight groups. At 1400 B fixed HP the observed saving is 136.02 ns per isolated operation. This is not a measured adapter CPU or throughput saving. All protected-decode baseline/candidate min–max ranges are separated in this run. Unprotected 64 B identity decode 22.72→24.32 ns (+7.04%, 1.60 ns absolute); fixed-pad 64 B decode 26.87→28.02 ns (+4.28%). Other unprotected decode changes range from -0.95% to +3.22%. Recheck small regressions before acceptance rather than claiming universal improvement. Encode is unchanged in source, and its measured medians vary slightly. No change to encryption or entropy policy.

Repository rules and Foundation stable initially stopped on the same rustfmt layout of the filter expression. Applied the exact formatting correction. All other functional/security gates still require acceptance of the corrected head.

Extend the protected profile workflow with a prior-base Rust mapped-batch owner built from the exact pull-request base SHA (same checked-out revision on manual runs), using the pinned toolchain and separate build. Record baseline SHA and executable checksum, preserve C, single wait, mapped batch and drain controls. Each profile now has 80 adapter rows, 240 total, plus the same direct calibration. Compare baseline and candidate mapped batch under the same profile/size/direction/rate and placement; reverse participant order on the second repeat. For this PR, the mapped-batch example and lockfile are unchanged from base, so the pair isolates the codec change subject to host variance. For future changes the base comparison measures the entire PR delta, not necessarily a single mechanism. Retain the same offered-rate and packet integrity constraints. This A/B does not yet have results. No entropy change is bundled into this candidate.
