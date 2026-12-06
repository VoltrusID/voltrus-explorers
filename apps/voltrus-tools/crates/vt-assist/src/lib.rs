//! The assistant's work that needs no window and no network.
//!
//! - [`chat`]: the chat service as a provider-neutral trait and the
//!   tool-call check; [`conversation`]: the agent loop as data (requests,
//!   the event stream, tool rounds).
//! - [`detect`]: what kind of document a dropped file is, from its name and
//!   its first bytes.
//! - [`parse`]: deterministic parsers for DBC, EDS, OPC UA NodeSet, BACnet
//!   EDE, GSDML and register tables (CSV, spreadsheets), offline and free.
//! - [`apply`]: a reviewed proposal into connections, through the editors'
//!   own form validation.
//! - [`gate`]: what each engine command does to the world, and the
//!   [`gate::AssistGate`] that parks the assistant's writes and scans until
//!   the user confirms them.
//! - [`history`]: the local record of every assistant action.
//! - [`proposal`]: what the assistant suggests (connections, points,
//!   simulators, read-only device summaries), each item with a confidence
//!   and the place in the document it came from.
//! - [`remote`]: a PDF manual's rows from the assistant service into a
//!   proposal, with the quote check run again here.
//! - [`verify`]: the quote check that keeps a model-made item only when the
//!   text it quotes is really in the document.
//!
//! See `docs/ai-assistant.md`.

pub mod apply;
pub mod chat;
pub mod conversation;
pub mod detect;
pub mod gate;
pub mod history;
pub mod parse;
pub mod proposal;
pub mod remote;
pub mod verify;

pub use detect::{DocKind, detect};
pub use parse::{ImportError, import};
pub use proposal::{
    Change, Citation, Confidence, Coverage, Decision, DocRef, Group, Item, ItemId, Locator,
    PointDraft, Proposal, ProposalId, ProposalOrigin, Summary, Tally, Target,
};
pub use verify::{PageText, QuoteCheck, check_quote, normalize, verify_quotes};
