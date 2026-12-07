# Mobile and desktop capability review

Source review, 5 December 2026. This compares the current mobile UI with the desktop code and host protocol; it is not an end-to-end device test. Capabilities can depend on the connected host version, agent, and permissions.

## Already available on mobile

- Choose a shared project, start and continue conversations, send prompts, stop work, view progress and respond to approvals. History includes desktop transcripts that can be resumed when a session is available.
- Choose an agent, model, reasoning level and permission mode when the host and agent expose them. Use `@` for indexed project paths and past chats, and `/` for agent commands, skills and supported Vibe actions.
- Browse and read project files, inspect a combined Git diff, switch or create branches and create worktrees.
- Open interactive host terminal sessions, and open shared HTTPS previews in an external browser. Appearance settings are shared with the desktop.

## Missing or partial compared with desktop

| Area | Mobile today | Desktop capability or gap |
| --- | --- | --- |
| Images and attachments | Project paths can be mentioned; a phone image or local file cannot be uploaded. | Desktop supports file and image attachments, including paste. Phone uploads and attachment payloads need host and client work. |
| Git review and actions | Combined, read-only diff; branch and worktree creation/switching. | Desktop has per-file status and diffs, staging, unstaging, discard, commit, push and pull. Mobile has no equivalent controls; terminal commands are not the same UI. |
| Files and editor | Browse and read text and Markdown. | Desktop supports editing and file operations. Mobile does not provide an editor, save, create, rename or delete UI. File listing is capped without a load-more control. |
| Browser and previews | Opens an existing shared HTTPS preview externally. | Desktop has an embedded browser and run/preview workflows; mobile cannot start or share a preview from its UI. |
| Conversation management | View history, resume available sessions, and open tool summaries. | No mobile controls for desktop actions such as exporting a transcript, editing and resending a previous prompt, or managing conversation titles. Some desktop slash actions explicitly report that they are desktop-only. |
| Settings and workspace | Theme and project selection. | Desktop has broader agent, extension, application and workspace controls; mobile cannot configure those from its settings. |
| Project discovery | Select a workspace already exposed by the host. | Opening a new local folder and managing the desktop's workspace layout remain desktop tasks. |
| Pairing and delivery | Scan or paste a link inside the app; build from source. | System Camera/deep-link handoff and store distribution are not implemented. |
| Background awareness | Live updates while connected; cached data when offline. | No mobile push-notification flow for completed work or approvals is present in this app. |
| Accessibility and theme | Native text inputs and 44-point targets in many shared controls. | Icon buttons use gesture-backed views without explicit accessible names in the shared mobile component. Input colors follow native system appearance rather than all custom Vibe themes; audit VoiceOver, contrast and keyboard behavior on-device. |

`docs/protocol.md` is useful for host capabilities but its parity table describes protocol availability in places, not necessarily a finished mobile UI: for example, `history.read` exists but there is no mobile export action. Conversely, mobile now calls `git.diff` even though the table lists the broader changes panel as planned.

## Suggested order

1. Image and local-file attachments, because they unblock common phone-first prompts.
2. Approval and completion notifications, with explicit opt-in and a design for reconnecting safely.
3. Per-file changes and diffs, followed by deliberate Git actions with confirmation for destructive operations.
4. File editing and preview/run controls, after defining conflict handling and remote access behavior.
5. Conversation management and the settings people actually need away from their computer.
