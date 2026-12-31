//! The app model shared by every front end, with no UI: saved connections,
//! tabs, how panes split inside a tab, and where it is all stored.

pub mod cloud;
pub mod commissioning;
pub mod demo;
pub mod drawings;
pub mod forms;
pub mod handoff;
mod layout;
pub mod library;
pub mod links;
pub mod live_check;
pub mod point_list;
pub mod remote;
pub mod report;
pub mod scan;
pub mod search;
pub mod secrets;
pub mod store;
pub mod watch;
mod workspace;

pub use layout::{Axis, Branch, Layout};
pub use workspace::{
    Appearance, Connection, ConnectionId, Pane, PaneId, PaneView, Tab, TabId, UiState, Workspace,
};
