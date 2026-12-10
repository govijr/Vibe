//! The agent inbox: which conversations need you, and answering them.

use super::*;

/// History only ever lands in an agent pane nobody has started a chat in:
/// no turns, nothing loading or queued, and no draft typed into it.
fn history_reuses_pane(kind: &crate::chat::PaneKind, busy: bool, started: bool, draft: bool) -> bool {
    *kind == crate::chat::PaneKind::Agent && !busy && !started && !draft
}

fn blank_agent_pane(chat: &crate::chat::Gx) -> bool {
    let started = !chat.conv.turns.is_empty() || chat.restore_session.is_some() || chat.opening_chat;
    history_reuses_pane(&chat.pane_kind, chat.busy(), started, !chat.editor.text.trim().is_empty())
}

#[cfg(test)]
mod history_pane_tests {
    use super::*;

    #[test]
    fn history_only_reuses_an_empty_agent_pane() {
        use crate::chat::PaneKind;
        assert!(history_reuses_pane(&PaneKind::Agent, false, false, false));
        assert!(!history_reuses_pane(&PaneKind::Agent, true, false, false));
        assert!(!history_reuses_pane(&PaneKind::Agent, false, true, false));
        assert!(!history_reuses_pane(&PaneKind::Agent, false, false, true));
        assert!(!history_reuses_pane(&PaneKind::Terminal, false, false, false));
        assert!(!history_reuses_pane(&PaneKind::Browser, false, false, false));
        assert!(!history_reuses_pane(&PaneKind::File("src/main.rs".into()), false, false, false));
    }
}

