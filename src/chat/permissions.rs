//! The conversation's access level (see `crate::access`): answering the
//! agent's permission requests it allows, and the picker beside the mode
//! picker that sets it for this conversation or the project.

use super::*;
use crate::access::{self, Access};

impl Gx {
    /// Where the project default is kept: a task's worktree shares its
    /// project's, and a remote folder is named with its host, user and port,
    /// so `dev@box` and `root@box` don't share a level.
    fn access_project(&self) -> String {
        match &self.remote_host {
            Some(host) => format!("{}:{}", host.target(), self.workspace.display()),
            None => crate::shell::project_of(&self.workspace).to_string_lossy().into_owned(),
        }
    }

    /// A conversation started or reopened: use what it was set to, or else
    /// its project's default.
    pub(crate) fn adopt_access(&mut self) {
        let saved = self.conv.session_id.as_deref().and_then(access::for_session);
        self.conv.access = saved.unwrap_or_else(|| access::for_project(&self.access_project()));
    }

    pub(crate) fn set_access(&mut self, level: Access) {
        self.conv.access = level;
        if let Some(id) = &self.conv.session_id {
            access::set_session(id, level);
        }
        self.show_flash(format!("{} for this conversation", level.label()));
    }

    pub(crate) fn project_access(&self) -> Access {
        access::for_project(&self.access_project())
    }

    /// Make this conversation's level the default for new ones in its project.
    pub(crate) fn set_project_access(&mut self) {
        access::set_project(&self.access_project(), self.conv.access);
        self.show_flash(format!("New conversations here start with {}", self.conv.access.label().to_lowercase()));
    }

    /// Whether gx's access level applies: once the agent has started, and
    /// not for agents whose own modes already set how much they may do (see
    /// `access::agent_has_permission_modes`).
    pub(crate) fn access_applies(&self) -> bool {
        self.conv.session_id.is_some() && !access::agent_has_permission_modes(self.conv.modes.iter().map(|m| m.value.as_str()))
    }

    /// Answer a permission request without asking, if the access level
    /// covers it. Returns the request back when it still needs you.
    pub(crate) fn auto_permission(&mut self, id: Value, title: &str, kind: &str, options: &[AskOption]) -> Option<Value> {
        if !self.access_applies() || !self.conv.access.allows(kind) {
            return Some(id);
        }
        let Some(choice) = access::auto_option(options.iter().map(|o| (o.id.as_str(), o.kind.as_str()))).map(str::to_string) else {
            return Some(id);
        };
        let Some(acp) = self.conv.acp.as_mut() else { return Some(id) };
        acp.respond(id.clone(), json!({"outcome": {"outcome": "selected", "optionId": choice}}));
        self.conv.current_turn().items.push(Item::Ask {
            request_id: id,
            title: title.to_string(),
            options: options.to_vec(),
            chosen: Some(choice),
            auto: true,
        });
        None
    }

    /// The access picker, for agents without permission modes of their own.
    pub(crate) fn render_access_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.access_applies() {
            return None;
        }
        let level = self.conv.access;
        let trigger = div()
            .id("access-trigger")
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(11.5))
            .text_color(rgb(match (level, self.access_menu) {
                (Access::Full, _) => DANGER,
                (_, true) => BODY,
                _ => 0xa5a5aa,
            }))
            .hover(|s| s.text_color(rgb(if level == Access::Full { DANGER } else { BODY })).bg(rgb(0xf6f6f7)))
            .cursor_pointer()
            .child(level.short())
            .on_click(cx.listener(|this, _, _, cx| {
                this.access_menu = !this.access_menu;
                this.mode_menu = false;
                this.model_menu = false;
                this.dismiss_sidebar();
                cx.notify();
            }));
        let mut col = div().relative().child(trigger);
        if self.access_menu {
            let mut panel = menu_panel().id("access-menu").w(px(300.)).on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.access_menu = false;
                cx.notify();
            }));
            for (i, a) in Access::ALL.into_iter().enumerate() {
                let selected = a == level;
                panel = panel.child(
                    menu_row(ElementId::NamedInteger("access".into(), i as u64), selected)
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_color(rgb(if a == Access::Full { DANGER } else { INK })).child(a.label()))
                                .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" })),
                        )
                        .child(div().text_size(px(11.)).line_height(relative(1.4)).text_color(rgb(MUTED)).child(a.description()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_access(a);
                            this.access_menu = false;
                            cx.notify();
                        })),
                );
            }
            let is_default = self.project_access() == level;
            panel = panel.child(
                div()
                    .id("access-project-default")
                    .mx_1()
                    .mt_1()
                    .px_2()
                    .py_1p5()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .text_size(px(11.))
                    .text_color(rgb(if is_default { FAINT } else { ACCENT }))
                    .when(!is_default, |d| d.cursor_pointer().hover(|s| s.text_color(rgb(INK))))
                    .child(if is_default {
                        format!("{} is this project's default", level.label())
                    } else {
                        format!("Use {} for new conversations here", level.label().to_lowercase())
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !is_default {
                            this.set_project_access();
                        }
                        cx.notify();
                    })),
            );
            col = col.child(div().absolute().bottom(px(30.)).right_0().child(fade_in(panel, "access-menu-in".into())));
        }
        Some(col.into_any_element())
    }
}
