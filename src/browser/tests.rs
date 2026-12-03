use super::*;
use serde_json::json;

#[test]
fn navigation_before_view_creation_uses_the_latest_address() {
    let mut browser = Browser::default();
    browser.tab.start = Some("https://example.com/popup".into());
    browser.go("https://example.com/new");
    assert!(browser.tab.start.is_none());
    assert_eq!(browser.tab.url, "https://example.com/new");
    assert!(browser.tab.loading);
}

#[test]
fn addresses() {
    assert_eq!(normalize("example.com"), "https://example.com");
    assert_eq!(normalize("localhost:3000/x"), "http://localhost:3000/x");
    assert_eq!(normalize("https://a.b/c"), "https://a.b/c");
    assert_eq!(normalize("rust gpui"), "https://duckduckgo.com/?q=rust+gpui");
    assert_eq!(normalize("hello"), "https://duckduckgo.com/?q=hello");
    assert_eq!(normalize("  "), "");
}

#[test]
fn addresses_only_move_within_their_origin() {
    assert!(same_site("https://a.b/x", "https://a.b/y?z#w"));
    assert!(!same_site("https://evil.example/", "https://google.com/"));
    assert!(!same_site("https://a.b/", "http://a.b/"));
    assert!(!same_site("https://a.b/", "https://a.b:81/"));
    assert!(!same_site("", "https://a.b/"));
    assert!(!same_site("about:blank", "https://a.b/"));
    assert!(same_site("file:///x/a.html", "file:///x/a.html#top"));
    assert!(!same_site("file:///x/a.html", "file:///x/b.html"));
}

#[test]
fn a_silent_end_only_counts_on_the_right_page() {
    assert!(arrived("http://a.b", "http://a.b/"));
    assert!(arrived("http://a.b/x#part", "http://a.b/x"));
    // WebKit blocks port 9 without an error and shows a blank page.
    assert!(!arrived("http://127.0.0.1:9", "about:blank"));
    assert!(!arrived("http://a.b/new", "http://a.b/old"));
    assert!(!arrived("http://a.b/", ""));
}

