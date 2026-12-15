//! senchmp-proto: wire protocol v0 (docs/protocol.md). Owner: Agent B (task B90).
//!
//! Hand-written little-endian encoding, no serde on the wire. Any wire change bumps [`PROTO`] in
//! the same commit as docs/protocol.md.

mod ambient;
mod auth;
mod codec;
mod packet;
mod state;

pub mod info;
pub use ambient::{ambient_flags, AmbientEntity, AmbientKind, AMBIENT_ENTITY_LEN, AMBIENT_RADIUS_M, MAX_AMBIENT_PER_MSG};
pub use auth::{hex32, parse_hex32, password_hash, sha256};
pub use codec::{Error, Reader, Result, Writer};
pub use packet::*;
pub use state::{flags, MoveMode, PlayerState, VehicleState};
