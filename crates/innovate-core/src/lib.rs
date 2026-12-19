//! Domain types shared by Innovate's backends and its UI.
//!
//! Nothing here performs IO. The Docker and Aspire crates turn the outside world into these types
//! and report them as [`Event`]s; the UI sends [`Command`]s back. That seam keeps the UI testable
//! without Docker or .NET, and the backends testable without a window.

// Each `pub mod` declares a module whose code is in the file of the same name (`aspire.rs`).
// `pub` makes it reachable from other crates, as `innovate_core::aspire`.
pub mod aspire;
pub mod docker;
pub mod format;
pub mod message;
pub mod settings;
pub mod telemetry;

// `pub use` re-exports these, so other crates can write `innovate_core::Command` instead of
// `innovate_core::message::Command`.
pub use message::{AspireCommand, Command, DockerCommand, Event, EventSink, LogLine, LogSource, Notice, NoticeLevel, Op, OpId};
