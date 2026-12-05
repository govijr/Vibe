//! The conversation history: every agent's chats, grouped by project, with
//! filters for the agent and the folder.

use std::{
    cell::{Cell, RefCell},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    rc::Rc,
};

use super::{history::History, *};

/// Chats a project shows before "Show more".
const SHOWN: usize = 5;
/// How tall each kind of line is, in points.
const PROJECT_H: f32 = 32.;
const CHAT_H: f32 = 44.;
const MORE_H: f32 = 28.;

#[derive(Debug, PartialEq)]
enum Line {
    Project { path: String, open: bool },
    Chat(SessionRow),
    More { path: String, expanded: bool },
}

/// What the history shows, kept until something it's made from changes.
struct Model {
    key: u64,
    lines: Vec<Line>,
    /// Every agent's name, by id.
    names: HashMap<String, String>,
    /// The agents and projects there are to filter by.
    agents: Vec<(String, String)>,
    projects: Vec<String>,
}

/// A pane's history list.
pub(crate) struct HistoryList {
    model: RefCell<Option<Rc<Model>>>,
    scroll: ListState,
    /// The history came over from another pane: it's already on screen, so
    /// it doesn't slide in again.
    moved: bool,
    /// Where it was scrolled to there, until this pane draws it.
    carried: Cell<Option<ListOffset>>,
}

impl Default for HistoryList {
    fn default() -> Self {
        // Lines just out of sight are ready before they scroll in.
        Self {
            model: Default::default(),
            scroll: ListState::new(0, ListAlignment::Top, gpui::px(300.)),
            moved: false,
            carried: Default::default(),
        }
    }
}

/// The project a conversation's folder belongs to: a git worktree counts as
/// the repository it was made from.
fn project_of(cwd: &str) -> String {
    thread_local!(static KNOWN: RefCell<HashMap<String, String>> = Default::default());
    KNOWN.with(|known| {
        known.borrow_mut().entry(cwd.to_string()).or_insert_with(|| find_project(cwd)).clone()
    })
}

fn find_project(cwd: &str) -> String {
    // A linked worktree's `.git` is a file pointing into the main one.
    let linked = std::fs::read_to_string(Path::new(cwd).join(".git")).ok().and_then(|text| {
        let dir = text.strip_prefix("gitdir:")?.trim().replace('\\', "/");
        dir.split_once("/.git/worktrees/").map(|(repo, _)| repo.to_string())
    });
    // Claude Code's worktrees stay with their project once removed.
    linked.unwrap_or_else(|| cwd.split("/.claude/worktrees/").next().unwrap_or(cwd).to_string())
}

fn project_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("No folder")
}

/// The list's lines for `rows` (newest first): projects in the order of
/// their latest chat. `selected` stays in sight past "Show more".
fn lines(
    rows: Vec<(String, SessionRow)>,
    collapsed: &HashSet<String>,
    expanded: &HashSet<String>,
    selected: Option<&str>,
) -> Vec<Line> {
    let mut projects: Vec<(String, Vec<SessionRow>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (path, row) in rows {
        let i = *at.entry(path.clone()).or_insert_with(|| {
            projects.push((path, Vec::new()));
            projects.len() - 1
        });
        projects[i].1.push(row);
    }
    let mut out = Vec::new();
    for (path, chats) in projects {
        let open = !collapsed.contains(&path);
        out.push(Line::Project { path: path.clone(), open });
        if !open {
            continue;
        }
        let all = expanded.contains(&path);
        let more = chats.len() > SHOWN;
        out.extend(
            chats
                .into_iter()
                .enumerate()
                .filter(|(i, row)| all || *i < SHOWN || Some(row.id.as_str()) == selected)
                .map(|(_, row)| Line::Chat(row)),
        );
        if more {
            out.push(Line::More { path, expanded: all });
        }
    }
    out
}

/// Change how the history is filtered or folded, and keep it.
fn change_view(cx: &mut Context<Gx>, change: impl FnOnce(&mut history::SidebarView)) {
    let history = cx.global_mut::<History>();
    change(&mut history.view);
    history.save();
    cx.notify();
}

fn line(height: f32) -> gpui::Div {
    div().w_full().h(px(height)).flex().items_center().gap_2().px_2().rounded_lg()
}

fn one_line() -> gpui::Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
}

