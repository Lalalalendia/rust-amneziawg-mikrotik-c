# M05C6 — local failure-injection regression controls

This test-only slice exercises existing local accounting and diagnostic APIs. It does not alter production behavior, network code, dependencies or runtime availability.

- 4,096 deterministic mixed reservation, release and temporary-scope operations across sixteen budgets, compared after every operation against an independent integer ledger. Both successful and returned-error callbacks are covered.
- 32 deliberately unwinding temporary operations. Check that the prior balance is restored each time and the historical peak remains correct.
- Run 654 cases: inject short writes followed by BrokenPipe, PermissionDenied or zero progress at every byte boundary of the eight fixed diagnostic records. Successful full writes remain possible at the end boundary; failed writes retain precisely the expected prefix.

The tests use only synthetic data and local writers. This does not claim process-abort recovery, actual external-resource cleanup, concurrent shutdown, bounded write latency or a complete service lifecycle. Results require CI on the exact branch revision. No operational networking or protocol behavior is modified.
