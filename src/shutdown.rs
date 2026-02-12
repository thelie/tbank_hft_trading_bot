use tokio::sync::mpsc;
use tracing::{error, warn};

use crate::engine::event::Event;

/// Set up Ctrl+C signal handler that sends shutdown event.
pub fn setup_shutdown_signal(event_tx: mpsc::Sender<Event>) {
    tokio::spawn(async move {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {
                warn!("Ctrl+C received, sending shutdown event");
                let _ = event_tx.send(Event::Shutdown).await;
            }
            Err(e) => {
                error!(error = %e, "Error setting up Ctrl+C handler");
            }
        }
    });
}
