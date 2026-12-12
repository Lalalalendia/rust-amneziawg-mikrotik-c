# M02B1 — typed configuration primitives

This package implements 24 of the 108 inventoried environment names at the raw parsing level. It does NOT supply a complete configuration or a usable tunnel. The existing CLI remains fail-closed. No new runtime dependencies.

| Group | Names |
|---|---|
| General (11) | AWG_LISTEN, AWG_REMOTE, AWG_MODE, AWG_SRC_PORT, AWG_TIMEOUT, AWG_DNS_REFRESH, AWG_HE_DELAY, AWG_STATE_FILE, AWG_LOG_LEVEL, AWG_STATS, AWG_DNS |
| Numeric profile (13) | AWG_JC, AWG_JMIN, AWG_JMAX, AWG_S1–S4, AWG_H1–H4, AWG_RANDOM_TRAILERS, AWG_DISABLE_COOKIES |

Input is an explicit map, with missing and empty values distinguished. Parsing has no filesystem, network or process environment side effects. Errors store field name and error class only, never raw values. Numeric parsing uses checked standard-library conversions; ports use bounded ranges of up to 32 entries. Port range order and duplicates are preserved. C source cases from test_dns.c are represented in Rust tests; this is not yet a differential harness.

## Deliberate compatibility decisions

- Only complete signed/unsigned decimal values; reject overflow, trailing garbage and whitespace. Supported boolean spellings: on/off, true/false, yes/no (case-insensitive), and complete signed numeric strings. Reject unknown spelling instead of interpreting it as false or true via a prefix.
- Operating mode and log level accept exact documented spellings rather than a first-character match. Source ports accept random/-1, auto/0 and 1–65535; reject other negative values and overflow.
- Listen accepts IPv4, bracketed IPv6 or an empty host (IPv4 wildcard). Reject invalid or hostname listen values instead of silently binding all interfaces. Explicit zero listen port is retained as in the reference parser. Remote accepts literal addresses or conventional ASCII hostname labels, not empty/malformed hosts or invalid numeric IPv4 lookalikes. Bracketed names must be IPv6 literals. DNS override accepts an IP literal only; this deliberately excludes arbitrary resolver-file content.
- Missing/empty optional values use the C initial defaults except AWG_STATE_FILE: explicitly empty disables persistence. Clamp DNS refresh to >= 0 and family delay to 0..5000 as in C.
- Profile numeric fields, timeout and statistics are still raw values. Cross-field constraints, finite resource ceilings and validated type construction are M02C; do not expose these values to packet processing until that step. Key parsing, CPS, fallback profiles, performance/hardware defaults and recovery controls remain to implement.

Tests exercise numeric overflow, missing values, exact defaults, explicit zero/empty values, endpoint syntax, malformed addresses, bounded port ranges, mode/source-port choices and diagnostic redaction. Source inventory TSV still marks fields planned because complete reference parity has not been demonstrated.
