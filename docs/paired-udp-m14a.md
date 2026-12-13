# M14A — paired local UDP pilot

The paired-udp workflow tests the actual frozen C executable and a bounded
Rust example owning FixedAdapter. The production CLI stays closed. Trigger
manually on a selected revision to repeat. The checked-out fork must match
299ed4f8fea83c85a96f3096c50a36eda74a0e95. The workflow records host, versions,
checksums, revisions and raw samples. It publishes no executable.

The C build uses musl-gcc and the original Makefile as in the pinned Dockerfile.
The Rust build uses the static x86_64 musl target. Both implementations
use the same local Linux kernel, one pinned logical
CPU for the owner and another for the Python driver. This is a closed-loop
IPv4 request and echo through two UDP sockets. One synthetic normal profile
has fixed headers, no padding, no junk and no optional extensions. The C
run disables automatic CPU selection and GRO. The Rust owner polls without
sleep and has eight slots per direction. The C owner retains its normal
worker and wait strategy. No router, WAN, independent VPN or real keys.

Each fresh process receives a synthetic initiation and must send the
expected wire image. The driver validates source addresses, type words,
counters and full contents on both legs. It discards 128 warmup rounds
and times 2,048 round trips. Six passes alternate the order of the two
executables for each of 64, 512 and 1,400 bytes. A complete run has 36
rows and 147,456 measured directional deliveries. Any missing, duplicate,
misdirected or malformed reply fails the measurement.

Combined packets/s counts two verified deliveries per round. Latency
includes both UDP legs and driver checks. Nearest-rank percentiles use
per-round samples. Total elapsed time includes Python packet preparation.
Owner CPU is the change in user plus system ticks from /proc at the host
clock frequency. RSS is sampled at the end of the measured interval.
Neither is an idle cost or a peak. CPU tick quantization matters for these
short intervals. Driver overhead and scheduling can dominate. Do not
derive a release threshold, maximum throughput or device performance
from this pilot. Loss under saturation, more profiles, real recovery and
target measurements remain open.
