//! Family-aware endpoint selection and bounded waiting for system lookups.

mod selection;
mod worker;

pub use selection::{Candidates, LookupError, Query, Rotation};
pub use worker::Resolver;
