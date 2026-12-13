//! Bounded single-packet profile conversion. Native WireGuard still verifies
//! peer identity and payloads. A matching message shape is not authentication.

mod inbound;
mod outbound;
mod profile;
mod server;

pub use profile::{Conversion, FrameError, WireProfile};
pub use server::ServerCodecs;
