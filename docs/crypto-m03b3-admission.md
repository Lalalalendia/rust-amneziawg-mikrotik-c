# M03B3A — bounded CPS admission

This slice validates template syntax and prospective sizes in all twenty primary/fallback fields. It does not render templates or generate bytes, open sockets, send traffic or implement the protocol. Low-level TemplateInputs remains a borrowed raw snapshot, while ProfileSet admission checks every configured template before returning. The limits are 8192 input bytes, 32 tags including ignored empty-source tags, and 1500 total output bytes. The source and tag limits are explicit Rust safety policy; the output bound follows the fixed C buffer capacity rather than accepting a template that would be truncated by generation.

The parser uses borrowed text, checked output-size arithmetic and a small scalar shape. No heap storage or output buffer is allocated by validate_template. Errors name only the field and error class; invalid input is not echoed. Exact tags are required for zero-argument forms; malformed suffixes and unknown tags are rejected instead of silently accepted. Numeric lengths may not narrow into uint16_t. Zero-output-only templates remain rejected.

## Differential evidence

The shared fixture has 53 rows, 47 expected matching normalized syntax/size results and 6 deliberate stricter Rust decisions. Each side compares accept/reject, segment count, output bytes and static bytes. The pinned C reference is compiled unchanged and only cps_parse/cps_max_size are called. No generation routines run in the new harness. Tests are synthetic.

Named pure-syntax C cases covered by candidate fixtures: parse_static_bytes, parse_random, parse_timestamp, parse_counter, parse_random_chars, parse_random_digits, parse_rc_rd_invalid, parse_multi_segment, parse_empty, parse_invalid, parse_large_static, parse_max_static, parse_overflow_static, parse_int_overflow (14/26). Mixed syntax/rendering cases parse_mixed_rc_rd and parse_d_tags have syntax-only coverage, not full test mappings. The other ten cases depend on rendering/randomness/time behavior. All 26 remain recorded in the reference inventory; migration acceptance must distinguish partial and complete coverage. This is not a claim that the rendering tests pass.

Generation, checked downstream integration, complete reference acceptance, resource measurement and target execution remain open. No new dependencies.
