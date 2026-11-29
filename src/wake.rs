//! Wakes the UI early when something arrives from another thread (agent
//! output, terminal output, an agent's tool call), so the UI's tick can sleep
//! long while nothing is happening instead of polling 60 times a second.

use std::sync::Mutex;

static WAKERS: Mutex<Vec<async_channel::Sender<()>>> = Mutex::new(Vec::new());

/// A channel that gets a message whenever `poke` is called. Several pokes
/// before the receiver looks count as one.
pub fn signal() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(1);
    WAKERS.lock().unwrap().push(tx);
    rx
}

/// Wake every view's tick now. Cheap; safe from any thread.
pub fn poke() {
    if let Ok(mut w) = WAKERS.lock() {
        w.retain(|tx| !matches!(tx.try_send(()), Err(async_channel::TrySendError::Closed(_))));
    }
}
