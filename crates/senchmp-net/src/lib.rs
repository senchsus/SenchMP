//! senchmp-net: acks and reliable events, clock sync, interpolation, and a small UDP wrapper.
//! Owner: Agent B (tasks B90, B91). See docs/protocol.md.
//!
//! `Connection`, `ClockSync` and `InterpBuffer` do no I/O and read no clock: callers pass times in
//! µs. That keeps them testable (see the loss/reorder simulation in tests/) and usable from the
//! client's net thread, the server and the bot alike.

mod client;
mod clock;
mod conn;
mod interp;
pub mod path;
mod seq;
mod udp;

pub use client::{raw, ClientConfig, ClientLink, LinkEvent, LinkState, HELLO_RESEND_US, PARTING_AHEAD, PING_EVERY_US, SERVER_TIMEOUT_US};
pub use clock::{ClockSync, Sample};
pub use conn::{Connection, Received, Stats};
pub use interp::{InterpBuffer, SampleKind, DEFAULT_DELAY_US, DEFAULT_MAX_EXTRAPOLATION_US};
pub use seq::{seq_diff, seq_newer};
pub use udp::Socket;

pub use senchmp_proto as proto;
