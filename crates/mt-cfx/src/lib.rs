//! IPC-CFX (IPC-2591, Connected Factory Exchange) for Voltrus.
//!
//! CFX endpoints (placement machines, ovens, inspection systems) publish JSON messages in a common envelope over
//! AMQP 1.0, and answer requests sent to them point to point. This crate has no UI dependencies:
//!
//! - [`Envelope`] and the typed message bodies in [`messages`] and [`structures`], serialized the way the official
//!   CFX SDK (CFXVERSION 2.1) writes them, `$type` included, so the SDK reads what Voltrus writes;
//! - [`decode`] and [`validate`]: every field of the envelope and of a known body checked against the schema in
//!   [`schema`], with one [`Issue`] per problem and the JSON path it is at, instead of the first serde error;
//! - [`station::Station`]: one endpoint's state, faults, counts and a simple OEE from its messages;
//! - [`sim::Line`]: a simulated SMT line (placer, reflow oven, AOI) for demos and tests;
//! - [`amqp`] (feature `amqp`): a client for brokers and endpoints (plain or TLS, SASL PLAIN or anonymous) that
//!   subscribes, publishes and sends SDK-style point-to-point requests, and an endpoint that serves the simulator.
//!
//! The SDK's messages are written as it writes them; where the SDK reads more forms than it writes (an enum as a
//! number, a resource state as its name), decoding accepts them and says so as a warning.

pub mod enums;
pub mod envelope;
pub mod messages;
pub mod schema;
pub mod sim;
pub mod station;
pub mod structures;
pub mod time;

#[cfg(feature = "amqp")]
pub mod amqp;

pub use envelope::{
    CFX_VERSION, Decoded, Envelope, Payload, decode, decode_payload, decode_value, validate,
};
pub use messages::{Body, MessageKind, MessageSpec, spec_for};
pub use schema::{Issue, Severity};