impl Shell {
    /// Announce state changes once, never replaying restored inbox entries.
    pub(super) fn check_agent_alerts(&mut self, cx: &mut Context<Self>) {
        let entries = self.inbox_entries(cx);
        let mut current = HashMap::new();
        for entry in entries {
            let id = entry.id();
            let previous = self.agent_states.get(&id);
            let changed = previous.is_some_and(|old| inbox::key(old) != inbox::key(&entry.state));
            let actionable = matches!(entry.state, inbox::AgentState::NeedsInput | inbox::AgentState::NeedsAuth | inbox::AgentState::Failed(_) | inbox::AgentState::Stopped(_) | inbox::AgentState::Done);
            if changed && !matches!(entry.state, inbox::AgentState::Idle) && self.agent_alert.as_ref().is_some_and(|a| a.1 == id) {
                self.agent_alert = None;
                cx.notify();
            }
            if changed && actionable {
                self.alert_serial += 1;
                let serial = self.alert_serial;
                if load_state("agent_sounds").as_deref() != Some("off") {
                    play_agent_sound(&entry.state);
                }
                self.agent_alert = Some((serial, id, entry.state.clone(), entry.agent, entry.title));
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.agent_alert.as_ref().is_some_and(|a| a.0 == serial) {
                            this.agent_alert = None;
                            cx.notify();
                        }
                    });
                }).detach();
                cx.notify();
            }
            current.insert(id, entry.state);
        }
        self.agent_states = current;
    }

    pub(super) fn render_agent_alert(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, target, state, agent, title) = self.agent_alert.as_ref()?;
        let target = *target;
        let (icon, color) = inbox_icon(state);
        let label = match state {
            inbox::AgentState::NeedsInput => "Needs your approval",
            inbox::AgentState::NeedsAuth => "Sign in required",
            inbox::AgentState::Failed(_) => "Agent encountered an error",
            inbox::AgentState::Stopped(_) => "Agent stopped early",
            inbox::AgentState::Done => "Agent finished",
            _ => return None,
        };
        Some(div().id("agent-alert").absolute().top(px(52.)).right(px(18.))
            .w(px(310.)).p(px(12.)).rounded_lg().bg(rgb(0xffffff))
            .border_1().border_color(rgba(0x00000018)).shadow_lg().cursor_pointer()
            .flex().items_start().gap_2()
            .child(line_icon(icon, color))
            .child(div().min_w_0().flex_1().flex().flex_col().gap_1()
                .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(label))
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{} · {}", agent, title)))
                .child(div().text_size(px(10.)).text_color(rgb(MUTED)).child("Open agent inbox")))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.agent_alert = None;
                if this.inbox.is_none() { this.toggle_inbox(window, cx); }
                if let Some(inbox) = this.inbox.as_mut() { inbox.only = None; inbox.picked = Some(target); }
                cx.notify();
            })).into_any_element())
    }
    /// The conversations in this window that are working or want you, most
    /// urgent first. Idle ones (blank, or read and quiet) stay in Chats.
    pub(super) fn inbox_entries(&self, cx: &gpui::App) -> Vec<inbox::Entry> {
        let mut out: Vec<inbox::Entry> = self.views.iter().flat_map(|v| v.gx.read(cx).inbox_entries(&v.gx, v.id, cx)).collect();
        out.retain(|e| e.state.group() != inbox::Group::Idle);
        inbox::sort(&mut out);
        out
    }

    pub(super) fn attention_count(&self, cx: &gpui::App) -> usize {
        let one = |g: &Gx| g.agent_state().wants_you() as usize;
        self.views
            .iter()
            .map(|v| {
                let g = v.gx.read(cx);
                one(g) + g.split_chats.iter().filter(|(_, c)| c.read(cx).pane_kind == crate::chat::PaneKind::Agent).map(|(_, c)| one(c.read(cx))).sum::<usize>()
            })
            .sum()
    }

    pub(super) fn toggle_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inbox.is_some() {
            self.close_inbox(window, cx);
            return;
        }
        self.switcher = false;
        self.cycler = None;
        // History and inbox are views of the same sidebar.
        for v in &self.views {
            v.gx.update(cx, |g, cx| {
                g.sidebar = false;
                for (_, chat) in &g.split_chats {
                    chat.update(cx, |c, _| c.sidebar = false);
                }
                cx.notify();
            });
        }
        // Opens with the top row picked: what's waited on most.
        self.inbox = Some(Default::default());
        window.focus(&self.focus);
        cx.notify();
    }

    pub(super) fn close_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inbox = None;
        self.focus_conversation(window, cx);
        cx.notify();
    }

    /// Switch views without closing and reopening the shared sidebar.
    fn show_history_from_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inbox = None;
        if let Some(view) = self.view(self.focused) {
            let g = view.gx.read(cx);
            let target = g.split_chats.iter().find(|(id, _)| *id == g.chat_focus)
                .map_or_else(|| view.gx.clone(), |(_, chat)| chat.clone());
            target.update(cx, |g, cx| {
                if !g.sidebar {
                    g.toggle_sidebar();
                }
                let scroll = g.history_scroll();
                g.take_over_history(scroll);
                cx.notify();
            });
        }
        self.focus_conversation(window, cx);
        cx.notify();
    }

    /// Put the keyboard back in the conversation that had it, split off or not.
    pub(super) fn focus_conversation(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.view(self.focused) else { return };
        let g = v.gx.read(cx);
        let chat = g.split_chats.iter().find(|(id, _)| *id == g.chat_focus);
        let focus = chat.map_or(&g.focus, |(_, c)| &c.read(cx).focus).clone();
        window.focus(&focus);
    }

    /// Go to a conversation from the inbox.
    pub(super) fn inbox_open(&mut self, (view, chat): inbox::Id, window: &mut Window, cx: &mut Context<Self>) {
        if !sidebar_pinned(Sidebar::History) {
            self.inbox = None;
        }
        if self.view(view).is_none() {
            return;
        }
        self.show(view, window, cx);
        if let Some(v) = self.view(view) {
            v.gx.clone().update(cx, |g, cx| {
                g.show_chat(chat.unwrap_or(0), window, cx);
            });
        }
        cx.notify();
    }

    /// Focus an open conversation, or load history in the focused agent pane.
    pub(super) fn open_history_chat(&mut self, view: u64, split: Option<u64>, (agent, session, cwd): (&str, &str, &str), window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view(view) else { return };
        let source = split.and_then(|id| view.gx.read(cx).split_chats.iter().find(|(c, _)| *c == id))
            .map_or_else(|| view.gx.clone(), |(_, chat)| chat.clone());
        let origin = source.read(cx);
        let matches = |chat: &Gx| {
            chat.pane_kind == crate::chat::PaneKind::Agent
                && (chat.conv.session_id.as_deref() == Some(session) || chat.restore_session.as_deref() == Some(session))
                && chat.conv.agent.id() == agent
                && same_machine(chat.remote_host.as_ref(), origin.remote_host.as_ref())
        };
        let live = self.views.iter().find_map(|view| {
            let host = view.gx.read(cx);
            if matches(host) {
                return Some((view.id, None));
            }
            host.split_chats.iter().find(|(_, chat)| matches(chat.read(cx))).map(|(id, _)| (view.id, Some(*id)))
        });
        if let Some(target) = live {
            self.inbox_open(target, window, cx);
        } else {
            let title = origin.titles.get(session).cloned()
                .or_else(|| origin.history_rows(cx).into_iter().find(|row| row.id == session).map(|row| row.title));
            // An empty agent pane on screen takes it, the one picked from first;
            // a pane with a chat in it is never touched.
            let host = view.gx.read(cx);
            let mut leaves = Vec::new();
            host.chat_tree.leaves(&mut leaves);
            let pane = |id: u64| if id == 0 { Some(view.gx.clone()) } else { host.split_chats.iter().find(|(c, _)| *c == id).map(|(_, chat)| chat.clone()) };
            let from = split.unwrap_or(0);
            let empty = leaves.iter().copied()
                .filter(|id| *id != crate::chat::EMPTY_CHAT)
                .filter_map(|id| pane(id).map(|chat| (id, chat)))
                .filter(|(_, chat)| blank_agent_pane(chat.read(cx)) && same_machine(chat.read(cx).remote_host.as_ref(), origin.remote_host.as_ref()))
                .min_by_key(|(id, _)| *id != from);
            if let Some((id, target)) = empty {
                view.gx.update(cx, |host, cx| host.show_chat(id, window, cx));
                target.update(cx, |chat, cx| {
                    chat.open_chat(agent, session.into(), cwd.into(), title);
                    cx.notify();
                });
            } else {
                view.gx.update(cx, |host, cx| {
                    if let Some(id) = split { host.chat_focus = id; }
                    host.open_history_in_new_pane(agent, session, cwd, title, window, cx);
                });
            }
        }
    }

    pub(super) fn inbox_answer(&mut self, gx: &Entity<Gx>, turn: usize, item: usize, option: String, cx: &mut Context<Self>) {
        gx.update(cx, |g, cx| {
            g.answer_permission(turn, item, option);
            cx.notify();
        });
        cx.notify();
    }

    /// The conversations the open tab lists.
    pub(super) fn inbox_listed(&self, cx: &gpui::App) -> Vec<inbox::Entry> {
        let only = self.inbox.as_ref().and_then(|i| i.only);
        let mut entries = self.inbox_entries(cx);
        entries.retain(|e| only.is_none_or(|g| e.state.group() == g));
        entries
    }

    pub(super) fn inbox_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Only plain keys: ⌘D isn't "deny".
        let m = ev.keystroke.modifiers;
        if m.platform || m.control || m.alt || m.function {
            return;
        }
        let entries = self.inbox_listed(cx);
        let ids: Vec<_> = entries.iter().map(inbox::Entry::id).collect();
        let Some(inbox) = self.inbox.as_mut() else { return };
        // Keys act on the row that was highlighted, never on one that just took its place.
        let shown = inbox.picked;
        let at = inbox.settle(&ids);
        let picked = at.filter(|_| inbox.picked == shown).map(|i| &entries[i]);
        // Once a row is dealt with, the one below it is next.
        let next = at.and_then(|i| ids.get(i + 1).or(i.checked_sub(1).and_then(|i| ids.get(i)))).copied();
        match ev.keystroke.key.as_str() {
            "escape" => return self.close_inbox(window, cx),
            key @ ("up" | "k" | "down" | "j") => {
                let Some(i) = at else { return };
                let to = if matches!(key, "up" | "k") { i.saturating_sub(1) } else { (i + 1).min(ids.len() - 1) };
                inbox.picked = Some(ids[to]);
                // The list's children are its rows and the header above each section.
                let headers = entries[..=to].chunk_by(|a, b| a.state.group() == b.state.group()).count();
                inbox.scroll.scroll_to_item(if to == 0 { 0 } else { to + headers });
            }
            key @ ("tab" | "left" | "right") => {
                inbox.step_tab(key == "left" || m.shift);
                inbox.scroll.scroll_to_item(0);
            }
            "enter" => {
                if let Some(id) = picked.map(inbox::Entry::id) {
                    return self.inbox_open(id, window, cx);
                }
            }
            // Allow / deny the picked one's question with its first option of that kind.
            key @ ("a" | "d") => {
                if let Some((e, ask)) = picked.and_then(|e| e.ask.as_ref().map(|a| (e, a))) {
                    let allow = key == "a";
                    if let Some((option, _, _)) = ask.options.iter().find(|o| o.2 == allow) {
                        inbox.picked = next;
                        let (gx, turn, item, option) = (e.gx.clone(), ask.turn, ask.item, option.clone());
                        self.inbox_answer(&gx, turn, item, option, cx);
                    }
                }
            }
            // Mark read: a finished one goes idle and leaves the inbox.
            "x" => {
                if let Some(e) = picked.filter(|e| e.state.group() == inbox::Group::Finished) {
                    inbox.picked = next;
                    let gx = e.gx.clone();
                    self.inbox_mark_read([gx], cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn inbox_mark_read(&mut self, read: impl IntoIterator<Item = Entity<Gx>>, cx: &mut Context<Self>) {
        for gx in read {
            gx.update(cx, |g, cx| {
                g.unread = false;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn render_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = self.inbox_entries(cx);
        let entries = self.inbox_listed(cx);
        let ids: Vec<_> = entries.iter().map(inbox::Entry::id).collect();
        let Some(inbox) = self.inbox.as_mut() else { return div().into_any_element() };
        let picked = inbox.settle(&ids);
        let (only, scroll) = (inbox.only, inbox.scroll.clone());
        let docked = sidebar_pinned(Sidebar::History);

        // The top bar's left buttons again, in the same spot, so they stay
        // put while this is open; the inbox button closes it.
        let tools = self.view(self.focused).map(|v| v.gx.clone()).map(|gx| gx.update(cx, |g, cx| g.render_chat_tools(false, true, false, cx)));
        let header = div().relative().flex_none().h(gpx(crate::ui::LIGHTS_Y * 2.)).children(tools);

        let finished: Vec<_> = all.iter().filter(|e| e.state.group() == inbox::Group::Finished).map(|e| e.gx.clone()).collect();
        let title = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .h(px(36.))
            .px_4()
            .child(div().id("inbox-show-chats").text_size(px(13.)).text_color(rgb(MUTED)).cursor_pointer().child("Chats")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_history_from_inbox(window, cx);
                })))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("Inbox"))
            .when(self.attention > 0, |d| {
                d.child(
                    div()
                        .min_w(px(18.))
                        .h(px(18.))
                        .px_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(rgb(HOVER_BG))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(BODY))
                        .child(self.attention.to_string()),
                )
            })
            .child(div().flex_1())
            .when(!finished.is_empty(), |d| {
                d.child(
                    small_button("inbox-read-all".into(), "Mark all read", MUTED)
                        .on_click(cx.listener(move |this, _, _, cx| this.inbox_mark_read(finished.clone(), cx))),
                )
            })
            .child(crate::ui::pin_button("inbox-pin", docked).on_click(cx.listener(|this, _, window, cx| {
                set_sidebar_pinned(Sidebar::History, !sidebar_pinned(Sidebar::History));
                // Pinned, it leaves the keyboard to the conversation.
                if sidebar_pinned(Sidebar::History) {
                    this.focus_conversation(window, cx);
                }
                cx.notify();
            })));

        let tabs = div().flex_none().flex().gap_1p5().px_4().pt_1().pb_3().border_b_1().border_color(rgba(0x0000000d)).children(
            inbox::TABS.into_iter().enumerate().map(|(n, tab)| {
                let on = tab == only;
                div()
                    .id(ElementId::NamedInteger("inbox-tab".into(), n as u64))
                    .px_2()
                    .py(px(3.))
                    .rounded_md()
                    .border_1()
                    .border_color(rgba(if on { 0x00000014 } else { 0x0000000d }))
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(tab.map_or("All", inbox::Group::label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(inbox) = this.inbox.as_mut() {
                            inbox.only = tab;
                            inbox.scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }))
            }),
        );

        let mut list = div().id("inbox-list").flex_1().min_h_0().flex().flex_col().pb_2().overflow_y_scroll().track_scroll(&scroll);
        let mut group = None;
        for (i, e) in entries.iter().enumerate() {
            let g = e.state.group();
            if group != Some(g) {
                group = Some(g);
                list = list.child(inbox_section(g, entries.iter().filter(|x| x.state.group() == g).count()));
            }
            list = list.child(self.render_inbox_row(picked == Some(i), e, cx));
        }
        if entries.is_empty() {
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .pb(px(60.))
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(line_icon("icons/inbox.svg", FAINT).size(px(26.)))
                    .child(only.map_or("No agents working or waiting", inbox::Group::empty)),
            );
        }

        // Only the keys that do something for the picked row.
        let on = picked.map(|i| &entries[i]);
        let mut keys = vec![("↑↓", "Move")];
        if let Some(e) = on {
            keys.push(("↵", "Open"));
            if let Some(ask) = &e.ask {
                keys.extend(ask.options.iter().any(|o| o.2).then_some(("A", "Allow")));
                keys.extend(ask.options.iter().any(|o| !o.2).then_some(("D", "Deny")));
            }
            if e.state.group() == inbox::Group::Finished {
                keys.push(("X", "Mark read"));
            }
        }
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_4()
            .border_t_1()
            .border_color(rgba(0x0000000d))
            .text_size(px(11.))
            .text_color(rgb(MUTED))
            .whitespace_nowrap()
            .children(keys.into_iter().map(|(key, does)| {
                let cap = div()
                    .min_w(px(17.))
                    .h(px(17.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgba(0x00000014))
                    .text_size(px(10.))
                    .text_color(rgb(BODY))
                    .child(key);
                div().flex().items_center().gap_1p5().child(cap).child(does)
            }));

        // The whole window's height on its left edge, over every pane and
        // dock, like the chat history.
        let vp = window.viewport_size();
        let panel = div()
            .id("inbox")
            .absolute()
            .left_0()
            .top_0()
            .h(vp.height)
            .w(px(sidebar_width(Sidebar::History)).min(vp.width))
            .flex()
            .flex_col()
            .bg(rgb(0xfcfcfd))
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .when(!docked, |d| d.shadow_lg())
            .font_family(".SystemUIFont")
            .text_size(px(13.))
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.inbox_key(ev, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::ToggleInbox, window, cx| this.close_inbox(window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::ToggleHistory, window, cx| {
                this.show_history_from_inbox(window, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if !sidebar_pinned(Sidebar::History) {
                    this.inbox = None;
                }
                // Unless the click puts the keyboard somewhere itself.
                cx.defer_in(window, |this, window, cx| {
                    if (this.inbox.is_none() || sidebar_pinned(Sidebar::History)) && this.focus.is_focused(window) {
                        this.focus_conversation(window, cx);
                    }
                });
                cx.notify();
            }))
            .child(header)
            .child(title)
            .child(tabs)
            .child(list)
            .child(footer);
        // Over anything a pane draws above itself.
        gpui::deferred(panel).with_priority(2).into_any_element()
    }

    pub(super) fn render_inbox_row(&self, picked: bool, e: &inbox::Entry, cx: &mut Context<Self>) -> AnyElement {
        let id = e.id();
        let name = format!("inbox-{}-{}", id.0, id.1.unwrap_or(0));
        let (icon, color) = inbox_icon(&e.state);
        let idle = e.state.group() == inbox::Group::Idle;
        let failed = matches!(e.state, inbox::AgentState::Failed(_));
        let when = e.since.map(inbox::ago).unwrap_or_default();
        let one_line = |d: gpui::Div| d.min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis();
        let top = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                one_line(div().flex_1())
                    .font_weight(if idle { FontWeight::NORMAL } else { FontWeight::MEDIUM })
                    .text_color(rgb(if idle { BODY } else { INK }))
                    .child(e.title.clone()),
            )
            .child(one_line(div().flex_none().max_w(px(96.))).text_size(px(11.)).text_color(rgb(MUTED)).child(e.agent.clone()))
            .when(!when.is_empty(), |d| {
                d.child(div().flex_none().min_w(px(22.)).text_right().text_size(px(11.)).text_color(rgb(MUTED)).child(when))
            });
        let bottom = div()
            .flex()
            .gap_2()
            .text_size(px(12.))
            .when(!e.place.is_empty(), |d| d.child(one_line(div().flex_none().max_w(px(120.))).text_color(rgb(MUTED)).child(e.place.clone())))
            .child(
                one_line(div().flex_1())
                    .text_color(rgb(if failed { DANGER } else if idle { MUTED } else { BODY }))
                    .child(e.summary.clone()),
            );
        let mut body = div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(top).child(bottom);
        if let Some(ask) = &e.ask {
            // The first way to say yes stands out; the rest are outlined.
            let main = ask.options.iter().position(|o| o.2);
            let mut buttons = div().flex().flex_wrap().gap_1p5().pt_1p5();
            for (n, (option, label, _)) in ask.options.iter().enumerate() {
                let (gx, turn, item, option) = (e.gx.clone(), ask.turn, ask.item, option.clone());
                let button = div()
                    .id(ElementId::Name(format!("{name}-ask-{n}").into()))
                    .max_w_full()
                    .px_2()
                    .py(px(3.))
                    .rounded_md()
                    .border_1()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .child(label.clone());
                let button = if main == Some(n) {
                    button.bg(rgb(INK)).border_color(rgb(INK)).text_color(rgb(0xffffff)).hover(|s| s.opacity(0.85))
                } else {
                    button.border_color(rgba(0x0000001a)).text_color(rgb(BODY)).hover(|s| s.bg(rgba(0x0000000a)).text_color(rgb(INK)))
                };
                buttons = buttons.child(button.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.inbox_answer(&gx, turn, item, option.clone(), cx);
                })));
            }
            body = body.child(buttons);
        }
        div()
            .id(ElementId::Name(name.into()))
            .flex_none()
            .flex()
            .items_start()
            .gap_2p5()
            .mx_2()
            .mt(px(2.))
            .px_2()
            .py_2()
            .rounded_lg()
            .line_height(px(17.))
            .when(picked, |d| d.bg(rgb(HOVER_BG)))
            .when(!picked, |d| d.hover(|s| s.bg(rgba(0x00000008))))
            .cursor_pointer()
            .child(div().flex_none().h(px(17.)).flex().items_center().child(line_icon(icon, color)))
            .child(body)
            .on_click(cx.listener(move |this, _, window, cx| this.inbox_open(id, window, cx)))
            .into_any_element()
    }
}

/// Use the operating system's short notification sounds without an audio engine.
fn play_agent_sound(state: &inbox::AgentState) {
    #[cfg(target_os = "macos")]
    {
        let name = match state {
            inbox::AgentState::Done => "Glass",
            inbox::AgentState::NeedsInput | inbox::AgentState::NeedsAuth => "Ping",
            _ => "Basso",
        };
        let path = format!("/System/Library/Sounds/{name}.aiff");
        std::thread::spawn(move || { let _ = std::process::Command::new("/usr/bin/afplay").args(["-v", "0.35", &path]).status(); });
    }
    #[cfg(target_os = "linux")]
    {
        let name = if matches!(state, inbox::AgentState::Done) { "complete" } else { "dialog-warning" };
        std::thread::spawn(move || { let _ = std::process::Command::new("canberra-gtk-play").args(["-i", name]).status(); });
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = state;
}
