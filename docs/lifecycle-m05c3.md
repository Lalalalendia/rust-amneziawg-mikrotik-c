# M05C3 — explicit local component lifecycle

The runtime owner now contains a pure lifecycle state machine. It has New, Running, Stopping, Stopped and Failed states. Start, stop request, confirmed cleanup completion and failure are explicit actions. The first accepted stop reason and first failure reason are preserved; duplicate notifications have defined idempotent behavior. Invalid transitions are rejected without mutation.

Stop may be requested before start. A stopping component cannot restart, and a stopped or failed instance is terminal. Completion must be reported explicitly by the owner after actual cleanup. Failure during stopping preserves the accepted stop reason and records the failure cause, without claiming cleanup completed. A terminal state is bookkeeping only, not evidence that resources were released. A new component instance is required for another lifecycle.

The model does not own threads, timers, resources, deadlines or shared state. Stop reasons and failure kinds are closed enums, with no arbitrary strings, identifiers or external errors. No synchronization, allocation, unsafe code or new dependencies are required by the production model. No operational runtime or protocol behavior is enabled.

Four tests cover the full 20-state, eight-action reachable-state matrix (160 combinations), exact target states, unchanged/rejected transitions, terminal states, duplicate stop/failure notices, and refusal to restart after a pre-start stop. Actual cancellation, cleanup, inter-thread coordination and bounded shutdown still require integration evidence before M05C can be accepted.
