# M04D2 — storage resource evidence

Measure ordinary initialized byte storage without traffic, keys, or protocol-specific data. Three operations (range trim, reversible edit, and full reset) at four backing capacities: 64, 512, 1756 and 4096 bytes. Each operation constructs a bounded borrowed window over pre-existing stack storage. The edit writes two fixed eight-byte markers, observes the active slice, and restores its original range. Trim changes only the range. Reset clears the entire backing slice. The three operations deliberately have different semantics; trim is not a substitute for reset when handing storage to another consumer.

## Acceptance

- Twelve external Valgrind heap comparisons of one vs 1,000 calls; zero growth in intercepted allocations, frees and allocated bytes. Require the existing two positive controls from the same workflow and Valgrind version.
- Check deterministic result-derived checksums and verify all backing bytes are zero after the reset loop.
- Five uninstrumented timing samples per case after one warmup, 100,000 calls each (60 timing samples). Record raw elapsed times, median, minimum and maximum. Alternate case order between passes. No timing threshold on shared runners.
- Archive raw Memcheck logs and JSON evidence. No new runtime dependencies or unsafe.

The timing loops include construction, checks, observer barriers and loop overhead, and use hot, already allocated storage. Reset repeatedly clears the same buffer; it is not a measurement of full pool initialization, cache misses, cross-thread ownership transfer, or actual router throughput. There is no claim of improved speed or peak-memory reduction. OS buffers, kernel allocation, external copies and stack peaks are outside this metric.

The common positive-control validation is shared with the existing template observer. The existing generic primitive and template acceptance remain mandatory within this workflow. M04D as a whole remains open.
