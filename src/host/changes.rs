//! The change feed: every piece of data a client can fetch belongs to a
//! topic, and each topic remembers the sequence number of its last change.
//! Clients hold `GET /v1/changes` open and refetch only what changed.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use serde_json::{Value, json};
use tokio::sync::watch;

pub(super) struct Changes {
    epoch: String,
    seq: u64,
    topics: HashMap<String, u64>,
    signal: watch::Sender<u64>,
}

static CHANGES: LazyLock<Mutex<Changes>> = LazyLock::new(|| {
    Mutex::new(Changes {
        epoch: super::identifier()[..16].to_owned(),
        seq: 1,
        topics: HashMap::new(),
        signal: watch::Sender::new(1),
    })
});

/// Record that `topic` changed and wake every waiting client.
pub(super) fn bump(topic: impl Into<String>) {
    let mut changes = CHANGES.lock().unwrap();
    changes.seq += 1;
    let seq = changes.seq;
    changes.topics.insert(topic.into(), seq);
    changes.signal.send_replace(seq);
}

/// Several topics as one change.
pub(super) fn bump_all<I: IntoIterator<Item = String>>(topics: I) {
    let mut changes = CHANGES.lock().unwrap();
    let mut any = false;
    for topic in topics {
        if !any {
            changes.seq += 1;
            any = true;
        }
        let seq = changes.seq;
        changes.topics.insert(topic, seq);
    }
    if any {
        let seq = changes.seq;
        changes.signal.send_replace(seq);
    }
}

pub(super) fn head() -> (String, u64) {
    let changes = CHANGES.lock().unwrap();
    (changes.epoch.clone(), changes.seq)
}

/// What changed after `since`, or None when the client must reset.
fn since(epoch: &str, since: u64) -> (Value, bool) {
    let changes = CHANGES.lock().unwrap();
    if since == 0 || epoch != changes.epoch || since > changes.seq {
        return (
            json!({"epoch": changes.epoch, "seq": changes.seq, "changed": [], "reset": true}),
            true,
        );
    }
    let mut changed: Vec<&String> = changes
        .topics
        .iter()
        .filter(|(_, seq)| **seq > since)
        .map(|(topic, _)| topic)
        .collect();
    changed.sort();
    let ready = !changed.is_empty();
    (
        json!({"epoch": changes.epoch, "seq": changes.seq, "changed": changed}),
        ready,
    )
}

/// The long poll behind `GET /v1/changes`. Never holds the host state lock.
pub(super) async fn wait(epoch: &str, after: u64, wait: std::time::Duration) -> Value {
    let mut signal = CHANGES.lock().unwrap().signal.subscribe();
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        signal.mark_unchanged();
        let (reply, ready) = since(epoch, after);
        if ready {
            return reply;
        }
        if tokio::time::timeout_at(deadline, signal.changed())
            .await
            .is_err()
        {
            return since(epoch, after).0;
        }
    }
}
