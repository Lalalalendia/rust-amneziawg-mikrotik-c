# M05C1 — fixed diagnostic records and fail-closed CLI output

The metrics owner exposes seven typed, data-free event codes, with Error, Info and Debug verbosity and an explicit disabled state. The API does not accept arbitrary message text, addresses, configuration values, payloads, keys or error chains. Static ASCII records have a tested 96-byte maximum, including newline. The existing runtime-unavailable record is preserved byte for byte; the remaining events are contracts for future integration, not claims that these operations have already been implemented.

The caller supplies a Write destination. Disabled records perform no writes. Enabled records use write_all, which handles partial writes and Interrupted in the usual standard-library manner. The API propagates destination errors without formatting them. It does not allocate a record buffer, retain an event queue, or flush the writer. Writers may allocate internally. Synchronization, atomic multi-threaded record emission, bounded write latency, shutdown deadlines, retries and log rotation remain caller/runtime concerns; a failing writer may leave a partial record.

The existing scaffold binary now calls the facade for its refusal diagnostic. Failed stderr output cannot turn the refusal into a success. The version output uses a fallible write instead of a print macro that can panic on a closed pipe. No new invocation is accepted. CLI return codes and successful output text remain unchanged.

Six library integration tests cover all seven exact records, all 28 filter/event combinations, short writes, an interrupted write, suppressed events, BrokenPipe/PermissionDenied/WriteZero and facade output. The five existing CLI tests remain mandatory. No new dependency, unsafe block, networking, protocol transformation or router execution.

This is the first observability slice of M05C. It does not close M05C (actual runtime lifecycle, counters and shutdown acceptance remain open), M05A or M00B.
