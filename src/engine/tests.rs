//! The engine on its own: updates in, transcript and settings out.

use serde_json::json;

use super::{model::Item, *};

fn conversation() -> Conversation {
    let mut c = Conversation::new(Agent::default_agent(), None);
    c.session_id = Some("s".into());
    c
}

#[test]
fn streamed_text_joins_one_reply() {
    let mut c = conversation();
    let none = HashMap::new();
    for chunk in ["Hel", "lo"] {
        c.apply_update(&json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": chunk}}), &none);
    }
    assert_eq!(c.turns.len(), 1);
    match &c.turns[0].items[..] {
        [Item::Text { text, .. }] => assert_eq!(text, "Hello"),
        _ => panic!("expected one text item"),
    }
}

#[test]
fn tool_calls_update_in_place() {
    let mut c = conversation();
    let none = HashMap::new();
    c.apply_update(&json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read", "status": "pending", "rawInput": {"path": "a.rs"}}), &none);
    c.apply_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}), &none);
    let tools: Vec<_> = c.turns[0].items.iter().filter_map(|i| if let Item::Tool(t) = i { Some(t) } else { None }).collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].status, "completed");
    assert_eq!(tools[0].title, "Read a.rs");
}

#[test]
fn config_and_usage() {
    let mut c = conversation();
    let none = HashMap::new();
    c.apply_update(&json!({"sessionUpdate": "config_option_update", "configOptions": [
        {"id": "model", "currentValue": "b", "options": [{"value": "a", "name": "A"}, {"value": "b", "name": "B"}]},
        {"id": "mode", "currentValue": "plan", "options": [{"value": "plan", "name": "Plan"}]},
    ]}), &none);
    assert_eq!(c.model.as_deref(), Some("b"));
    assert_eq!(c.models.len(), 2);
    assert_eq!(c.mode.as_deref(), Some("plan"));
    c.apply_update(&json!({"sessionUpdate": "usage_update", "used": 10, "size": 100}), &none);
    assert_eq!(c.context, Some((10, 100)));
}

#[test]
fn your_title_wins_over_the_agents() {
    let mut c = conversation();
    c.apply_update(&json!({"sessionUpdate": "session_info_update", "title": "Agent's"}), &HashMap::new());
    assert_eq!(c.title.as_deref(), Some("Agent's"));
    let renamed = HashMap::from([("s".to_string(), "Mine".to_string())]);
    c.apply_update(&json!({"sessionUpdate": "session_info_update", "title": "Agent's"}), &renamed);
    assert_eq!(c.title.as_deref(), Some("Mine"));
}

#[test]
fn interleaved_thinking_does_not_split_the_reply() {
    let mut c = conversation();
    let none = HashMap::new();
    let msg = |c: &mut Conversation, s: &str| c.apply_update(&json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": s}}), &none);
    let thought = |c: &mut Conversation, s: &str| c.apply_update(&json!({"sessionUpdate": "agent_thought_chunk", "messageId": "m1-0", "content": {"type": "text", "text": s}}), &none);
    msg(&mut c, "I'll ");
    thought(&mut c, "by exploring ");
    msg(&mut c, "start ");
    thought(&mut c, "the repo");
    msg(&mut c, "now.");
    match &c.turns[0].items[..] {
        [Item::Text { text, .. }, Item::Thought { text: th }] => {
            assert_eq!(text, "I'll start now.");
            assert_eq!(th, "by exploring the repo");
        }
        other => panic!("expected one reply and one thought, got {} items", other.len()),
    }
    // A tool call ends the run: what follows starts fresh.
    c.apply_update(&json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read"}), &none);
    thought(&mut c, "next");
    msg(&mut c, "Done.");
    assert_eq!(c.turns[0].items.len(), 5);
}
