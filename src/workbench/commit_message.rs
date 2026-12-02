//! Writing a commit message with the agent: the changes that would be
//! committed, and the repository's recent subjects for its style, go to the
//! conversation's agent in a hidden side session (see `chat::side_task`).

use super::*;
use crate::chat::SideKind;

/// The most diff sent to the agent; past this it gets the file list and
/// the start of the diff, which is plenty for a subject line.
const MAX_DIFF: usize = 40_000;

impl Gx {
    /// Fill the commit box with a message the agent writes for the changes
    /// that the Commit button would commit (staged ones, or else all).
    pub fn write_commit_message(&mut self, cx: &mut Context<Self>) {
        if self.bench.writing_message || self.side_task_running(SideKind::CommitMessage) {
            return;
        }
        let staged_only = self.bench.status.changes.iter().any(|c| c.staged);
        if self.bench.status.changes.is_empty() {
            self.set_notice("There's nothing to commit");
            return;
        }
        self.bench.writing_message = true;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let gathered = cx.background_executor().spawn(async move { gather(&dir, staged_only) }).await;
            this.update(cx, |this, cx| {
                let started = gathered.and_then(|changes| this.start_side_task(SideKind::CommitMessage, prompt(&changes)));
                if let Err(e) = started {
                    this.bench.writing_message = false;
                    this.set_notice(format!("Couldn't write a message: {e}"));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The agent's answer for `write_commit_message`.
    pub(crate) fn commit_message_written(&mut self, outcome: Result<String, String>) {
        self.bench.writing_message = false;
        match outcome.map(|text| clean(&text)) {
            Ok(message) if !message.is_empty() => {
                self.bench.message.set_text(&message);
                self.bench.message.select_all();
                self.bench.editing_message = true;
                self.touch_caret();
            }
            Ok(_) => self.set_notice("The agent's answer was empty"),
            Err(e) => self.set_notice(format!("Couldn't write a message: {e}")),
        }
    }
}

/// What the agent gets to see: subjects, a file summary and the diff.
struct Gathered {
    subjects: String,
    stat: String,
    diff: String,
    untracked: Vec<String>,
}

fn gather(dir: &Directory, staged_only: bool) -> Result<Gathered, String> {
    let head = has_head(dir);
    let subjects = if head { git(dir, &["log", "-n", "12", "--no-merges", "--format=%s"]).unwrap_or_default() } else { String::new() };
    let (stat, diff) = if staged_only {
        (git(dir, &["diff", "--cached", "--stat", "--no-color"])?, git(dir, &["diff", "--cached", "--no-color"])?)
    } else if head {
        (git(dir, &["diff", "HEAD", "--stat", "--no-color"])?, git(dir, &["diff", "HEAD", "--no-color"])?)
    } else {
        (git(dir, &["diff", "--cached", "--stat", "--no-color"])?, git(dir, &["diff", "--cached", "--no-color"])?)
    };
    let untracked = if staged_only {
        Vec::new()
    } else {
        git(dir, &["ls-files", "--others", "--exclude-standard"])?.lines().map(str::to_string).collect()
    };
    Ok(Gathered { subjects, stat, diff, untracked })
}

fn prompt(g: &Gathered) -> String {
    let mut p = String::from(
        "Write a git commit message for the changes below.\n\n\
         Reply with the commit message only: a subject line of at most 72 characters in the imperative mood \
         (\"Add…\", \"Fix…\"), then, only if the change needs explaining, a blank line and a short body that says \
         what changed and why, wrapped at 72 columns. No code fences, quotes, headings or preamble. \
         Don't run tools or read files: everything you need is below.\n",
    );
    if !g.subjects.trim().is_empty() {
        p.push_str("\nRecent commit subjects in this repository (match their style, for example a `feat:` prefix if they use one):\n");
        p.push_str(g.subjects.trim_end());
        p.push('\n');
    }
    if !g.stat.trim().is_empty() {
        p.push_str("\nFiles changed:\n");
        p.push_str(g.stat.trim_end());
        p.push('\n');
    }
    if !g.untracked.is_empty() {
        p.push_str("\nNew files:\n");
        for f in g.untracked.iter().take(100) {
            p.push_str(f);
            p.push('\n');
        }
    }
    if !g.diff.trim().is_empty() {
        p.push_str("\nDiff:\n");
        p.push_str(&clip_diff(&g.diff, MAX_DIFF));
        p.push('\n');
    }
    p
}

/// The first `max` bytes of `diff`, cut at a line end.
fn clip_diff(diff: &str, max: usize) -> String {
    if diff.len() <= max {
        return diff.to_string();
    }
    let mut end = max;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    let cut = diff[..end].rfind('\n').map_or(end, |i| i + 1);
    format!("{}[… the rest of the diff is left out: {} more bytes]\n", &diff[..cut], diff.len() - cut)
}

/// The message from an agent's reply: without fences, quotes or a lead-in.
fn clean(reply: &str) -> String {
    let mut lines: Vec<&str> = reply.trim().lines().collect();
    // "Here's a commit message:" and the like.
    if lines.len() > 1 && lines[0].trim_end().ends_with(':') && lines[0].split_whitespace().count() <= 8 {
        lines.remove(0);
    }
    let mut text = lines.join("\n").trim().to_string();
    if text.starts_with("```") {
        text = text.trim_start_matches('`').split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default();
        if let Some(end) = text.rfind("```") {
            text.truncate(end);
        }
    }
    let text = text.trim();
    let text = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text);
    let text = text.strip_prefix('`').and_then(|t| t.strip_suffix('`')).unwrap_or(text);
    text.trim().to_string()
}

#[cfg(test)]
mod message_tests {
    use super::*;

    #[test]
    fn replies_are_cleaned() {
        assert_eq!(clean("Add login page\n"), "Add login page");
        assert_eq!(clean("Here's a commit message:\n\nFix crash on empty folder"), "Fix crash on empty folder");
        assert_eq!(clean("```\nfeat: add undo\n\nBody line.\n```"), "feat: add undo\n\nBody line.");
        assert_eq!(clean("```text\nfix: typo\n```\n"), "fix: typo");
        assert_eq!(clean("\"Update README\""), "Update README");
        // A subject that happens to end in a colon stays.
        assert_eq!(clean("Note: keep this"), "Note: keep this");
    }

    #[test]
    fn long_diffs_are_cut_at_a_line() {
        let diff = "a\n".repeat(100);
        let cut = clip_diff(&diff, 11);
        assert!(cut.starts_with("a\na\na\na\na\n[… the rest"));
        assert_eq!(clip_diff("short\n", 100), "short\n");
    }

    #[test]
    fn the_prompt_carries_style_and_changes() {
        let g = Gathered {
            subjects: "feat: one\nfix: two\n".into(),
            stat: " a.rs | 2 +-\n".into(),
            diff: "diff --git a/a.rs b/a.rs\n".into(),
            untracked: vec!["new.rs".into()],
        };
        let p = prompt(&g);
        assert!(p.contains("feat: one") && p.contains("a.rs | 2") && p.contains("new.rs") && p.contains("diff --git"));
    }
}
