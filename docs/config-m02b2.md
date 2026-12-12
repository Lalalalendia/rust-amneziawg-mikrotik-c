# M02B2 — requested performance and recovery configuration

Adds 23 inventoried names: 19 performance settings (all rows in that category), three rotation settings, and AWG_FB_AFTER. Together with M02B1, 47 of 108 names have a typed parsing implementation on the candidate branch. This is parsing coverage, not functional parity.

Performance requests are separated into Scheduling and PacketIo. Automatic defaults remain distinguishable from explicit zero and manual choices. HardwareFacts is injected; the pure subset of effective defaults covers initial socket buffer request/adaptation, batch wait, and soft rotation for a 64-bit platform with at least four available CPUs. The 16 MiB buffer request is not an observed effective Linux socket buffer. Full scheduling/affinity/privilege and runtime arbitration, buffer autotuning and recovery are M02C/M05/M08/M09 work, not implemented here.

Reference locations: main.c:510–520,543–563,596–745,854–877; proxy.c:339–368,579–670,2643–2663; proxy.h:762–827. All source references point to the existing pinned revision.

## Deliberate compatibility decisions

- Complete decimal input only. Reject invalid CPU indices below -1, invalid RPS masks, negative busy-poll/spin/TX thresholds, and nonpositive explicit socket buffer requests instead of carrying invalid settings into runtime. RPS masks are restricted to the reference's analyzable eight hex digits. CPU availability will be validated against actual affinity at runtime.
- Preserve unset sender Auto distinct from the explicit `auto` token, which the C parser treats as enabled. `on`, `off`, `no` and numeric core values are supported. Use exact documented spellings rather than accepting arbitrary words.
- Global and override RT priorities clamp to 0..50. Preserve absence versus explicit zero. TX slots are normalized to 2..8 at parsing (the reference clamps when allocating); batch wait to 0..2000. Explicit `auto` for batch wait and socket buffer is not treated as an absent setting; use an unset/empty value for the reference automatic default.
- Time/volume spans use checked arithmetic and strict units; 0/off disables them. Invalid spans return redacted errors rather than silently reverting to defaults. The parser accepts values within checked u32 units; any further conversion to runtime tick/byte budgets needs checked arithmetic and resource bounds.
- Spin and RT are requested values; conflict handling and privilege checks are not yet performed. No values are used to start a thread, perform syscalls, change scheduling, rotate endpoints or create sockets. Do not treat parsed values as a validated production configuration.

15 unit/integration test functions cover the defaults, injected hardware combinations, bounds, explicit settings and negative inputs. No new dependencies or changes to the executable. Inventory statuses remain planned pending differential acceptance.
