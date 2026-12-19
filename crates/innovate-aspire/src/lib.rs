//! Drives the Aspire CLI and reads its dashboard's telemetry.

use innovate_core::{AspireCommand, EventSink};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Starts the backend on `runtime`. It runs until the returned sender is dropped.
pub fn spawn(runtime: &Handle, _events: EventSink) -> UnboundedSender<AspireCommand> {
    let (tx, mut rx) = unbounded_channel();
    runtime.spawn(async move { while rx.recv().await.is_some() {} });
    tx
}
