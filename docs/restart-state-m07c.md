# M07C — restart hints and write limits

The reference is proxy.c at 299ed4f8, especially state_read_prefer6, state_write, he_learn, warp_keep and warp_restore. Hints use the compatible one-byte 4/6 format or an additional newline-delimited port and IP. A stored address can only guide a choice among newly resolved records and the port must still belong to the configured set. No dial or automatic state path is selected here.

The first family change consumes the one per-run write opportunity even on failure. In-memory preference keeps following later changes. Endpoint changes are written at most hourly. An empty path disables persistence. A missing file starts with the default order. Malformed files are rejected in full, including a valid first byte followed by corrupt data. This intentionally rejects more than the permissive C prefix reader.

On Linux use a private, trusted directory with a single writer. A preflight rejects nonregular files and existing symlinks. It cannot protect against a hostile concurrent directory owner. Writes use an exclusive 0600 sibling, file sync, atomic replacement and parent directory sync. Failure of the last sync can occur after replacement. Power-cut durability and flash behavior still need device tests. An interrupted sibling is never reused or removed blindly.

Run cargo test --locked --test restart_state for restart, corruption, rate limits, disabled paths, temporary collision, symlink rejection and replacement failure.
