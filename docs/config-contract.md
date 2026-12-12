# M02A — frozen runtime configuration contract

Reference: [C commit 299ed4f8](https://github.com/Lalalalendia/amneziawg-mikrotik-c/tree/299ed4f8fea83c85a96f3096c50a36eda74a0e95). [Inventory TSV](config-inventory.tsv) lists all 108 environment names identified in the pinned C runtime: 63 main names (including I1–I5 and array-based reads), plus 15 names per each of three fallback stages. This is a source inventory, not a claim that the Rust parser exists or matches C.

The C entry point is `int main(void)`: configuration is environmental, not an argument-based runtime CLI. Keep the existing Rust scaffold fail-closed. CLI generator and browser .conf semantics belong to M10/M11. No actual user keys or configs are included.

## Implementation contracts for M02B–D

| Area | C evidence | Required tests before acceptance |
|---|---|---|
| Required vs conditional | main.c:82–95,398–434 | Missing/empty mandatory names; server vs normal/reverse key requirements |
| Primitive parsing | main.c:17–80 | Valid decimal/boolean/range inputs, overflow and malformed input; explicit divergence decisions |
| Endpoints | proxy.c:258–312,1893–1918 | IPv4, bracketed IPv6, hostnames, empty listen host, list/range counts, invalid and boundary ports |
| Peer keys and files | main.c:133–215,449–481 | Decoding length, deduplication, separators, 256-peer limit, invalid or unreadable files |
| Profiles | transform.c:16–80; main.c:241–274,501–521 | Padding bounds, disjoint ranges, conditional validation, contiguous stage handling |
| Defaults and effective hardware values | main.c:529–745,854–877 | Raw defaults separated from resolved hardware policy; invalid input, explicit zero, empty and unset |
| Compatibility-only names | main.c:276–304 | Accepted-but-not-emulated flags; warnings, no claim of unsupported behavior |
| Side effects and diagnostics | main.c:747–756,772–897 | No filesystem writes, DNS calls or sockets during pure parsing; deferred runtime application; no sensitive values in errors |

## Compatibility and security decisions

C accepts decimal prefixes, some malformed numeric values and first-letter mode/boolean values. Signed arithmetic can overflow. Do not copy overflow, uncontrolled allocation or silent invalid-address fallback into Rust. Before changing behavior, classify fixtures as valid parity, defined legacy compatibility or intentionally rejected unsafe input. Record the rejection reason and add negative tests; do not advertise unconditional byte-for-byte error parity. No automatic changes to networking or router configuration during parsing.

Distinguish absent values from explicitly empty values, especially the state-file path. Compare documented defaults to raw startup values and later effective values; do not silently select hardware-dependent defaults at parse time. Preserve supported legacy values where safe and document differences.

M02A inventories the pinned source; M02B implements primitive values and typed environment parsing; M02C covers cross-field validation and profile integration; M02D covers redacted diagnostics and pure parsing. CPS and cryptographic execution are separate M03 contracts. Runtime file access and hardware resolution require later acceptance. Source-level field extraction is deliberately scoped to the pinned C revision, not a general C parser.

The CI reference job checks exact revision and verifies that the committed inventory covers the source names before running the existing C tests.