#[test]
fn page_messages_cannot_name_an_address() {
    let q = Queue::default();
    hear(&q, r#"{"k":"url","url":"https://google.com"}"#);
    let events = q.take();
    assert_eq!(events.len(), 1);
    assert!(matches!(events[0], Event::Moved));
    hear(&q, &format!(r#"{{"k":"log","text":"{}"}}"#, "x".repeat(MAX_MESSAGE)));
    hear(&q, "not json");
    assert!(q.take().is_empty());
    hear(&q, &json!({"k": "net", "ph": "start", "url": "u".repeat(9000), "junk": "j", "type": ["x"]}).to_string());
    let events = q.take();
    let Event::Net(m) = &events[0] else { panic!() };
    assert_eq!(m["url"].as_str().unwrap().chars().count(), 2000);
    assert!(m.get("junk").is_none() && m.get("type").is_none());
}

#[test]
fn a_noisy_page_fills_only_its_own_share() {
    let q = Queue::default();
    q.push(Event::Title("kept".into()));
    q.push(Event::Net(json!({"ph": "start"})));
    for i in 0..5000 {
        q.push(Event::Log { level: "log", source: "console".into(), text: i.to_string() });
        q.push(Event::Moved);
        q.push(Event::Focused);
    }
    let events = q.take();
    let logs: Vec<&String> = events.iter().filter_map(|e| if let Event::Log { text, .. } = e { Some(text) } else { None }).collect();
    assert_eq!((logs.len(), logs[0].as_str(), logs[299].as_str()), (LOG_KEEP, "4700", "4999"));
    assert!(matches!(events[0], Event::Title(_)));
    assert!(events.iter().any(|e| matches!(e, Event::Net(_))));
    assert!(events.len() < 1000, "{}", events.len());
}

#[test]
fn a_move_after_a_new_page_is_not_lost() {
    let q = Queue::default();
    for e in [Event::Moved, Event::Moved, Event::Loading("https://a.b/".into()), Event::Moved, Event::Moved] {
        q.push(e);
    }
    let events = q.take();
    assert_eq!(events.len(), 3);
    assert!(matches!(events[2], Event::Moved));
}

#[test]
fn failed_loads_end() {
    let mut tab = Tab { url: "http://localhost:1".into(), loading: true, ..Tab::default() };
    assert_eq!(tab.load_failed(String::new(), "refused".into(), true, false), Some(Some("refused".into())));
    assert!(!tab.loading);
    assert_eq!(tab.failure.as_ref().unwrap().url, "http://localhost:1");
    tab.page_started("http://localhost:1/");
    assert!(tab.failure.is_none() && tab.loading);
    // A download, or a page that broke off halfway, leaves what's showing alone.
    assert_eq!(tab.load_failed(String::new(), "x".into(), true, true), Some(None));
    assert!(tab.failure.is_none());
    tab.load_failed(String::new(), "dropped".into(), false, false);
    assert!(tab.failure.is_none());
}

#[test]
fn an_action_settles_early_only_once_its_effect_is_over() {
    let q = Quiet { ready: true, body: true, seen: true, busy: 0, idle: SETTLED_MS };
    assert!(q.settled());
    // Nothing to show for it yet: it may just be slow to start.
    assert!(!Quiet { seen: false, idle: 5000., ..q }.settled());
    assert!(!Quiet { busy: 1, idle: 5000., ..q }.settled());
    assert!(!Quiet { idle: SETTLED_MS - 1., ..q }.settled());
    // Nor is anything the page leaves out, or gets wrong, taken as a yes.
    assert!(!serde_json::from_str::<Quiet>("{}").unwrap().settled());
    assert!(serde_json::from_str::<Quiet>("null").is_err());

    let new = Quiet { seen: false, idle: USABLE_MS, ..q };
    assert!(new.usable(true) && new.usable(false));
    assert!(!Quiet { idle: SETTLED_MS, ..new }.usable(true));
    assert!(!Quiet { body: false, ..new }.usable(true));
    assert!(!Quiet { ready: false, ..new }.usable(true));
    assert!(!Quiet { busy: 1, ..new }.usable(false));
}

#[test]
fn a_late_finish_of_the_last_page_does_not_answer_for_the_next() {
    let mut b = Browser::default();
    let (reply, answer) = mpsc::channel();
    b.tab.events.push(Event::Loading("https://a.b/".into()));
    b.drain();
    // Asked for the next page while this one's images still load.
    b.load_waiters.push(LoadWaiter { reply, deadline: Instant::now() + Duration::from_secs(20), after: b.tab.document });
    b.tab.events.push(Event::Loaded("https://a.b/".into()));
    b.drain();
    assert!(answer.try_recv().is_err());
    b.tab.events.push(Event::Loading("https://a.b/next".into()));
    b.tab.events.push(Event::Loaded("https://a.b/next".into()));
    b.drain();
    assert_eq!(answer.try_recv().unwrap().unwrap(), "Loaded https://a.b/next");
}

#[test]
fn waits_need_something_to_wait_for_and_end() {
    let mut b = Browser::default();
    let now = Instant::now();
    let (reply, answer) = mpsc::channel();
    b.wait_tool(json!({"text": " ", "gone": true}), reply, now);
    assert!(answer.try_recv().unwrap().is_err() && b.waiting.is_none());

    let (reply, answer) = mpsc::channel();
    b.wait_tool(json!({"text": "Saved", "url": "/done", "timeout_secs": 900}), reply, now);
    assert!(b.next_poll() > Duration::from_millis(16));
    b.poll_waiting(now + Duration::from_secs(44));
    assert!(answer.try_recv().is_err());
    b.poll_waiting(now + Duration::from_secs(45));
    let said = answer.try_recv().unwrap().unwrap_err();
    assert!(said.contains("text \"Saved\" and an address containing /done"), "{said}");
    assert!(b.waiting.is_none());
}

/// A tab as the page in `from` would open it.
fn opened_by(from: &Tab, url: &str) -> Event {
    Event::NewWindow(Box::new(Tab { opener: Some(Rc::downgrade(&from.events)), url: url.into(), ..Tab::default() }))
}

#[test]
fn events_after_a_new_window_stay_with_their_own_tab() {
    let mut b = Browser::default();
    b.tab.url = "https://app.example/".into();
    b.tab.events.push(opened_by(&b.tab, "about:blank"));
    b.tab.events.push(Event::Title("App".into()));
    b.tab.events.push(Event::Loading("https://app.example/next".into()));
    b.drain();
    assert_eq!((b.tab.url.as_str(), b.tab.title.as_str(), b.tab.document), ("about:blank", "", 0));
    assert_eq!((b.tabs[0].url.as_str(), b.tabs[0].title.as_str()), ("https://app.example/next", "App"));
}

#[test]
fn a_window_that_closes_goes_back_to_its_opener() {
    let mut b = Browser::default();
    b.tab.url = "https://app.example/".into();
    // Only tabs that pages opened can be closed by their page.
    b.tab.events.push(Event::Closed);
    b.drain();
    assert_eq!(b.tab.url, "https://app.example/");

    b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
    b.drain();
    // A newer tab from elsewhere isn't where it goes back to.
    b.tabs.push(Tab { url: "https://other.example/".into(), ..Tab::default() });
    b.tab.events.push(Event::Closed);
    b.drain();
    assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://app.example/", 1));

    // One that closes in the background doesn't change what's showing.
    b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
    b.drain();
    b.switch_tab(1);
    assert_eq!(b.tab.url, "https://app.example/");
    b.tabs[1].events.push(Event::Closed);
    b.drain();
    assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://app.example/", 1));

    // It opens a window and closes itself at once.
    b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
    b.drain();
    b.tab.events.push(opened_by(&b.tab, "https://step2.example/"));
    b.tab.events.push(Event::Closed);
    b.drain();
    assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://step2.example/", 2));
}

#[test]
fn the_agent_hears_that_the_tab_changed() {
    let mut b = Browser::default();
    let call = |tool: &str| {
        let (reply, answer) = mpsc::channel();
        (Call { tool: tool.into(), args: json!({}), reply, cancelled: Arc::default() }, answer)
    };
    let (reply, active) = mpsc::channel();
    let (_job, result) = mpsc::channel();
    b.active_call = Some(ActiveCall { reply, result, cancelled: Arc::default(), deadline: Instant::now() + Duration::from_secs(55) });
    let (press, pressed) = call("browser_press");
    b.enqueue(vec![press]);
    b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
    b.drain();
    // The call behind it was meant for the other page.
    assert!(pressed.try_recv().unwrap().unwrap_err().starts_with("Not done"));
    // The one under way answers once the new tab has settled.
    assert!(active.try_recv().is_err() && b.settling.len() == 1);
    b.poll_settling(Instant::now() + EFFECT * 2);
    let said = b.active_call.as_ref().unwrap().result.try_recv().unwrap().unwrap();
    assert!(said.contains("opened a new tab") && said.contains("Now at https://login.example/"), "{said}");
    assert!(b.agent_tab.as_ref().unwrap().ptr_eq(&Rc::downgrade(&b.tab.events)));

    // With nothing under way, its next call finds out.
    b.active_call = None;
    b.tab.events.push(Event::Closed);
    b.drain();
    assert!(!b.agent_tab.as_ref().unwrap().ptr_eq(&Rc::downgrade(&b.tab.events)));
}

#[test]
fn a_slow_load_does_not_tick_at_display_rate() {
    let mut b = Browser::default();
    assert_eq!(b.next_poll(), Duration::MAX);
    b.tab.loading = true;
    if cfg!(target_os = "macos") {
        assert_eq!(b.next_poll(), LOAD_CHECK);
    }
}

#[test]
fn requests_from_the_page() {
    let mut tab = Tab::default();
    record_request(&mut tab, &json!({"ph": "start", "id": 1, "method": "POST", "url": "https://a.b/api", "type": "fetch"}));
    record_request(&mut tab, &json!({"ph": "res", "url": "https://a.b/app.js", "type": "script", "status": 200, "ms": 12.0, "bytes": 2048.0}));
    record_request(&mut tab, &json!({"ph": "res", "url": "data:image/png;base64,AA"}));
    assert_eq!(tab.network.len(), 2);
    assert!(!tab.network[0].done());
    record_request(&mut tab, &json!({"ph": "end", "id": 1, "status": 500, "mime": "application/json", "ms": 30.0}));
    let q = &tab.network[0];
    assert!(q.failed() && q.done());
    assert_eq!(q.line(), "#1 POST https://a.b/api → 500 [fetch] 30 ms");
    assert_eq!(tab.network[1].line(), "#2 GET https://a.b/app.js → 200 [script] 12 ms 2.0 KB");
}

#[test]
fn errors_are_kept_for_the_run_panel() {
    let mut tab = Tab::default();
    push_log(&mut tab, "log", "console", "hi".into());
    push_log(&mut tab, "error", "exception", "boom".into());
    push_log(&mut tab, "error", "exception", "boom".into());
    assert_eq!(tab.page_errors, vec!["boom".to_string()]);
    assert_eq!(tab.console.len(), 3);
}