impl Gx {
    /// Where the history is scrolled to, to take to another pane.
    pub(crate) fn history_scroll(&self) -> ListOffset {
        self.history_list.carried.get().unwrap_or_else(|| self.history_list.scroll.logical_scroll_top())
    }

    /// Show the history that was open in another pane, as it was there.
    pub(crate) fn take_over_history(&mut self, scroll: ListOffset) {
        self.sidebar = true;
        self.history_menu = false;
        self.history_list.moved = true;
        self.history_list.carried.set(Some(scroll));
    }

    /// The history was just opened here, so it slides in.
    pub(crate) fn slide_history_in(&mut self) {
        self.history_list.moved = false;
    }

    fn agent_name(&self, id: &str, names: &HashMap<String, String>) -> String {
        names.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    fn history_model(&self, cx: &App) -> Rc<Model> {
        let history = cx.global::<History>();
        let remote = self.remote_host.is_some();
        let mut hasher = DefaultHasher::new();
        (history.revision, remote, &self.workspace, &self.hidden, &self.conv.session_id).hash(&mut hasher);
        for s in &self.sessions {
            (&s.id, &s.title, &s.cwd, &s.updated).hash(&mut hasher);
        }
        let key = hasher.finish();
        if let Some(model) = self.history_list.model.borrow().as_ref().filter(|model| model.key == key) {
            return model.clone();
        }

        let names: HashMap<String, String> = Agent::all().into_iter().map(|a| (a.id().to_string(), a.label().to_string())).collect();
        let view = &history.view;
        let only_folder = if remote { None } else { view.folder.as_ref() };
        let mut agents: Vec<(String, String)> = Vec::new();
        let mut projects: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        for row in self.history_rows(cx) {
            if remote && !row.cwd.is_empty() && Path::new(&row.cwd) != self.workspace {
                continue;
            }
            let project = project_of(&row.cwd);
            if !agents.iter().any(|(id, _)| *id == row.agent) {
                agents.push((row.agent.clone(), self.agent_name(&row.agent, &names)));
            }
            if !project.is_empty() && !projects.contains(&project) {
                projects.push(project.clone());
            }
            if view.agent.as_ref().is_none_or(|agent| *agent == row.agent)
                && only_folder.is_none_or(|folder| *folder == project)
            {
                rows.push((project, row));
            }
        }
        agents.sort_by(|a, b| a.1.cmp(&b.1));
        let lines = lines(rows, &view.collapsed, &view.expanded, self.conv.session_id.as_deref());

        // The list measures its lines again, from where it was scrolled to.
        let scroll = &self.history_list.scroll;
        let top = scroll.logical_scroll_top();
        scroll.reset(lines.len());
        scroll.scroll_to(top);
        let model = Rc::new(Model { key, lines, names, agents, projects });
        *self.history_list.model.borrow_mut() = Some(model.clone());
        model
    }

    fn render_chat_line(&self, s: &SessionRow, agent: String, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.conv.session_id.as_deref() == Some(s.id.as_str()) && self.conv.agent.id() == s.agent;
        let when = s.updated.as_deref().map(relative_time).unwrap_or_default();
        let when = when.trim_end_matches(" ago").replace("just now", "now");
        let group: SharedString = format!("session-{}-{}", s.agent, s.id).into();
        let confirming = self.confirm_delete.as_deref() == Some(s.id.as_str());
        let small = |id: &'static str, label: &str, color: u32| {
            div()
                .id(id)
                .px_1p5()
                .rounded_sm()
                .text_size(px(11.))
                .text_color(rgb(color))
                .hover(|d| d.text_color(rgb(INK)).bg(rgba(0x0000000a)))
                .cursor_pointer()
                .child(label.to_string())
        };
        let (rename_id, delete_id, delete_agent) = (s.id.clone(), s.id.clone(), s.agent.clone());
        // Take the time's place while the pointer is on the line.
        let tools = div()
            .flex()
            .flex_none()
            .gap_0p5()
            .when(!confirming, |d| d.invisible().w(gpui::px(0.)).overflow_hidden().group_hover(group.clone(), |s| s.visible().w_auto()))
            .child(small("rename", "Rename", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.start_rename(rename_id.clone(), cx);
                cx.notify();
            })))
            .child(
                small("delete", if confirming { "Delete?" } else { "Delete" }, if confirming { DANGER } else { MUTED }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.confirm_delete.as_deref() == Some(delete_id.as_str()) {
                            this.delete_session(&delete_agent, delete_id.clone(), cx);
                        } else {
                            this.confirm_delete = Some(delete_id.clone());
                        }
                        cx.notify();
                    }),
                ),
            );
        let (agent_id, id, cwd) = (s.agent.clone(), s.id.clone(), s.cwd.clone());
        // The title and its time, with the agent's name under them.
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(one_line().flex_1().text_size(px(13.)).text_color(rgb(INK)).child(s.title.clone()))
            .when(!confirming, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(rgb(0xa5a5aa))
                        .group_hover(group.clone(), |s| s.invisible().w(gpui::px(0.)).overflow_hidden())
                        .child(when),
                )
            })
            .child(tools);
        div()
            .id(group.clone())
            .group(group)
            .w_full()
            .h(px(CHAT_H))
            .flex()
            .flex_col()
            .justify_center()
            .pl(px(30.))
            .pr_2()
            .rounded_lg()
            .when(selected, |d| d.bg(rgb(HOVER_BG)))
            .hover(|d| d.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(title)
            .child(one_line().text_size(px(11.)).text_color(rgb(0xa5a5aa)).child(agent))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_delete = None;
                this.dismiss_sidebar();
                let split = (this.chat_focus != 0).then_some(this.chat_focus);
                cx.emit(shell::ShellEvent::OpenHistoryChat { agent: agent_id.clone(), session: id.clone(), cwd: cwd.clone(), split });
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_history_line(&self, item: &Line, names: &HashMap<String, String>, cx: &mut Context<Self>) -> AnyElement {
        match item {
            Line::Chat(row) => self.render_chat_line(row, self.agent_name(&row.agent, names), cx),
            Line::Project { path, open } => {
                let path = path.clone();
                line(PROJECT_H)
                    .id(SharedString::from(format!("project-{path}")))
                    .hover(|d| d.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(line_icon("icons/files.svg", MUTED))
                    .child(one_line().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(BODY)).child(project_name(&path).to_string()))
                    .when(!*open, |d| d.child(line_icon("icons/chevron.svg", FAINT).size(px(10.))))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        change_view(cx, |view| {
                            if !view.collapsed.remove(&path) {
                                view.collapsed.insert(path.clone());
                            }
                        });
                    }))
                    .into_any_element()
            }
            Line::More { path, expanded } => {
                let path = path.clone();
                line(MORE_H)
                    .id(SharedString::from(format!("more-{path}")))
                    .pl(px(30.))
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .hover(|d| d.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(if *expanded { "Show less" } else { "Show more" })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        change_view(cx, |view| {
                            if !view.expanded.remove(&path) {
                                view.expanded.insert(path.clone());
                            }
                        });
                    }))
                    .into_any_element()
            }
        }
    }

    /// The filter menu: one agent or all, one project or all.
    fn render_history_filters(
        &self,
        agents: &[(String, String)],
        projects: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = &cx.global::<History>().view;
        let (agent, folder) = (view.agent.clone(), view.folder.clone());
        let heading = |label: &'static str| div().px_2().pt_1p5().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(label);
        let row = |id: String, label: String, on: bool| {
            menu_row(ElementId::Name(id.into()), on)
                .flex()
                .justify_between()
                .gap_3()
                .child(one_line().child(label))
                .child(div().flex_none().text_color(rgb(ACCENT)).child(if on { "✓" } else { "" }))
        };
        let mut list = div().id("history-filter-list").flex().flex_col().gap_0p5().max_h(px(360.)).overflow_y_scroll().child(heading("Agent"));
        let choices = std::iter::once((None, "All agents".to_string()))
            .chain(agents.iter().map(|(id, name)| (Some(id.clone()), name.clone())));
        for (id, name) in choices {
            let on = agent == id;
            list = list.child(row(format!("filter-agent-{}", id.as_deref().unwrap_or_default()), name, on).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.history_menu = false;
                    change_view(cx, |view| view.agent = id.clone());
                },
            )));
        }
        // A remote machine's history is only ever its open folder's.
        if self.remote_host.is_none() {
            list = list.child(heading("Folder"));
            let here = project_of(&self.workspace.to_string_lossy());
            let choices = [(None, "All folders".to_string()), (Some(here.clone()), format!("This folder ({})", project_name(&here)))]
                .into_iter()
                .chain(projects.iter().filter(|path| **path != here).map(|path| (Some(path.clone()), project_name(path).to_string())));
            for (path, name) in choices {
                let on = folder == path;
                list = list.child(row(format!("filter-folder-{}", path.as_deref().unwrap_or_default()), name, on).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.history_menu = false;
                        change_view(cx, |view| view.folder = path.clone());
                    },
                )));
            }
        }
        // Behind the menu, so a click anywhere else in the history closes it.
        div()
            .id("history-filter-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.history_menu = false;
                cx.notify();
            }))
            .child(
                menu_panel()
                    .id("history-filters")
                    .occlude()
                    .absolute()
                    .top(gpui::px(LIGHTS_Y * 2. + 38. * self.zoom))
                    .right(px(10.))
                    .w(px(240.))
                    .child(list),
            )
            .into_any_element()
    }

    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.remote_host.is_none() && cx.global::<History>().due() {
            let (agent, cwd) = (self.conv.agent.id().to_string(), self.workspace.clone());
            cx.defer(move |cx| history::ask_other_agents(agent, cwd, cx));
        }
        let model = self.history_model(cx);
        if let Some(top) = self.history_list.carried.take() {
            self.history_list.scroll.scroll_to(top);
        }
        let view = &cx.global::<History>().view;
        let only_agent = view.agent.clone();
        let only_folder = if self.remote_host.is_some() { None } else { view.folder.clone() };
        let filtered = only_agent.is_some() || only_folder.is_some();

        // What's being filtered to, each cleared by clicking it.
        let chip = |id: &'static str, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .bg(rgb(HOVER_BG))
                .text_size(px(11.))
                .text_color(rgb(BODY))
                .cursor_pointer()
                .child(one_line().child(label))
                .child(div().flex_none().text_color(rgb(MUTED)).child("×"))
        };
        let bar = div()
            .flex_none()
            .h(px(30.))
            .mb_1()
            .px_4()
            .flex()
            .items_center()
            .gap_1p5()
            .child(div().flex_none().text_size(px(12.)).text_color(rgb(MUTED)).child("Chats"))
            .child(div().flex_1())
            .when_some(only_agent.as_ref(), |d, agent| {
                d.child(chip("clear-agent", self.agent_name(agent, &model.names)).on_click(cx.listener(|_, _, _, cx| {
                    change_view(cx, |view| view.agent = None);
                })))
            })
            .when_some(only_folder.as_ref(), |d, folder| {
                d.child(chip("clear-folder", project_name(folder).to_string()).on_click(cx.listener(|_, _, _, cx| {
                    change_view(cx, |view| view.folder = None);
                })))
            })
            .child(
                div()
                    .id("history-filter")
                    .flex_none()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(line_icon("icons/filter.svg", if filtered { INK } else { MUTED }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.history_menu = !this.history_menu;
                        this.confirm_delete = None;
                        cx.notify();
                    })),
            );
        let list = if model.lines.is_empty() {
            let message = if filtered {
                "No conversations match these filters"
            } else if self.sessions_loading || matches!(self.conv.status, Status::Starting) {
                "Loading…"
            } else {
                "No conversations yet"
            };
            div().px_4().py_2().text_size(px(12.5)).text_color(rgb(FAINT)).child(message).into_any_element()
        } else {
            let shown = model.clone();
            gpui::list(
                self.history_list.scroll.clone(),
                cx.processor(move |this: &mut Gx, i: usize, _, cx| match shown.lines.get(i) {
                    Some(item) => this.render_history_line(item, &shown.names, cx),
                    None => div().into_any_element(),
                }),
            )
            .px_2()
            .flex_1()
            .min_h_0()
            .into_any_element()
        };

        // The header repeats the top bar's left buttons in the same spot, so
        // they stay put while the list is open; the clock closes it. Beside
        // a pinned inbox they sit where that leaves room.
        let docked = self.history_docked();
        let header = div()
            .relative()
            .flex_none()
            .h(gpui::px(LIGHTS_Y * 2.))
            .mb_2()
            // Beside a pinned inbox, whose header has them already, it
            // doesn't repeat them.
            .when(self.dock_left < 1., |d| d.child(self.render_chat_tools(true, true, false, cx)))
            .child(
                div()
                    .absolute()
                    .right(px(10.))
                    .top(gpui::px(LIGHTS_Y - 12. * self.zoom))
                    .child(pin_button("history-pin", docked).on_click(cx.listener(|_, _, _, cx| {
                        let pin = !sidebar_pinned(Sidebar::History);
                        set_sidebar_pinned(Sidebar::History, pin);
                        cx.emit(shell::ShellEvent::PinsChanged);
                        cx.notify();
                    }))),
            );

        // The whole window's height on its left edge, over every pane and
        // dock, wherever this chat pane sits in the window. Pinned, it sits
        // in the room the shell keeps for it beside the panes.
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let panel = div()
            .id("sidebar")
            .absolute()
            .left(gpui::px(self.dock_left - x))
            .top(gpui::px(-y))
            .h(gpui::px(self.window_size.1))
            .w(px(sidebar_width(Sidebar::History)))
            .flex()
            .flex_col()
            .pb_4()
            .bg(rgb(0xfcfcfd))
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .when(!docked, |d| d.shadow_lg())
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.history_menu = false;
                this.dismiss_sidebar();
                cx.notify();
            }))
            .child(header)
            .child(bar)
            .child(list)
            .when(self.history_menu, |d| d.child(self.render_history_filters(&model.agents, &model.projects, cx)));
        let panel = if self.history_list.moved {
            panel.into_any_element()
        } else {
            panel
                .with_animation("sidebar-in", Animation::new(Duration::from_millis(SWING_MS)), |el, t| {
                    el.opacity((t * 2.2).min(1.)).ml(px(-28. * (1. - theme::swing(t))))
                })
                .into_any_element()
        };
        gpui::deferred(panel).with_priority(2).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> SessionRow {
        SessionRow { agent: "fx".into(), id: id.into(), title: id.into(), cwd: String::new(), updated: None }
    }

    #[test]
    fn chats_group_by_project_with_the_open_one_in_sight() {
        let mut rows: Vec<_> = (0..7).map(|i| ("/a".to_string(), row(&i.to_string()))).collect();
        rows.insert(1, ("/b".into(), row("b")));
        let none = HashSet::new();
        let out = lines(rows.clone(), &none, &none, Some("6"));
        let seen: Vec<_> = out
            .iter()
            .map(|line| match line {
                Line::Project { path, .. } => path.clone(),
                Line::Chat(row) => row.id.clone(),
                Line::More { .. } => "more".into(),
            })
            .collect();
        assert_eq!(seen, ["/a", "0", "1", "2", "3", "4", "6", "more", "/b", "b"]);
        let collapsed = HashSet::from(["/a".to_string()]);
        assert_eq!(lines(rows, &collapsed, &none, None).len(), 3);
    }

    #[test]
    fn removed_claude_worktrees_stay_with_their_project() {
        assert_eq!(find_project("/gone/app/.claude/worktrees/task"), "/gone/app");
        assert_eq!(find_project("/gone/app"), "/gone/app");
    }
}
