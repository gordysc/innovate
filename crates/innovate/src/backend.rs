//! The UI's end of the backends: where commands go.

use innovate_core::{AspireCommand, Command, DockerCommand};
use tokio::sync::mpsc::UnboundedSender;

/// Sends commands to the backends. Cloning is cheap and every clone reaches the same ones.
#[derive(Clone, Debug)]
pub enum Backend {
    Live {
        docker: UnboundedSender<DockerCommand>,
        aspire: UnboundedSender<AspireCommand>,
    },
    /// Hands every command to a channel, for the demo's pretend engine and for tests.
    Channel(std::sync::mpsc::Sender<Command>),
    /// Drops every command, for snapshots.
    Null,
}

impl Backend {
    pub fn send(&self, command: Command) {
        // A closed channel means the app is shutting down, so there's nobody left to tell.
        match (self, command) {
            (Self::Live { docker, .. }, Command::Docker(c)) => drop(docker.send(c)),
            (Self::Live { aspire, .. }, Command::Aspire(c)) => drop(aspire.send(c)),
            (Self::Channel(tx), c) => drop(tx.send(c)),
            (Self::Null, _) => {}
        }
    }
}
