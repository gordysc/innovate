//! Talks to the Docker Engine over its API and reports what it finds.

use innovate_core::{DockerCommand, EventSink};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Starts the backend on `runtime`. It runs until the returned sender is dropped.
pub fn spawn(runtime: &Handle, _events: EventSink) -> UnboundedSender<DockerCommand> {
    let (tx, mut rx) = unbounded_channel();
    runtime.spawn(async move { while rx.recv().await.is_some() {} });
    tx
}
