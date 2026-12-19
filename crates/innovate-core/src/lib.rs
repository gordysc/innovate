//! Domain types shared by Innovate's backends and its UI.
//!
//! Nothing here performs IO. The Docker and Aspire crates turn the outside world into these types
//! and report them as [`Event`]s; the UI sends [`Command`]s back. That seam keeps the UI testable
//! without Docker or .NET, and the backends testable without a window.

pub mod aspire;
pub mod docker;
pub mod format;
pub mod message;
pub mod settings;
pub mod telemetry;

pub use message::{AspireCommand, Command, DockerCommand, Event, EventSink, LogLine, LogSource, Notice, NoticeLevel, Op, OpId};
