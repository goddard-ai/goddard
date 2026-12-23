# Changelog

Release notes for Goddard Desktop and features shared across clients.
Changes specific to the mobile app are in
[the mobile changelog](CHANGELOG.mobile.md).

## [0.20.0]

### Features

- **Sessions**
  - **Background streaming:** Tasks running out of view use less desktop work while retaining permissions and completion notifications. Transcripts retry loading automatically. Queued follow-ups send when a turn finishes out of view. Follow-ups keep their worktree, with recovery offering an existing checkout or saved snapshot when needed.
  - When searching sessions in the command palette, transcript results that match every term as a whole word appear ahead of partial-word matches.
  - Opening an unread task marks it as read immediately by default. Choose Short (1.5 seconds) or Long (3 seconds) in General settings to keep tasks unread during quick visits.
  - Agent tasks keep host resource reservations until the turn ends, so later builds or device commands can reuse them. Use `goddard-agent resource release` to free capacity sooner.
- **Sidebar**
  - **Dormant older tasks:** In Date view, Dormant shows working tasks and tasks from the last 24 hours based on sidebar Ordering, plus older tasks to reach 20 when available. Reveal the rest with one click. They hide again after 15 minutes of inactivity or when you close the group. Older unread tasks and the selected task stay visible above the button.
  - **Landed group:** Turn on **Show Landed group** in General settings to see landed tasks directly below Pinned, ordered by their latest update or landing. Like Pinned, Landed tucks tasks older than a day behind **Show older tasks** while keeping at least five visible when available. Older unread tasks and the selected task stay visible above the button.
  - Idle sidebar tasks show a checkmark after a successful landing, including `merge submit`, or when `/land` stops on rebase conflicts. The working spinner takes precedence during an active turn.
  - **Pinned older tasks:** Pinned shows working tasks and tasks from the last 24 hours based on sidebar Ordering, plus older tasks to reach five when available. Reveal the rest with one click. They hide again after 15 minutes of inactivity or when you close the group. Older unread tasks and the selected task stay visible above the button.
  - Turn on **Group related tasks** in General settings to keep agent-spawned tasks together in the sidebar. The newest task in your chosen sort order determines where the group appears.
  - **Sticky active task:** When the active task scrolls out of view, its row stays at the edge of the sidebar. Select it to scroll just enough to bring the task back into view. At the bottom edge, the active task takes priority over the latest unpinned task.
  - When Pinned fills the sidebar, the latest unpinned task and its group header stay visible at the bottom.
- **Composer**
  - Suggested pushes now show progress in a toast. Choose Archive after push to queue archiving, or cancel it while the push runs. If the push fails, the task stays open and Push is available again.
  - Attach files or a folder from the paperclip menu in the prompt composer.
  - **Draft picker:** Press Up in an empty composer to browse saved drafts. Use the arrow keys to select one and Enter to move it into the composer without sending. Find hidden drafts under **View hidden drafts** in the command palette. Press Delete to remove the selected draft and Cmd-Z to bring it back.
  - **Paste send and navigate:** In Settings → General, turn on **Send and navigate on paste** and enter one or more trigger words separated by commas (defaults to `bo`). Pasting text that ends with a trigger sends the draft without the trigger and runs your next-unread-task shortcut.
  - The composer suggests **Land** when the last turn added commits to a task worktree and there’s no other suggested action.
- **Transcript**
  - With turn status markers enabled, choose **Make it happen** after an **Aligned** reply when the assistant agrees with a concrete suggestion it can carry out.
  - With turn status markers enabled, replies that mainly propose a direction show **Proposed**. Choose **Make it happen** when the assistant recommends one concrete path it can carry out.
  - **Transcript:** Find-in-transcript searches the full retained history, including tool output that has not been downloaded. Long tasks open with recent messages and activity while retaining saved permissions and provider settings. Paged history shows a muted loading spinner and preserves your position. Turn navigation represents all retained visible prompts and jumps directly to unloaded turns. Jump to End goes straight to the latest messages when newer history is still unloaded. Paging retains messages at page boundaries, including final responses. Task navigation keeps the current screen visible for up to 100 ms while the destination loads, then switches immediately when ready or shows loading feedback. Opening or paging one task avoids saving unrelated transcripts.
- **Terminals**
  - Close idle terminals across projects from the command palette, including restored terminals. Pinned terminals stay open, as do split terminals with a running command in any pane.
  - After picking a project in Run project script, choose Custom to run a shell command in a standalone terminal at the project root.
  - Ask a task to open an interactive terminal in its workspace and use the shell in the desktop app’s right panel.
- **Keyboard**
  - Assign a shortcut to Land changes in Key Bindings to land the current task’s worktree.
  - See active keyboard shortcuts beside desktop dialog actions. Confirm killing a terminal, redeeming a reset credit, or discarding Git changes by activating the action button.
  - Enable “Select No project with a shortcut” in Settings → General to choose No project directly from a New Task draft with ⌘⇧N. The shortcut still cycles backward in the open project switcher.
- Computer Use can now perform a sequence of desktop actions and check the resulting window in one call.
- Computer Use can wait for a window change locally and report whether it succeeded without sending screenshots.
- Open “Focus project…” with Cmd+Option+Shift+P on macOS or Ctrl+Alt+Shift+P elsewhere. Change the shortcut in Settings > Keybindings.
- Request an eight-hour status update in Settings → Friends. Sharing is off by default. Choose projects per Friend and review each Codex summary or send it automatically.
- Copy the current branch name from the command palette.
- Cmd+K puts exact task titles first, favors tasks in the sidebar and recent updates, and searches messages only when no task title matches.
- Assign shortcuts for Unfocus project, Resume, Create draft, View drafts, and Unarchive in Settings > Keybindings. All five start unassigned.
- Press ⌘W to hide the right panel before closing the window, keeping its tabs open.
- The Sync Branch picker and slash command menu favor entries you use often and recently.
- Open relative file links in task transcripts from the task workspace.
- The Sync Branch project picker favors frequently and recently selected projects within each ahead or behind group.
- Filter tasks in Command K by title, project, branch, or worktree, with pinned tasks first. Press Command Enter to search conversation history, or see history automatically when no tasks match.
- See your average time to first view, completed tasks, agent time, and input waits in a private weekly recap. Open Weekly insights from the command palette to review it or turn off automatic recaps.

### Experiments

- **Boss**
  - Use `boss assist` for read-only answers and `boss act` for outcome work. Assistants can search, read, and inspect Git changes with `goddard-agent workspace`. Existing errands and goals can still finish or resume.
  - Boss delegates questions to Assistants and outcome work to Actors. Answers, decisions, handoffs, and completed outcomes appear in the transcript as they happen.
  - Open Boss or Counsel for the first time to see how that chat works and an example of what to ask.
  - Reopening Boss chat switches immediately when the chat is already known. Leaving it for a task switches to that task while its transcript loads.
  - Open Commits beside Tasks in the Boss panel to search and review commits landed by employees in the last 30 days.
  - **Counsel recommendations:** Counsel can suggest a next step after answering. Review the exact message and sources before approving it for Boss. The card tracks delivery, offers a retry on failure, and folds completed recommendations into one line.
  - **Counsel:** Counsel has its own chat after the Boss section. Open it with `/counsel` to discuss next steps grounded in recent sessions, revise or defer recommendations, and send an approved instruction to Boss with linked conversation history. The composer shows Counsel’s name and avatar. Use `/clear` to start a fresh Counsel conversation.
  - The Boss can start a normal Goddard task with `goddard-agent create` when you ask for one.
  - Employee chats now open in the Boss chat’s right panel by default. Turn off **Open employee chats in the right panel** in Boss settings to open them as separate chats.
  - Employee group buttons and status indicators now align with the Boss row in the sidebar.
  - Set an employee’s service tier with `--service-tier` on `boss act` or `boss assist`, or with `serviceTier` on a Boss chain step.
  - Boss handoff cards show the project and its local or remote icon beside the title.
  - Switching to or from Boss chat does less work when the conversation contains a long history of employee reports and replies.
  - Use **Configure Merge Submit Backup** in the command palette to send successful employee submissions to a dedicated remote backup branch, with a retry available if the push fails.
  - Open Needs handoff in Boss Tasks to find employees who stopped with changes still waiting to be handed over.
  - Phonon replaces Piper for local voice briefings and Boss speech. Existing Piper selections switch to Phonon’s default English voice, and additional English voices are available in Voice briefing settings.
  - Turn on the project context shortcut in Boss settings to attach a project to your next Boss message with ⌘N.
  - Open Resources next to Tasks in Boss chat to see host capacity, pending reservations, and clear locks held by attached workloads.
  - Enable Boss in Settings → Experiments to reveal its settings pane and open it directly.
  - **Sidebar archiving:** Tasks and deliverables disappear immediately when archived, retain pending changes across restarts, and offer grouped Undo. Undoing a single task archive reopens the task and keeps its pin or other sidebar edits. Routine saves stay quiet; slow saves and failures appear above the sidebar footer without shifting rows, with Retry and expandable recovery details. Archive confirmations retain the task or deliverable wording and count.
  - Aligned employee names, role icons, and status labels on Boss summon cards and tightened the spacing between rows.
  - Open retained employee tasks from older blocked outcomes in the Boss Tasks tab, including employees whose work never started.
- **Providers**
  - Turn on **Keep Codex running during daemon restarts** in Settings → Experiments to keep supported local Codex tasks running when Goddard restarts its daemon. The setting is off by default.
  - With the stable runtime enabled, opening a third or fourth task on the same host no longer crowds out provider updates or agent CLI requests.
  - Emergency stop can now reach other tasks while a provider in the stable runtime is waiting for a reply to a prompt or cancellation.
  - With the stable runtime enabled, a daemon restart during a text-only or reasoning update can now resume the reply without repeating or losing that update.
  - With the stable runtime enabled, restarting the daemon after a failed launch or a settings change no longer starts a second provider for the same task.
- **Git**
  - Hover over a commit in the Git panel to preview it beside the history list. Click the short hash or press ⌘C on a focused commit row to copy the full hash.
  - Search the Git panel by commit message, author, or SHA across the current branch or all locally available branches and tags.
  - Search commits, copy the open commit’s GitHub link, or show the active file’s history from the command palette. File history follows renames and is also available on tracked changes in the Git panel.
  - The Git panel collapses the commit area on a clean worktree. Double-click the divider to maximize or restore history, and use Up and Down in an open commit to browse neighboring commits.
  - **Landing queue:** See `/land` queue position in desktop, web, and mobile, and cancel a landing before it starts. `/land` and `merge submit` share each repository’s queue. Duplicate requests attach to existing jobs, and reconnecting checks status without submitting again. Desktop `/land` uses one transcript element for progress and results, retaining conflict details when resolution continues in chat. You can keep the Git panel open and switch tasks while a landing continues.
  - **Panel tab:** Open Git as a right-panel tab from the top bar or with ⌘⌥G. When Git is the selected tab, ⌘⌥G hides the panel even if you’re typing in the composer. Select a commit to open its overview in the main area. ⌘W closes the overview before the panel.
  - Sync branch opens conflict-resolution tasks in the checkout where Git paused, even when new tasks default to a worktree.
- Enable or disable automatic voice briefings from the command palette.
- Saving a wireframe comment attaches it to your draft as a context chip. Use **Add thread to message** to attach the full discussion.
- With turn status markers enabled, use **Fix the bug** to follow up when a turn identifies a bug that still needs fixing.
- Wireframe previews keep your selected screen and open comments when an agent updates the file.

### Fixed

- **Sessions**
  - Opening the task catalog cleans up expired archives faster when they share a repository.
  - Archive tasks even when their worktree directory has already been deleted manually.
  - Opening a Codex chat now gives slow sessions more time to load and retries a temporary startup failure once.
  - Goddard bounds the request backlog for stalled tasks and keeps room for Stop and Close.
  - The task catalog stays responsive while hosted evaluations wait for their provider.
  - Status markers and suggested actions now wait until the selected task is idle and its follow-up queue is empty.
  - The task list can load while the daemon cleans up leftover task scratch files.
  - Codex keeps optional MCP startup failures quiet until you mention the server. Expand the activity for details or retry the connection.
  - Git status stays responsive while opening tasks that need to refresh their Codex history.
- **Sidebar**
  - Keep the desktop responsive during task updates by writing routine window and sidebar state in the background.
  - Sidebar branch labels refresh faster in repositories with many local branches.
  - Running tasks stay in Today in the sidebar’s Date grouping, even across the day boundary, and accepted replies refresh their activity date.
  - When archiving or moving a task to Dormant opens the next task, the sidebar keeps your scroll position if you scrolled it in the last eight seconds.
  - A stalled GitHub lookup in the sidebar no longer holds up Git status or other workspace commands.
  - Toggling the right panel with the keyboard shortcut no longer hides the sidebar while you’re peeking at it.
  - Sidebar task actions appear when you hover over the row edges and when another task moves under the pointer after archiving.
- **Composer**
  - Desktop steering prompts appear in the transcript immediately, even while the provider connects, and reach the agent at the first available opportunity.
  - Desktop follow-ups appear in the queue immediately and stay queued when you reopen a long task or its agent runtime changes.
  - Git status stays responsive while the file finder and composer index project files. Large Git listings stop once enough results are available.
  - Drag files from Finder into a right-panel side chat to attach them to that chat.
  - The composer can suggest Land again when a task’s worktree has new commits to land.
  - The Land suggestion above the composer disappears as soon as landing is requested.
  - Reduced the dotted underline beneath the project picker in the new task composer to 1 px.
  - The New Task workspace selector now restores the selected project’s last-used workspace when you switch projects.
  - Stopping a turn keeps follow-up prompts queued. Press Enter in the empty desktop composer to resume, or use Steer to send a queued prompt.
  - Git status stays responsive while the composer discovers provider slash commands.
- **Providers**
  - Fixed Codex model discovery getting stuck when a Windows launcher leaves the App Server running.
  - A stalled provider model listing uses the last available catalog while version checks continue.
  - Git workspace actions stay responsive during provider discovery, and an unresponsive version check stops after ten seconds.
- **Git**
  - Git status stays responsive while Goddard snapshots worktrees for archiving.
  - The sidebar does less Git work when checking worktrees with unpushed commits. A tag with the same name as the worktree branch no longer hides unpushed commits.
  - Git status and rewind stay responsive while Goddard checks dormant worktrees for archiving.
  - `/land` now retries when another Git process briefly holds the index lock.
  - Switching tasks stays responsive while a worktree lands, even when the landing task has a long transcript or several landings are being monitored.
  - Keep checkout status and new prompts responsive while archive previews inspect large worktrees.
  - Git status stays responsive while automatic upstream fetches wait for a remote.
  - Git status stays responsive while Goddard removes archived worktrees.
- **Transcript**
  - Removed the **Unverified** turn badge. **Not tested** appears when the assistant can offer a specific check to run, and **Errors remain** also covers unresolved checks that need your help.
  - Long transcripts show recent messages while the turn navigation rail loads.
  - Long tasks open at the latest messages when their saved scroll position predates paged history.
  - Wide Mermaid diagrams in desktop chat now fit the conversation pane instead of falling back to source code.
  - Resume a task without typing a prompt and see the model change notice on the resumed turn.
  - Sending a follow-up from a long task can reuse the loaded transcript page.
  - Fixed Start at top losing the space beneath a sent prompt when the transcript refreshes.
  - Scrolling through a transcript recovers the reading position if history changes while a page is loading.
- **Panels**
  - Fixed blank HTML wireframe previews and browser pages on macOS.
  - Browsing an HTML wireframe keeps your keyboard in Goddard. While writing a wireframe comment, press Esc to go back or use Focus Composer to return to chat. Your unsent comment stays available.
- **Terminals**
  - Pressing Cmd+W in a split floating terminal closes the focused pane and keeps the other panes open.
  - Pressing Cmd+W in a focused right-panel terminal closes that terminal pane first. Running commands still prompt for confirmation.
  - Command-J reopens the right-panel terminal after its workspace becomes available again.
  - Sidebar terminal actions appear immediately when closing a terminal moves another row under the pointer.
  - Clicking a task’s terminal in the sidebar opens its task and puts keyboard focus in that terminal in the right panel.
- **Keyboard**
  - When the current view has no workspace, Cmd+P lets you pick a project and open a file beside that view without creating a draft.
  - Key Bindings keeps your place in the list when you change or reset a shortcut.
  - ⌘N cycles projects by when you last used them. Search can still find projects you haven’t used yet.
- **Navigation**
  - Goddard opens the next task while preparing to archive a worktree task. Canceling the archive confirmation returns you to the task you were archiving.
  - Opening tasks and files stays responsive when another connection to the same daemon stops reading replies.
  - Open the new-task directory picker faster in folders with many files.
  - Cmd+K selects the first result when you edit the query and keeps the selected result when delayed matches reorder the list.
  - Inbox, Automations, Projects, and Brain now show their own top bars instead of the last selected task’s details, with navigation available when the sidebar is collapsed.
  - Cmd+K places transcript search matches immediately below your selected result, so Down Arrow moves to the highest-ranked match below it.
- Loading spinners keep animating while the mouse is still and the rest of the window is idle.
- Keep checkout status responsive when a prompt-start checkpoint is capturing a worktree under background load.
- Keep end-of-turn checkpoints moving in other worktrees when several captures wait on the same worktree.
- Keep checkout status and prompt preparation responsive when several tasks wait for a checkpoint in the same worktree.
- Codex commentary keeps its opening words when the completed message arrives, even if streaming started mid-sentence.
- Fixed a macOS issue where starting another Goddard build could prevent an existing task from using Computer Use after a kernel reset or before its first action.
- Select and copy error messages and their details directly from desktop notifications.
- Git status badges refresh with less delay when several tasks are visible.
- Workload cancellation and lease checks can proceed while a device acquisition refreshes inventory.
- Deliver quick daemon health and navigation replies sooner on otherwise idle connections.
- Keep checkout status and prompt preparation responsive while archive, inbox, and usage work fills the daemon’s subprocess capacity.
- Brief daemon disconnects no longer flash a banner or shift the workspace. If retries keep failing, a floating notice offers Reconnect.
- Messages waiting for a task to reconnect can now send automatically after a brief daemon disconnect.
- Workload supervision can check reservations while a device inventory refresh is running.
- Supervised workloads can check their reservations without waiting for a simulator inventory refresh.
- Keep checkout status and new prompts responsive while the Usage page loads pricing and scans local history.
- Workspace actions stay responsive while account usage refreshes wait on providers.
- Daemon settings stay responsive while Whistle checks its dictation model.
- Preserve the order of deferred daemon requests when pending admission replies fill the response buffer.
- Return the saved turn checkpoint on the first capture after restarting the daemon.
- Long Codex tasks can reopen after an interrupted turn without downloading the entire transcript.
- Resolve in Chat now finishes landing through Goddard and marks the task as Landed once the changes reach the base branch.
- Keep prompt preparation and checkout status responsive during slow GitHub inbox polls, and time out stalled credential checks so polling can resume.
- Long commands in Run project script… now truncate to keep script names visible.
- Reduced desktop slowdowns and connection drops caused by repeating archived worktree cleanup.
- Keep new prompts and checkout status responsive while completed turns save checkpoints.
- When workspace setup prevents a message from sending, Goddard shows the cause and confirms that it kept your message.

## [0.19.0]

### Features

- **Sessions**
  - Tasks running out of view use less desktop work while retaining permissions and completion notifications. Transcripts retry loading automatically. Follow-ups keep their worktree, with recovery offering an existing checkout or saved snapshot when needed.
  - Active task goals pause automatically when Jev marks the latest turn as “Awaiting decision”.
  - Devin failures now leave a local diagnostic timeline of runtime startup, submissions, and outcomes without message content. Logs rotate within 20 MB and expire after seven days while Goddard is running.
  - **Task scratch:** `goddard-agent scratch NAME` gives a task's agent a daemon-owned folder for reproducible files (downloads, fixtures, caches) that survives machine restarts and lives on the host the task runs on. It is deleted when the task is archived or removed, and Reclaim Disk Space can clear an idle task's scratch.
  - Restore archived chats with “Unarchive...” in the command palette; browse the 20 most recently archived chats or search older chats.
- **Sidebar**
  - Cmd-click in the sidebar selects tasks without adding the current task; use Cmd-Shift-click to include it in a range.
  - Click a sidebar group’s eye icon to toggle extra details until you leave the group; hovering alone no longer activates it. Keyboard activation keeps details visible until released.
  - Hover over a task in the sidebar for 200 ms to preload its latest transcript window before opening it.
- **Composer**
  - Continue unfinished work with a suggested prompt when a turn is marked Partial.
  - Copy or cut reference and pasted-text chips between tasks without losing their chip form; pasted-text chips copied from transcript messages also stay collapsed when pasted into the composer.
  - When an agent offers one clear recommendation, Jev can suggest “Do that” to ask the agent to carry it out.
  - Mention skills with `@` in the desktop composer, alongside files and tasks, and insert them as inline chips.
- **Providers**
  - New Antigravity tasks use Goddard’s chat and tool approvals with a current Antigravity CLI. Existing Antigravity tasks still open in the terminal.
  - Auto (Jev) stays visible in the model picker and joins the end of favorites when configured and enabled. Favorite shortcuts now follow the first nine favorites in order, with no slot reserved for Auto.
  - Long waits near a full context window now show that the provider may be compacting; the context usage panel reports likely compaction when a large usage drop follows. These hints never interrupt or restart a task.
- **Git**
  - The dirty-worktree archive dialog now lets you discard uncommitted changes or ask the agent to clean up and request archiving.
  - Run Git commit, push, pull, and pull with rebase from the command palette using the active terminal, task workspace, or project; each command shows its target directory.
- **Transcript**
  - New file and folder attachments retain their originals in the transcript even when an agent edits or deletes its working copies.
  - Summary paragraphs starting with “Put simply: ” appear bold and larger, making the takeaway easier to spot.
  - Task transcripts show “Sending prompt…” until the provider accepts the prompt, with working time starting at acceptance and preparation progress still shown.
  - **Transcript:** Find-in-transcript searches the full retained history, including tool output that has not been downloaded. Tasks open with their full session so saved permissions and provider settings stay accurate. Paged history shows a muted loading spinner and preserves your position. Turn navigation represents all retained visible prompts and jumps directly to unloaded turns. Paging retains messages at page boundaries, including final responses. Task navigation keeps the current screen visible for up to 100 ms while the destination loads, then switches immediately when ready or shows loading feedback.
- **Panels**
  - Background processes now show active processes first and at most five exited processes in the dropdown and tab, with an “Exited processes” heading in the tab.
  - When reading a Markdown file in the right panel, click a link to another Markdown file to open it in a new tab there.
- **Terminals**
  - Use the command palette from a focused terminal to go to its primary `.git` checkout root, return to the previous checkout visited through these commands, or go to an existing checkout of the default branch.
  - Copy the focused terminal’s retained history and current screen as plain text with “Terminal: Copy scrollback” in the command palette.
  - Use each terminal’s actions menu to split panes, move a pane out, or unsplit the whole group while keeping shells and running commands alive.
  - Press Cmd+Shift+Enter while a right-panel terminal has focus to maximize the panel or restore its previous size.
  - Press Cmd+F (Ctrl+F on Windows and Linux) in a terminal to search its scrollback and jump between matches.
- **Navigation**
  - Use “Search worktrees…” in the desktop command palette to find a project's worktree, open a recent task, or create a task in that worktree.
  - Choose whether Go to next unread completion prefers starred projects after unread work is exhausted with “Prefer starred projects when nothing is unread” in General settings, enabled by default.
  - Switch focused projects directly with “Focus project…” in the command palette while “Unfocus project” remains available.
- **Settings**
  - Edit suggested prompts directly beneath their row in Jev → Prompts, with separate Label, Prompt, and Condition fields for composer text, agent instructions, and Jev’s suggestion criteria.
  - Choose how many recent task transcripts stay in memory under General → Sessions, defaulting to three. Retained tasks receive background transcript updates; older tasks reload when reopened without stopping their agents.
- Your most-used `@` suggestions now rank first within each project, ahead of suggestion type, with usage remembered across restarts.
- **Project sync actions:** Use “Sync to remote host...” in the command palette to push committed changes to origin and pull them in a matching project, or “Sync to friend...” to request a Friends sync pairing. Both use the current project or ask you to choose; uncommitted changes are never committed automatically.

### Experiments

- **Boss**
  - Boss and employee chats now retain access-mode changes before their first message; newly summoned employees inherit the supervisor’s saved access mode, including Full access after a restart.
  - **Boss:** employee chains paused on approval gates are now resolvable — the Boss view's new Chains section lists every chain, records an explicit approve or reject per required gate, and offers pause, resume, retry, accept handoff, and cancel for the current state. Retries of committed-workspace chains retain the original checkout, including uncommitted work, once its previous employee has released it. Clean descendant repairs by released prerequisite owners can also be retried after the daemon verifies their managed adoption lineage and outcome; ownership or source changes before dispatch still stop the retry.
  - **Boss:** retrying a paused dependency chain after released prerequisite repairs no longer rejects repairs the Boss admitted under a rotated chat generation or a planning session — the recovery check compares the supervising principal, not the stranded session id, and now names which ownership fact blocked the retry.
  - **Concurrent writer reload:** Boss no longer wedges on "Boss database changed in another host" when a second daemon shares its data directory: the extra daemon now refuses to start on an already-owned directory, and a conflicted write reloads the committed state so the next operation succeeds.
  - Boss context now focuses on current work and pending decisions, leaving project catalogs, finished employees, and automation details available on demand.
  - Ask Counsel to relay instructions to Boss or message an existing task directly. Recommendation cards stay inline in Counsel history, and automatic reviews wait while a recommendation is open or saved for later.
  - **Counsel flag:** Counsel now has its own opt-in under Settings → Experiments, off by default. It works only while Boss is also enabled; turning Counsel off leaves Boss running on its own, and your Counsel chat and recommendations are still there when you turn it back on.
  - **Counsel recommendations:** Counsel shows each recommendation as a card at the point in the chat where it was proposed, with the exact Boss message behind a collapsed "Message to Boss" section. After Counsel finishes answering, it may add a fresh recommendation on its own, and an approved instruction is delivered to Boss by Counsel with visible pending/failed/sent status that can be retried.
  - Opening Counsel leaves the chat idle. Press Enter on an empty composer to ask Counsel to continue.
  - Counsel has its own chat after the Boss section. Open it with `/counsel` to discuss next steps grounded in recent sessions, revise or defer recommendations, and send an approved instruction to Boss with linked conversation history.
  - **Boss:** `goddard-agent boss deliverable publish` now returns the stored deliverable record and its `deliverable:<id>` reference, so employees can cite published artifacts in chain results and handoffs.
  - Cmd+Shift-clicking a sidebar item starts a range from the selected deliverable or task, including both endpoints and the items between them.
  - Selecting sidebar deliverables with Cmd-click now moves keyboard focus to the selection so archive shortcuts work after using a browser preview.
  - Boss chat no longer captures Git checkpoints or delays follow-up messages with “Checking for changes”.
  - Boss, Counsel, and employees keep distinct names so you can tell who is speaking.
  - **Employee approvals:** The Boss chat now pins an employee's unanswered request — a tool permission, a structured question, or a computer-use approval — to the top of its transcript with the same controls the employee's task shows, so you can answer it inline instead of navigating to the employee's task.
  - **Boss:** Direct messages resume expired employees, including the latest employee in a chain and assignments whose outcome already closed. When an employee cannot resume, the composer disables direct input and Send, explains why, and offers the current employee when available.
  - Boss employee groups automatically collapse when all their employees have expired, and reopen when a live employee joins unless you collapsed the group yourself.
  - **Boss:** retry failed artifact handoffs in the existing local checkout at its current committed source, preserving unrelated work and the original completion gates.
  - Agents now receive a reminder of the memory guidelines and must explicitly confirm proposed notes before they enter shared memory. Unconfirmed proposals expire.
  - The Boss's work digest no longer reports an outcome as needing attention when the wait recorded after the evidence explains the pause, matching the Tasks panel — newer evidence and owed reviews still surface.
  - **Boss:** reopening a completed outcome now stays open — a finished employee chain no longer re-marks it completed on the next pass, and a reopened outcome accepts a new finishing chain.
  - Boss Tasks now groups resumed outcomes and counts those needing attention based on their current status, even if an earlier attempt was blocked.
  - Boss Tasks no longer lists an outcome in Blocked when the wait the boss recorded afterward explains the pause, and it surfaces paused chains that stalled on an unhandled error.
  - Prevent archiving the Boss chat, including with the archive keyboard shortcut. Use `/clear` to reset its conversation.
  - The Recently viewed tasks modal now omits Boss, Counsel, and employee chats.
  - **Sidebar archiving:** Tasks and deliverables disappear immediately when archived, retain pending changes across restarts, and offer grouped Undo. Routine saves stay quiet; slow saves and failures appear above the sidebar footer without shifting rows, with Retry and expandable recovery details. Archive confirmations retain the task or deliverable wording and count.
  - Boss reminders now omit tasks that gained an assignment, waiting reason, or completion while the alert was queued.
  - **Boss:** "Start now" on a queued employee now continues a task paused by host memory protection instead of hanging on "Starting," and a queued ticket that cannot dispatch yet reports the real wait reason.
  - Boss Tasks aligns Show more with outcome status indicators, removes trailing attempt-history and follow-up rows, and marks employees awaiting follow-up with a yellow bell.
  - Boss now saves new chats and queued employees together with their session records in the task database, retaining existing JSON files as migration backups and avoiding full-file rewrites for small coordination updates.
  - **Boss:** unattended-task reminders now leave deliberately held work alone: a chain parked by its Pause control counts as a recorded wait, while a chain paused by a failed handoff still surfaces with its pause reason. The first reminder also waits an hour of quiet instead of 15 minutes.
  - Cmd+K task search excludes Boss and employee tasks, including retired employees.
  - Improve Stop response during native Codex and Claude operations while preserving the stopped turn's history. Stops during Boss or required-plan preparation no longer appear as prompt failures.
- **Sessions**
  - **Qa layout:** QA sessions keep chat beside the commit diff, show permission requests, and offer a Commit button to reopen the reviewed changes. Chat, Review, and Terminal state now survive provider startup. QA conversations stay out of the main window's sidebar, including after a review ends. Project QA settings use the shared model picker and initially select your last-used provider and model. QA settings can also use the primary local checkout, restore its original branch afterward, reuse dependency installs, and attach to an existing server URL.
  - Jev title rewrites are now opt-in in Settings → Jev. When enabled, rewrites use broader task context and keep titles focused on the product goal. Provider updates continue to preserve custom titles.
- **Git**
  - **Land progress card:** `/land` progress in the transcript now shares the “Landed” card's look, and a landing that stops on conflicts reports a single line — the conflicted files stay in the conflict dialog and the working tree instead of listing in the transcript.
  - The Git panel now shows a single base lane after landing, without leaving HEAD orange or offset from the rest of the shared history.
  - **Landing queue:** See `/land` queue position in desktop, web, and mobile, and cancel a landing before it starts. `/land` and `merge submit` share each repository’s queue; duplicate requests attach to existing jobs, and reconnecting checks status without submitting again. Desktop `/land` uses one transcript element for progress and results, retaining conflict details when resolution continues in chat. You can keep the desktop Git panel open while a landing is in progress.
  - Open Git as a right-panel tab from the Git button in the top bar.
- Dependency chains can retry from verified committed repairs in their original workspace while preserving ownership and recovery checks.
- **Rush this:** Turn on “Rush this” from a sidebar task’s right-click menu or choose “Rush current task” in the command palette to enable fast service where available, briefly interrupting and resuming active work. Rushed tasks appear in a dedicated sidebar group above Pinned. Input requests and finished tasks open the task’s usual conversation and controls in a modal when another task is selected. Queued prompts and active goals continue without opening the modal. Click outside or press Escape to dismiss without responding. The modal keeps its width when the right panel is open behind it.

### Fixed

- **Sessions**
  - Rewinding a task cancels older background change checks and prevents their late results from attaching to replacement turns.
  - Reopening an idle Codex task now includes turns added by resuming the same thread in Codex CLI.
  - Fixed `/compact` showing a daemon disconnected error when a restored session needs to reopen its provider thread.
  - Fixed a slow task rewind or fork delaying controls in other tasks.
  - Devin sessions now get separate time for startup and a first response after sending a message. Timeouts identify the delayed stage and explain when message delivery remains uncertain.
  - Prevent delayed task saves from restoring messages removed by a successful rewind.
  - Long goals now scroll inside the Goal editor instead of overflowing into the modal’s actions.
  - Preserve the original Codex conversation when rewinding a message, so a lost provider reply leaves the task and its files recoverable.
  - Keep tasks and their model settings after rewinding to the beginning and restarting Goddard.
  - Provider-generated titles can replace the initial prompt-based placeholder once, then preserve the generated title and any title chosen by you.
  - Stop can now cancel a pending Codex message rewind without waiting for the provider reply.
- **Composer**
  - Copying a sent message or composer text now includes pasted text chip contents in blockquotes titled “Pasted text.”
  - Prompts recover after another client rewinds the task and replaces its runtime, and ask you to retry if history or selected options change while preparing a prompt.
  - Hide the composer’s mode chip until the saved session mode has loaded, instead of showing “Auto-accept edits” while loading.
  - If Goddard can’t prepare the workspace for a message, it tells you the message wasn’t sent and prompts you to retry.
- **Providers**
  - The model picker shows which model started after Auto (Jev) routing, including when the app starts a fallback.
  - Fixed Codex tasks failing to start when Goddard finds a Codex CLI version that does not accept `--stdio`.
  - Fixed the usage panel showing `%{count}` instead of `1` when one reset credit is available.
  - Prompts keep the model and options selected when sent, or report a settings failure before running. Late failures preserve newer model choices and rewound turns.
  - The provider-switch confirmation now receives keyboard focus when it opens, and Escape dismisses it even before focus arrives.
  - Fixed a startup error when switching providers in an existing task, and preserved the prior conversation so you can switch back after reopening the task.
- **Transcript**
  - Keep image attachments visible after reopening a task, including filenames containing spaces.
  - Show images generated by Codex in the task transcript.
  - Prompts sent immediately now appear in the transcript while the existing “Sending prompt…” status is shown.
  - Return to previously viewed tasks without waiting for their transcripts to reload; loaded content stays in memory for the lifetime of the window.
  - Fixed `/land` leaving its “Landing onto…” message behind after a successful landing instead of showing the Landed banner.
  - Fixed the transcript shifting when turn status markers arrive after opening a task; marker lines now reserve their space and scroll horizontally in narrow windows. Copy actions occupy the first footer line when no markers apply.
  - Fixed screenshots linked from local files in agent responses showing only their captions.
  - Markdown file links in agent replies open in the right panel preview even when the file is outside every known project.
  - Long transcript notices wrap onto multiple lines, and web links in them are clickable.
  - Follow-up prompts sent into a running turn appear immediately and stay visible while awaiting provider acknowledgment, including across transcript refreshes.
  - Reopening a task preserves how your prompt was written, including pasted-text chips and task references, when the provider received an expanded version.
  - Fixed the transcript jumping back to an older scroll position shortly after sending from the latest turn with “Keep scroll position when sending” enabled.
- **Terminals**
  - **Busy card escape:** Pressing Escape inside a floating terminal that's running a command no longer hides the card outright: the press still reaches the program (vim, fzf, and other TUIs keep working) and the card's close button arms — a deliberate second Escape within three seconds hides it. An idle shell still hides on one press.
  - Split panes now fill the floating terminal card. Use the first pane’s toolbar to expand or hide the group.
- **Keyboard**
  - When you archive a task with the keyboard shortcut, Goddard stays on the task if it needs your confirmation, and only moves to the next task once the archive actually happens.
  - Press Cmd+Enter again after starting a landed task’s push to queue Archive immediately; the task stays open if the push fails.
- **Permissions**
  - Approval requests now play your completion sound when they arrive in another task, respecting sound settings and project focus.
  - Read-only `goddard-agent` commands, including task reads, searches, and help, run without human approval prompts.
  - Changing a task’s permission mode now takes effect when you immediately resume it, as well as when you send a new message.
- **Friends**
  - Retrying a first Codex reply to a forwarded message opens a fresh thread when the earlier attempt never started and includes the original message as context.
  - Agents now receive the shared message, or file-transfer note and receipt, when you first reply to a task received from a friend.
- Fixed daemon startup hanging when a scheduled automation's recent history crosses a daylight-saving clock rollback.
- Fixed intermittent Computer Use denials immediately after allowing access.
- **Daemon request waits:** Slow operations waiting for daemon capacity no longer stall later actions on the same app connection. Resource release and cancellation have a dedicated worker. `goddard-agent resource acquire` keeps its place in line through brief polling overload. `goddard-agent resource run` survives brief overload and stops its whole process group when cancelled.
- The desktop task list can load while transcript saves are queued behind a slow database write.
- The file tree stays responsive while background provider checks keep the daemon busy.
- Fixed “Move to worktree” reporting success while a task could revert to its original checkout.
- Inbox, Drafts, Automations, Projects, and Brain now show their own top bars instead of the last selected task’s details, with navigation available when the sidebar is collapsed.
- Opening a file with Cmd+P keeps existing right-panel files open and puts the new tab first.
- Fixed remote daemon access settings hanging on Windows when changing credentials or turning access off.
- Reclaim Disk Space scans and cleans tasks one at a time to reduce contention, shows results and progress as they arrive, and lets you rescan after failures. Canceling skips tasks still in the scan queue.
- A maximized file tab in a task's side panel keeps its file tree resizable, and picking another file in the tree no longer restores the panel.
- A stalled sandbox checkpoint lookup now times out after five seconds, so sandbox sign-in reports an error and frees a daemon worker for other requests.
- Reading provider and other daemon settings no longer waits for an in-progress settings save.
- Tasks move to Today in the sidebar’s Date grouping when a reply is accepted into a running turn.
- Goddard keeps responding to unrelated requests while friend operations or sandbox sign-in wait on a peer or VM preparation.
- SSH hosts detect unresponsive connections and preserve working tunnels during recovery. Prompts waiting for a remote are saved locally and recover to Drafts after an app restart; authentication failures restore the composer.
- Opening a desktop task no longer waits for unrelated background task loads to free a slot.
- Fixed tasks briefly (or indefinitely, on failure) falling back to the loading state after opening, where a control-only task view snapshot could wipe the loaded transcript; tasks deleted elsewhere now leave the list instead of loading forever.
- Fixed occasional failures when multiple tasks save the same screenshot on Windows.

## [0.18.0]

### Features

- **Composer**
  - Use Tab and Shift+Tab in the composer to indent and outdent unordered list bullets by two spaces, leaving the first bullet unchanged.
  - The new-task project picker boosts projects you choose frequently, with older choices gradually losing weight. Stars and the current project keep their priority, and preferences survive app restarts.
- Opening a file from a transcript link or Cmd+P hides the right panel's file tree by default; you can show it again with the tree toggle.
- Use the manual Pull changes suggestion when a clean branch is strictly behind its upstream; it rechecks the checkout and fast-forwards only, without merging or rebasing local commits.
- See which Jev actions are on at a glance, with an enabled count, clear switches, muted disabled rows, and descriptions explaining when each suggestion is considered.
- Keep late-night tasks together with sidebar days that start at 4 AM local time; change “Day starts at” in General settings from midnight through 6 AM. Older tasks use rolling “Last 7 days” and “Last 30 days” groups.

### Experiments

- **Boss**
  - Boss employees can no longer read unrelated retired assignments, and permission changes revoke stale integration access.
  - **Boss chains:** Recover paused chains by accepting a failed handoff check, revising the paused step, or retrying from its recorded base. Accepting a handoff still requires an explicit resume. Repaired checks resume without stale-revision errors, and simultaneous resumes cannot launch duplicate employees.
  - Boss chat refreshes recover automatically from abandoned, unsubmitted transitions left behind by an earlier `/clear`, so those stale transitions no longer pause coordination again.
  - Boss completion reports survive restarts, failed employee resumption preserves parked prompts, and failed deliverable updates preserve the last published copy.
  - Boss automatically recovers valid employee history after a checksum mismatch without an app warning; missing or unreadable history no longer prevents the daemon from starting.
  - Boss queue positions now reflect priority and the Start now control, matching the order in which employees are considered for admission.
  - A remote host's employees, plans, and boss chats no longer appear as ordinary tasks on clients without the Boss experiment enabled.
  - Find avatar style, employee chat search, and sidebar grouping in Settings → Boss. Turn off “Group employees in sidebar” for one list without group headers, with planning sessions first.
  - **Boss chains:** Accepting a handoff with an unavailable artifact now lets the next step start with a warning naming the missing reference. When a step cannot start, the paused chain shows the actual cause.
- Updated Computer Use with upstream improvements to macOS background input and browser interactions.
- **QA Sessions:** Turn on the QA Sessions experiment in Settings → Experiments to show the start and setup actions in the Command Palette.
- Enable Wireframes in Settings → Experiments to preview HTML/CSS designs in Goddard's active theme on macOS and Windows, with persistent comment markers and reply threads. Use Add to message to stage feedback for the agent, then send it explicitly.

### Fixed

- **Sidebar**
  - Task renames, pinning, archiving, and dormant-state changes now stay applied when background refreshes overlap the action.
  - Archiving, pinning, or moving a task to Dormant now updates the task list on other connected clients, including mobile and web clients, without reloading.
- **Providers**
  - Select Devin Fusion lead/sidekick pairs without mixing up their reasoning levels, and switch Fast mode on or off from the model picker.
  - Switching providers preserves the task's goal, status, and progress.
  - Fixed the new-task model picker showing local providers for a remote project; remote project chips now show a server icon and the host name after the project name.
- **Terminals**
  - Fixed an emoji like ⚠️ in terminal output pushing the rest of its line sideways and clipping characters off the edge; it now draws in place over its own cell.
  - Pinned task terminals become standalone terminals when their task is archived, keeping their running processes and split panes.
- Fixed Computer Use calls waiting indefinitely behind busy automation; stop cancels queued calls, timeouts include queue waits, and reset interrupts an unresponsive kernel.
- Removed the repeated “Could not save local state” toast; save failures remain in diagnostic logs.
- Remote desktop clients now show manual interruptions as Stopped and release closed agent runtimes so they can follow the next prompt's stream.
- Jev action switches now also hide status-based suggestions, including You decide and Diagnose, and prevent their keyboard shortcuts from sending disabled prompts.
- Tasks started from a desktop connected to a remote host now use that host’s Computer Use settings.

## [0.17.0]

### Features

- **Git**
  - Start QA Session from the command palette to test the next local QA-branch commit in its own window, with saved server commands, agent chat, diff comments, and approval to push that commit to the default branch.
  - **Reclaim disk space:** the command now opens a dropdown anchored to a new topbar button instead of a centered dialog. The button stays for the whole flow — hiding the dropdown never cancels a scan or deletion — and disappears when you cancel or confirm the finished result.
- **Transcript**
  - Cmd+K transcript search favors exact phrases and closely grouped words, including older answers, and opens each task at its strongest matching message.
  - Search Cmd+K transcripts with words in any order, or quote a phrase to require that exact text.
  - Choose Appearance → Transcript → Sent prompt position → Compact to keep earlier conversation visible and follow new activity immediately; Start at top remains the default.
- **Terminals**
  - Split terminals right or down from the command palette, or hold Alt/Option to switch the terminal split button to split down.
  - Run saved custom commands in remote project terminals using the remote host's shell and environment, with completion notifications and close-on-success behavior.
- Press Cmd+Shift+Enter in an empty task composer to push the current branch in a local workspace when it tracks an upstream, has outgoing commits, and has no incoming commits.
- Project dropdowns now share a searchable, scrollable picker with a limited list height, including project filters and configuration forms.
- The picker’s navigation keys can be customized.
- Find individual settings by name in Cmd+K and open their matching settings controls.
- Combine page or group names with setting keywords in Settings search, such as “Transcript markdown”; direct setting matches appear before group matches, then page matches.

### Experiments

- **Boss**
  - Boss employee completion now saves its outcome or pending handoff together with the finished employee, preventing a restart from losing the outcome update.
  - **Boss chains:** worktree steps can name a moving base. `baseRevision` now accepts a ref resolved when the step admits (for example `"main"`) or `{"type":"previousStepLanded"}` to fork at the previous step's accepted landing, so a sequential chain no longer pins every step to one commit captured at creation. Retry `sourceRevision` takes the same values, and full commit ids still pin an exact base.
  - Fixed Back navigation getting stuck on the Boss chat after `/clear` — the button showed earlier history that presses could no longer reach.
  - Reduced the work needed to save Boss updates when there are many retired employees.
  - Three-finger swipes and mouse back/forward buttons now navigate while the pointer is over a memory-note editor in Boss Brain.
  - Boss resource queues no longer retain stopped devices because another platform's inventory failed, block new builds on cancelled rentals, or leave spare build slots unused behind device waits.
  - New Boss employees appear in the sidebar with their avatar already drawn instead of flashing a letter placeholder first.
  - The Boss can now prompt standalone tasks with `goddard-agent prompt TASK_ID`; the message delivers as a new turn or a steer instead of failing with "not a Boss employee".
  - Failed Boss employee summons no longer leave orphan outcomes, and new outcomes and finishing assignments are saved together.
  - Retrying a Boss employee summon with the same request ID returns the original employee even after retirement and restart.
  - Boss chats recover from provider compaction without becoming permanently blocked, preserve conversation history and queued messages, and show recovery notices in the transcript. Automatic and manual refreshes use ordinary provider startup.
  - `goddard-agent boss view` now prints a compact state digest instead of the full Boss state; pass a section name such as `boss view outcomes` for one slice, or `--full` for the previous complete dump.
- **Git**
  - Choose GitHub references, task pull requests, issue and PR browsing, the notification inbox, and repository activity independently in Settings → Experiments; existing GitHub preferences carry over to all five switches.
  - Enable Git worktree management in Settings → Experiments to show the Git settings page for managing worktrees and branches.
- Three-finger swipes and mouse back/forward buttons now navigate while the pointer is over VoicePad dictation cards.

### Fixed

- **Sidebar**
  - Reduced background Git work in large task histories by refreshing visible checkout badges and backing off failed requests.
  - Reduced repeated Git history work when refreshing task sidebar badges, while keeping working-tree changes current.
- **Composer**
  - Steering submitted while assistant text streams now sends when the same turn resumes reasoning or tool work, instead of waiting for the turn to finish.
  - Fixed `/compact` and other provider commands disappearing from the slash-command picker when resuming Devin sessions.
- **Providers**
  - **Remote Auto option:** The model picker shows Auto for a new task only when that project's daemon has Jev configured. Remote projects without Jev no longer offer an option that can only fall back to the last-used model.
  - Favorited models keep their model-picker rows and shortcut hints when a provider omits them from its catalog, so you can still select, reorder, or remove them.
- **Git**
  - Branch pickers, sidebar branch labels, and terminal labels avoid scanning file changes, reducing background Git work in large repositories.
  - Bounded Git output and process cleanup so slow or noisy commands consume fewer resources and failed reads cannot return partial results.
  - Reduced duplicate background Git requests when checkout changes arrive during a refresh.
  - Large Git diffs use compact context when needed and report an error when the complete changes exceed the preview limit.
  - Prevented overloaded subprocess queues from starting extra Git processes after their requests expire.
- **Transcript**
  - Fixed duplicate responses appearing after different clients save the same task transcript.
  - Sending a prompt follows the new turn when you are already reading the latest turn, even with Keep scroll position when sending enabled.
  - Copying a selection that stays inside one blockquote no longer includes the `>` markers at the start of each line. Selections that also reach unquoted text still keep them.
  - Cmd+K shows transcript matches as hosts reply, ranks them across hosts, and reports incomplete or failed searches.
  - Cmd+K transcript search finds matching tasks in the focused project even when other projects have many matches.
  - Cmd+K keeps your selected result when transcript search finishes and reorders the list.
- **Navigation**
  - Three-finger swipes and mouse back/forward buttons now navigate while the pointer is over a pasted-text editor.
  - Three-finger navigation swipes now retain movement through brief touch interruptions and count the final movement as fingers lift from the trackpad.
- **SSH**
  - Closing or quitting Goddard no longer warns about active tasks running on remote hosts.
  - Fixed SSH connections failing with “too long for Unix domain socket” when Goddard uses a long checkout or data directory path.
  - SSH connections recover after the remote daemon restarts, including when its SSH connection stays open and its daemon port changes.
  - Change the remote daemon token or allowed browser origins without an address-in-use error when keeping the same port.
  - Failed remote task deletions retain their host ownership, keeping retries from reaching the local daemon.
  - The SSH host picker handles Unicode comments without crashing and no longer lists inline comment words as host aliases.
  - Connect to remote daemons using IPv6 addresses without connection timeouts caused by address parsing.
  - SSH password answers and cancellations are no longer lost when delivered immediately after a prompt appears.
  - **Remote project duplicates:** Fixed remote projects appearing twice in the project picker and sidebar after a remote host's connection details were edited or the app reconnected — and fixed a leak that could write a remote host's projects into the local daemon's own catalog.
  - SSH connections use the bundled daemon fallback when an incompatible remote daemon needs an upgrade and no matching release is published.
- Escape now dismisses confirmation and SSH authentication dialogs reliably, and closes search dialogs immediately even when their fields contain text.
- Expand providers and open inline editors directly from Settings search results.
- Dropped remote connections release their subscriptions and terminal ownership immediately.

## [0.16.0]

### Features

- **Composer**
  - Choose an existing Git worktree from the composer's workspace selector, with search and a quick way back to Local. The picker lists worktrees without waiting for status scans of every checkout.
  - `@` autocomplete prioritizes transcript-mentioned files and directories, then other local paths, projects, tasks, and remaining references. Normal tasks can reference any regular project, including their own, and fuzzy matching rejects widely scattered letters.
  - Hover over inline pasted-text chips in the composer or sent messages to preview their contents, and click to read the full text in a right-panel tab; double-click a composer chip to edit it.
  - **Recent prompt restore:** The composer remembers the last five prompts you sent — choose "Restore recent prompt…" from the command palette to find one and stage it back into the composer as an editable draft instead of sending it. Restoring over an existing draft is undoable with ⌘Z.
  - **Save draft shortcut:** Show a **Save draft** chip above the composer whenever it contains content, with a hint for its keyboard shortcut. Selecting it saves the composer as a draft and clears the composer after the draft is written; the chip hides while queued prompts are visible, and ⌘S still opens branch sync when the composer is empty or unfocused.
- **Terminals**
  - **Docked card:** ⌘T — or "New terminal in…" in the command palette — opens a terminal as a floating card at the top of the screen, focused and sized so the prompt is always visible, over whatever page you were on. A full-screen terminal's minimize button floats it and returns to the previous page; Escape or the card's close button hides the card while the shell keeps running, and ⌘W while it is focused kills the terminal.
  - Terminal labels show the nearest package and linked worktree name, falling back to the active branch when no worktree name is available, beside the directory in sidebar rows and terminal headers.
  - In a standalone split terminal, press ⌘⇧Enter (Ctrl+Shift+Enter on other platforms) to maximize the focused pane; press it again to restore the split layout.
  - Run project scripts from the command palette to move them to the top of that project's script list. The order is remembered across app restarts.
  - Clicking a terminal in the sidebar now opens it full screen instead of docking it as a card at the top of the screen.
  - **Splits:** Split right-panel terminals into up to three stacked panes or standalone terminals into a grid of up to nine panes using the split button or ⌘⌥D. Drag a sidebar terminal into another terminal to join its split; hover sidebar terminals while dragging to preview them.
  - Press Cmd+Shift+Enter in a focused single-pane standalone terminal to switch between the full-page view and floating card, returning to the previous page when minimized. Split standalone terminals keep using the shortcut to maximize or restore the focused pane.
- `goddard-agent` and its `map` command now default to readable text in terminals and pipes. Scripts that parse JSON responses or errors must pass `--output json`.
- When a task uses a new worktree, Cmd+P can find untracked files linked in that task's transcript.
- **Files:** A repository's `.gitattributes` now steers syntax highlighting — a `linguist-language=<name>` rule colors matching files in the file viewer and in diff surfaces, so a brand-new language can borrow the closest lexer the app ships. Declarations override the extension table, and names the lexer does not know render plain rather than guessing.
- **Sync branch:** The project picker shows ahead and behind counts, lists projects with outgoing commits first and incoming commits second, and keeps recent order inside each group. Press Shift+Enter to sync a project's current branch and keep the picker open; Enter opens its branch picker.
- Press ⌘L (Ctrl+L on other platforms) to switch focus between the main composer and the open side-chat composer.
- Open Markdown file links such as `/path/to/notes.md:42` at the rendered block containing the requested line in the preview.
- Agents can queue native builds, virtual devices, and shared desktop input with `goddard-agent resource`, using shared capacity across Goddard projects under the same OS account; raw launches still require cooperative coordination.
- Remember the last access mode separately for each project, and restore it after restarting Goddard or when starting another task in that project.
- Local Codex, Claude, Amp, Pi, and ACP tasks reclaim idle providers before pausing active work under memory pressure; the default 4 GiB budget allows larger tasks while the host has headroom.
- The sidebar no longer lists tasks on a remote host that has never connected this session; once a host has been online, a later drop keeps its tasks visible with an unplug indicator instead of an Offline label.
- **Temporary chat:** In the Cmd+N picker, choose **New chat** for a regular projectless conversation or **Temporary chat** for an incognito one. Both appear above **Recently used**; the first recent project is selected when the picker opens, and the row shows its ghost icon.
- Steers sent while a reply is streaming now appear as pending messages at the end of the transcript — below the working indicator — instead of occupying the follow-up queue above the composer.

### Experiments

- **Boss**
  - **Approved plan delivery:** Boss employees assigned an approved plan receive its exact frozen text inside their execution input alongside the implementation brief — no review turn or acknowledgement line. The attempt shows Preparing, Delivered, or a specific blocker; all approved plans up to the 256 KiB approval limit are supported on qualified local runtimes; unsupported runtimes block predictably, and retries redeliver the same approved revision while preserving existing work.
  - Boss approval now freezes the reviewed text, and implementation assignments stay bound to that approved revision. Draft plan assignments require explicit read-only research.
  - **Boss:** Approving an archive request now reports by name any task that could not be archived — for example one already archived or removed while the card waited — instead of silently skipping it, and a repeated answer to a settled request is safely ignored.
  - Archive pending employees from the sidebar using the archive button shown on hover or keyboard focus; their queued work is cancelled.
  - Boss messages no longer fail because the active chat was archived; the daemon restores that chat automatically while keeping retired conversations archived.
  - Archived Boss employees stay out of the sidebar until resumed; resuming restores their existing transcript and workspace.
  - Archiving an employee still queued to start now removes it from the summon queue — it previously stayed queued and could launch into an archived task.
  - The Boss avatar style picker includes Mascots — mascot logos from ipaslogo.com, downloaded once into the app's data directory the first time the style is used. Picking it needs network access; other styles still work offline.
  - The Boss avatar style picker includes Gaze, Moods, Line Face, Agent Avatars, and Avvvatars. Gaze is the default for new identities.
  - Choose one avatar style for the Boss and all employees in Settings → Appearance. New face keeps the selected style while giving that identity a new face.
  - **Boss Brain:** Opening a Boss's Brain page now hides the right panel instead of showing the boss chat's strip; the panel returns as it was when you leave the page.
  - **Employee chains:** Run ordered employee steps with verified artifact access and workspace handoffs. Each step passes its result to the next employee, pauses for uncertain evidence, and reports once when the chain completes; failed launches can retry from a verified fresh workspace. Reports identify what started the Boss turn even after the employee has retired.
  - Create or revise Boss chain steps using an exact project name or registered root path, with ambiguity errors and canonical project identities preserved across retries.
  - **Boss chat `/clear` command:** Type `/clear` in the Boss chat to reset the conversation — a fresh chat takes over with no transcript carried over, and retired Boss chat sessions are removed. Previously delivered or queued employee notifications stay dismissed, including after restarting Goddard. Employees, planning sessions, and memory are untouched.
  - Inspect the complete Boss command contract with `goddard-agent boss --schema`, including typed inputs, scripting routes, role limits, and structured summon options.
  - **Cli guidance:** Agents now learn the canonical `goddard-agent` invocation grammar — command paths, positionals, and flags — in session instructions, task messages, handoffs, and the Computer Use skill; retired whole-operation JSON examples no longer appear, and payload attempts fail with a targeted `--help` hint.
  - Discover Boss capabilities with `goddard-agent boss --help`: complete local help, family guides, role limits, and canonical command usage remain readable when piped. Whole-operation JSON invocations now fail with guidance to use command paths and flags.
  - In Boss chat, press ⌘J to open a terminal, matching ⌘T; elsewhere ⌘J still focuses the terminal panel.
  - **Collapsed group avatars:** A collapsed employee group in the sidebar — Building, Helping, or Employees under a boss — now shows small avatars for up to four of its non-expired members right in the group header, with "+N more" counting the remaining non-expired members.
  - Clicking a commit hash in the Boss chat transcript opens that commit's diff in the right panel's Review tab, pinned to the named commit.
  - Boss project mentions now put recently referenced projects first when matches are otherwise equal, while stronger name matches stay ahead.
  - On an employee’s page, use the composer’s Send-to menu to message or steer that Employee, or switch back to Boss. A missing target refuses the send instead of redirecting it.
  - Boss employee assignments relay your request with less expansion and rely on employee personas and project context instead of repeating setup instructions.
  - **Boss:** From Boss chat, `goddard-agent archive` can now propose archiving a task in any project, not just the Boss workspace — the request card names each task's project, and your approval is still required before anything is archived.
  - Press ⌘W while viewing a deliverable in Boss chat to return to the chat; ⌘W keeps its existing behavior elsewhere.
  - Clicking a local Boss deliverable that is a directory, unsupported file, or unavailable file opens it in Finder without changing the current app view. Previewable files keep opening in Goddard.
  - Back from a Boss deliverable preview returns to the chat or planning session you opened it from, and Forward reopens the same deliverable.
  - **Deliverable multi select:** Deliverable rows in the sidebar join the multi-selection: ⌘-click toggles rows in, ⌘⇧-click selects the range, and the row menu's pin, sweep, restore, archive, and remove actions batch over every selected deliverable — ⌘⇧A archives and ⌘⌥P pins or unpins them too.
  - Markdown previews of Boss deliverables open at the beginning of the document and keep your reading position while you read, search, or receive content updates.
  - An open deliverable's title, file name, and preview controls now live in the window's top bar beside the navigation buttons, replacing the separate file header row and the "Goddard Boss" identity that crowded it.
  - **VoicePad:** A deliverable's preview page gets its own VoicePad — press to talk or open the pad there and its text belongs to that deliverable, never the Boss chat's underneath or a sibling deliverable's. The pending-prompt queue also tucks away while a VoicePad is open so the pad's card stays flush with the composer.
  - **Boss:** the sidebar's Deliverables group header gains a hover-revealed button that opens the full Deliverables list in the Boss brain; it also takes keyboard focus, so Tab reaches it without hovering.
  - The sidebar's Deliverables section now sits above the Boss block with a gift icon and the same label style as the action rows, and a published deliverable keeps its row for a day instead of twelve hours.
  - The Deliverables sidebar header shows an unread dot while collapsed when a listed deliverable has not been opened or was republished since it was last viewed.
  - **Boss:** Devin employees on required plans now count delivery only after the provider accepts the submitted input — a rejected or failed send blocks the attempt and keeps the brief instead of falsely showing Delivered.
  - Fixed duplicate employee finish and blocker reports reaching the Boss: a report parked behind a busy supervisor could be delivered twice when a daemon restart or a competing delivery pass replayed its queued copy before the first steer landed.
  - Reduce the chance of provider compaction in long Boss conversations by rotating after context usage passes 75% of the provider-reported context window.
  - **Employee attention:** Flag Boss employee summons for follow-up. Finished employees show an unread dot that clears on open; flagged rows stay on the sidebar until unflagged or manually archived. Cmd/Ctrl+Shift+U toggles attention; Automations moved to Cmd/Ctrl+Alt+Shift+U.
  - Switch the composer from Boss to Employee in that employee’s chat and send a prompt to start queued work without waiting for model slots; hardware reservations and launch prerequisites still apply.
  - On an employee's page, the composer's Send-to menu now lists only Boss and that chat's employee — labeled "Boss" and "Employee" — instead of the whole roster, and a send can only reach one of those two.
  - Finished Boss employees now appear by their most recent completed turn, with the newest completion first; queued and working employees keep their existing order.
  - Boss employee model switches now retain the selected provider, model, and effort after client saves, live updates, and reconnects.
  - Employees can read Boss plan documents under `plans/` — such as an approved design handed off for implementation — without needing the file pinned to their persona.
  - Holding Alt in the Boss sidebar shows an employee's project beside their name, with the project shortened first when space is tight.
  - **Employees:** The Employees tab now shows each employee’s project beside their name, with the relative time on that same line.
  - Boss employees now group under Building for lasting changes and Helping for research, reviews, checks, monitoring, and chores. Choose purpose when assigning work; older unclassified employees remain visible under Employees until explicitly classified.
  - Employees now contact Boss during work only for blockers that require supervisor or human action; routine results arrive in their final reports.
  - Resume a stopped or interrupted Boss employee in place, keeping its existing transcript and workspace.
  - **Boss:** employees can run `goddard-agent search` to search task transcripts inside their assigned project — sibling tasks and earlier employee runs included. Other projects stay out of reach; only the boss still searches across every project.
  - Arrange Boss employee sidebar rows into two lines so names, roles, project context, and activity time are easier to scan.
  - The Boss Employees tab and expanded outcome rows no longer show model and reasoning details or a Resume button, employee chat headers no longer show Resume, and outcome employee rows no longer repeat each employee's job title.
  - Keep employee job titles truncated alongside worktree markers and last activity on one detail line in the Boss sidebar.
  - Hover an expired employee's sidebar row to reveal an Archive button that removes it from the list; the employee stays in the Boss page's Employees history.
  - Fixed prompting or steering a finished employee failing with "Could not start the agent" — the message now re-enters the employee in the summon queue and resumes its existing transcript and workspace once a slot opens.
  - Switching a finished or failed Boss employee’s model now resumes its existing assignment through capacity admission with the selected provider, model, and effort.
  - Boss preserves messages sent during a stalled session refresh and reports delivery failures instead of silently losing the prompt.
  - Fixed relative file references in Boss chat so clicking one opens the referenced file in the right panel.
  - Boss chats keep their selected model and reasoning effort instead of using Jev's automatic model or per-turn effort routing.
  - **Boss:** Gaze-style avatars no longer hop. The face stays put while its eyes glance around and blink — on sidebar rows, employee cards, and the employees page — and everything stays still when Reduce Motion is on.
  - Boss chat can send prompts and use its CLI again without waiting for unfinished provider safety checks. Frozen refreshes and compaction incidents still hold queued work until replacement safety checks pass.
  - The Boss session no longer displays a context-compaction warning while its existing refresh process continues.
  - **Earlier-chat annotations:** The Boss chat's loaded earlier-conversation rows support text annotations — select a passage in a previous session's reply and choose Add to chat to stage it with the same input used for other transcript annotations. The sent message carries the source session and message for the Boss to trace back.
  - **History scroll load:** Scrolling to the top of a Boss chat now loads the previous rotated conversation on its own — no need to activate the "Load earlier conversation" control first. The view stays anchored on the messages already on screen while older ones fill in above, and the control remains as the retry after a failed load.
  - **Boss history search:** Agents can run `goddard-agent history search` to find retained work — task transcripts, employee sessions (expired and retired included), and earlier Boss chats — by natural-language terms plus project, person, date, and source-kind filters. Each hit carries an evidence excerpt and a source the agent can open; a coverage block reports exactly what was searched, what the result cap cut, and what the caller's access excluded. The search is read-only and never revives or unarchives a record.
  - **Boss History search:** The Boss page's Employees → History view can now find retained work — ordinary tasks, employees (expired and retired included), earlier Boss chats, and planning sessions — by topic or person, with project, source-kind, and date filters. Hits show the matching excerpt, source, project, date, and archive state; a footer reports exactly what was searched and offers Show more when results are capped. Opening a hit lands on the matched passage and never resumes or unarchives the record.
  - Reduce Boss background CPU usage when many retired employees are present.
  - Boss corrections and followups now reach an employee’s active turn immediately, including prompts sent with explicit queue delivery. Employees waiting for capacity still wait for admission.
  - Keep temporary Boss instructions through chat refreshes with source-backed pins, release conditions, automatic outcome settlement, and an Instructions page for review and editing. Boss also receives a compact current work brief while older transcripts remain available on demand.
  - Employee resource reservations accept a brokered Linux VM by name — `exclusive:["linux:<name>"]` with `resident_devices:1` — sharing the single resident-device slot and same-name exclusivity with iOS and Android reservations.
  - Expand long recorded memories directly in Boss and employee transcripts with Show more and Show less, and undo a recording from its card.
  - **Boss Brain:** Memory Records rows now take notes — pick a row's note affordance or select an exact passage in its text to pin feedback, and pending notes gather at the bottom of the Memory page for review and editing before they go. The page's own composer sends them to Boss as context through the same submission path as everything else; nothing changes in memory until Boss decides what to do with them.
  - **Boss employees:** The shared memory guidance in a task's first prompt now states the session's actual bucket access — the project bucket plus any granted buckets — describes append-only correction and failure semantics, and re-delivers when an employee's grants change between turns.
  - Browse accessible memory notes in one Memory Records feed on the Boss Brain page, newest first. Search record text, project, or bucket, filter by project, and send corrections to Boss from each row.
  - **Boss Memory:** Memories recorded by the Boss or an employee now leave a compact card in that session's transcript — the note's text with its bucket and recorder — that stays visible outside the turn's work fold. Each card's Undo button removes the note from its bucket and settles the card to a Removed state; clicking the card opens the Memory page. Agents can also retract a note with `goddard-agent memory retract NOTE_ID`.
  - Boss chat `@` mentions now put matching projects first and omit memory files.
  - **Merge submit:** `goddard-agent merge submit` now refuses to land when the QA branch is checked out in more than one worktree, or when the submitting worktree itself sits on the QA branch, instead of fast-forwarding whichever checkout it found first.
  - Completing a Boss outcome now stops its assignments still queued to start — they previously stayed queued forever. Finishing employees can start after failed sibling assignments settle and pending handoffs are resolved; unresolved failures still prevent automatic outcome completion.
  - **Outcomes and assignments:** Boss can coordinate durable outcomes through bounded employee assignments, with assignment history preserved across employee retirement and app restarts. The Tasks tab groups expandable outcomes by status; successful finishing assignments complete quietly, while failures and unfinished handoffs need attention. Open outcomes without active work receive a batched reminder after 15 minutes, then at most daily.
  - **Boss:** the command palette gains a Search employee chats command (shown while the Boss experiment is on). It lists recent employee chats — expired, retired, and archived included — from the last 3 days, narrows them by name, job, or message text, and lands on the matched passage without unarchiving the record. The window is adjustable under Settings → Experiments → Boss and employees, from 1 to 30 days or Off.
  - **Boss personas:** Shipped persona default updates now flow into customized roles automatically — a shipped default persona is its shipped base plus whatever you appended, so a new shipped revision swaps the base beneath your text instead of waiting on a review. Persona settings edit only the appended customization for shipped roles; resetting a default clears it, and the boss still reports each update once in its next turn.
  - **Boss personas:** If an upgraded install cannot tell which saved role is the shared Employee base — several candidates survive and none provably matches a shipped default — Goddard now asks you to pick it in Settings → Boss → Personas instead of guessing. Employees cannot be summoned or resumed until you choose, and every candidate's instructions, permissions, icon, and pinned documents stay exactly as saved.
  - Every Boss employee receives the shared Employee base instructions followed by its role. Summoning without a persona uses Employee alone; missing roles fail explicitly, and Boss cannot be assigned as an employee persona.
  - Compare Boss and Employee persona instructions with their shipped defaults in Settings → Boss → Personas, and reset appended customizations with Undo.
  - Boss persona names are now unique, shipped roles recover without duplicate seeding, and unused custom personas can be deleted from Personas or the Boss CLI. Shipped defaults and personas referenced by current or retired employees are protected.
  - **Boss personas:** Persona details in Settings → Boss → Personas now show the instruction layers an employee actually receives as a labeled bullet list — the inherited Employee base, the role's shipped default, and your appended customization, in the order they are composed. Only the customization layer is editable; the inherited and shipped layers are read-only.
  - Boss personas can default new assignments to Building or Helping; explicit assignment purpose takes precedence, and existing employees keep their purpose.
  - ⌘N project picks no longer open a queued employee's task that happens to share the project — a pick always lands on a real New task draft now instead of reusing a boss-owned session that only looks unstarted.
  - ⌘N on the boss chat: picking a project or "No project" now reliably lands on the New task page; previously a still-pending open of the chat could snap the view back right after the pick.
  - With Wireframes enabled in Settings → Experiments, open a planning session’s Plan panel and switch to Wireframe to preview its companion design as it updates. Missing companions stay hidden; invalid designs show an error without affecting the document.
  - Plan documents a planning session publishes no longer list in the sidebar's Deliverables group or the Boss page's Deliverables tab — the plan stays reachable through its planning session and the Plans tab. Other deliverables are unaffected.
  - Boss employee instructions and CLI help now explain that verified approved-plan delivery does not require a separate employee acknowledgement; existing assignment restrictions still apply.
  - Finalizing a planning session interrupts the current Boss turn and takes priority over employee notifications and queued employee or user prompts.
  - Fixed the plan document preview keeping a stale copy after a planning session rewrote its plan — the plan tab and the Boss Plans detail now refresh on every write.
  - Planning session replies can now be selected and annotated from the transcript, with the quote attached to the planning discussion.
  - Planning sessions now mark independent work that can run in parallel and reserve dependencies for real prerequisites or shared-state constraints.
  - Draft planning sessions now list under a collapsible Planning group beneath their boss in the sidebar, and each row names the project it is planning for instead of a generic Planning label.
  - **Boss project discovery:** `goddard-agent boss projects list` shows every registered project's canonical id, name, path, and temporary status, and `boss projects resolve` pins one selector — an id, exact name, or absolute root path — to its canonical record. Unknown, ambiguous, malformed, or temporary selections fail with a stable code and a concrete correction instead of silently picking a project. The Boss context digest now shows each project's id alongside its name and path; employees cannot read the catalog.
  - Boss chat prompts no longer stall forever when they mention an ongoing instruction — the send used to wedge the daemon's Boss lock.
  - **Boss chat:** Provider switch handoff instructions stay hidden from the transcript while the provider still receives them.
  - A queued Boss employee’s transcript ends with its wait reason, queue position, and a Start now button that bypasses model capacity limits; hardware reservations and launch prerequisites still apply.
  - Queued employees stopped, archived, or removed before a daemon restart now stay stopped — a restart could previously launch them anyway. A queued employee whose project folder was deleted also expires instead of sticking the queue.
  - Show an hourglass on collapsed Boss employee groups when their employees are queued; show the spinner only while work is running.
  - Boss session refreshes no longer replay employee notifications or "no active assignment or waiting reason" reminders that a retired chat already received.
  - Boss chat now keeps its scrollback and current position when its session refreshes, without reopening the chat or leaving the page you are viewing.
  - Boss employees keep internal investigations in supervisor reports and publish deliverables when you ask for an artifact. Markdown deliverables open in reading mode independently of your file editor preference.
  - Boss delegates codebase research and completion checks to employees, requiring reported evidence before calling work complete or behavior verified.
  - Resuming an interrupted employee now runs its "verify your partial work" check before the follow-ups queued while it was down — the queued prompts still deliver afterward, in order.
  - Resumed employees return to the sidebar immediately, even when waiting for capacity after being archived; queued groups show an hourglass, and admitted employees show their new startup status.
  - **Boss:** Employees and chain steps no longer fail when a provider reports a transient error it flags as retryable — a Devin rate-limit wave, for example — the turn retries in place on a short backoff instead of expiring the employee or pausing the chain. A provider that keeps failing still reports the turn failed after the bounded retries run out.
  - **Boss:** Typing an "Add to chat" comment on a transcript excerpt no longer loses the draft or its highlight when the Boss chat rotates mid-edit — the annotation carries to the refreshed chat and still ships with your next message. The comment editor also stays visible while the refreshed chat is loading.
  - An unsent message drafted in the Boss chat now survives session rotation — the text, attachments, and annotations carry over to the replacement chat instead of staying behind on the archived one.
  - Messages sent from an employee’s page or a deliverable’s preview reach the active Boss chat after a session rotation, even before the app receives the update. Failed sends preserve the draft.
  - Boss requests a fresh chat after settled context usage crosses its threshold, without waiting for the provider’s prompt cache to expire. Replacement activation still requires qualified runtime safety checks.
  - Boss chat transcripts hide the injected session rotation context from user messages.
  - Follow-ups queued in Boss chat remain queued across a session refresh and send in order once the replacement is ready; stopping Boss keeps them parked.
  - **Rotation start timeout:** Fixed Boss chat failing to start or send while a session refresh was retiring the previous chat — a stalled provider teardown no longer blocks Boss commands for minutes, and the chat now reports a clear retry-able error if a Boss operation is still in flight.
  - Delayed or paused Boss session refreshes show their status above the transcript, with a concrete cause and Retry refresh action when paused.
  - **Boss session refresh:** Fixed Boss chat leaving the user on its archived session after a refresh — the chat now follows the replacement automatically, whether the refresh lands while the chat is on screen, under a Boss page or deliverable preview, or while a navigation was in flight.
  - **VoicePad:** A VoicePad open on a Boss chat now survives session rotation — its transcript carries over to the replacement chat, landing muted, instead of staying behind on the archived one.
  - Fixed tasks and Boss employees losing follow-ups or access to task tools after a provider restart or model change. Failed launches release their resources, and providers that connect or exit immediately keep their first events.
  - Boss scripts now return compact mutation acknowledgements and a state digest, preventing large history from reporting an accepted operation as failed and stopping later script operations.
  - Boss scripts: `op(#{...})` calls that return the full boss state — like `resolveHandoff` and `attachPlan` — no longer fail with "Size of object map too large" once the daemon's records grow past a fixed property budget.
  - Fixed Boss chat scrollback dead-ending partway through earlier conversations: a retired conversation could lose its archived flag and get rejected, leaving older pages behind a retry that could never succeed.
  - **Session refresh safety:** Boss refreshes pause when replacement safety or delivery cannot be verified. Messages and employee results stay saved, and uncertain handoffs cannot silently retry. Current providers remain unqualified for replacement activation; ordinary Boss and planning conversations can still run.
  - **Setmodel effort default:** Fixed `boss employee model` leaving a switched employee on its old reasoning effort — switching provider or model without naming an effort now lands on the new model's catalog default (a rung packed into the model id is honored too) instead of silently keeping the provider thread's stale level.
  - Show the number of terminals and recent deliverables beside each collapsed group in the sidebar.
  - Find recent Deliverables beside Terminals in the sidebar utility group, above the Boss section.
  - Sidebar rows for Boss chats, employees, planning sessions, and deliverables now drag into the current chat — the drop stages the same reference chip an `@` mention would.
  - Employees summoned by planning sessions and employees that do not finish a task or chain now appear beneath a collapsed Errands sidebar header, with counts and unread attention; expand it to browse their work.
  - Boss sidebar groups sit closer together when collapsed and keep more separation when expanded.
  - Sidebar task and Boss deliverable navigation now gets priority over background daemon requests and transcript traffic.
  - **Boss sidebar open:** Fixed clicking the Boss in the sidebar sometimes doing nothing during a chat refresh — a click mid-refresh now waits for the daemon's answer or lands on the replacement chat, instead of dying on the retired session or being dropped because the selection moved underneath it.
  - Align employee status and archive controls with the employee name in the Boss sidebar.
  - **Boss:** Employee personas now ship four built-in specialist roles — Researcher, Feature Developer, Bug Investigator, and Verifier — selectable like custom roles when summoning. Each layers its method on the shared Employee base, gets its own revision-tracked default instructions, and carries no extra permission grants; customized role text is preserved through shipped updates.
  - Stopping the Boss chat no longer lets queued employee reports resume it immediately; they stay parked until you send the Boss another message.
  - **Boss:** Suggested actions in an employee chat now name the employee and job title before the action, so the request stays clear when sent to that employee.
  - **Boss employee authority:** `goddard-agent boss summon --boss-authority` (or `bossAuthority` in scripting) grants an employee Boss-level operation authority for that admission — Boss-authorized operations accept its credential while human-only actions still refuse it. Boss or human callers only; the grant is fixed at summon, cannot be passed on or added by later edits, and ends when the assignment does.
  - Employee summon cards now appear in the Boss chat the moment the Boss summons them, instead of only after the transcript reloads.
  - Boss summon now returns working only after dispatch completes and queued only with a verified blocker. A confirmation timeout identifies the accepted employee, allowing inspection or a retry with the same request ID.
  - Employees can message their supervisor with `goddard-agent steer-supervisor` without a task ID; updates steer live work or start a new turn immediately instead of waiting in a prompt queue.
  - **Boss task attempts:** Expanding a Boss task in the Tasks tab now shows a full employee card only for each assignee's current attempt; earlier retries collapse into one-line history entries that still name the verdict, cause, and time — so repeated plan-delivery retries no longer fill the tab with duplicate "Open plan" and "Retry plan delivery" controls.
  - **Boss:** The Tasks tab folds tasks untouched for more than a day behind each group's "Show more" toggle, and each group always keeps at least its leading task visible.
  - Filter the Boss Tasks tab by outcome title and project, with “All projects” selected by default; searching expands matching groups and reveals older matches.
  - In the Boss chat's Tasks tab, outcome rows hide assignee names, avatars, and pending wait reasons; expanded employees match sidebar rows. Expanding or collapsing an outcome preserves the scroll position.
  - Keep the Boss Tasks tab open in chat by default; it stays in the tab strip when you close other tabs.
  - Open published deliverable links from Boss or employee replies in the right-panel preview, including links to the original source file in older messages.
  - Boss waits until your queued prompts finish before delivering employee notifications, and keeps those employee prompts out of the prompt queue UI.
  - Queued employees appear in a separate Waiting group after Helping, which hides when empty.
  - Employees stay visible in the Boss sidebar while switching workspaces instead of appearing expired.
  - Employees no longer appear in the composer’s `@` autocomplete, including side chats.
  - Open the Git panel in an employee chat to review and manage that employee's worktree when the Git panel experiment is enabled.
  - Archive an eligible planning session from its sidebar row without opening the plan; right-click and ⌘⇧A remain available, and archived plans stay out of Settings → Archived chats like other Boss sessions.
  - A deliverable's preview page offers the same right-click menu as a chat message — Copy Selection, Search with Google, Copy Message, and Send to Friend — acting on the published document's text.
  - The Goals panel now groups employee work as Pending, Blocked, In progress, and Finished — Pending starts collapsed, collapsed groups show a muted row count, and blocked or needs-attention tasks collect under Blocked.
  - Remote Boss rows now show the configured machine name beneath the Boss name, so you can tell which machine owns each Boss and its employees.
  - Boss messages in employee transcripts and task previews now show the Boss avatar and name above the message.
  - In boss chat, file and commit references in a reply use the project named by that prompt when it includes exactly one project chip.
  - **Chat code run project:** Running a code block from a Boss chat reply now runs it in the project the reporting employee worked in — or in the project the message's paths point to — instead of always using the Boss's own folder, and asks which project when it cannot tell.
  - Resizing the deliverable preview now remembers its width separately from the Boss chat panel.
  - Viewing a deliverable hides the Boss chat's right panel; returning to chat restores it.
  - While a deliverable's preview page is open, the sidebar's Boss row no longer stays highlighted as selected — the deliverable's own row carries the selection instead.
  - Boss steering prompts stay queued if their chat rotates before the provider acknowledges them.
  - **Topbar controls:** The boss chat's top bar no longer shows the 'Open project in…' button or the environment info button; those controls target employee workspaces, not the boss's own session.
  - Keep the sidebar toggle, unread bell, and back/forward controls available in the top bar while viewing a deliverable or Boss Brain page with the sidebar hidden.
  - **Employee model reconfigure:** Boss employee model changes now apply mid-flight as one step — the open turn stops cleanly, the new provider/model/effort applies, and the employee resumes its assignment — and intentional stops no longer mark the turn failed or interrupt the supervisor chat.
  - Cmd+C now copies selected text from Markdown deliverable previews and file previews.
  - Focusing a task or the Boss chat no longer drops the app's connection to the Goddard daemon when several large transcripts are waiting to be saved.
  - **Deliverable annotations:** Option-click a block in a Markdown deliverable to open its annotation editor and attach the comment to your next chat message.
  - Selecting text on a deliverable's preview page offers Add to chat and opens the comment editor — the floating controls were unreachable there.
  - Employee sessions now offer the same right-panel tabs as regular tasks, while Goals stays exclusive to boss chat.
  - Hide pending or blocked outcome rows in the Tasks panel when their employee session is archived.
  - Finalize a plan directly from its planning session. Agent requests require your explicit answer on the Boss chat before the plan freezes and implementation begins.
  - Planning sessions now keep their design documents in Boss files instead of project worktrees, so plans survive worktree cleanup.
  - Fresh employee summons prefer initials not already used by current or recently finished employees.
  - ⌘S in a boss chat no longer opens "Sync branch…" on a "not a repository" error — a resolved workspace that isn't a Git checkout now asks which project to sync, same as having no repository context at all.
  - Removed the inferred project label from Boss prompt footers, which could imply project context had been attached.
  - Employee transcript reads preserve command and file-read evidence for at least 48 hours after expiry, and long tool arguments no longer hide the output.
  - Boss chat now combines employee finish notices that arrive during the same response into one collapsed completion group.
- **Sessions**
  - With Wireframes enabled in Settings → Experiments, task agents can run `goddard-agent wireframe PATH.wireframe.json` to validate and open designs. Task-file and planning previews shrink to fit the panel width; background-task previews open when selected.
  - Automatically play the next queued voice briefing after the current one ends, with a short pause between briefings.
- **Sidebar**
  - With the experimental quick-action dock on, the sidebar's bottom-left strip shows a cluster of mini dock orbs instead of the settings and keyboard-shortcut buttons while the dock is hidden; hovering the strip still raises it.
  - With the experimental quick-action dock on, its button artwork and glyphs are decoded at startup, so the first raise paints instantly instead of popping images in as they load.
- **Composer**
  - Approval requests stay clear of suggested actions, VoicePad transcription bubbles, and floating turn-status markers above the composer.
  - Enable Composer dictation in Settings → Experiments to record speech and insert an offline Whistle transcription at the caret on Apple silicon Macs; the first use downloads the model. Recording continues until you stop. Disabled by default.
  - **Voicepad shortcuts:** In the VoicePad scratchpad, ⌥M now opens or resurfaces the pad when it is closed or hidden and keeps its mute-toggle meaning once the pad is up. Escape peels off the discard confirmation, a selection or caret, and an open annotation box first, then hides the pad — the transcript keeps, and the former Cancel pill is now Discard, still the only destructive path. While the pad is up, the suggestion chips and floating action buttons above the composer stay out of its way.
- **Transcript**
  - The **Go fast** speed reader is now an experiment opt-in — turn on Speed reader under Settings → Experiments to keep the right-click entry on assistant replies and Markdown previews.
  - **Help requested marker:** With turn status markers on, a reply that needs you to do something outside the chat — run a command, grant a permission, change a setting — now shows a **Help requested** chip under the response, plus a "Done — continue" suggestion to resume once you've handled it.
  - Voice briefings now default to a single sentence under 20 words stating the agent's current status; saved custom instructions stay unchanged.
  - While a voice briefing plays, its headphones icon stays in the response footer instead of also appearing beside the turn in the transcript rail.
- **Settings**
  - **Custom MCP servers:** Add your own MCP servers on the Integrations settings page — a stdio command or a remote HTTP endpoint, scoped to the providers you pick. Remote calls ride the local proxy so configured headers stay out of provider config files.
  - **VoicePad:** Enable double-clicking the blank chat margins to show or hide an open VoicePad. This setting is off by default.
  - Choose a voice name or ID for each voice briefing speech model in Settings, including custom models; clearing the field restores the model’s default voice.
- MCP integrations: tools from connected services that stream their responses no longer hang or fail in agents, and an unreachable service now reports an error instead of leaving the agent waiting.
- **Stable runtime:** a runtime-confirmed model or effort change now reaches the sidebar and task detail without a refresh — confirmed selections are fenced by a durable activation mark so stale event replays and out-of-date client saves cannot resurrect a superseded pick.
- **Voice briefings:** Automatic playback now waits for you to arrive at a chat with an unread off-screen completion — a reply that finishes while you're already reading it never speaks later. A new "Eager voice briefings" switch (on by default, under "Automatic playback") prepares the summary and audio while you're away so arrival can play immediately; turn it off to generate only when you open the chat. Background-window playback is retired — the "Auto-play while unfocused" option is gone.
- **VoicePad:** Dictating with Alt+Space while an "Add to chat" comment card is open now types the transcript into the comment field itself, at the caret, instead of a hidden VoicePad pad. The recording indicator still shows in the card while you hold the chord.
- **VoicePad:** The Alt+Space hold-to-talk chord now works while the latest recording's bubble is being edited — pressing it used to type a nonbreaking space into the bubble's field instead of starting a new recording.
- **VoicePad:** Pressing Enter with the VoicePad open and no transcript now sends the text in the composer as expected.
- **VoicePad:** Double-clicking blank space beside the composer now toggles an open VoicePad too — the margin gesture covers the whole chat column, including empty chats. Enable it in Settings > Experiments > VoicePad.
- VoicePad microphones remain recognized through Bluetooth profile switches, and hold-to-talk retries a refused start instead of staying stuck on “microphone unavailable.”
- **VoicePad:** Hold Alt+Space to dictate without opening the pad, then edit the transcription bubble or send accumulated text from the composer. Choose Whistle for offline transcription or keep AI Gateway. Recording continues until you release the shortcut, stop, or mute; failed transcription can retry saved audio. Enable VoicePad in Settings → Experiments.
- The Git panel in a standalone terminal follows its current directory, showing the nearest repository's branch, history, and staging area, or an empty state outside a repository.
- Pause a voice briefing to hear it soften out over about 150 ms.
- **Voicepad render polish:** In the VoicePad scratchpad, the composer's VP button now hides while the pad is open and returns when it closes, hides, cancels, or sends; the annotation box wraps dictated text at its edge instead of running off-screen; and the paragraph dividers follow the Border intensity setting and read a bit more clearly by default.

### Fixed

- **Sessions**
  - Automation webhooks no longer intermittently fail when a trigger request arrives in multiple network packets.
  - Agents now need user approval for each task rename. `/rename` approves one rename; later renames ask again, and manually choosing a title clears any pending approval.
  - Automation run history now survives daemon restarts, queued runs wait for their own prompt to finish, and unsaved outcomes are reported without automatically repeating provider work.
  - Queued messages from other agents now resume delivery when their recipient is idle, even if the sender is no longer active.
  - Managed goals no longer add unread completion markers or play completion sounds for off-screen intermediate turns.
- **Sidebar**
  - Archiving a task with the keyboard shortcut keeps the temporarily revealed sidebar open.
  - Archiving the selected task preserves the sidebar scroll position, moves only enough to reveal the next active task, and briefly highlights its row.
  - Limit background dormant-worktree cleanup so it leaves room for interactive daemon requests after launch.
  - Hovering the window's left edge to peek the hidden sidebar no longer shifts the top-row icons — the sidebar toggle, bell, and back/forward buttons now hold the same position they occupy in the header.
  - Sweeping the task you're viewing into the sidebar's Dormant group now selects the next task in the list instead of leaving the shelved task open.
  - Fixed collapsed sidebar group headers showing both an unread dot and a working spinner at once; unread now takes precedence.
- **Composer**
  - Hide suggested actions whenever the composer has draft content, so they do not compete with writing; while a reply is running, keep only preemptive actions available when the composer is empty.
  - Long prompts in the composer now fade at the edges when they scroll past the visible text area.
  - Save draft, suggested actions, and sticky turn statuses no longer shift the transcript when they appear or change above the composer; queued prompts still reserve space.
  - On the new task page, `@` file suggestions now list the files on the selected base branch when "New worktree" is the workspace, instead of the project checkout's files.
  - Resume turns labeled Partial by Jev with Enter on an empty composer or the submit button’s play icon.
  - **Queued annotation chips:** Queued follow-ups carrying annotations or session and paste references now preview them as compact chips flowing inline with the prompt text above the composer — line breaks included — and clicking one to edit restores the draft with the same chips instead of raw token text.
  - Hovering a queued follow-up above the composer no longer paints its highlight past the queue card's rounded top corners.
  - When a task can no longer accept an immediate steer, the composer keeps the prompt in the draft instead of silently adding it to the follow-up queue.
  - ⌘V in a chat now pastes into the composer even when the field isn't focused, instead of doing nothing. Paste still goes to whichever text field has focus, and image or file clipboards still attach.
- **Providers**
  - Auto model and reasoning-effort routing now judge the benefit of deeper analysis rather than task length or implementation volume, and follow-up effort decisions use the previous turn's context.
  - Fixed Codex tasks appearing to stall with no output when the provider's connection drops — the transcript now shows a single "Retrying the request" row that updates with the reconnect reason instead of silently spinning.
  - Tasks with a goal skip Jev's per-turn reasoning-effort adjustments until the goal is cleared.
  - **Stable runtime:** cancelling a stable-runtime turn no longer lets the next prompt race ahead of the provider — dispatch stays held until the cancelled turn's terminal event is durable, across daemon reloads; an uncertain or unanswered cancellation keeps the hold instead of guessing.
  - **Stable runtime:** long-running Codex sessions no longer stall as resolved approvals and inputs accumulate; the adapter drops provider-resolved native requests and refuses answers to dead request ids instead of writing them into a void.
  - Stable runtime reconnection preserves the original agent CLI grant expiry and blocks expired or stopped-session authority instead of issuing a fresh authorization window.
- **Transcript**
  - Fixed the fade at the end of a collapsed long prompt so it appears at the truncation point.
  - Stopped or interrupted turns without a provider error now say the agent stopped before responding, instead of showing a Codex-specific message.
  - Context compaction notices no longer appear in task transcripts.
  - Returning to a chat you had scrolled up in — while a turn finished in the meantime — now reliably shows the jump-to-bottom button above the composer instead of leaving it hidden.
  - Expanded pasted-text attachments now shrink to fit narrow chat columns instead of clipping at their fixed width.
  - Keep queued prompts' Steer action available while text streams, and show a steered prompt in the transcript until it is delivered.
  - Fixed text selection in agent responses containing tables: dragging inside a table cell no longer collapses the selection or snaps it to the row's first cell, so a short span inside a single cell selects as expected.
  - Long text in Markdown table cells now wraps within its column, while wide tables still scroll horizontally and show a fade at the edge.
- **Panels**
  - In the Tasks tab, blocked outcome rows keep their status without showing the blocker reason; expanding rows hides outcome “waiting on” notes and the “provider exited mid-turn” cause too.
  - Newly opened Markdown previews start at the beginning of the document and keep your reading position while the content updates.
  - Long lines in Markdown file previews now wrap within the available panel width.
  - Maximizing a file tab in the right panel keeps the file tree visible and available to resize or toggle.
  - Errands assigned to a plan now appear in the Goals tab alongside goal assignments.
  - Fixed the right edge fade on horizontally scrolling Markdown tables so it stays at the table viewport's right edge.
- **Terminals**
  - The sidebar's Terminals group highlights only the active standalone terminal, not terminals associated with tasks.
  - **Cmd t split:** Pressing ⌘T on a floating terminal now splits it into a sibling pane in the same group instead of replacing the card, so the running shell stays visible; at the pane limit the chord shows an "at most N panes" hint, and on a maximized standalone terminal it adds the pane and restores the grid.
  - Collapsing the Terminals group in the sidebar now keeps the currently active page open.
  - Copy and paste now work reliably in a full-page terminal: ⌘C copies the grid's selection even while a chat transcript still holds one, and the Edit menu's Copy, Paste, and Select All reach a focused terminal.
  - In a floating terminal, press ⌘W to close the terminal and its shell; press Escape to hide the card while keeping the shell running.
  - Terminals that announce a localhost URL stay visible in the Terminals group, including when the group is folded.
  - Background command output now updates carriage-return progress lines in place instead of displaying repeated redraws.
  - Pinned terminal location labels use the disambiguated project name when multiple projects share a name.
  - Creating a terminal no longer unfolds the sidebar's Terminals group, and the terminal filling the main area keeps a row under the folded group.
  - Fixed terminal apps detecting the opposite light or dark theme when querying the integrated terminal's background color.
- **Navigation**
  - Project search now requires consecutive letters in names or paths, reducing unrelated results while typing in the project picker and “New task in…”.
  - Switch tasks while their conversations load, with a retry option if loading fails; background recovery now yields between batches to keep navigation responsive.
- **Settings**
  - Fixed API keys disappearing without configuring the provider when applying them in Settings → Providers.
  - The built-in “Sharpen complex answers” auto-prompt now starts disabled and is disabled on load if its shipped settings are untouched; edited rules are preserved.
- **Platform**
  - Debug builds keep the app, daemon, and agent CLI together, preventing stale CLI copies after rebuilds and keeping completed runtimes available after build-cache cleanup.
  - Dev channel downloads keep using the last published signed build while a new build is being packaged and published.
  - The Nightly dev watcher (`bun run dev --serve`) no longer quits when a build fails — it reports the failure, keeps the update feed and daemon running, and retries on the next source change.
  - Japanese and Simplified Chinese translations now include recent controls across the app instead of falling back to English.
  - Fixed duplicate project registrations causing project names to expand into absolute paths, including on Windows.
- Split terminal is available in keyboard shortcut settings, and the shortcut reference lists Focus Terminal and Push Base Branch with their current context restrictions.
- Pass a search query directly to `goddard-agent search "your query"`; the existing `--text` and `--file` forms remain available.
- Spinners retry redraws while idle so a missed frame does not immediately stop their animation.
- Computer Use can start or reset its JavaScript kernel after a cancelled call. Connection failures now distinguish disconnects from timeouts and provide a private diagnostic log path.
- Agent commands close their daemon connections cleanly instead of logging a WebSocket reset after successful requests.
- Pressing ⌘N from a focused floating terminal opens a task and focuses its composer for immediate typing.
- Fixed a text field crash when search or annotation highlights became stale after its content changed.
- Fixed Escape sometimes failing to close the command palette or file finder when it was pressed before the picker's search field had taken focus.
- Vertical scrolling over a Markdown table continues moving the transcript, while horizontal table scrolling stays contained until it reaches an edge.
- Agents are instructed to keep memory notes brief and durable, leaving status reports and verification logs in task transcripts.
- The model picker now scrolls smoothly when you drag a favorite model to its top or bottom edge.
- **Microphone consent:** Goddard can now ask for microphone access: signed builds were missing the audio-input entitlement macOS requires before showing the consent prompt, so the app never appeared under System Settings → Privacy & Security → Microphone and dictation could not be granted.
- Resource reservations no longer stay blocked forever when a task ends while its `goddard-agent resource run` workload is still running; Goddard now stops the leftover workload and frees its capacity once it exits.
- A reservation stuck waiting for an unavailable simulator or emulator no longer starves requests behind it: satisfiable requests bypass the blocked head, and `goddard-agent resource status` names what each wait is for.
- `goddard-agent resource` wait messages now name the device or capacity pool actually blocking a request and which reservations hold it, instead of an unrelated task.
- **Restart provider resume:** Fixed tasks failing to resume after an app restart with "Could not start the agent" while the provider CLI was still being detected — the resume now waits for the CLI to be found and only reports it missing if it still cannot be found.
- **Stable runtime:** resolved command tombstones and agent-ingress records can no longer grow without bound — the host refuses new commands and ingress submissions at explicit retention limits instead of accumulating metadata and compaction work indefinitely, while expired identities keep rejecting and unresolved requests are never reclaimed.
- The three-finger trackpad swipe for back/forward navigation now works when the pointer is over a maximized right panel — the gesture previously did nothing there.
- The Tasks tab now scrolls its expanded history and active task sections together, instead of trapping the pointer in separate section scroll areas.
- Temporary chats now show the ghost icon everywhere — the Temporary chip under the composer, the sidebar and header badges, and the command palette — and the chip matches the access mode selector instead of reading as a filled pill.

## [0.15.0]

### Features

- **Sessions**
  - Agents can propose archiving tasks with `goddard-agent archive`, naming one or more tasks in their project and a reason; the proposal shows as an approval card on the agent's own task and nothing is archived until you approve it — approving archives the tasks, closes their side chats, and stops their runtimes like a manual archive.
  - The default Boss now delegates execution and long-running work to employees, tracks what is in flight, and checks their committed work before reporting it complete.
  - Boss chats automatically continue in a fresh session after context exceeds 80% and the provider prompt cache goes cold. A transcript marker identifies both sessions; the previous conversation remains archived, and rotation can be disabled in daemon settings. Previous conversations stay in chat scrollback, with older sessions loaded on demand and turn navigation spanning the loaded history.
  - Employees working on an approved plan now wake their supervisor when they finish, including successful goal work, with the plan queue and blockers needed to continue.
  - Open a queued employee from the sidebar to read the prompt waiting for dispatch, then send the boss a message with that employee attached as context.
- **Sidebar**
  - Finished employees leave the sidebar and release their names after an hour if the boss has not assigned them another prompt.
  - Assign an icon to each Boss persona to show beside its employees' job titles in the sidebar and top bar; a custom employee icon takes precedence. The bot icon stays exclusive to custom commands — it can't be assigned to employees or personas.
- **Composer**
  - New Settings → General toggle "Enter steers the running turn" swaps the composer's Enter chords: Enter steers the draft into the running turn and ⌘Enter queues it. Shift+Enter still inserts a line break.
  - Typing `@` in a boss chat or planning-session composer now offers the roster's employees with their avatars, the planning sessions with a compass, and non-session references — projects, personas, deliverables, memory buckets and documents, and automations — that insert as labeled chips naming the target in the prompt. Sent prompts render serialized references as chips labeled with the target’s short name instead of showing paths and reference syntax.
  - Composers whose drafts go to the Boss — the Boss chat, its planning sessions, and employee or deliverable pages — style the send button with the designed chrome artwork; it appears dimmed until the draft can be sent. Other chats keep the plain filled button.
  - A VP mic button beside send in the composer starts a voice scratchpad: speak and a live transcript builds paragraph by paragraph in place of the chat, with "okay next" starting a new paragraph and clicking a written line or bullet opening an annotation box whose dictation lands as bullets under it — clicking elsewhere commits the open annotation, and clicking a line with nothing on it yet marks where dictation lands next. The transcript is editable in place — drag-select text anywhere in it and it takes the keyboard, typing replaces the selection or Delete cuts it, and arrows or a Tab landing walk a caret that only marks where dictation lands; click back into open space or the composer to type a prompt again. Each chat keeps its own scratchpad: switching chats pauses the one you left and the VP button opens the chat you're viewing, where unmuting resumes it — clicking VP while the scratchpad is up cancels the session. Mute — or ⌥M while the scratchpad is up — turns off the microphone and closes the transcription stream until unmute reconnects, landing any half-dictated phrase as solid text; Hide keeps dictating in the background of the same chat, and Enter sends the whole transcript as one message. Dictation streams the microphone to the `microsoft/mai-transcribe-2-streaming` model through the AI gateway, so it needs a gateway credential and microphone permission. If the stream drops or the service pauses transcription mid-session, the scratchpad reconnects on its own and keeps the transcript. Left silent for four minutes a pad stops on its own — muted, transcript kept — and unmuting resumes it.
  - Finished sentences in the voice scratchpad now pass through the `alibaba/qwen3.8-27b` text model for light cleanup — filler words, false starts, and stutters drop out — once the next sentence starts, so the line you are still dictating is never rewritten. Text you edited by hand is left alone, and the raw words stay whenever the gateway cannot answer. Interim dictation also no longer shows periods in the gray live text; sentence punctuation appears when the text finalizes.
  - The voice scratchpad now marks sentences being cleaned with a small spinner at the end of their paragraph, the recording dot breathes while dictation is live, the hint line bolds "enter", and the Mute pill holds a fixed width across the toggle.
  - The composer's send button now sends the voice scratchpad's transcript, lighting up as soon as the scratchpad holds speech just as it does for a typed draft — previously only Enter could send it.
  - In the VoicePad scratchpad, ⌥M now opens or resurfaces the pad when it is closed or hidden and keeps its mute-toggle meaning once the pad is up. Escape peels off the discard confirmation, a selection or caret, and an open annotation box first, then hides the pad — the transcript keeps, and the former Cancel pill is now Discard, still the only destructive path. While the pad is up, the suggestion chips and floating action buttons above the composer stay out of its way.
  - In the VoicePad voice scratchpad, saying "okay, let's make an edit" while annotating a paragraph turns the rest of that box's dictation into a rewrite instruction — commit with "okay next" or by clicking away and the `alibaba/qwen3.8-27b` cleanup model rewrites the paragraph in place; the instruction never lands as a bullet, and the paragraph stays as-is if it changed since or the call fails. Annotating a bullet now opens a box whose dictation lands as nested sub-bullets under it, up to nine levels deep.
- **Providers**
  - Change an employee’s model while it is running by interrupting its turn; same-provider changes keep the existing conversation and apply in place when supported.
  - OpenCode tasks now run on OpenCode 2.0 — the provider adopts the shared `opencode` background service instead of starting a per-project server, turns survive service restarts, and tasks created under the earlier OpenCode 2 beta provider keep their history and composer preference.
- **Git**
  - Employees working in daemon-managed Git worktrees can submit their completed commits to the configured QA branch with `goddard-agent merge submit`; submissions wait for serialized access, rebase onto the latest tip, run verification, and report the landed SHA. Unrelated untracked files in the QA checkout are preserved; blocked submissions identify the checkout and affected files or Git operation.
  - The boss can retarget a single project's QA branch with the `setProjectQaBranch` operation — employee `merge submit` landings and the review queue for that project use it instead of the daemon-wide setting until the override is cleared.
  - Employee `merge submit` is now opt-in per project: a worktree employee's submission fails with "submissions not enabled for this project" until the boss enables it with the `setProjectSubmissions` operation.
  - The Git panel in a standalone terminal follows its current directory, showing the nearest repository's branch, history, and staging area, or an empty state outside a repository.
- **Transcript**
  - Boss messages in employee transcripts and task previews now show the Boss avatar and name above the message.
  - Boss chat now shows a quiet marker at the top of a turn naming which employee report woke it — a finish, failure, or blocker — and several reports arriving together collapse into one expandable row. Clicking a marker opens the reporting employee's transcript. Replies to employee messages resolve file links and commit references in that employee’s checkout, with the project’s primary checkout as the fallback when its worktree is gone. Employee updates wait for the employee’s message stream to finish before waking the boss.
  - Mermaid code fences in the transcript now render as diagrams; invalid or oversized diagrams keep their selectable source code.
- **Terminals**
  - ⌘T over the boss chat now asks which project the new terminal belongs to — pick a registered project and the terminal opens at its root with keyboard focus. With no registered projects the shortcut keeps its usual directory guess.
  - A terminal the boss opens now appears only in the app window you asked it from, not every connected client.
  - Ask the boss to open a pinned terminal for a dev server or watcher; if its requested directory is unavailable, Goddard uses the selected project or home directory and reports the fallback.
- **Keyboard**
  - Press ⌘L (Ctrl+L on other platforms) to switch focus between the main composer and the open side-chat composer.
  - ⌘= / ⌘− now step the interface, code, and terminal font sizes together wherever the focus is, and ⌘0 resets all three to their defaults. Big Picture moved from ⌘0 to ⌃`.
  - ⌘D "Go to next unread completion" now covers the Boss surfaces too: an unread planning session or an unviewed deliverable can be the jump's target, and a boss chat with unseen replies joins the queue — always last, below every unread task, plan, and deliverable.
- **Settings**
  - Set voice briefing volume and a daily do-not-disturb window in Settings → Experiments → Voice briefings. Automatic playback waits during the window; manual replay stays available.
  - Added a "Keep scroll position when sending" toggle in Settings > General — when on, sending a prompt leaves a scrolled-up transcript where you left it instead of jumping to the new message. Boss chat and other transcripts retain that position even when the last row is offscreen or being remeasured.
  - Choose a speaker for the LibriTTS Piper voice in Settings → Experiments → Voice briefings; new briefings use your saved choice. (macOS and Windows — the Piper engine isn't built for Linux yet.)
- **Platform**
  - On macOS, other apps and scripts can open `goddard://` links: `goddard://new-task?prompt=<text>` lands on a new task with the prompt already in the composer — it never sends itself — and `goddard://task/<id>` links now open that task from outside the app too.
  - Computer Use tasks can ask to attach to a browser's real signed-in profile, so agents can work in pages where the user is already logged in; attaching needs its own approval and the exact app window. Computer Use remains an experimental opt-in.
  - Agents can queue native builds, virtual devices, and shared desktop input with `goddard-agent resource`, using shared capacity across Goddard projects under the same OS account; raw launches still require cooperative coordination. Queued requests leave spare capacity available to other work while preserving earlier requests’ priority.
- Use `goddard-agent` commands with positional IDs and flags for common task and Boss work. Long prompts and file content can come directly from UTF-8 files or stdin; run any command with `--help` or `--schema` to discover its inputs.
- Abandoned planning sessions can now be dismissed: right-click a plan's sidebar row and choose Archive, or select the session and press ⌘⇧A — it leaves the sidebar and stays out of Settings → Archived chats like other Boss sessions.
- Archived employee sessions now show a muted "Archived" chip in the window's top bar when opened from history or search — viewing one no longer restores it, so the roster stays unchanged.
- Manage scheduled automations from the Boss: list schedules and recent run status, create or edit automations, pause or resume them, and delete them.
- The Boss's Brain button now opens the last section you visited. Browse Memory in an expandable tree of named buckets — documents render as Markdown previews, and a read-only Records view lists each named bucket's notes and summaries. Use Ask Boss to correct to send a selected memory to the Boss as a correction request; memory remains Boss-managed.
- The Boss's Brain sections read first now: Personas show rendered instructions and quiet grant metadata with editing behind an explicit Edit action, Employees split into Active and History with inline queue reasons and model details, Plans become one library under Active/Approved/Archived, and Deliverables list the full library under All/Pinned/Dormant/Archived. The Brain header moves rename and new-face into a labeled Identity menu.
- Deliverable rows in the sidebar's Recent deliverables group show an unread dot — the same marker a task gets for an unseen completion — when a deliverable is new or an employee re-published it since you last opened it. Clicking the deliverable clears the dot.
- The boss can publish files and folders its employees produce as deliverables with `goddard-agent boss publishDeliverable`; deliverables appear in a Recent deliverables section above Pinned for twelve hours. Clicking one opens its task — the boss chat with the deliverable attached as context — and a previewable file also opens in the in-app file viewer. Each row carries its age at the right edge like a task row's timestamp, and deliverables can be pinned, moved to dormant, archived, revealed in Finder, or removed from the sidebar through their hover buttons and right-click menu.
- Typing while viewing an employee's task — or after clicking a published deliverable in the sidebar — now commands the boss instead: the composer reads "Use the boss to control this employee..." or "Use the boss to edit this deliverable..." and names the boss next to the model picker, and the message lands in the boss chat with the employee or file attached.
- The Boss now keeps a live map of your projects, tasks, employees, and automations: every message you send it carries a compact overview of what is live in each project, and it can fetch the full snapshot itself with the new `context` operation. With an evaluation backend configured, a context router also attaches that full snapshot automatically to messages that need it, tracking which project holds your attention across the chat. When a routed message had a project in focus, that project shows in the sent message's hover footer beside the timestamp.
- Opened the continuous Boss chat directly from the sidebar, with a private automatic workspace, the shared composer, and an avatar greeting without a project picker.
- The Boss's `search` now spans every project's task transcripts instead of only its own, `project:` filters may name any registered project, and each hit reports its project — so the Boss can find and `read` tasks anywhere on the daemon, not just in the project a chat happens to live in.
- The Boss now delegates waits to employees instead of polling itself — watching a task, waiting on an employee, or rechecking a condition is summoned work, and its own `goddard-agent resource` acquires are refused — so the Boss stays available for your next request.
- A deliverable's preview page offers the same right-click menu as a chat message — Copy Selection, Search with Google, Copy Message, and Send to Friend — acting on the published document's text.
- Boss-published files are now called deliverables: the sidebar section reads Recent deliverables, row menus and composer context use the same name, and the boss's `publishBundle`/`dismissBundle` operations are `publishDeliverable`/`dismissDeliverable` (pin, sweep, archive, and mark-viewed renamed to match). Saved bundles carry over automatically.
- Employee tasks show a ⋮ button after the job title in the top bar that opens the Assignment popover — the brief, persona, model, workspace, access, and resource state the summon recorded — and queued or starting employees show their assignment card instead of the new-task empty state.
- Employees can publish their own work as deliverables with `goddard-agent boss deliverable publish` — the file or folder must live inside the employee's assigned workspace, and it lands in the sidebar's deliverables section like boss-published ones. Deliverable management (pin, dismiss, archive) stays boss-only.
- Boss employee icons now describe the job: summon accepts an icon override and personas carry a default from an expanded icon set, while titles without either choice match work categories — bug fixing, localization, packaging, infrastructure, database — and fall back to a brain glyph instead of a generic person.
- Let the boss switch an employee's provider, model, and reasoning effort for its next turn while keeping the same employee and transcript.
- Supervisors can revive an interrupted employee with `goddard-agent boss resume EMPLOYEE_ID` (or the `resume(sessionId)` eval binding): the employee requeues with its transcript, workspace, and provider cursor intact plus a "verify and continue" prompt, behind whatever follow-ups parked before it expired.
- The boss can run Rhai scripts inside the daemon with the new `eval` operation — one `goddard-agent boss` call batches operations and chains their results, and variables persist between evals for the session. `goddard-agent schema` documents the bound functions.
- The Boss chat opens Goals by default: five recent finishes with Show more directly below, then work in progress and queued assignments. Finished goals leave the list after 24 hours while task history stays available. Each compact two-line row opens its task, where blocked reasons remain available, and preview rows stay fully visible at different UI font sizes.
- Added job titles beneath Boss and employee names; employees receive stable human names from Goddard while the boss chooses their job titles. Distinct role icons — researcher, developer, bug investigator, reviewer, tester, and more — mark employees in the sidebar and window header; the boss's own entries stay icon-free.
- Clicking a previewable deliverable now opens the file on its own page — the in-app file viewer fills the column instead of the boss chat's side panel — with the composer showing the boss's avatar and name, so a message sent from the page lands on the boss chat with the bundle attached. Employee pages keep their composer after the employee finishes: sending there still commands the boss with the employee as context, replacing the "chat with boss" footer. ⌘N now goes to whichever was used most recently — a boss chat you messaged, or the New Task page — and pressing it on the boss chat opens the project switcher, which lists the boss like a project so picking it returns to the chat.
- Planning-session plan documents now take annotations: select text in the plan tab, choose "Add to chat" (or press ⌘L), and the comment ships with your next message as a quoted `@plans/<name>.md` passage with its line range — the same annotation format chat selections already use.
- In a planning session, the **Finalize plan** chip above the composer finalizes the plan in one click — or press ⌘⏎ while the composer is empty; the planning agent's own request to finalize still asks for your approval. Once approval goes out, the session's composer becomes a read-only status card.
- Approving a planning session's design returns you to its boss chat, where a "finalized its design" notice names the approved plan and links back to the planning session while it's still open.
- Plans now carry an ordered work breakdown the Goals panel groups on: finalization seeds the list from the approved document's course of work, and the Boss reshapes it through new `updatePlanItems`, `setPlanItemState`, and `setPlanOutcome` operations. Completed and abandoned plans record audited outcomes (who, when) and reopen to approved; done and dropped items reopen to to-do. `summon` and employee `control`'s new `setPlan` tag assignments to a plan and work item — unknown or finished references fail rather than landing untagged.
- The boss can open dedicated planning sessions through a new `createPlan` operation: each session works like a product designer — thinking through the user experience, flows, edge cases, and tradeoffs — and drafts a design doc under `memory/plans/` in the boss's files, leaving implementation specifics to the employees who build it. Planning sessions run Codex's GPT-6.1-Sol model at medium effort by default. Several plans can run at once, and `finalizePlan` asks the user to approve before freezing the document — the session then stays active for a one-hour grace window, during which it implements the approved design by summoning and coordinating employees, before archiving like any managed task. Pending employee reports no longer block chat history when opening a boss, employee, or existing task from the sidebar.
- Boss memory operations now address projects directly: `goddard-agent boss memory` accepts a registered project name or absolute path via `--project` instead of requiring the opaque `project-<hash>` bucket id, and employees omit the bucket entirely to reach their assigned project's shared bucket.
- Supervisor prompts to a running employee now steer into its open turn instead of waiting for the turn to finish — `goddard-agent boss prompt` and `goddard-agent prompt` default to interrupt delivery; pass `--delivery queue` (or `delivery: "queue"` on the control op) to park a message behind the current work.
- ⌘P file search now works in the Boss chat — it lists the boss's own files (plans, memory, personas) and opens the pick in a file preview. Planning-session documents also moved out of `memory/` into a top-level `plans/` folder in the boss's files; existing documents migrate on the next daemon start.
- The boss can send a finished employee another prompt to bring it back on duty — the employee reappears in the sidebar's working group while it runs, instead of needing a fresh summon for every follow-up.
- Check employee status quickly with `roster`; use `view` when you need the full boss state and employee details.
- The Boss can move a live employee between the primary checkout and a fresh managed Git worktree in one action: `control` with `setWorkspace` stops the employee's current turn, rebinds its workspace (`local` for the project checkout, `worktree` with `baseBranch` for a new worktree), and resumes the same transcript there. A failed switch leaves the employee running in its old workspace.
- Boss and employee rows in the sidebar now show the same status icons as tasks — except the blue unread dot, which employees never carry since a finished turn is their steady state — finished employees report their name and finish time in the fold row, the pickers' slot shows the boss or employee's avatar and name, and employee names in the boss's transcript paint as avatar chips that open the employee's chat.
- Boss and employee sessions no longer duplicate as ordinary tasks in the sidebar — they live only in the boss section and highlight when selected like tasks. Hold ⌥ on an employee row to see its provider logo, model, and reasoning effort; clicking the boss also folds an expanded finished-employee list back up.
- Boss employees now finish silently: a clean completion updates the employee's status in `view` and `context` instead of delivering a prompt that spends a boss turn. Employee turns do not play the completion sound, including when their queued follow-ups finish. Employees can flag a blocker with `reportBlocker` to interrupt their supervisor mid-work and make their finish report — and a new "Always report when finished" persona grant restores prompted finishes per persona.
- A Boss steer that redirects an employee's assignment can now retitle the job in the same action — pass `jobTitle` with the steer and the sidebar row, task header, transcript, and employee list all relabel without queueing an extra prompt or adding a transcript message.
- When the boss summons an employee, its transcript now shows a live card with the employee's name, job title, current status, and their freshest reply line — updating as the employee works, and opening the employee's chat on click.
- Boss summons can pin an employee's reasoning effort with `reasoningEffort`, validated against the resolved model's supported efforts — an unsupported id fails the summon instead of silently running at another effort.
- Boss summon accepts per-field `permissions` overrides for named memory bucket IDs, integrations, delegation, and Computer Use; `control` gains `setPermissions` to revise a live employee's grants without editing the persona.
- Summons no longer fail when model capacity is full: a valid summon is admitted as a durable queued ticket and dispatched in per-boss FIFO order as slots free. Boss-configured `setResourcePolicy` limits now cap each provider+model pair (`liveLimit`, with a `hardCap` reachable only by summons that explicitly ask for burst), and dispatch takes model and host resources atomically through the host broker, so queued employees hold no worktree, runtime, or device claims until they start. Prompts sent to a queued or finished employee park on its ticket and replay when it dispatches. Hold Option over a queued or starting employee in the sidebar or summon card to reveal the model and reasoning effort assigned to its ticket. Cancelling an employee while it is queued keeps the Boss chat quiet.
- Boss summons can now declare the host resources an employee needs up front — `resources: {"native_builds": 1}` for a device build, named `ios:`/`android:` devices with `resident_devices`, or `desktop_input` — and a contested set queues the ticket instead of erroring, so jobs that need a simulator or a build slot can be staffed in one step. The new `setResources` control changes the set on an employee that is already summoned: a queued ticket re-enters admission on it, and a running employee swaps to it once capacity frees without interrupting its turn.
- A boss can group employee summons into a wave by passing the same `groupId`: the daemon reports once when every member finishes, fails, or is cancelled — including waves cancelled entirely — instead of leaving the boss to track each employee's finish.
- Boss and employee sessions show a top bar with the worker's avatar, name, and job title — double-click the name to rename it or the avatar for a new face — and their right panel offers just file previews, Browser tabs, and side chats.
- Made the Boss brain page easier to scan with clearer file controls, editor fields, and permission toggles.
- Summon can now hand a finished employee's worktree to a new employee: `workspace: "adopt"` with `adoptWorktree` naming the path runs the new employee — a different persona and model are fine — in that checkout with its uncommitted work intact, so a dead employee's work in progress no longer requires resurrecting the same session. Adoption only succeeds while the owning employee is finished, failed, or cancelled; a live owner's worktree is refused.
- Boss employees can now be summoned into a dedicated Git worktree — summon accepts `workspace: "worktree"` and `baseBranch`, so delegated work runs in its own checkout instead of the project's primary directory. Bosses are instructed to rely on those summon fields and never create worktrees themselves with `git worktree`.
- Added Boss after Terminals: a persistent boss delegates work to temporary employees, with recent employee chats and a brain page for editing compartmentalized memory, personas, and their permissions.
- The daemon now sheds idle, resumable task runtimes when the operating system reports memory pressure — on macOS, Linux, and Windows — instead of only evicting them after 30 idle minutes. Running turns and queued work are never evicted, and shed tasks reopen on demand.
- Summoned employees now have a larger pool of human names, and Goddard adds an initial when a name is already in use.
- A deliverable's preview page now joins back/forward history like chats and pages — Back or Escape returns to the boss chat underneath — and the boss top bar and prompt queue no longer render over it. The queued prompts reappear unchanged when you return to the chat. The deliverable composer hides the boss turn's stop control and queues prompts behind an active turn, including when you use the steer shortcut. ⌘N from the page lands on the boss chat instead of opening the project picker over the file.
- Ask the boss to open an `http` or `https` page in the boss chat’s right panel; the browser tab appears for the user there.
- Employees can use their project's shared memory bucket through explicit bucket operations, with agent-written summaries and durable original notes; Boss can inspect and add legacy memory files to a named bucket with a dry-run migration command that preserves every source file.
- Planning sessions the boss starts now show in the sidebar directly beneath the boss row — above employees — with the idea being planned as the title and a compass "Planning" subtitle. Opening one puts its plan document in a read-only preview tab, a banner offers to finalize the plan, generic suggested-action chips stay off the planning composer's suggestion lane, and approved plans leave the sidebar immediately and stay readable under a new Plans tab on the boss's page.
- Bosses can build a reusable library of purpose-specific employee personas and refine existing roles as recurring work patterns emerge.
- Opening a transcript search result — a message match in the command palette, or a `goddard://task/<id>?message=<id>` link — now scrolls the task's transcript to the matched message and flashes it, instead of landing on the latest turn and leaving the hit to find by hand.
- Remote Boss rows now show the configured machine name beneath the Boss name, so you can tell which machine owns each Boss and its employees.
- Employees and ordinary task agents can now use `goddard-agent memory` — `overview`, `scan`, `zoom`, `record`, `summary`, and `buckets` — against their session's shared project memory, and new sessions receive a bounded overview of it with their startup context. Boss-only `create` and `migrate` stay under `goddard-agent boss memory`.
- Agents can run bounded browser tasks from a URL, goal, and supplied field values using Jev-selected scrolling, clicks, and text entry. Runs use a new isolated browser profile and report verified completion only when declared checks pass; missing inputs are handed back.

### Experiments

- **Sessions**
  - **[Experimental]** Turn on Boss and employee tasks in Settings → Experiments. The experiment is on in development builds and off in release builds unless enabled. Employee avatars recover from a failed or evicted raster instead of staying on the initials fallback. Employee chats omit Jev turn-status markers.
  - **[Experimental]** Turn on Wireframes in Settings → Experiments to let planning sessions emit low-fidelity screen wireframes beside the plan document. The file viewer previews `.wireframe.json` files as theme-aware elements — they follow the selected theme like real UI. Emitted files are kept while the experiment is off. On in development builds, off in release builds unless enabled.
- **Sidebar**
  - **[Experimental]** With the experimental quick-action dock on, the sidebar's bottom-left strip shows a cluster of mini dock orbs instead of the settings and keyboard-shortcut buttons while the dock is hidden; hovering the strip still raises it.
  - **[Experimental]** With the experimental quick-action dock on, its button artwork and glyphs are decoded at startup, so the first raise paints instantly instead of popping images in as they load.
- **[Experimental]** Added canned speech for the Boss: the `speak` operation voices a message through connected clients while the voice briefings experiment is on, splitting utterances into reusable fragments so generated clips play instantly on repeat. Spoken text is also recorded in the selected session transcript in conversation order. Saved clips stay live for a month after their last replay; once the library grows past a few hundred clips, expired and least-replayed clips are pruned. Pause playback or replay the last utterance from the Boss row in the sidebar.
- **[Experimental]** Enable Composer dictation in Settings → Experiments to record up to 30 seconds and insert an offline Whistle transcription at the caret on Apple silicon Macs; the first use downloads the model. Disabled by default.
- **[Experimental]** Boss voice messages no longer talk over you or play while you're elsewhere in the app. Outside the boss chat, a message waits for you to say "Go ahead" aloud, choose **Open boss chat and play** on the notification, or open the boss chat; while speaking, Goddard listens on-device and pauses between clips until you finish talking. Microphone and speech recognition are used locally only — if permission is denied, messages play as before.
- **[Experimental]** Voice briefings and Boss `speak` can now run fully offline with Piper neural voices on macOS and Windows, with short pauses between sentences. In Settings → Experiments → Voice briefing, choose **Piper** as the voice model, then pick a **Piper voice**; the voice model downloads to your data directory on first use and synthesis runs locally afterward. Hosted voices remain the default, and Piper clips reuse the same caching and fragment reuse as hosted speech.
- **[Experimental]** Voice briefings now default to a single sentence under 20 words stating the agent's current status; saved custom instructions stay unchanged.

### Fixed

- **Sessions**
  - Manually renaming a task now revokes the standing "always allow" agent-rename grant, so a human-chosen title stays human-owned and the next `goddard-agent rename` asks for permission again.
  - Archiving a chat whose employee worktree still holds uncommitted work is now refused with the worktree's path instead of silently discarding it; clean worktrees archive as before.
  - Goal reminders from `/goal` no longer appear in the follow-up queue or the transcript. A prompt you queue now always sends ahead of an automatic goal reminder, and the app only evaluates goal progress once the task is actually idle.
  - Managed goals no longer add unread completion markers or play completion sounds for off-screen intermediate turns.
  - Prompt or steer an expired employee to resume its session and transcript. If its name has already been assigned to someone else, Goddard explains that you need to summon a new employee.
- **Sidebar**
  - Projects that share a folder name no longer render identically in the sidebar and project pickers — two `dev` directories now read `goddard/dev` and `text-coral/dev`, extending to more of the path when still ambiguous.
  - Fresh employee summons prefer initials not already used by current or recently finished employees.
  - Hovering the window's left edge to peek the hidden sidebar no longer shifts the top-row icons — the sidebar toggle, bell, and back/forward buttons now hold the same position they occupy in the header.
  - Sidebar task rows and the selected task's title bar no longer show a Planning phase chip, and the "Hide Planning chips on task rows" setting is gone.
  - Sweeping the task you're viewing into the sidebar's Dormant group now selects the next task in the list instead of leaving the shelved task open.
- **Composer**
  - Inline chips in the composer and sent messages — session mentions and collapsed pastes — no longer draw their leading icon over the label's first letter when the interface font lacks em and en space glyphs.
  - An employee working in a project shows the same project, workspace, and branch chips below its composer as a regular task; the worker's avatar and name now stand in only when there are no chips to show, as on the boss chat.
  - The composer's `@` suggestions no longer include employee sessions; project, file, and other reference suggestions remain available.
  - A planning session's composer no longer shows project, workspace, and branch chips — plans always run in the boss's own workspace, so the pickers' slot now carries the boss's avatar and name instead.
  - The chips and command/mention suggestions that float above the composer no longer cover parked follow-ups; while prompts are queued they rest above the queue card instead.
  - Hovering a queued follow-up above the composer no longer paints its highlight past the queue card's rounded top corners.
  - The chat composer's send arrow stays legible over its chrome button artwork in light and dark themes — the designed light underlay now sits beneath the dark arrow instead of recoloring a single icon per state.
  - When a task can no longer accept an immediate steer, the composer keeps the prompt in the draft instead of silently adding it to the follow-up queue.
  - Hovering a suggested-action chip above the composer — including a voicing briefing's pause/resume — no longer turns the chip transparent; it darkens slightly in light themes and lightens in dark themes.
- **Git**
  - The composer no longer offers "New worktree" or "Move to worktree" for projects whose folder is not a Git repository, where those choices would fail when the task starts. The workspace and branch chips drop out of the composer's footer, and a draft that was already planning a worktree there falls back to the project folder.
  - "Sync branch…" no longer does nothing when it has no repository to work with — run it with no task or project selected and it asks which project to sync, then opens that project's branch picker.
- **Transcript**
  - The boss's own chat and boss planning sessions no longer show turn status markers (Complete, Aligned, Awaiting input, and friends) in the transcript or the floating pill; the verdict chips still appear on ordinary tasks and employee transcripts.
  - Copying part of a message or other markdown text now puts the rendered text on the clipboard; markdown syntax such as `**` or `##` is included only when the selection covers a whole block like a paragraph or list item.
  - Employee transcript reads preserve command and file-read evidence for at least 48 hours after expiry, and long tool arguments no longer hide the output.
  - Long transcripts scroll more smoothly — the app was rescanning the whole session once per visible row on every frame; it now scans once per frame.
  - Returning to a long transcript — most noticeably a busy Boss chat — no longer stalls while settled turns are re-folded.
  - Employee completion updates stay in the boss's context without appearing as system messages in the chat transcript.
  - Interrupted turns now name who ended them — a turn cut short by the daemon, provider, or an expiring employee reads "Interrupted after Ns" instead of "You stopped after Ns", and an interrupted expiry leaves a notice naming the cause.
  - Returning to a chat you had scrolled up in — while a turn finished in the meantime — now reliably shows the jump-to-bottom button above the composer instead of leaving it hidden.
  - Ordered lists in transcripts keep the numbers the author typed — a prompt or message that lists "3, 7, 9" no longer renumbers itself to "1, 2, 3".
  - Transcript reference chips have equal padding on both edges and a slightly wider gap between their icon or employee avatar and label, including chips that open a sent prompt.
  - Keep queued prompts' Steer action available while text streams, and show a steered prompt in the transcript until it is delivered.
  - The response footer's "Generate voice briefing" button and a handful of other controls now draw their icons — the SVGs shipped on disk but were never registered in the app's embedded icon set, so they rendered as blank space.
  - Voice briefing controls sit beside the context gauge, with restart, pause/resume, skip, and a ticking duration. When playback and its queue finish, the transport buttons stay visible but disabled and faded, and the duration hides. Automatic briefings follow the visible idle chat with one waiting clip, and message headphones replay any completed reply and mark the reply being spoken. Briefings no longer keep message footers visible when the message is not hovered.
- **Panels**
  - The right panel's `+` add-tab menu now closes when the pointer leaves both the button and the menu, instead of staying open until a click or Escape.
  - The built-in browser no longer redraws the whole window at the display's refresh rate for the duration of a page load; the progress bar updates at about 30 fps while loading and stops scheduling frames once the load finishes or the tab unmounts.
  - Option-click a block in a Markdown deliverable to open its annotation editor and attach the comment to your next chat message.
  - Employee sessions now offer the same right-panel tabs as regular tasks, while Goals stays exclusive to boss chat.
  - Large Markdown files and deliverables open much faster in the file viewer and deliverable page — the preview renders only the part of the document on screen instead of laying out the whole file up front, which also makes scrolling big documents smoother.
  - Toggling the sidebar with a right panel open no longer snaps the panel narrower at the start of the animation or wider at the end. The panel keeps its width while the chat column gives way, and only yields once the chat reaches its minimum — growing back just as smoothly when the sidebar hides.
- **Terminals**
  - Running a project script with the sidebar's Terminals group folded no longer hides the new terminal — the group now expands and scrolls to the new row whenever a terminal is created.
  - Terminals that announce a localhost URL stay visible in the Terminals group, including when the group is folded.
  - Selecting terminal text now scrolls through history while you hold the pointer near the top or bottom edge.
- **Keyboard**
  - Fixed Escape sometimes failing to close the command palette or file finder when it was pressed before the picker's search field had taken focus.
  - Cmd+C now copies selected text from Markdown deliverable previews and file previews.
- **Settings**
  - Boss and employee sessions no longer appear in Settings → Archived chats.
  - Saving a task no longer reverts daemon-owned project fields — a project's Boss submissions opt-in, QA-branch override, and Friends marker now survive client saves.
  - The built-in “Sharpen complex answers” auto-prompt now starts disabled and is disabled on load if its shipped settings are untouched; edited rules are preserved.
  - Voice dictation no longer loses the microphone when Bluetooth devices connect or disconnect. Settings → General → **Voice → Microphone** now pins dictation and voice consent to a specific input device; if it disappears, capture waits for it to return instead of silently switching mics.
- **Platform**
  - Fixed new tasks losing their `goddard-agent` commands when the daemon's own build or install directory was replaced or cleaned while it kept running — for example a build-cache cleanup; the daemon now keeps private copies of the binaries it hands to agents and tells the session when the surface can't start.
  - Fixed a "Broken pipe" failure that could stop a Computer Use task when its native helper restarted between actions; the action now transparently resumes on a fresh helper when it is certain nothing ran.
  - Dev channel downloads keep using the last published signed build while a new build is being packaged and published.
- Projects → Activity rows line up: the header, release titles, and status/date columns no longer misalign or repeat titles.
- The summon card a Boss chat leaves in its transcript keeps the employee's avatar, name, job title, and icon after the employee retires or its task is archived.
- Boss and employee avatars no longer render with jagged pixel edges — the sidebar, top bar, and @-mention chips now rasterize each face near the size it displays.
- Employees on a large roster now keep their generated avatars instead of settling on letter placeholders once the roster outgrew the avatar cache.
- Boss and employee avatars retry temporary rendering failures instead of immediately staying on a letter placeholder.
- Polished the deliverable preview page: its top bar shows the deliverable's title with the file's type icon and filename and stays clear of the window's traffic-light buttons when the sidebar is hidden, markdown documents center like the maximized file preview, the boss's avatar and name show once below the composer instead of repeating next to the model picker, and content scrolling under the composer dissolves into the surface like the transcript does.
- Archived boss chats keep their tool and command output instead of being stripped to skeletons after a week — rotations no longer erase the output context recent boss chats still reference.
- Placed the brain control inside the Boss sidebar button, sharing its row highlight while keeping memory navigation separate.
- New Bosses receive clearer default guidance for correcting active work, queuing follow-ups, and summoning a fresh employee for new jobs or employees that are finishing.
- A deliverable's preview page now keeps its own composer draft — typing on a deliverable page no longer overwrites the boss chat's draft, and each surface restores its own text when you return to it.
- Returning to the boss chat from a deliverable's preview page — via Back, Escape, or clicking the boss row — no longer keeps the file attached to the next message; the deliverable only rides along while its page is on screen.
- Deliverables published from an employee's workspace now keep working after that workspace is cleaned up — publish stores a copy of the file or folder instead of pointing at the original path, so archiving the employee's chat no longer breaks its sidebar entries.
- While a deliverable's preview page is open, the sidebar's Boss row no longer stays highlighted as selected — the deliverable's own row carries the selection instead.
- The sidebar's Recent deliverables section now shows the five newest entries and folds the rest behind a Show more row, the same fold project groups use — pinned deliverables still lead the list.
- Fixed Boss employees expiring in the middle of a tool call when a follow-up landed right as their turn ended — the finish now waits for the running turn to settle instead of cutting it short.
- Summoned employees draw randomly from the curated name pool instead of following alphabetical order, while keeping names unique on the live roster and reusing retired names.
- Boss employees in the sidebar now list newest summon first and hold their position — a row no longer jumps as the employee works or finishes; completed employees still fold behind Show more.
- An employee's page now shows the follow-up prompt and the live "Working" indicator when the boss revives a finished employee — previously the transcript stayed stuck on the finished turn until it was reloaded.
- Boss employees no longer dead-lock when their work needs a native build slot or a device — a summon admission that declared no host resources used to block the employee's first `resource` call instead of letting it acquire capacity.
- Added Japanese and Simplified Chinese translations for Boss and aligned its smaller brain button with the sidebar’s right edge.
- Employee mood avatars are now generated locally instead of fetched from an external service — they appear while offline and no avatar seeds leave the machine.
- Clicking the Boss chat while a previous Boss request is still in flight now navigates instead of silently doing nothing.
- Approving a plan now hands implementation to the boss: finalizing reports the approved design to the boss chat, which coordinates the work there — the planning session stays open briefly for questions instead of building it itself.
- A planning session no longer opens its side panel on a loading screen the moment it starts — the plan tab now appears once the session has written real content to its plan document.
- A planning session the boss starts with `createPlan` no longer pulls you away from the task you're viewing: the new plan appears under the boss in the sidebar and only opens automatically while you're already in the boss chat.
- Queueing a follow-up for a Boss employee that is finishing its turn no longer loses the message — it now delivers first when the employee is resumed.
- Removing a queued follow-up in the Boss chat now sticks — the chip no longer reappears when you return to the conversation.
- Queued follow-ups in the Boss chat no longer send a second time after restarting the app — a delivered message now leaves the prompt queue for good.
- Boss employees waiting in the summon queue no longer look finished in the sidebar and on summon cards — they show an hourglass whose tooltip names the wait reason, such as a full model slot limit.
- Boss employees start and resume without sending "started working" notices, and follow-ups queued while they wait to resume arrive together in order. Expiry notices no longer quote blocker text already reported to the supervisor.
- A retired employee's task no longer reappears in the sidebar's task list when it leaves the boss's employee roster; it stays reachable from the boss transcript instead.
- Made the Boss row its own sidebar heading, indented employees beneath it, and collapsed completed employees behind Show more.
- Employees that failed or expired no longer keep showing a working spinner in the sidebar; the row now reflects that the session ended.
- Returning to a Boss chat no longer re-loads every employee transcript it has ever summoned; live status and commentary stream for the most recent summon cards, and older cards still show their name and status.
- The boss chat's top bar no longer shows the 'Open project in…' button or the environment info button; those controls target employee workspaces, not the boss's own session.
- Launching the app with `GODDARD_DAEMON_ADDRESS` set but `GODDARD_DAEMON_TOKEN` missing no longer panics — the launch reports the incomplete pair and exits cleanly, and the dev watcher now starts a local daemon instead of adopting an external daemon it has no token for.
- A daemon that stops answering but is still running no longer restarts itself — running tasks keep their provider processes while Goddard reconnects. If it stays unresponsive, a banner explains the state and offers a "Restart daemon" action that first confirms the restart interrupts running work.
- Reconnecting to an unresponsive daemon and spawning a replacement are now bounded operations instead of hanging on a stalled socket or a slow boot, and the daemon outage log records one "unreachable" entry per continuous outage — including whether recovery kept the same daemon alive rather than restarting it.
- Fixed `goddard-agent` commands hanging for up to two minutes when the daemon could not decode the request — e.g. a `boss` operation newer than the running daemon build — which now gets an immediate error naming the failure.
- Fixed icons that rendered blank: the sidebar's Automations row, the voice-briefing headphones in the command palette and transcript footer, the composer pause button while a briefing plays, the composer-drafts experiment card, and the Cloudflare and OpenRouter provider logos in Settings.
- Opening the Boss chat stays fast no matter how long it has been used — switching to it no longer resaves and reships the whole transcript on every visit.
- The plan preview no longer flashes a loading screen on every boss update — the document now stays on screen while it refreshes and only repaints when the plan actually changes.
- Codex tasks no longer log startup failures for the ChatGPT desktop app's bundled node_repl and cua_repl MCP servers on machines without the app installed.
- Side chats now show the pending follow-up queue above their composer, like the main chat — a queued message can be steered into the running turn, pulled back into the lane's composer for editing, or removed.
- The three-finger trackpad swipe for back/forward navigation now works when the pointer is over a maximized right panel — the gesture previously did nothing there.
- ⌘S in a boss chat no longer opens "Sync branch…" on a "not a repository" error — a resolved workspace that isn't a Git checkout now asks which project to sync, same as having no repository context at all.
- Clicking out of a VoicePad note box commits it and moves dictation to a fresh paragraph instead of resuming the annotated one, and ⌥M pauses capture without losing an open note.
- In the VoicePad scratchpad, dictating no longer flickers or ghosts when partial words resolve into final text — provisional and settled words are now a single laid-out line — and annotation and bullet text wrap inside their boxes instead of running off the edge.
- In the VoicePad scratchpad, deleting a transcript selection now leaves a live caret — typing continues right where the cut happened, space included, and Backspace/Delete cut beside it. Enter always sends the scratchpad while it's up — a Mute pill click or a focused row no longer eats it — and drag-selecting with an empty annotation box open cancels the box so the selection can edit, while a box holding dictated text keeps the gesture from selecting.
- In the VoicePad scratchpad, the divider for the next paragraph and the red record dot appear the moment dictation moves on ("okay next" or clicking out of a note box) — the dot sits on the blank line where the next words land, and the line fills in as they arrive.
- In the VoicePad scratchpad, the composer's VP button now hides while the pad is open and returns when it closes, hides, cancels, or sends; the annotation box wraps dictated text at its edge instead of running off-screen; and the paragraph dividers follow the Border intensity setting and read a bit more clearly by default.
- Typing an edit into the VoicePad transcript no longer jumps to the composer mid-word — pressing Space at the edit caret kept ending the edit and diverting the rest of what you typed into the draft.
- Unmuting the VoicePad scratchpad now reliably restarts the microphone and transcription — including after switching chats, after the pad paused itself, or after mic permission was granted in System Settings since a denial.
- Employee instructions now reserve supervisor interruptions for blockers that require supervisor or human action, and direct recoverable failures and non-blocking findings to normal work and finish reports.
- Boss chat transcripts now show a brief session rotation notice while rotation diagnostics stay in daemon logs.
- Keep composer and transcript chips together when text wraps, so chip labels remain readable on narrow lines.

## [0.14.0]

### Features

- **Sidebar**
  - Holding Option over the task list now shows each task's provider logo next to its model name instead of a generic sparkle icon.
  - In Sidebar options, choose Grouping → Project and Project order → Manual to arrange groups within the starred and unstarred sections by dragging; Alt+Up/Down also moves the focused group, and the order is saved. The Chats group can also move among unstarred project groups.
  - Planning tasks stay in their date groups; Settings no longer offers “Group recent Planning tasks.”
- **Composer**
  - Search and switch projects from the project name in the New task prompt. Results use the composer’s starred and recent ordering.
  - In the composer’s project picker, remote projects now show their host alias after the project name.
- **Transcript**
  - Right-clicking a link in a task transcript now labels its copy item after what it copies: “Copy URL” for web links, and “Copy File Path” for links that point at a file — which copies the decoded path without any line-number or heading suffix.
  - After submitting a prompt with a newly selected model in an existing session, see the provider's logo beside the model-change notice and focus the info icon for a reminder that prompt-cache reuse can change across models and increase costs.
- **Terminals**
  - Opening the Terminals sidebar group now keeps it open while you switch to a task, Inbox, Drafts, Automations, or a project page — it folds again only when you collapse it yourself or close its last terminal.
  - Open terminals now return after restart as fresh shells at their last reported working directory, with recent plain-text scrollback restored above the prompt.
- Find Guided reading in Appearance settings, where it stays off by default and lets you adjust how much and how often words are emphasized.
- Daemon request pools now attribute queued and running work per command in `daemon-stats.jsonl` (`requestPools.*.commands`), so a saturated heavy queue names the jobs holding it — including which workspace operations — instead of only reporting queue depth.
- Friend-delivered chats, files, and folders now share the Friends group; each task shows its sender, file senders can set a display title, and the quarantine banner refers to a delivery as a task. Delivery tasks inherit New task's remembered provider and model, start with Full access inside Sandbox, and keep files quarantined until you trust them. After you trust a delivery, previewable files open in the right panel, other files open with their OS default app, and folders open in the expandable Files tree.
- Run **Rebase worktree** from the command palette to replay an idle worktree session's commits onto its recorded base branch. Dirty worktrees show an error toast, and rebases that stop on conflicts open the conflict dialog. The command and dirty-worktree message are also translated into Chinese and Japanese.
- Issues and pull requests now use GitHub's own status glyphs, and issues closed as "not planned" show the muted crossed-circle instead of the completed check.
- Focus the Archived Chats search field when opening the page so you can start filtering chats immediately.
- Terminals opened on a remote host's workspace now run on that host over its daemon connection — SSH and socket remotes both work — instead of refusing to open. The tab renders locally, resizes propagate to the remote PTY, and a dropped connection reattaches to the still-running shell with its recent screen restored.
- Incognito tasks now default to the Local workspace. The first time you use Incognito, a confirmation explains that it is for throwaway chats and does not add security or privacy; Project Memory is described as experimental.
- Side chats now support the same composer features as the main task: `@` file and task mentions, `/` command suggestions and execution, dragging a task from the sidebar to reference it, and selecting text in an agent's reply or commentary to annotate it with a comment before sending.
- Model and focus shortcuts follow the composer you last focused, including a visible side chat. Typing with no composer focused also returns to that composer when its draft is empty.

### Experiments

- **Providers**
  - **[Experimental]** Enable Adaptive model handoffs in Settings → Experiments to let Auto tasks that started on Hard use Medium for routine follow-up work and return to Hard when needed, with each model change noted in the transcript.
  - **[Experimental]** Computer Use now runs through a task-scoped `goddard-agent` CLI across supported providers, with persistent JavaScript bindings, existing access approvals, and screenshot paths agents can open directly.
- **[Experimental]** Voice briefing settings now show the full spoken-summary prompt in a multiline editor, with a reset button when it has been customized. With the optional Jev gate enabled, its multiline criteria editor offers clickable examples to append decision, blocker, and risk criteria; automatic playback remains off by default, and the response footer and command palette can generate or cancel briefings on demand. While a clip plays, pause or resume it above the composer and see its remaining time.
- **[Experimental]** Each provider's Project Memory model picker now includes Favorites and Recents, so you can reuse a familiar model without searching the full catalog.
- **[Experimental]** The sidebar's quick-action dock now shrinks its magnified buttons back to normal size as it slides away when the pointer leaves, instead of snapping them to rest size mid-drop.

### Fixed

- **Sessions**
  - Tasks an agent or automation created no longer open to a bare prompt: a turn that finished before you first opened the task now loads its full transcript.
  - Before considering a title change, agents can read their current title from their own task transcript. They keep it unless the task has substantially changed or pivoted, and use its unique subject instead of recent progress when renaming.
  - Fixed a bug where the app could intermittently report "Goddard daemon is disconnected" while several tasks were streaming at once, dropping in-flight actions like `/compact` until the connection re-established.
  - Restarting the app no longer floods a task with "the Goddard daemon is unreachable" alerts while the daemon is still coming back — the background-work poll now waits quietly for the connection instead of reporting each missed beat.
  - Moving a task to Dormant or Archive now releases its provider runtime immediately, including runtimes retained by the daemon after the task was last opened.
  - Removing a queued agent prompt no longer shows an error if it has already started delivering.
- **Sidebar**
  - Keep the top bar bell quiet for intermediate turns in an active goal; it still lights up when a task needs your input.
  - Pinning multiple selected tasks keeps the batch selected, and immediately reopening its right-click menu offers to unpin them.
  - The sidebar checks active task checkouts every 30 seconds and allows only one scan at a time; archived tasks keep their last-known status and refresh when unarchived. Diagnostics now retain bounded, redacted stderr from the local daemon and path-free checkout scan timing and request counts.
  - Archiving multiple selected tasks now keeps every required confirmation instead of skipping tasks or replacing their dialogs.
- **Composer**
  - With the "Composer drafts" experiment off, the app no longer pops a save-failed toast every time a draft would persist — clients check the flag before asking the daemon to load or store drafts.
  - Hovering the goal chip in the composer now shows the goal wrapped in a compact card instead of one long line, so lengthy goals stay readable.
  - The suggested-action chip no longer offers "Keep going" after turns that finished cleanly — it could only appear where there was nothing to continue. Turns that genuinely stopped mid-work still get the option through the "Needs continuation" status chip.
- **Providers**
  - Codex child-thread notifications no longer add late activity to the main conversation or finish its turn early.
  - SWE-2 Medium and SWE-2 Max are back in the Devin model picker, including the Jev routing class maps — Devin moved thinking level out of the model name into a session option, which had left only SWE-2 High listed.
  - ⌘⌥2 now selects your first favorite model — ⌘⌥1 stays on Auto routing, so favorites shift up one slot and a ninth favorite no longer takes ⌘⌥9.
  - Tasks running on Grok Build now show when the provider rate-limits or runs out of free usage — retries get a live status row, and a spent quota fails the turn with Grok's message instead of ending it looking completed
  - Chinese and Japanese provider settings now include the hosted inference credential guidance and current voice briefing details.
  - Project memory distillation no longer attempts to start inherited Codex JavaScript and computer-use REPL servers.
  - After updating Codex CLI, reopen the model picker to discover its new models without restarting Goddard.
  - Press Alt+Shift+Tab while the model picker is open to move to the previous model.
  - Auto model routing keeps ordinary exploration and planning on your Medium model preference, reserving Easy for clearly mechanical work and Hard for unusually demanding tasks.
- **Git**
  - Fixed turn checkpoints failing when a project tracks files inside a folder its ignore rules exclude, such as a force-added vendor directory.
  - Only remind a task to commit after an empty land when its checkout has uncommitted changes.
- **Transcript**
  - The transcript’s **Blocked** marker now means requested work is still stopped by an unresolved external obstacle; resolved issues and completed turns no longer count as blocked.
  - Transcript blockquotes now keep the indentation written after the `>` marker, so quoted code or aligned text no longer collapses against the quote bar.
  - `/compact` now leaves a persistent "Compacted context" row in the task transcript; previously the record folded into a generic "Worked for" group, so the command looked like it did nothing.
  - The transcript’s **Failed** marker now requires an unresolved error that leaves requested work incomplete; recovered tool errors no longer mark a successful turn as failed.
  - The jump-to-bottom button now moves above turn status markers and Jev-suggested actions when they appear above the composer.
  - Transcript MCP startup failures now use a concise warning, with a control to copy the full diagnostic.
  - Fixed the "Revert to here" prompt editor ignoring keystrokes — such as Backspace over selected text — once you click into it.
  - Resumed Devin sessions now show the real date each reply finished in the transcript footer instead of "Dec 31st 1969"; sessions resumed from other providers fall back to the session's last-activity date.
- **Navigation**
  - Typing a custom command’s full name or a literal substring of at least three non-space characters in the command palette now puts matching labels first, ahead of actions that only match fuzzily.
  - The GitHub notification inbox now joins ⌘[ / ⌘] back-and-forward history like the other main-column pages — opening it records the surface it covered so back returns to it, and closing it leaves a hop that forward (or back) can replay.
- **Friends**
  - Fixed “Send to friend” on an agent message silently doing nothing instead of opening its confirmation dialog.
  - Friend projects now show their person icon in the sidebar.
- Tasks archived more than a week now shed their stored tool output, arguments, and thinking text; an archived transcript keeps its messages and a skeleton of which tools ran, and the task is still removed entirely after thirty days. Recorded tool output in new transcripts is also capped tighter per activity, and the daemon's eval decision log now caps itself instead of growing without limit.
- Fixed image files opening to a blank pane in the file viewer — photos, icons, and SVGs now preview again, still with ⌘+scroll zoom and vertical panning.
- Use ⌘↩ to activate the visible suggested action when focus is outside the composer, as long as the composer is empty.
- Maximizing a right-panel tab now persists per task — switching to another task and back returns to the maximized panel instead of a docked one, and the remembered state survives relaunching the app.
- In Settings → Jev, each prompt suggestion is now titled with the label shown on its floating composer chip.

## [0.13.0]

### Features

- **Sessions**
  - `goddard-agent create` accepts an optional `title` and keeps it instead of inferring a title from the first prompt.
  - Show a “Preparing archive…” progress toast while Goddard inspects a worktree before opening the archive confirmation.
  - Local agents can request task-specific code context with `goddard-agent map`; Jev ranks indexed declarations and returns `path:line` locations plus candidate paths that did not fit. The Project Map experiment toggle and automatic index status chip are removed.
  - The Ctrl-Tab task switcher and the project switcher's Recently used list now keep their ordering across restarts instead of starting fresh each launch.
- **Composer**
  - Pasting multiple lines while the composer caret sits inside a Markdown blockquote now keeps the whole paste quoted — each pasted line after the first opens with the line's own `>` run, so a `>> ` line stays nested and blank lines don't break the quote.
  - Session and pasted-text chips in the composer now lead with matching icons; session chips show the task title without a `session:` prefix.
  - The composer’s draft counter is scoped to the current project — “No project” tasks share one pool — and it steps aside while the composer already holds a draft; a draft saved in a “No project” task that’s since closed still lands in a no-project composer when used.
  - The composer's project picker now opens with a search field and a scrollable list like the branch picker beside it, and sorts projects by when a task was last created inside them — starred projects pin to the top, ranked by the same recency.
- **Providers**
  - Cursor, Devin, Droid, Fx, Grok, and Kimi receive connected integrations inside Goddard sessions when their agent advertises HTTP MCP; otherwise Goddard keeps the provider's managed config-file delivery.
  - The usage panel's plan limits now cover Copilot, Cursor, Droid, Kimi, Muse, and Amp alongside Claude, Codex, OpenCode, and Grok, reading each tool's own saved sign-in (GitHub `gh` for Copilot, `amp usage` or `AMP_API_KEY` for Amp, and so on). Claude's panel also picks up OAuth-app, routine, and extra-usage lanes, and Codex honors `CODEX_HOME` and a custom `chatgpt_base_url`. Devin's lane is removed: its only readable quota endpoint fails server-side and the real billing API needs a web session the CLI never stores.
- **Transcript**
  - Pasted diagnostics alerts in the task transcript now show their message in a danger-styled box with a copy button.
  - When a task replies by restating what you asked and waits for a green light, the turn now shows an Aligned marker instead of Answered, and the suggested reply becomes "Make it happen" — one click (or ⌘↵) starts the work rather than an ambiguous "Keep going."
  - Follow a transcript link ending in `.md#heading` to open that Markdown file at the matching heading.
  - Agent replies render `<ref_snippet>` markers as clickable file and line references.
  - Stop showing one-click “I choose” actions when a turn asks the user to pick an option; the question stays available for a manual reply.
  - When GitHub notifies you about a pull request a task opened — review comments or failing checks — Jev can now offer a one-tap follow-up on that task's composer: "Address review" or "Fix CI." Both prompts are editable under Settings → Jev → Suggestions and eligible for automatic run at your configured thresholds.
  - Turn-end suggestions cover more of the replies you actually send: "You decide" when the agent asks you to choose between options, "Diagnose" when a turn ends failed or blocked without repairable errors, "Implement the plan" while a task sits in its planning phase, and "What next?" when the likely move is asking for direction. Prompt text stays editable under Settings → Jev → Suggestions.
  - Turn footers can now mark a turn Failed or Blocked even when the closing reply reads like a normal ending — an unrecovered error or a missing permission no longer hides behind a "Complete" verdict.
- **Panels**
  - Markdown files opened in the Files panel now render a leading `---` YAML frontmatter block as a field table in preview mode instead of showing the raw fence.
  - Pressing Cmd-F while a markdown preview is open in the Files panel now searches the rendered document — matches highlight in place, Enter jumps between them, and the usual case, whole-word, and regex toggles apply.
- **Settings**
  - Settings → Providers gained an Inference providers section — TypeSafe, Vercel AI Gateway, Cloudflare Workers AI, and OpenRouter keys are entered once, stored in the system keychain, and shared by every feature that needs hosted inference (Jev evaluations, voice briefings). Existing keys migrate automatically, and voice briefings can now run on OpenRouter as well as the Vercel AI Gateway.
  - The Jev routing settings now show how often each Easy/Medium/Hard assignment has routed a task — session-start routes on the main class rows and mid-session phase moves on each provider's own rows.
  - The Memory settings page groups a project's change log by day, lets you filter notes, and marks the ones a new session may receive — commit references are styled and copyable, and the summary shows its line budget with an Edit button.
  - Choose which app opens `MEMORY.md` from the Project memory Edit menu.
  - Choose a project memory model from the searchable model picker in Settings → Memory. Each provider stays scoped to its own models, and “Provider default” clears its override.
  - Goddard now sends anonymous product analytics through PostHog; sharing can still be disabled in Settings → General.
  - In Settings → Providers, choose a provider's title cleanup model in a searchable picker, or select Provider default to clear the override.
- **Platform**
  - On a first launch, Goddard opens maximized with the menu bar and Dock visible; later launches restore your saved window placement.
  - App updates and release downloads now use GitHub Releases. Existing installs receive the transition through their current update feed.
- After Land succeeds, the composer suggests **Push changes**. Once the base is pushed or already up to date, it suggests **Archive**.
- "Focus project…" in the command palette pins the sidebar to one project's tasks — a colored banner above "New task" shows which project is focused (click it or run "Unfocus project" to clear), and while focused, new tasks, ⌘D, task search, and completion notifications stay inside that project.
- Settings → General gains "Starred tasks first when jumping": when on, ⌘D visits a starred project's seen-but-idle tasks before unread completions in other projects, instead of keeping every unseen completion ahead.

### Fixed

- **Sessions**
  - Fixed Devin and other agent-client-protocol tasks failing to resume with a "session is locked" error after their runtime was closed, replaced, or evicted.
  - When starting a new task, Goddard skips the Friends file-sharing project when choosing a default project. You can still select Friends explicitly.
  - The Resume command's provider button now stays clickable while a provider's sessions are still loading, so you can switch providers without waiting for the list to finish.
  - Stopping a task after its message was sent but before the agent confirmed it started now says so in the transcript — "Stopped before the agent started — the message may not have reached it" — instead of a generic "Stopped" that read like interrupted work.
- **Sidebar**
  - Sidebar sections you fold or expand — Pinned, Terminals, date and project groups — now keep their state across restarts instead of resetting each launch.
  - When grouping sidebar tasks by date, empty date groups no longer appear—for example, an empty Today header when today’s tasks are all shown under Planning.
- **Providers**
  - Fixed Codex replies where an interim update ran into the final answer with no space between sentences; separate updates now stay a paragraph apart.
  - Tasks only receive the Computer Use hint when the `goddard_js_repl` server was attached at launch.
  - Provider sessions continue when the Computer Use helper cannot start, and Goddard reports and journals the cause.
  - Antigravity MCP sync now initializes an empty config file instead of reporting a JSON parse error.
  - Grok Build sessions with Computer Use enabled now start successfully and receive Goddard's Computer Use instructions with each regular prompt.
  - Project memory distillation no longer adds a task to the ChatGPT app on every run — the background pass now uses a throwaway Codex thread that is never persisted or synced.
  - Provider switching now handles long conversation histories and temporary Jev outages more reliably, falling back when a context handoff cannot be evaluated.
  - Kept a task’s existing title when switching providers, even if the new provider suggests a title based on the handoff prompt.
  - Provider failure alerts no longer mistake informational stderr logs for errors.
  - A provider's plan-usage failure now lands in Settings → Diagnostics like other app errors — once per distinct error, so retrying lanes don't flood the log — and the error text carries the endpoint's own message when it sends one, instead of a bare "HTTP 500".
- **Git**
  - Fixed a checkpoint-capture error alert that could appear when a task's worktree merged or checked out a commit deleting files; affected turns now get their restore point.
  - When you choose a base branch for a new task, the Git panel shows that branch's commit history.
  - The commit graph in the Git panel now draws a real curve where the branch lane hands off to the base lane, ends the lane line at the newest commit instead of stubbing past it, and centers each commit dot on its line.
  - The Git panel's open state is now per task: switching sessions closes it unless that task had it open, and each task's panel — including a half-written commit message — is preserved and restored.
  - Fixed a "turn checkpoint capture exceeded its 30-second time limit" error that could appear after a turn finished on repositories with many refs; affected turns now get their changed-files card and restore point.
- **Transcript**
  - Turn markers that refine a status, like "Go ahead" or "Needs continuation," no longer understate the model's confidence — the chip shows the refinement's own score instead of a multiplied one.
  - User prompts in the transcript keep soft line breaks when rendered as markdown.
- **Panels**
  - Opening a file with Cmd+P now expands its folders and selects it in the Files tree.
  - Expand tool activity and completed-turn work in side chats by clicking their disclosure rows or focusing them and pressing Enter or Space.
  - Side chats now show completed file change summaries, including the changed paths and line counts.
  - Hovering a side-chat reply now reveals its timestamp and copy control.
  - Side chat replies now show the same timestamp and copy control as replies in the main transcript.
- **Keyboard**
  - ⌘E and ⌘. now cycle their highlighted choices while held; release the Command key to apply the selection. Use ⌘⇧E to cycle reasoning effort backward.
  - Holding ⌥ and pressing ⇧Tab after opening the favorite model picker now moves the highlight backward, even when you press it immediately after ⌥Tab.
- **Settings**
  - Going back out of Settings no longer loses the forward hop: forward now reopens Settings on the pane it left, and the pane history inside keeps replaying.
  - Settings → Jev usage now shows managed-goal evaluations with a translated name and description.
- Fixed "daemon is busy" errors when several provider checks or Git operations ran at once — requests now wait briefly for capacity instead of failing, a `goddard-agent ask` no longer holds a request worker while it waits for your answer, and the daemon limits how many short-lived subprocesses run at once so bursts queue instead of overloading slower machines.
Fixed modal dialogs and the command palette painting their card at double the entrance-fade opacity, letting the scrim bleed through as a dark veil mid-fade.
- The Claude model picker now shows the release version Claude Code names in each family row's description — "Opus 5.5 (1M context)", "Sonnet 5", "Haiku 4.5" — instead of the bare family name.
- Fixed Computer Use reporting missing macOS Accessibility and Screen Recording access mid-session: each helper build now installs to its own directory instead of replacing the shared one, so a rebuild can no longer invalidate the helper process a task is already using.
- Quitting Goddard on the Drafts, Automations, or Inbox page now reopens that page on launch instead of landing on the selected task.
- Tasks running on a connected remote host now show that host's providers and models in the model picker instead of the local machine's — the remote machine's installed CLIs, disabled providers, and custom binary paths apply, and Antigravity is no longer offered for remote tasks.
- Voice briefings generate again — the speech request now sends the protocol header the AI Gateway requires.
- A reply's voice briefing no longer plays a second time when you revisit its task after a restart.

## [0.12.0]

### Features

- **Settings**
  - Auto model routing, turn status markers, and suggested actions graduated from Experiments to the Jev settings page, where each can be switched on its own — they still need a configured Jev API key to run. Auto model routing is now a three-way setting: Show in model picker (the default), Force as default model, or Disabled.
  - Choose Fish Audio S1, S2 Pro, and S2.1 Pro Free for voice briefings in Settings → Experiments, alongside existing speech models and custom model IDs.
- `goddard-agent` gains a `models` subcommand that lists the provider/model combinations `create` accepts — combinations tasks on this machine have actually run, ordered with each model's first-party (vendor-native) harness first, then by recency, with an `auto` entry at the top whenever a Jev backend is configured. `create` also accepts `model: "auto"`, which routes the new task's first prompt through Jev model routing.
- In a commit diff, click a file header to collapse or expand it, or use the control at the top to collapse or expand every file.
- Use ⌘D to jump to the next unread completion; Ctrl+backtick is no longer assigned to that action.
- Archiving the task you're viewing now picks where to land based on why you opened it: a task that had an unread reply or was waiting on you when you visited continues to the next task needing attention, while a task you were revisiting hands off to the next task below it in the sidebar. The "After archiving a task" and "Continue ⌘D when archiving" settings are gone — no configuration needed.
- When a task has several background processes, its right-panel tab lists them all in order — the one you opened stays expanded and the rest collapse into rows you can click or keyboard-expand to inspect.
- Show Devin plan name and daily and weekly quota in the usage meter when Devin's local CLI credentials are available.
- The command palette now offers **Undo last archive** after you archive a task: it restores the task and opens it, and a batch archive comes back as a group. The offer lasts until you use it or restart the app — longer than the toast's Undo button.
- Closing or exiting a terminal in the main area returns to the screen you opened it from when that screen is still in navigation history.
- Runnable fenced code blocks in a task's transcript — `bash`, `sh`, `zsh`, `shell`, `python`, `ruby`, `javascript`, `perl`, `php`, `lua`, and `r` — now show a play button next to the copy button. Clicking it opens a terminal tab in the task's workspace and runs the block there, so you can watch the output and keep using the shell afterward.

### Experiments

- **[Experimental]** Added a "Move fast, break things" switch on Settings → Jev → Suggestions: Jev leans toward momentum — land, push, commit, fix — and those next-step suggestion chips appear more readily. Automatic actions keep their own thresholds.

### Fixed

- **Composer**
  - The composer's Continue button now shows a pending state while a queued send waits on the post-turn change check, instead of silently doing nothing on click. The queued continue appears as its own row above the composer (removable like any queued message), repeat presses no longer stack duplicate resumes, and the "Checking for changes…" card explains that queued messages send when it finishes.
  - The selected task's session header is hidden while viewing Composer Drafts and returns when you leave the page.
  - Press ⌘Z after Escape saves composer content as a draft to restore that content to the composer.
  - The "Push and open a PR" suggestion no longer appears for a task working in a checkout that is already on the repository's default branch, and it now clears once the changes are landed or a pull request exists for the branch.
  - Stop now works while a sent prompt is still preparing — during Auto model routing, workspace setup, or checkpoint capture — abandoning the wait and returning the prompt to the composer.
- **Providers**
  - The model picker's Auto (Jev) selection now carries to the next new task like a concrete model does — the draft re-routes its own first prompt instead of inheriting the previous task's resolved model.
  - Provider tasks and checks now clean up their child processes when you end them.
- **Git**
  - Git checkpoints save without blocking task updates and stop with a warning if Git stalls for 30 seconds.
  - On the Projects page, a temporary GitHub CLI or network error no longer marks a GitHub repository as non-GitHub; Refresh retries the lookup.
  - Stopping a planning turn that has not changed any files skips the Git checkpoint capture.
- **Transcript**
  - Fixed the floating turn-status markers popping out and back in shortly after a transcript scroll ended.
  - The transcript's waiting label now names the work actually running while a prompt prepares — workspace setup, checkpoint capture, routing, or provider startup — instead of showing "Routing task…" for the whole wait.
  - Hide the unread reply dot when the transcript is too narrow to show turn navigation.
- **Terminals**
  - Clicking or dragging to select text in a terminal now lands on the row under the pointer; the hit target previously drifted up to a row off toward the bottom of the grid.
  - Typing or pasting in a terminal returns its scrollback view to the live bottom.
- **Keyboard**
  - ⌥Tab cycles the composer session's favorite models as intended: hold ⌥ and tap Tab to step the highlight, release ⌥ to apply the pick, or press Escape to close the picker without changing anything.
  - Fixed Escape doing nothing while a keyboard option picker was open — it now closes the ⌘/ model, ⌘⌥N workspace, and ⌘⌥⇧N branch pickers (and backs out of branch creation first), instead of passing through to stop the running turn.
- **Settings**
  - The automatic answer sharpening prompt now focuses on rewriting; Jev decides whether an answer needs it.
  - Voice briefings now report when audio playback cannot start instead of marking the clip as played, so you can retry it.
- The daemon stays responsive when several subprocess-heavy requests run at once.
- Sessions no longer periodically stall and disconnect under heavy Git activity.
- The daemon resumes accepting connections after a temporary system resource shortage.
- Very long goals now wrap and stay scrollable in the goal dialog instead of overflowing the page.
- Tasks a Goddard agent spawns with `goddard-agent create` now inherit the agent's access mode and run environment — a sandboxed agent's spawned tasks stay sandboxed — instead of always starting with the default access on the host.
- Keep the worktree icon and timestamp at the far end of sidebar session rows while holding Alt to peek at the configured model.

## [0.11.0]

### Features

- **Composer**
  - With the Composer drafts experiment on, pressing Escape on the new task page with text in the composer saves it as a draft — the draft parks on the Drafts page and the field clears.
  - A side chat opened with a bare `/side` can now pick its own provider, model, reasoning effort, and agent preset before its first prompt — the composer chips stay editable until the chat starts, then lock as before. `/side <prompt>` keeps the inherited posture locked from the start.
- **Git**
  - When a task's worktree sits on a detached HEAD, the branch toggle below the composer now names its base branch in parentheses — for example, `a1b2c3d (main)` — instead of showing the commit alone.
  - The "Sync branch…" picker (⌘S) now pushes after it pulls: commits the branch has that its upstream lacks are published too, so a synced branch ends up even with its remote in both directions.
- **Keyboard**
  - The ⌘⌥N workspace picker and ⌘⌥⇧N branch picker now work like the ⌘N project switcher: hold the chord, tap it again to step through the options, and release the modifiers to pick — Escape cancels. The branch picker also gained a search field, which takes focus when you let go without stepping so you can filter by name.
  - The ⌘/ model picker now draws the same rows as the composer's model menu — provider icon, effort and fast-tier marks, favorite stars and their ⌘⌥2–9 hints — and gains a search field. Hold ⌘ and tap / to step forward, or ⌘⇧/ to step backward; letting go picks the highlighted model, and releasing without stepping leaves the search field focused so you can filter.
- **Settings**
  - Add ClickUp to Settings > Integrations. Connect your workspace with ClickUp's OAuth flow to search and manage tasks, Docs, and Chat.
  - Click a setting title in search results to copy its name while opening that setting.
  - Diagnostics rows now show the exact time each error happened, and app errors record the task, working directory, provider, and daemon they surfaced in — everything a copied record needs for a bug report.
  - Settings → Jev now groups its sections behind Suggestions, Automation, and Usage tabs instead of one long page. The Suggestions tab can switch off individual suggested actions so Jev never offers them; the Automation tab lists only the actions still enabled, each with its own automatic-run probability.
  - Settings → Memory now renders the project's MEMORY.md as formatted Markdown — headings, lists, links, and code — instead of raw text. The section headers also show the summary's line count, the change log's note count and latest date, and a new button reveals the `.goddard/memory` folder in the file manager.
  - The Jev page's routing section now offers Easy, Medium, and Hard model picks per provider — the set of models an Auto-routed task may move between mid-task. Classes left unmapped keep the provider's default model.
  - Settings navigation now scrolls independently while the search field stays visible at the top, with breathing room after the final section.
  - Choose the voice briefing's summary and speech models from the Experiments settings, with current gateway options and custom-model entries.
- Star a project from a project picker to surface its tasks first: starred projects lead the sidebar's Project grouping, ⌘D reaches their unread tasks before anyone else's and their idle tasks ahead of other projects' idle ones, and the top-bar bell shows a star — accent while that task holds something unread, subdued once it only leads the queue.
- Collapse or expand the file tree while viewing a file in the right panel. Files opened from transcript links start with the tree collapsed.
- Submit `/rename` in a task composer to let the agent choose and apply a concise title immediately.
- Holding Alt in the sidebar temporarily shows each session's model and reasoning effort in place of its project and Git details.
- Hover over a transcript link whose label differs from its destination to see the full URL.
- The Window menu now carries the standard window commands — Minimize (⌘M), Zoom, and Toggle Full Screen (⌃⌘F) — all rebindable from the Keybindings settings page.

### Experiments

- **[Experimental]** Composer drafts — saving unfinished composer text and attachments across sessions and devices — moved behind Settings → Experiments → Composer drafts and now default off. Turn the experiment on to keep the Drafts page and pick up parked drafts where you left them.
- **[Experimental]** Enable Settings → Experiments → Subagents to delegate bounded work through the session's provider-native helpers; Claude Code, OpenCode, GitHub Copilot, and Pi support the full roster with enforced read-only explorer tiers, while Codex and OpenCode 2 are advisory and unsupported providers explain that helpers are unavailable.

### Fixed

- **Sidebar**
  - The collapsed sidebar's peek panel no longer stays stuck open when the pointer leaves the window over the quick-action dock or its hover strip.
  - Planning tasks shown in the recent Planning group no longer repeat the Planning chip on each sidebar row; older Planning rows still follow the explicit label setting.
- **Providers**
  - Keep Goddard Computer Use guidance out of the first message so it does not interfere with generated task titles.
  - Fixed Devin selection failures for saved base models with no reasoning effort; Goddard now uses an advertised variant of that model.
- **Terminals**
  - Terminal Option chords on macOS now reach the shell the way it expects: ⌥←/⌥→ move by word and ⌥⌫ deletes one, instead of inserting the composed glyph or dropping the key.
  - Closing the last main-area terminal (e.g. ctrl+d) now lands on a working New task page — previously its model picker stayed disabled and keyboard focus was lost until pressing ⌘N.
- **Settings**
  - Auto routing can no longer move a running task to a model you didn't configure. Mid-task model moves now resolve through your Easy/Medium/Hard picks — per provider first, then the shared class map — and the evaluation model's own suggestions are limited to models you approved.
  - Settings → Daemon now shows only connection settings — the listener, credentials, remote hosts, keep-awake, and build info. Agent tools and Agent settings moved to a new Agents group in Settings → General, and New task environment and QA branch joined the Sessions and Git groups there.
- Side chats now show the inherited project, workspace, branch, and context-usage indicator below their composer, and bare side-chat opens focus the side-chat composer.
- Sessions spawned by the project-memory experiment's background distillation no longer appear in the `/resume` picker, including on providers that cannot delete them.
- Fixed confirmation dialogs ignoring your answer — clicking the action button in a confirm now runs it instead of doing nothing. Affected sending a transcript message to a friend, removing a friend, rejecting a review commit, switching a task's project, and deleting an automation.
- Scrolling to the bottom of a task's transcript while it is working no longer snaps the view back up to the message that started the turn.

## [0.10.0]

### Features

- **Sessions**
  - `goddard-agent ask` lets an agent render a structured question card mid-turn and block until the user answers, clarifies, or dismisses — bringing agent-to-user elicitation to providers with no native question mechanism
  - Pick "No project" at the top of the "New task in…" picker to start a task that isn't attached to a project.
  - A task's project can be changed from the project picker at any time — even mid-turn. The agent is told its new working directory immediately, a marker in the transcript records the move, and switching to a different repository asks for confirmation first.
  - Finished tasks can get a clearer title when Jev finds their automatic title confusing or noisy. Choose an inexpensive title cleanup model for supported providers in Providers settings.
- **Composer**
  - Toggle incognito on an unstarted task with `/incognito`, remove the incognito chip with its close control, and see “New incognito task” in the header.
  - A side chat's composer now matches the main composer's card: the model, access, and option chips stay visible but disabled so the chat's inherited settings still show, while send, stop, and continue all work. A bare `/side` also focuses the side chat's composer on open; `/side <prompt>` leaves focus where it was.
- **Transcript**
  - Clicking a Pasted text chip in a user prompt expands the full pasted content inline; click it again to collapse.
  - Right-click a link in a response or a Markdown file preview to open it, copy it, open it in a built-in browser tab, or open it in a private window of your default browser (when the browser supports it).
- **Settings**
  - Adjust an auto prompt’s sensitivity to make its follow-up trigger more or less often.
  - In Jev settings, opt in to automatic suggested actions one by one and set each action's required probability from 80% to 100%. Direct Commit suggestions still require review in the commit dialog.
  - On macOS, General settings can now switch the update channel between Stable and Dev. Dev checks dev.goddardai.org — the feed a dev worktree publishes with `bun run dev --serve` — instead of released versions.
  - Open Settings → Memory to read a project's saved memory and browse its dated change log. New entries require Project memory to be enabled under Experiments.
  - Settings rows now lead with an icon matching the option they control, making it easier to scan a page and spot the setting you want.
- After landing a worktree, the transcript offers to push its base branch, then offers Archive once the branch is pushed.
- Archiving a task you reached with ⌘D now jumps to the task ⌘D would have opened next — the same landing as pressing it again — instead of the "After archiving a task" destination. On by default; turn it off in Settings → General → "Continue ⌘D when archiving".
- Renaming a task no longer needs the preemptive top-bar toggle — the agent's rename now asks in the transcript as a permission card that stays pinned at the top until you answer, with Rename, Always allow, and Deny.
- In Settings → General, turn on "Group recent Planning tasks" to move tasks still planning and active within 30 minutes between Pinned and Today. The Planning marker is off by default unless Phase-aware routing is enabled; you can hide it on task rows while keeping it in the selected task's title bar.

### Experiments

- **[Experimental]** Computer Use now asks before an agent accesses an app, browser tabs, the clipboard, or the whole desktop, including in Full access. The Goddard JavaScript REPL is available to more local providers, and app approvals can be saved and revoked in Settings.
- **[Experimental]** The Projects Review tab lists dev commits ahead of main and starts a release task for the confirmed approved range.
- **[Experimental]** Added an experimental Voice briefing opt-in: opening a task whose latest reply is longer than 300 characters speaks a ~45-second summary — what the agent did, then any decision or action it needs from you. Configure your AI Gateway key, summary model, and Gemini 3.8 TTS tier under the card in Settings → Experiments.

### Fixed

- **Sessions**
  - Incognito actions now show their hat-and-glasses icon in the command palette.
  - Fix the archive and dormant-sweep warnings listing "unpushed" commits after the session's base branch is rebased: commits whose patch already reached the base under a rewritten SHA no longer count, so the dialog and the sidebar badge only report the session's own work
- **Composer**
  - Suggested actions above the composer now perform a concrete step; requests to supply details or choose without listed options no longer show a misleading action or ⌘Enter shortcut.
  - Hide the manual reasoning effort control in the composer while Auto (Jev) is selected, since Jev chooses the effort for each turn.
  - Steering now reaches an agent immediately while it thinks or uses tools; messages sent during reply text remain queued for the next turn.
- **Providers**
  - Picking Auto routing no longer carries over to the next task — a new task starts on the provider and model Auto last routed to, with routing off until you choose Auto again.
  - Fixed model picker rows painting their selected and hovered fill flush against the panel edge — rows now keep a visible side gutter.
- **Git**
  - Turn checkpoints stage only files changed during that turn. A follow-up after stopping an untouched turn also skips the worktree scan, while preserving work present when the turn began.
  - The "Sync branch…" picker (⌘S) and the Git panel's sync button skip the pull when the branch's upstream has nothing new — a toast reports the branch is already up to date, and uncommitted changes no longer make a no-op sync fail.
- **Keyboard**
  - Press ⌘⌥1 to select Auto routing in the composer; ⌘⌥2–⌘⌥9 select the first eight starred models. Auto routing is also available in the ⌥Tab model cycle.
  - Use ⌘⌥← and ⌘⌥→ to sweep through Big Picture tasks while keeping ⌥← and ⌥→ available for moving through words in text fields.
  - Fixed the option modals shown by selection shortcuts (access mode, model, workspace, branch) opening with an empty list — the choices render again.
  - Fixed the “New task in…” project picker hiding its search field while ⌘N cycled recent projects — the field stays visible, and releasing ⌘ commits the highlighted project.
- **Settings**
  - The built-in “Sharpen complex answers” auto prompt no longer fires on answers that are already concise — it now requires a response that is materially too long, dense, or broad for the request. Rules you have customized are left untouched.
  - The Auto Prompt editor fields in Settings → Jev now grow with their content, so long prompts and trigger questions stay readable while editing.
- Menu and dialog drop shadows no longer pop in a beat after the card appears — the shadow fades in with the entrance instead of being held back until the card turns opaque.
- The experimental sidebar dock is no longer cut off at the sidebar's edge — it draws above the rest of the window, and the hover strip that raises it reaches a little higher above the bottom bar.
- Context-menu flyouts like **Send to friend** now open centered on the row you hovered, so the submenu sits next to your pointer instead of aligned to the top of the menu.
- Fixed a crash that could quit the app as soon as a transcript showed an activity row whose detail is a file name — the link's context menu was being registered while the transcript was locked for rendering.

## [0.9.0]

### Features

- **Sessions**
  - `goddard-agent search` accepts an optional `last_turns` count that confines each task's transcript search to its most recent turns, so agents can skip stale early-turn matches when looking for recent sibling work.
  - Let agents rename their own tasks after a per-task grant in the transcript, and let you rename a task with `/rename <title>` in the composer.
  - Incognito tasks: a hat-and-glasses task lives entirely in memory — it reads no project memory, writes none, persists no transcript or checkpoints, and vanishes when the app quits. Start one from the command palette ("New incognito task…" variants) or with `/incognito` in a draft composer; side chats inherit the flag.
  - Confirming Reclaim Disk Space now shows a header toggle with live progress, opens a popover with the space freed when it finishes, and stays until you confirm the result.
- **Composer**
  - `/goal <description>` now keeps pursuing a goal with Jev on providers without native goals, pausing when the agent needs your input or the evaluator cannot safely continue.
  - Pasted text chips now use Jev to show labels such as “Bug report” or “Proposal” alongside their line counts. When Jev is configured, classification runs in the background and refreshes after edits; uncertain results keep “Pasted text”. Staged pasted text and session references remain chips as you change a task's project, workspace, or branch.
  - ⌘⌥T opens “Save as prompt template” for the current draft, or the most recently sent prompt when the composer is empty.
- **Providers**
  - The Providers settings page now shows an Update button on each detected agent CLI, which runs the CLI's own update command — or its documented installer when it has none — in an embedded terminal and refreshes the detected version.
  - The Jev routing class pickers in Settings → Routing now use the full model picker: search, provider rail, favorites, recents, and effort variants included. "Last used" is now "No override" — the class keeps your normal provider/model while Jev still classifies the task.
- **Git**
  - View a project's GitHub releases and Actions runs, including release notes and failed run logs, from its Activity tab.
  - Point the Projects page's Review tab at any branch via the new "QA branch" field in Settings → Daemon — it defaults to `qa`.
- **Transcript**
  - Right-click a Markdown preview or agent response and choose **Go fast** to read its prose one word at a time, with adjustable speed and pauses for code, equations, and tables.
  - Returning to a task that's still working now lands on the live end of its transcript whenever you left while watching the current turn, even if you had scrolled up within it. Leaving while reading older turns still restores your exact spot, and a task that finished while you were away keeps its usual landing.
- **Terminals**
  - Terminal tabs in the right panel now close automatically when their shell or program exits instead of leaving a dead, dimmed surface behind
  - Run project script… (⌘R) now asks where to run when the repo has more than the local checkout: the current task's worktree leads the list, followed by the local checkout and any worktrees not created by Goddard. Scripts run outside the task's own workspace open in a standalone terminal.
- **Keyboard**
  - “Double check...” (⌘⌥C) opens a linked side chat that respectfully challenges the current agent’s reasoning and, when available, asks it one focused question.
  - Settings now includes a Keybindings page where you can browse every command's shortcut on a visual keyboard, filter by modifier or key name, rebind keys, and see conflicts before saving.
  - Keyboard shortcuts for model, favorite/recent model, reasoning effort, access and environment, workspace, and branch choices now open a centered modal that shows the available options before a selection is applied.
  - Press ⌘N on the New Task page to search projects by name or path; press ⌘N or ⌘⇧N again to cycle through recently used projects.
  - Press Enter or ⌘⏎ to send a drafted prompt even when the composer isn't focused — as long as focus isn't inside another text field or a dialog. Enter sends the way the composer's own Enter does, and ⌘⏎ steers the way its chord does; a control that activates on Enter still wins the key.
- **Navigation**
  - Open Archived Chats, Automations, Inbox, or Projects from the command palette, or start adding a remote host there.
  - When nothing is unread, ⌘D now visits each idle task once before cycling back, so repeated presses keep moving instead of re-opening a task you just saw. The cycle resets after 10 minutes without a press.
- **Settings**
  - There's a new Diagnostics page in Settings — also reachable from the command palette — listing errors the app reported alongside daemon restarts and panics, newest first. Select any row to copy its record for a bug report.
  - Configure Jev auto prompts that send a follow-up after a completed task turn matches your questions. Ships with an enabled rule that asks the agent to sharpen answers likely to overwhelm you.
  - The Jev settings page's token usage breakdown now says what each spend category is for, and categories such as Action predictions show their names instead of raw log tags.
  - Settings keeps a back/forward history across panes: ⌘[ and ⌘] — or the new arrow buttons in the titlebar — step through the pages visited this session, restoring each page's scroll position, and back steps out of Settings once the history is spent.
- **Friends**
  - Find Friends actions in the command palette, including adding a friend, copying your friend code, sharing a file or folder, sharing a project, and opening Friends settings.
  - Files and folders received from friends now appear as a card in the task instead of plain text — folders list their contents, images show a preview you can zoom, and Open unlocks once you trust the files.
- The daemon's per-minute stats log (`daemon-stats.jsonl` in the app data directory) now itemizes each child process — pid, process name, subtree memory, and the owning task and provider when known — and reports per-session resident transcript sizes, so memory questions name the task that holds the RAM.
- The dock's circular buttons in the sidebar now follow the active theme: their background uses the composer input color and their icons use the body text color instead of fixed white and black.

### Experiments

- **Transcript**
  - **[Experimental]** Turn status markers suggest a matching next step for go-aheads, decisions, missing details, unfinished work, repairable errors, and untested code. Suggested prompt text can be edited or reset in Jev settings.
  - **[Experimental]** When a turn's status pill and its suggested-action chips would both float above the composer, they now share one row — the pill leads the suggestions instead of overlapping them.
  - **[Experimental]** Turn status markers can now show Answered, Nothing to do, or Pushed back when a turn ends without completed work — distinguishing answers to questions, requests that needed no changes, and asks the agent declined or redirected.
- **[Experimental]** Suggested-action chips above the composer can now be triggered with ⌘Enter while the composer is completely empty — no text, attachments, or annotations — and show a ⌘↵ hint whenever the shortcut is live. Once a draft is started, ⌘Enter keeps its usual meaning of steering the running turn.
- **[Experimental]** Phase-aware routing (requires Auto model routing): tasks the evaluator judges plan-worthy open on your hardest-class model, downshift one class tier once the tool stream or the evaluator says planning ended, and climb back if implementation stalls — sidebar rows show Planning/Executing while it runs.
- **[Experimental]** ⌥← and ⌥→ now sweep sessions backward and forward through Big Picture's card grid — opening it if needed — and ↵ opens the highlighted session while ↓ or ⌘↵ drops into its composer. Big Picture also appears in the command palette.
- **[Experimental]** Project memory distillation no longer inherits a session's model, reasoning effort, or service tier — the Project memory card in Settings → Experiments has a per-provider model picker (each provider's own default unless changed), and the throwaway provider session each background run creates is deleted afterwards instead of lingering in the provider's session list.
- **[Experimental]** Idle tasks in the sidebar now show how their last turn ended under the turn status markers experiment: a chat icon when the agent is waiting on a reply, a block icon when it hit a wall. The unread dot still takes precedence.

### Fixed

- **Sessions**
  - Archiving an idle Codex chat now closes its connection, so restoring it resumes the conversation with a fresh connection.
  - Fixed a busy or briefly unresponsive daemon being restarted by the app, which stopped every task's running turn; the app now reconnects in place and only replaces a daemon that stays unreachable. Recovery events are also logged to `~/.goddard/daemon-recovery.jsonl` so a restart's cause can be checked locally.
  - Sending a message to a task left idle past the daemon's runtime timeout no longer fails with "the message never reached the agent" — the app now hears that the runtime was retired and resumes the task on a fresh one.
  - Fixed long waits when opening an older task while other tasks are still streaming or the daemon has just restarted; clicks no longer queue behind in-progress saves, and saves during streaming now send only new transcript entries instead of the whole history.
- **Composer**
  - Continue on a task whose turn failed before the agent ever received it — for example when the daemon was too busy to start the provider — now resends your original message instead of a generic "keep going" nudge that reached an empty session.
  - Session references and pasted text sent from the composer now keep their compact chips in the transcript instead of expanding to the session token or the full pasted text. Clicking a session chip still opens its task.
  - ⌘↩ while the agent is generating now queues the message as a follow-up instead of injecting it mid-turn — a provider could acknowledge the steer and still drop it when the turn settled. Steering still applies to a task waiting on background work, where the message wakes the open turn directly.
- **Providers**
  - Rewinding a Codex task now works when Codex stores its conversation in paginated history.
  - Release a Codex thread's old writer before resuming it after a task runtime restarts, including when moving the task to a worktree.
- **Transcript**
  - Fixed a crash that could quit the app as soon as a transcript showed an activity row whose detail is a file name — the link's context menu was being registered while the transcript was locked for rendering.
  - When Goddard can't confirm a prompt reached its agent, the transcript now reports unconfirmed delivery instead of claiming the message never arrived.
  - Fixed the floating turn status markers (Settings → Experiments) not appearing while reading a long response: they were waiting for the turn's whole footer row to scroll out of view, so a "N files changed" card holding the row's top edge on screen kept them hidden even after the marker chips themselves had slid below the fold.
- **Keyboard**
  - Keyboard task navigation no longer lands on dormant tasks: ⌘D (next unread), ⌘⇧D (mark unread and move on), the post-archive landing, and the Ctrl-Tab switcher all skip tasks shelved in the Dormant section — a dormant task only opens when you pick it yourself.
  - The command palette ignores an Enter pressed immediately after ⌘K opens it, so the muscle-memory chord for clearing terminal scrollback no longer runs whatever command happens to be highlighted.
- Fixed the **Send to friend** flyout on a reply's context menu closing before the pointer could reach a friend, so clicking a name now opens the send confirmation.
- The new task page's sync strip now disappears promptly once a push or pull it launched finishes, and shows a spinner while it re-checks the branch's upstream instead of flashing away
- Fixed connected integrations going silent in file-configured providers (Devin, Claude Code, Cursor, and others) after a Goddard restart: the provider's MCP entry now refreshes to the current proxy address on every launch instead of pointing at the previous daemon's dead port.
- A terminal you ran commands in no longer dies when its task's workspace changes — for example when a draft task's new worktree is created. It moves to the sidebar's Terminals group and keeps running; a terminal that never ran anything still follows the task to the new workspace.

## [0.8.0]

### Features

- **Sessions**
  - Prompts a task's agent sends to another task with `goddard-agent prompt` now arrive labeled for the receiving agent — "from your side chat" or "the agent of another Goddard task," with the sender's task id and how to reply — instead of reading as text the user typed. The transcript still shows the sender's own words under the "Sent by agent" chip.
  - `goddard-agent read` returns a task's transcript as turn-tagged entries — messages and condensed tool activity — and can pull a single turn with `{"turn": N}`; a session's credential can always read its own task (and a side chat's parent), even with the cross-task agent tools off
  - Agents can now search the transcripts of sibling tasks in their own project through `goddard-agent search` — the same full-text corpus ⌘K scans — returning matching task ids, titles, status, and excerpts so an agent can find prior work without loading every transcript, then `read` the one that matters
  - Reclaim disk space from idle worktree sessions: a new "Reclaim Disk Space…" command (command palette and task context menu) lists started, inactive worktrees alongside the dependency installs and build outputs they still hold, and deletes only git-ignored regenerable directories — source changes and task history stay untouched.
  - Session search (⌘K and `goddard-agent search`) now understands `field:value` filters — `project:<name>`, `status:<idle|connecting|working|waiting|background|failed|busy>`, `archived:<true|false|any>`, and `limit:<n>` — with the remaining words searched as transcript text, so `status:idle retry logic` finds the idle task that mentioned retry logic
  - Side chats open with a snapshot index of their parent task — its user messages verbatim plus one cue line per turn's work — delivered as hidden context, and can pull any turn's current text with `goddard-agent read`
- **Composer**
  - The composer's model-options chip now shows a tooltip on hover, including the ⌘E shortcut that cycles reasoning effort.
  - `pasted text` chips in the composer are now editable: click one and a floating editor opens below it with the paste loaded — click away to save, press Escape to discard, or hit the trash icon to remove the chip. It replaces the old double-click-to-expand.
  - `@` task mentions in the composer now suggest only sessions from the task's own project — reference a session from another project by dragging it in from the sidebar.
- **Providers**
  - Codex plan meters now show banked reset credits with their nearest expiry, and a **Use reset** row redeems one behind a confirmation that spells out the weekly-reset anchor moving; the meter refreshes with the cleared windows
  - Switching a task to a new provider now hands off a compact per-turn index — the user's messages verbatim plus Jev-selected transcript excerpts — and the fresh session pulls any turn's full text on demand with `goddard-agent read`, instead of ingesting the whole extracted transcript; a missing Jev backend degrades to a pointer-only handoff rather than blocking the switch
- **Git**
  - Right-clicking a commit link in an agent response now lets you copy its full hash or message, or open its diff in the Git panel.
  - New General setting "Remind the task to commit after an empty land" (off by default): when a land reports the base already contains every commit, the owning task's chat gets a commit reminder unless its last message already names a commit
  - Syncing a branch closes the picker and shows pull progress in a toast.
- Add Alt+Shift+Tab to cycle favorite models backward.
- Projects can be starred from the New task project picker. A starred project's tasks lead ⌘D navigation — even ahead of unread completions elsewhere — and its group sits at the top of the sidebar's Project grouping; ⌘D shows a star next to the bell when it will land on one, and an off-screen starred completion plays a distinct sound (toggleable in Settings → Sounds).
- New "Keep awake" toggle in Settings → Daemon: while on, the daemon holds the host's sleep assertions so the mobile and web apps stay reachable — on AC power the machine stays awake even with the lid closed
- Choose which task events send system notifications while the app is in the background: new "Finished turn" and "Waiting for input" toggles under Settings → Notifications — and a task blocked on your approval or a question now banners instead of waiting silently
- Sidebar draft previews get a "Draft preview color" setting (General, under "Sidebar draft previews") with Subtle — now the default, matching the row's detail line — Accent, and Loud, the alert red they shipped with
- Custom commands, the workspace sync strip, and other app-run terminal commands now run as plain typed commands in shells with Goddard's integration hooks (zsh, bash 4.4+, fish) — no more opaque `source`-d script files — and print their script first on shells that still need the file
- Transcripts can link to another task with `[title](goddard://task/<task-id>)`: the link renders like any other and opens that task when clicked, which `goddard-agent search` results suggest so agent replies can point at the tasks they cite

### Experiments

- **Sessions**
  - **[Experimental]** Tasks can now run in the provider's own hosted environment — the composer's Environment menu gains a named cloud row (Devin Cloud, Codex Cloud, Claude Cloud, Cursor Cloud, Copilot Cloud, Droid Cloud) for providers that support one. Cloud tasks run against the repo's pushed state only, so Goddard asks you to push an unpushed branch or commits before submitting, and the task runs and reports like any other session.
  - **[Experimental]** Sandbox VM: provider credentials now live in one shared home per provider instead of a per-worktree directory, so sign-in happens once per provider; when a sandboxed session has no credentials its launch parks the prompt and opens the provider's interactive sign-in as a terminal tab in the session's right panel — and the VM now covers Amp, Cursor, Devin, Droid, Fx, Goose, Grok, Kimi, Pi, and Oh My Pi alongside Claude and Codex
- **[Experimental]** Turn status markers now float over the transcript's bottom edge while the settled turn's footer is scrolled below the fold, so the verdict stays visible while reading a long response; clicking the float scrolls the footer back into view

### Fixed

- **Sessions**
  - Selecting a task in the Dormant group no longer wakes it — dormant tasks stay put while you browse them and only return to the live groups when a prompt is sent or they're restored from the context menu.
  - Creating a task with no project no longer fails at submit when the workspace it restores was archived while still empty — an entry-less archive now recreates the directory instead of dying on "No such file or directory"
  - Choosing "No project" in the project switcher or project pickers now provisions a fresh scratch workspace instead of binding the new task to an earlier projectless task's directory — the stale binding could resurrect a finished task's files or fail outright when that directory was gone
  - The `/side` command never appeared in the composer's slash-command picker; it is now listed for every provider alongside `/resume` and `/land`.
  - The archive toast's Undo now selects the restored task directly instead of showing a second "Task unarchived" toast with a "View now" button.
- **Composer**
  - Move the Big Picture shortcut hint above the composer so the composer docks at the bottom of the overlay
  - Unstarring a model in the model picker no longer drops its row out of the favorites block — the star empties and the ⌘⌥ shortcuts compact immediately, but the row stays put until the picker closes so re-starring is a one-click undo.
- **Providers**
  - Explain that Codex thread conflicts and thread-open failures may come from the ChatGPT app or Codex CLI, and tell users to close the thread there before retrying in Goddard.
  - Fixed the reasoning effort menu disappearing on Grok models the hardcoded list predates (like Grok 4.7); effort options now come from the CLI's own model catalog, so newly released and custom models get their real ladder
- **Transcript**
  - Fixed a crash that could quit the app as soon as a transcript showed an activity row whose detail is a file name — the link's context menu was being registered while the transcript was locked for rendering.
  - The "Checking for changes…" card now appears only once a prompt is queued behind the turn's checkpoint — a capture that finishes before you send stays silent instead of flashing the card
  - The "Landed on `<base>`" card is its own transcript row again instead of stacking onto the response above, and its label no longer shows a text cursor on hover
- Keep the selected commit header clear of macOS traffic lights when the sidebar is hidden.
- ⌘⇧N is always "New task in…" — it no longer opens the project switcher on the New Task page, and only cycles that overlay in reverse while ⌘N has it up; ⌘N in Big Picture now raises the same visible project switcher for the new-task draft instead of stepping the destination invisibly
- Native Markdown rendering treats soft line breaks as spaces while explicit hard breaks remain line breaks.
- Reduced memory usage in long-running windows: transcripts of tasks nobody is viewing, remote images, parked panel file buffers and diffs, and cached issue/PR details are now released when idle and reload on demand instead of accumulating for the life of the window.
- Fix icons that never rendered: transcript status notices, the quit confirmation's Quit action, Git panel unstage buttons, the GitHub "Fix checks" action, draft attachment badges, and Projects worktree badges.
- The Git and right-panel toggles no longer shift position when a panel opens — the panel headers now match the top bar's height, inset, and icon spacing.
- Renaming a session in the sidebar could leave its status indicator offset from the row's right edge; the indicator now stays pinned to the timestamp edge through renames.

## [0.7.0]

### Features

- **Composer**
  - Tasks are now inline `session:` mentions in the composer — drag one from the sidebar or accept it from `@` autocomplete and it lands at the caret, holds its place in the prompt, and deletes atomically with Backspace.
  - Collapsed pastes join them: a folded paste now sits inline as a `pasted text` mention wherever the caret was — deletable with one Backspace, and a double-click splices it back into the field.
  - A new task's workspace chip now tints its icon and label with the theme's accent color while the local checkout is selected instead of a new worktree — toggle it with "Local workspace accent" in Settings → General
- **Git**
  - Changed-file rows in the Git panel now open a right-click context menu — Open Changes, Open File, Open File (HEAD), Stage/Unstage Changes, Discard Changes behind a confirmation, Add to .gitignore, Reveal in Finder, and Reveal in Files — also reachable with Shift-F10 on a focused row
  - The Git panel now remembers its own width separately from the right panel — resizing one no longer moves the other, and swapping between them slides between their widths
- **Panels**
  - Tasks, main-area terminals, and the Projects page each keep their own right panel — tabs park and restore per context instead of sharing one strip. The panel no longer lingers over Drafts, Automations, and the Inbox, and the Projects page hosts issue/PR details plus files rooted at the project.
  - File-name links — the file viewer's top bar, diff file headers, and file paths in chat activity rows and @-mentions — now open the file browser's right-click menu (Open In, Open With, Save As, Copy Path, Copy File Contents, Reveal in Finder), also reachable with Shift-F10 on a focused link
- **Terminals**
  - ⌘T pressed while a right-panel terminal has focus now opens another terminal tab in the panel — rooted in that terminal's directory — instead of taking over the main area
  - `Cmd+P` and the Files panel now work while a terminal fills the main area, searching and browsing the shell's current directory — a `cd` re-roots the panel, which keeps each directory's open files and unsaved edits parked for when you come back
- **Settings**
  - An enabled eval-backed experiment card on Settings → Experiments now warns when no evaluation backend is configured, with a shortcut to the Jev settings page.
  - Settings booleans that encode two named modes now render as dropdown menus so both sides of the choice carry a label — Appearance's System/Light/Dark, worktree base, sync strategy, both conflict handlers, Markdown files, math rendering, border weight, sidebar transparency, the terminal's modifier-click, and the sandbox default environment; stored preferences keep working unchanged
  - Settings pages in the sidebar now group by concern — personalization (General, Appearance, Keybindings), agent workflow (Providers, Skills, Commands, Terminal, Git), data (Usage, Archived), then Daemon — with experiment opt-in pages sitting directly above the Experiments page that enables them
- **Friends**
  - Forward a received bot reply to a friend: assistant messages in the
    transcript gain a Send to Friend submenu — pick a friend, confirm, and
    the text lands on their side as a session in the Friends project, like
    a delivered transfer's note
  - Send folders to friends, not just files — the share picker accepts either, and a folder crosses the wire as a blake3-verified collection that lands as a real directory tree on the other side
- Quitting (⌘Q) or closing the window (⌘W / close button) now asks for confirmation while task sessions or terminals still have work in progress.

### Experiments

- **[Experimental]** Action predictions: an Experiments-page opt-in that asks the evaluation model, at each turn's end, to guess your next move — and floats a one-click chip above the composer when the guess is confident and actionable (run the tests, commit, push, land, canned follow-ups); a local journal of consequential actions (~/.goddard/actions.jsonl) resolves each guess and logs verdicts to ~/.goddard/action-predictions.jsonl

### Fixed

- **Sessions**
  - Sessions now tell their agent about the `goddard-agent` command instead of leaving it undiscoverable on `PATH`: providers with a native instruction channel (Claude, Codex, Copilot, OpenCode, OpenCode 2) announce it at launch, and every other provider hears it through the session's first-prompt context — so asks like "create a task" or "message the other task" reliably reach `goddard-agent create`/`prompt`.
  - The archive and sweep confirmation dialogs now name the session's actual title instead of "New task" for tasks that were never manually renamed
  - A dropped daemon connection on a still-running daemon no longer restarts the process — the app reconnects in place instead, so a momentary socket blip stops interrupting every in-progress turn
  - A task whose provider process exited on its own no longer leaks the runtime's event replay backlog — the daemon now retires it the way an explicit close does, instead of holding it until restart
  - Provider runtimes a task leaves idle are now reclaimed after 30 minutes instead of living until the daemon exits — the next prompt resumes the provider from its cursor, and sessions that are busy or cannot resume are never killed. Tune with `runtime_idle_timeout_secs` in daemon settings; `0` disables eviction
  - Full-text session search no longer matches synthesized transcript notices — status lines like "the Goddard daemon restarted and this turn could not be reattached" were indexed as ordinary messages and surfaced tasks whose real content never mentioned the query
- **Composer**
  - Pasting a large or multi-line copy (20+ lines or 4 KB+) into the composer no longer swallows it — the splice that seats the pasted block's marker was dropping the block it had just created, leaving an invisible marker and losing the pasted text on submit
  - Wrapped text no longer strands closing punctuation on its own line — `!`, `?`, `)`, `]`, `"`, `—`, and similar characters now carry down with the word they belong to, most visibly in the annotation comment card
- **Transcript**
  - The post-turn "Saving changed files…" row is gone — while Goddard reads the worktree after a turn, the changed-files card itself appears in its normal spot reading "Checking for changes…" and fills in place when the checkpoint lands, across the transcript, Big Picture, and side chat
  - Assistant replies no longer splinter into one row per fragment while streaming — progress updates for tool rows already on screen no longer close the running message, and text that resumes mid-sentence across a tool call rejoins the message it was cut from
- **Terminals**
  - Terminals now draw block-mosaic glyphs — sextants, quadrant and eighth blocks, and shade fills — as exact cell-filling shapes instead of text, so output like Expo's dev-server QR code renders correctly instead of showing missing-glyph boxes
  - Deleting a task or project now closes its daemon-hosted terminals too — a web or mobile terminal whose client disconnected before closing it used to keep its shell running on the daemon until restart
- **Settings**
  - Eval-backed features now check the configured backend's credential before calling it: the provider-switch dialog warns when no usable backend exists and offers a shortcut to the Jev settings page — which opens even while no eval experiment is enabled — instead of failing mid-switch, and per-turn evaluations for status markers and action predictions no longer fire requests that can only fail.
  - Settings → Jev now stays in the sidebar whenever a feature that runs on the evaluation backend is enabled — Turn status markers and Action predictions count alongside Auto model routing — instead of only while the routing experiment is on
- Menu cards no longer let the content beneath ghost through at 90–95% alpha — the fill is opaque again, with the top-edge sheen kept as a lightness gradient
- Fix the quarantined-files banner's hint text spilling outside its rounded
  card: the text column now wraps within the banner instead of pushing past
  its edge
- Turn checkpoints on large repositories now land in seconds instead of minutes: captures reuse a per-worktree Git index so unchanged files aren't re-hashed, a turn that touched nothing commits the existing tree outright, and snapshots on the same worktree can no longer run concurrently
- The sidebar's branch labels and dirty/unpushed badges now re-scan when any session's turn ends, not only the selected one — commits an agent makes on your behalf no longer leave stale git status on its row.

## [0.6.0]

### Features

- **Sessions**
  - A Goddard daemon restart no longer kills in-flight work: the session reloads its provider transcript from the saved resume cursor, shows a "daemon restarted — resuming" marker, and continues the interrupted turn automatically (once per restart, only for turns the provider had actually started)
  - `goddard-agent create` can now omit `provider`, `model`, `reasoning_effort`, `service_tier`, and `context_window` — omitted fields inherit the calling task's configuration (clamped to what the resolved model's catalog lists), so agents spawn follow-up tasks without restating their own settings
- **Git**
  - Sync strips and push affordances now fetch the branch's remote-tracking ref in the background (at most once a minute while shown), so the suggested action reflects upstream as it is now rather than as of your last manual fetch — a colleague's merge surfaces as "Pull" instead of a stale "Push". Toggle off under Settings → Git.
  - Landed notices now carry a Push button that sends the base branch to its tracked upstream (⌘⇧↩ does the same for the selected task), showing a "Pushed" check once the remote holds the commits; a rejected push opens a dialog with the Git error and a "Sync & retry push" recovery
- **SSH**
  - Daemon settings now show a QR code for mobile pairing: "Show QR code" in the connection details reveals a code encoding the LAN address and token, and the mobile app scans it (Daemons → scan icon, or the daemon picker's "Scan QR Code…") to add and connect to the host without typing — the same `goddard://connect` link also works from the phone's camera app
  - Adding a remote host in Settings → Daemon now starts with a "Connect via" picker — SSH or WebSocket — that selects which fields render, instead of offering destination, address, and token as peers where a filled destination silently discarded the other two; SSH is the default on unix and the option is omitted on platforms without SSH support
- A manual update check no longer depends on reaching the app menu — the command palette offers a "Check for Updates" command, and Settings → General shows the installed version next to a "Check now" button
- The Dock menu on macOS and the taskbar jump list on Windows offer New task, Check for Updates, and Settings
- GitHub Copilot sessions now support mid-turn steering: a message sent while the agent is working is folded into the running turn instead of waiting for it to finish
- Right-click an `@` file mention in a sent prompt to copy its path or show it in the file manager

### Experiments

- **Transcript**
  - **[Experimental]** Guided reading: an Experiments-page opt-in that shapes the leading letters of each word semibold in transcript prose, with Fixation (1–5), Saccade (10–50), and Opacity (0–100) sliders; Latin-script text only, and code, math, and monospace output are untouched
  - **[Experimental]** Turn status markers now judge each settled turn against an ordered tool-call sequence (reads and searches collapse to a count), failed-call output tails, per-file diff stats, earlier turn prompts, and context-window occupancy. The ending is a single calibrated pick — Complete, Awaiting input, Partial, Blocked, or Failed — while new flags catch risky diffs (Needs review), retry loops (Thrashing), and unconfirmed assumptions (Assumed); Unverified now also catches verification that ran and failed.
- **[Experimental]** Project memory now verifies the commit SHAs it cites: each distillation pass resolves commit-shaped tokens in MEMORY.md against git — landed on a ref, on a detached worktree HEAD, or orphaned with a same-subject successor — records the status in LOG.txt, and the distiller rewrites dead citations instead of propagating them as durable fact
- **[Experimental]** The Jev settings page now shows evaluation token usage — totals plus a per-feature breakdown (routing, turn status markers, memory, permission review) summed from the daemon's decision log

### Fixed

- **Sessions**
  - Show prompts an agent queues into a task via `goddard-agent` in the target session's follow-up queue — marked as sent by an agent — instead of hiding them in daemon memory, with a remove action that cancels delivery before the prompt runs.
  - Project memory and the project map now reach steer-capable providers as hidden context after the first prompt — session titles no longer pick up the injected blocks, and the context never renders as a transcript row. Providers without steering keep the prepended-prompt behavior.
  - A prompt swallowed between the app and the provider no longer leaves a turn spinning forever — after a minute without the provider's turn-start acknowledgement the turn settles failed with a "message never reached the agent" notice, and the check re-arms when reattaching to a session still reporting an unconfirmed turn
  - Fixed task titles that could show the hidden `<project-memory>`/`<project-map>` context blocks injected into a session's first prompt — Kimi echoes the prompt back as its title and Devin's stored placeholder can truncate inside a block, so both the prompt-derived fallback and provider-reported titles now strip those spans.
  - Creating a task with no project no longer fails at submit — the daemon swept a freshly provisioned workspace's project row before the first prompt could attach a task, and a missing workspace directory is now recreated (or restored from its archive) instead of dying inside an opaque provider spawn error
- **Sidebar**
  - A collapsed sidebar group's unread dot now sits at the row's right edge like a session row's indicator instead of trailing the group label
  - A selected task's sidebar row no longer repeats its unsent draft text — the composer already shows it — and the draft line now leads with a pencil icon so it reads as a draft
  - Starting a sidebar multi-selection with ⌘-click now keeps the task you're viewing in the selection, matching Finder's extend-rather-than-replace behavior — ⌘-click it again to leave it out — and batch menu items say how many tasks they act on ("Archive 3 tasks")
  - Drag-selecting text into the left window edge — in the terminal, the transcript, or anywhere else — no longer pops open the hidden sidebar; the edge strip now reveals it only on unpressed pointer motion
  - Pinned terminals now sort to the top of the sidebar's Terminals group instead of staying in creation order among unpinned rows
- **Providers**
  - Devin sessions no longer leave a subagent's tool calls stuck on "Running" — they settle when the subagent's lifecycle update arrives, and each subagent now shows up as a labeled "Subagent: …" row instead of a bare Tool entry
  - A turn stopped externally — for example by Devin's model server rather than by pressing Stop — now marks the session failed (red ✕) instead of earning a completed-turn unread dot.
  - Fixed project-memory distillation failing for Devin sessions: the headless driver now replays the session's stored reasoning effort and service tier so a folded base model id like `swe-2` resolves to an advertised packed id, and falls back to the advertised default model when nothing matches
- **Git**
  - The commit card's message preview now ends its last visible line with an ellipsis when the body is cut off — clamped paragraphs previously clipped mid-line with no marker, and a message with paragraph breaks could spill past the four-line preview
  - The command palette's "Sync branch…" row now shows the ⌘S shortcut hint, resolved from the live keymap.
  - The new task page's sync notice now reports the base branch a planned worktree will be cut from — and names it — instead of the local checkout's branch; its button fast-forwards or pushes the base when the checkout can't reach it with `git pull`/`git push`
- **Transcript**
  - Changed-files cards no longer silently disappear on large repositories: checkpoint captures now wait up to ten minutes instead of two, a lightweight pre-turn ref preserves a diff base when the full start snapshot never lands, and a "Saving changed files…" row holds the card's place while the capture is still running
  - A markdown table in a sent prompt no longer squashes into the bubble width sized by the message's short text — the bubble now takes its full width allowance whenever the prompt contains a table
- **Keyboard**
  - Experimental surfaces are now fully operable without the pointer — the Projects tab strip gains tab stops and a ⌘⌥3 chord for Review, the Git panel's upstream section toggles with Enter/Space, the Jev credential warning and settings gear are focusable, Inbox toolbar controls and GitHub detail actions activate from the keyboard, Automations switches use the shared toggle (which also stops a row switch from opening the detail pane), and settings' Apply/Test/Suggest/Revoke buttons share one keyboard-ready button.
  - The ⌘⌥1–⌘⌥9 favorite chords and ⌥Tab model cycling no longer stall on favorites stored as packed model slugs (e.g. `swe-2-medium`): the alias's suffix effort now applies to the session instead of the model's default, and the rotation positions itself on the folded base combo so every press advances
- **Appearance**
  - Dracula's text selection is now a visible purple wash — it previously reused the user-prompt bubble's exact fill, so selecting part of a sent prompt showed nothing
  - Menu text in dark themes stays legible again: the glass card's specular sheen is shallower, and each palette's text tiers are now solved to WCAG contrast floors over every surface — Zenburn, Rosé Pine Moon, Everforest, Dracula, and GitHub Dark menu items had fallen to 1.8–4.5:1 and now clear the bar. High Contrast mode widens text contrast too, not just borders.
- Switching projects from a new task's composer now moves that draft's "New task" row to the picked project — typed text and all — instead of stacking a second row under the old one; picking "No project" does the same
- The file editor's annotation chrome — the "Add to chat" pill, the comment editor and its input, and the hover tooltip — no longer renders in the code face inherited from the pane; each surface now sets the UI face explicitly

## [0.5.0]

### Features

- **Sessions**
  - New "Default workspace" setting chooses where new tasks start: "Last used workspace" keeps the current per-project behavior, "Local" always starts on the project's checkout, and "New worktree" always forks a worktree from the base branch last picked for that project
  - ⌘⇧D is now a "come back to this later" chain: consecutive presses jump to the most important task the chain hasn't shown — unread completions first, then the idle rotation — and a task is re-marked unread only if it was unread on arrival or settled a turn while selected, so parking an already-read task no longer manufactures a dot
  - The Resume… provider picker only offers providers that can enumerate their terminal sessions, and the Resume view explains when a provider can't expose them instead of showing an empty list
  - Resume… now lists terminal sessions whose project folder was moved or deleted — marked "folder missing" — and resumes them in the nearest folder that still exists
  - The Resume view now says when a provider's CLI isn't installed on this machine instead of showing an empty session list
  - The pin (⌘⌥P) and mark-unread (⌘⌥U, ⌘⇧D) shortcuts now confirm what they did with a toast — including batch selections and pinned terminals
- **Providers**
  - ⌥Tab cycles the composer session through its favorited model+effort combos plus the most recently used selection
  - Switch a started task to a different provider from the model picker: the pick now warns about compaction cost, Jev extracts the relevant transcript verbatim, and the session resumes on the new provider with that context injected into the next prompt. Switching back resumes the earlier provider-side session and injects only the work it missed; a provider session that can no longer be resumed is restarted with the full compacted history and marked in the transcript. Requires a configured evaluation backend, shared with Auto model routing.
- **Git**
  - New "Change base branch…" command (⌘K) for a task's worktree: it shows the current base, offers the repo's other local branches, and replays the task's own commits onto the pick with `git rebase --onto` — the worktree must be committed first, conflicts open the usual resolve-in-chat dialog, and the pick becomes the branch Land targets
  - Generated commit messages are now reviewable before they land: a Generate action (⌘G) fills the dialog's message field instead of committing immediately, dismissing mid-generation actually cancels (the commit used to land anyway), and a caption names the provider and model doing the generating
- **Transcript**
  - System notices in the transcript — "Stopped", "Turn completed", provider failures, goal changes — now lead with a status icon so they read as chrome, not agent replies
  - The "Sent by agent" chip on agent-authored prompts now opens the task that sent it; archived and deleted source tasks leave the chip inert
- **Terminals**
  - Selecting text in the integrated terminal now copies it to the clipboard when the mouse is released — like iTerm2's copy-on-select — with a new "Copy on select" setting to turn it off; the selection itself stays visible
  - Terminal panes drop their header strip — the status dot, title, and working directory are gone and the grid runs to the top edge, with command status still reported on the terminal's sidebar row
  - New "Terminal link modifier" setting chooses which key opens links and file paths when clicked in the integrated terminal — Option instead of Command on macOS, Alt instead of Ctrl on Linux and Windows; the unselected key stays a plain click
  - Mouse-aware terminal programs — vim, htop, lazygit — now receive clicks, drags, releases, and scrolls (SGR, UTF-8, and X10 encodings); Shift-click still selects text, Shift-scroll still reaches the scrollback, and links keep opening via the modifier click unless the new "Open links in mouse-aware terminal programs" setting is turned off
- **Settings**
  - The Experiments settings page now opens behind a one-time warning that experiments can be buggy or corrupt your data; accepting it once reveals the toggles
  - Settings gains a dedicated Terminal page — font size, link-click modifier, mouse-aware links, and copy-on-select — while the math/Markdown/token-speed display options moved to Appearance and General now groups its rows under Sessions, Git, and Notifications headers
- **SSH**
  - Changing daemon exposure no longer restarts the daemon or interrupts running tasks: the exposed listener opens, rebinds, and closes in place over a new `setDaemonExposure` command, while the loopback listener and every active session keep running — so toggling "Expose managed daemon" in Settings is safe at any time
  - Daemon access tokens now read as 12-word mnemonic phrases — easy to read, say aloud, and type when connecting Goddard Web or a phone — while previously generated hex tokens keep working unchanged
- Click a filename wherever one renders — activity rows, diff file headers, attachment tiles, checkpoint previews, and dialog file lists — to open it in its default app
- The command palette now includes Remove project…, which removes a project and its tasks from Goddard without deleting the project folder from disk
- Select text in a right-panel file editor — or in its rendered markdown preview — and "Add to chat" pins a commented highlight there that quotes into the next message as @path with a [Selected lines N-M] marker and a fenced block
- The Projects page no longer docks a composer — ⌘N goes to the New task page instead, and opening the page or cycling its projects no longer creates a task draft (or connects to a remote host) just for viewing

### Experiments

- **[Experimental]** QA review moves behind its own Settings → Experiments opt-in — the Projects page's Review tab only appears while it's enabled.
- **[Experimental]** Auto model routing now maps each task class — Routine, General, Demanding — to a provider, model, and effort configured under Settings → Jev, with a "suggest from recent usage" button that fills them from your most-used combos: Jev classifies the task at session start, the routed model locks for the session's life, and a per-turn evaluation can shift reasoning effort at high confidence while the model stays put
- **[Experimental]** Sandbox VM environment: opt in under Settings → Experiments to run a task's agent inside an isolated Linux ARM64 VM instead of on this Mac. The access menu gains an Environment section (This Mac / Sandbox VM), each sandboxed task boots its own VM with the worktree mounted read-write and dev-server ports forwarded, and Codex and Claude run inside the guest with API credentials proxied — never copied in. General → Daemon can also make sandboxing the default for new tasks. The window title's Sandboxed badge only shows while a sandboxed session is on screen.

### Fixed

- **Sessions**
  - Mobile's /resume command no longer offers resume for a provider that's disabled in Settings
  - The Resume… provider list no longer offers disabled providers, and Resume opens on an enabled provider when the current session's provider is turned off
  - The Resume… command is hidden when no provider could offer sessions — every provider is disabled or no provider CLI is installed
- **Providers**
  - The Providers page's Checked caption reserves its line so rows no longer shift when it appears or disappears, and it now repaints itself at the minute and hour boundaries instead of going stale on an idle page
  - Provider rows show Checking… until the first detection completes instead of flashing Not detected, expanding a provider's settings no longer steals keyboard focus into the binary path field, and the setup buttons respond to Enter and Space without swallowing modified chords
  - The Set up button on an undetected provider now expands its documented install and sign-in steps instead of immediately running them — the expanded row's Run in terminal, which previews the exact script, stays the explicit way to execute it
  - A failed provider setup now leaves its embedded terminal open with the error visible instead of vanishing, sign-in flows that print a localhost URL no longer kill the terminal mid-login, and clicking Run in terminal while an install is running refocuses it instead of killing it
- **Git**
  - Git and `gh` invocations now run with the login shell's search path, so helpers spawned by name — `git-lfs` during checkout, credential helpers, `core.sshCommand`, signing programs — resolve when the app is launched from Finder instead of dying with "command not found"
  - The Git panel's "Land onto `<base>`" button now asks first — a confirmation names the base branch and the commit count before the rebase-and-fast-forward rewrites the shared branch
  - Creating a worktree no longer fails when Git's LFS filters can't run — the worktree materializes with LFS pointer stubs and a notice to run `git lfs pull` inside it instead
  - A worktree creation that fails partway no longer poisons the name — the leftover claim directory and any half-registered worktree are cleaned up, so retrying with the same name succeeds instead of failing with "already exists"
- **Transcript**
  - Copying a selection that covers exactly one inline code span puts just the code on the clipboard, without the surrounding backticks
  - The "Landed on `<base>`" transcript card now spans the message column and starts collapsed: its header opens the commit list, subjects take the width the hashes don't need, and a "Show N more commits" row reveals commits beyond the first five
  - Commit-looking hex in agent replies — UUID segments, content hashes — no longer gets a commit affordance: each candidate is verified against the repository before the underline, hover card, and diff link appear
- **Terminals**
  - ⌘⇧T with a terminal on screen no longer spawns a duplicate — it cycles to the next terminal in sidebar order, wrapping past the end (a lone terminal folds back to where it took over); with no terminal selected it still opens the group on the last-shown one, or a fresh global terminal in ~ when the group is empty
  - ⌘T with a session selected opens a global terminal in the session's workspace instead of a session-owned one — it no longer appears in that session's right panel; session terminals still come from ⌘J or the panel's terminal button
- **Settings**
  - Revoking an always-allowed app on the Computer Use settings page now confirms first, naming the app whose grant is being dropped
  - Tab and Shift-Tab now move through every settings form, not just the custom command editor — fields and controls across all settings pages register as tab stops, and buttons that could be focused but not activated (integration cards, skill actions, computer-use permissions, usage selectors) now respond to Enter and Space
- Removing a friend and revoking a paired device now ask first — a confirmation names the friend or device instead of dropping them on one click
- The GitHub inbox's Done action now confirms first — it's irreversible on GitHub's side — and a failed Done write puts the thread back immediately instead of waiting for the next poll to restore it
- ⌘N always lands on the New task page now — on Projects, Drafts, Automations, Inbox, and Settings it opened the recent-project switcher over the page (or did nothing in Settings) instead of navigating; the switcher still answers ⌘N while New task is the page on screen
- OAuth sign-in for MCP integrations works across providers that were failing: registered redirect URIs carry the real `/oauth/callback` path, the loopback redirect uses `localhost` (Supabase rejects `127.0.0.1`), and discovery follows RFC 9728 protected-resource metadata to reach the true authorization server — fixing connects for Supabase, Atlassian, Monday, GitHub, and Linear
- The Archived Chats search now resets when you leave the page instead of reviving the last visit's query on return
- The file viewer's "Open on GitHub" button now only appears when the remote actually has the file — untracked, uncommitted, and unpushed work no longer opens a 404 — and links to the remote branch (or pushed commit) GitHub can serve rather than the local branch name
- Project memory's git exclude now lands in the shared git dir where it takes effect — linked worktrees wrote it to a per-worktree `info/exclude` git never reads — and the pattern narrows to `.goddard/memory/` so `.goddard/commands` stays committable
- Landing a checkout's commits now clears its sidebar unpushed-count badge right away instead of waiting out the rescan cadence; pushes and new commits refresh the badge on the same moment too
- Remote hosts no longer interrupt with SSH password prompts or connection errors until you actually use them: background connects run non-interactively and retry with backoff, the auth prompt only appears when you open, submit to, or fork a session on that host, and offline or password-required hosts are badged in the sidebar with a reconnect action. Adding or editing a host in Settings connects right away and accepts its host key on first contact, offline rows get a Connect button, a failed attempt toasts the cause, and prompts queued to an unreachable remote are restored to the composer or saved as drafts instead of being lost. Prompts written in a remote project's draft also start their session on that remote instead of failing against the local daemon
- Stopping a turn no longer leaves the chat looking frozen: foreground commands show Stopping until the agent confirms they exited, follow-ups typed while the provider finishes winding down sit visibly in the queued-message card instead of vanishing into the driver, and closing terminals or restarting runtimes no longer stalls the session behind the old process's teardown

## [0.4.0]

### Features

- **Sessions**
  - Archiving a task now shows a "Task archived" toast with an Undo button that restores it — a multi-selection archives as one undoable group
  - Sessions can be swept into dormancy: hold Option while hovering a session and its pin button becomes a broom, or use "Move to Dormant" in the row's context menu (works on multi-selections too). Tasks with no activity for 7 days go dormant automatically — pinned and in-progress tasks are exempt, a task with uncommitted work keeps its worktree on disk, and the threshold is adjustable under Settings → General ("Dormant after", including a "Never" option). Under Date grouping dormant tasks collect in a collapsed "Dormant" group at the end of the sidebar; under Project grouping they stay inside their project, always below the fold — once every live session is revealed, "Show more" becomes "Show dormant". Dormant tasks stay until you archive them: any new activity, or "Restore" from the context menu, wakes them back into the list
  - Opening a task with unseen completions now shows an accent dot beside the first line of the agent's latest reply, fading out on the first scroll
  - `/side [prompt]` opens a side chat in the task's right panel — a fresh session linked to the task that can read its transcript with `goddard-agent read` and message it with `goddard-agent prompt`. Side chats live as tabs in the panel, out of the sidebar and switcher, resume across restarts, and are deleted with their parent task.
  - Selecting a task now reopens its transcript at the scroll position you left it at instead of jumping to the last prompt; tasks with unread completions or a pending question still open on their last turn.
- **Composer**
  - Typing a quote, backtick, or bracket over a text selection in the composer now wraps the selected text in the matching pair instead of replacing it
  - Collapsed text pastes now fold into the composer input as "Pasted text" chips at the paste position instead of collecting above it; pastes over 64 KB still become `paste.txt` file attachments
- **Providers**
  - ⌥Tab cycles the composer session through its favorited model+effort combos plus the most recently used selection
  - Goose is now a supported provider, driven over the Agent Client Protocol (`goose acp`). Goose sessions stream, prompt for permissions, and can be imported into Goddard like other ACP providers; the model comes from your `goose configure` setup.
  - The model picker's search field understands structured tokens — `provider:<id>` (e.g. `provider:pi`) and `effort:<id>` — which filter on the row's fields and wash the recognized value so a working token reads differently from a mistyped one; clicking a provider in the rail now toggles its `provider:` token instead of scrolling, while the favorites and recents buttons still jump to their sections
  - Every provider's model catalog now folds exploded aliases — `swe-2-high` and `swe-2-high-fast` listed next to (or instead of) `swe-2` — into one base row with a strength-ordered effort ladder and fast tier, the same fold the model picker already applied to Cursor's CLI slugs
- **Git**
  - New "Resolve land conflicts in chat" setting (Settings → General) sends the conflict-resolution prompt to the owning task's chat automatically when a land stops on rebase or merge conflicts, instead of showing the conflict dialog
  - Rank branch picker results by a blend of name fit and last-committed recency; with no search text the list now orders by most recently committed
  - Link commit hashes in agent messages: hovering shows the commit card, and clicking opens the commit's diff in the Git panel (requires the Git panel experiment)
  - Drag the divider between an open commit's diff and its file tree in the Git panel to resize the split; it adjusts the same panel width as the panel's own edge
  - The new-task sync strip now reads Pull changes when the checkout trails upstream and offers Push changes when it only leads, instead of always saying Sync changes
- **Navigation**
  - The Archived page's search now matches message text inside archived chats, not just titles and project names — rows found on content show a snippet of the matched line
  - The command palette gains a Prompts section listing every discovered prompt template: picking one with an argument hint inserts `/name ` for the usual submit flow, and any other inserts the expanded body so the prompt is visible and editable before it sends. "Save as prompt template" parks the composer draft and writes it to `~/.config/goddard/commands/<slug>.md`, and "Open prompts folder" keeps management in the markdown files that are already the source of truth
- **Permissions**
  - New tasks now default to Auto-accept edits instead of Full access — file edits apply without prompts while commands and other actions still ask first
  - Switching to Full access for the first time now shows a one-time confirmation explaining that the agent can run commands and edit files without approval prompts
- **Settings**
  - Settings → Daemon now shows the commit the app and the connected daemon were each built from, so a stale app/daemon pairing is visible at a glance
  - The settings sidebar now behaves like the chat sidebar: it shares the same width, drags wider or narrower from its right edge, and picks up the macOS sidebar transparency (vibrancy or Liquid Glass) when that setting is on.
- **Friends**
  - Friends and file transfers now find direct LAN paths through mDNS endpoint discovery instead of routing through relays, working even with the internet down
  - Manage pairings under Settings → Friends: pending requests show the requesting device with approve and decline controls, and the paired-devices list can revoke any device's token independently
- ⌘W on a terminal filling the main area kills it — with a confirmation first while a command is still running inside
- Keybindings search now filters by the keys themselves: typing a modifier in any spelling — "cmd", "command", "opt", "option", "ctrl", "control", "shift", "shft", "fn", or the ⌘⌥⌃⇧ glyphs — lists every binding that uses it, key names like "tab" or "f5" match too, and combinations such as "command p" narrow to the chords using them all.
- Discover and pair with daemons on the local network: an exposed daemon now announces itself over Bonjour and the share endpoint's encrypted link, Settings → Daemon lists nearby daemons with a Pair button, and the mobile app's daemon list shows an "On your network" section — approving a request on the host issues a revocable per-device token, so adding a machine no longer means copying an address and token by hand
- On macOS 26, the transparent sidebar renders as real Liquid Glass (`NSGlassEffectView`) lensing the desktop; older macOS keeps the existing vibrancy path unchanged. The transparency slider now drives the sidebar's translucent fill over the material — solid through frosted glass to a bare lens at 100%. Context menus and dropdowns get a Liquid Glass treatment too — a translucent card with a specular top sheen over whatever lies beneath
- Opening the right panel (⌘⌥B or the panel toggle) moves keyboard focus into the active surface — the terminal, browser, file editor, or diff file tree — so its keybindings (⌘R reload, ⌘± code zoom, find toggles) work from the first keystroke; surfaces with no focusable body focus the panel itself
- New "Sidebar draft previews" setting (General) shows a task's unsent composer draft on its own line under the sidebar row's title, drawn in the theme's alert color so an abandoned draft stands out

### Experiments

- **Friends**
  - **[Experimental]** Add project sharing between friends: pick which projects a friend can see, and when their share matches one of your repos by `origin` remote you can opt in to automatic sync — the default branch syncs out of the box, other branches are per-branch toggles, and commits you land auto-push (toggleable). A friend's push syncs immediately; a rebase conflict or dirty checkout raises an alert offering resolve-in-chat, merge instead, or abort — aborting pauses that branch until you sync it manually.
  - Attach an optional message when sending a file or folder to a friend — the receiver's chat shows the note above the delivered file as an agent-style message, inherits their last-used provider/model, and stays provider-selectable until they prompt it; the quarantined session's composer stays live: Enter on the empty composer hands the files and note to the agent while the transfer stays quarantined until trusted
  - Opt in to session sharing per shared project: a "Share sessions" toggle under each outgoing share lets a friend list that project's sessions and peek into any of them — live and read-only. Watched sessions show a banner naming the friend, never touch the friend's runtime, and disappear from view the moment sharing is revoked.
  - Move Friends — the friend-to-friend file transfer page — behind a Settings → Experiments toggle, off by default in release builds
  - Harden friend transfers against lost control messages: a missed done receipt no longer fails a completed download or hides the received file, sends dial with timeouts and stall to Failed instead of sitting at 0 B, and failures log their cause
  - Apply friend-request responses in one click — accepting mirrors the friend into the roster immediately instead of waiting for the protocol task, and repeat responds resolve as no-ops
  - The sharing surface's destructive actions now confirm before they run: unsharing a project, disabling a sync link, and aborting a stopped sync each ask first and name what they tear down
  - Add a customizable display name (what friends see) and per-friend local nicknames; completed transfers now also get a readable `Name-file` symlink under `~/Documents/Goddard/From Friends/`
- **[Experimental]** Reviewed Auto access: the Auto access mode now sends provider permission requests through the configured evaluation backend (Settings → Evaluation) instead of blanket-approving them. A `clear` verdict allows the action once — never a durable grant — while caution, an unreachable backend, or an unreadable answer escalates to the normal permission prompt, so Auto without credentials degrades to ask-the-user. Providers with their own review (Codex, Claude, fx, Droid) keep their native escalations.
- **[Experimental]** Automations: opt in under Settings → Experiments for an Automations page (⌘⇧U) that runs prompts on a trigger — hourly, daily, weekdays, weekly, a custom cron expression with an optional IANA timezone, or a webhook URL that fires a run on each POST — running each into a fresh task, a new worktree, or an existing one, with a run history that links every run back to its task. Deleting an automation confirms first — it names the automation and warns that its run history goes with it.
- **[Experimental]** MCP integrations: a new Settings → Integrations page (Experiments opt-in) connects official remote MCP servers — Linear, GitHub, Notion, Stripe, Figma, Supabase, and more — to the agents you choose. Goddard owns sign-in (OAuth or API key, credentials in the keychain) and serves every agent through its local MCP proxy, so providers never see upstream credentials. Connect once, any provider. Disconnecting an integration confirms first, naming the integration it signs out.
- **[Experimental]** Auto model routing gains a dedicated Settings → Jev page for the backend credentials and routing targets — reachable from the Auto row's gear button, which shows a warning badge while the selected backend has no API key. Each task class (Routine/General/Demanding) maps to a user-picked provider, model, and reasoning effort, and Jev can suggest mappings from recent usage. The routed model locks in at session start while Jev reevaluates the reasoning effort on every turn, changing it only when confident
- **[Experimental]** Project map: opt in under Settings → Experiments to give every new session a compact structural map of its workspace — the top-level symbols of the most-referenced files, budgeted near 1,000 tokens and prepended to the first prompt — so the agent skips cold repo exploration. A composer chip tracks indexing, and the sent map lands as a collapsible transcript row.
- **[Experimental]** Project memory: each project keeps a `.goddard/memory/` store (a curated `MEMORY.md` plus an append-only `LOG.txt`) that the daemon maintains automatically — finished sessions are distilled into durable notes in the background, and the store is injected into every new session's first prompt so agents start with prior decisions, preferences, and failed approaches instead of zero context. The store is excluded from git via `.git/info/exclude`, never appears in the transcript, and can be inspected or edited directly.
- **[Experimental]** QA review: proposed work lands on `qa` unreviewed and promotes to the base branch through the longest approved prefix. The Projects page gains a Review tab listing the queue oldest-first — `Test-Plan:` trailers and sensitive paths mark commits that need a human while everything else auto-approves — with per-commit approve, reject-and-revert, and a promote control for the approved frontier. Decisions live in `refs/notes/qa` and sync to friends over the existing share path. Reject-and-revert confirms first, naming the commit it's about to revert on the shared branch.
- **[Experimental]** Sidebar dock: opt in under Settings → Experiments, then hover anywhere along the sidebar's bottom strip to raise a quick-action dock — Inbox, Archived chats, Shortcuts, and Settings (plus Friends when its experiment is on) as round buttons that slide up from below the window's bottom edge to overlap the strip, magnify toward the pointer like the macOS Dock, slide back down when the pointer leaves, and stay raised while the pointer is on them even when a button opens Settings
- **[Experimental]** Turn status markers: opt in under Settings → Experiments to have the evaluation model score each finished assistant turn against a fixed marker set — complete, awaiting input, unverified, partial, blocked, failed, drifted — and show the markers that clear their threshold as chips with a confidence percentage under the response. Evaluations run only for the session on screen; turns that end off screen are scored when you open it. Requires a configured evaluation backend, shared with Auto model routing.

### Fixed

- **Sidebar**
  - Archiving a task mid-⌘⇧D sweep no longer lands selection back on a task the sweep just marked unread; the departure falls through to the next genuinely unread or idle session until another navigation ends the sweep
  - Holding ⌘ no longer shows the ⌘1–⌘9 row chips while a sidebar multi-selection exists, so the hints don't advertise a single-task jump over an active batch
  - Holding ⌘ for the ⌘1–9 sidebar chips no longer hides a session row's status icon, pin/archive controls, worktree and PR badges, or timestamp — the chip is now a pure overlay and the row underneath stays put
  - Folding the sidebar's Terminals group now returns to where you were — the fold skips every intermediate terminal in the back stack instead of landing on the previously viewed terminal
- **Providers**
  - Fix ACP tasks losing their conversation after Move to Worktree: a failed `session/load` — e.g. while the replaced runtime still held the provider's session lock — silently started a fresh provider session and overwrote the resume cursor. Failed resumes now retry transient errors briefly and surface the failure instead of forking onto an empty session
  - Antigravity's model list folds `base-effort` spellings like `gemini-3.1-pro-high` into one model row with an effort picker and drops the parenthesized effort from the label ("Gemini 3.1 Pro"), while traitless suffixes like `claude-opus-4-6-thinking` keep their full id instead of resolving to a base the CLI rejects
  - Selecting a Devin model no longer fails with "did not advertise model": the picker stores the folded base id with effort and fast as separate traits while Devin's ACP session advertises packed uids, and the stored traits are now repacked into candidate ids before matching
  - The model picker's rail no longer shows buttons for sections with no rows — other providers during a locked session, providers whose combos are all favorites or recents, and favorites/recents jumps whose stored entries no longer resolve to picker rows
  - OpenCode sessions no longer fail to start when the session server is slow to boot — its startup budget is now 30 seconds, up from 10
  - Detect provider CLIs installed after the daemon started and ones on PATH only via interactive shell config: provider refresh re-captures the login-shell environment, and a missed binary falls back to a single `command -v` resolution across all providers
  - Stop now interrupts an in-flight Computer Use `js` call on every provider: Goddard drops a `cancel-kernel` marker into the session's process directory that the QuickJS kernel polls, since its synchronous serve loop can never see an MCP `notifications/cancelled`. Stopping a Codex turn also keeps the app-server resident like every other provider instead of ending the process
  - Fixed Vercel AI Gateway evaluation calls failing with HTTP 400: `noul` questions are now translated to the spec's `boolean` type (and back on answers), the answering model id is read from gateway routing metadata, and the request no longer forces Zero Data Retention, which requires a Pro or Enterprise plan.
- **Git**
  - Re-picking a draft's base branch no longer runs `git switch` or disables branches owned by other worktrees — the draft's detached worktree is re-pointed in place, so every branch stays selectable
  - Archiving a chat no longer deletes its worktree while another unarchived chat shares it; the directory is removed once the last sibling chat is archived.
  - Syncing a checkout from the new task strip can no longer open a Git editor in the terminal tab — the pull now runs with `core.editor` and `sequence.editor` stubbed out
- **Panels**
  - Clicking a file row in a changed-files card now opens that file in the Review panel's turn diff instead of the file viewer, matching the Review button's destination
  - Keep the sidebar visible when the right panel is maximized — the layer now covers only the session column, and toggling the sidebar resizes the layer to match
- **Appearance**
  - In High contrast mode, the chevron carets on select-style controls and the disclosure chevrons on expandable rows (settings sections, transcript folds, menus) now render one text tier brighter so the affordance stays legible.
  - Browsing themes in the Appearance selectors no longer flashes back to the current theme a moment after each preview while "Match system appearance" is on
- The composer's access-mode rows now read but can't be picked while a turn is running — previously switching the mode mid-turn restarted the driver and silently cancelled the turn
- Fixed `~/Documents/Goddard/From Friends` symlinks pointing at the `transfers/<uuid>` folder instead of the received file itself.
- Shrunk the installer back to its old size — the Copilot SDK's default `bundled-cli` feature was embedding the entire ~118 MB Copilot CLI archive in the daemon even though sessions always launch the installed `copilot` binary, which had grown the download from ~35 MB to ~176 MB
- The Keybinding Manager no longer reports permanent unresolvable conflicts for declared fall-through pairs like ⌘N/⌘⇧N — bindings whose winner propagates the keystroke to the next command when its runtime gate fails
- Connecting to a remote host over SSH works again: the control socket option was passed in a form `ssh` rejected outright, the control master was started in confirmation mode so every later command and port forward was denied, and a host with no published daemon build failed right after the bundled daemon was uploaded.

## [0.3.0]

### Features

- **Sessions**
  - New "After archiving a task" setting (Settings → General) picks where selection lands: the next unread completion (default), the next non-busy session in sidebar order, or a fresh task composer
  - Archived chats now show a green checkmark and "Landed" label when their work was landed onto the base branch with `/land`
  - Add a "Mark all tasks as read" command-palette action that clears every unseen-completion dot at once
  - The "Task unarchived" toast now advertises ⌘⌥O — pressing it jumps straight to the restored task
- **Sidebar**
  - Collapsed sidebar groups now show the same unread dot sessions and terminals use when any hidden row has an unseen completion
  - Sidebar project groups now cap at seven chats; the "Show more" row reveals the rest in batches of thirty, so an active project can't grow its section without bound
  - Select multiple sidebar tasks with ⌘-click (⌘⇧-click extends the range) and act on them together — row menus and task shortcuts like pin, mark unread, archive, and copy working directory apply to the whole selection
- **Providers**
  - Add Antigravity as a provider: its sessions run the `agy` CLI's own TUI in a task-scoped terminal — the first prompt launches `agy -i`, reselecting a started session resumes with `agy --conversation`, and status and title come from agy's own store. The composer steps aside once the session starts so keystrokes belong to the TUI
  - Model picker is now one virtualized, filterable list with a jump rail instead of provider tabs: starred favorites lead (drag to reorder, ⌘⌥1–⌘⌥9 to apply), then recently used combos, then every provider's models — each row enumerates a model/effort/tier selection, with the provider mark on a second line and effort and fast mode drawn dimmer beside the name. Rail buttons clear the filter and scroll to that section, ⌘E / ⌘⇧E cycle reasoning effort for the current model in either direction, and packed CLI aliases (e.g. Cursor's `-high-fast` slugs) fold into their base model's effort and tier options
- **Git**
  - Landing a task now records a "Landed on `<base>`" card in its transcript listing the commits that landed — each SHA opens the commit diff — so where the work went stays visible in the session's record.
  - ⌘S now opens a "Sync branch…" picker outside the file editor (where ⌘S still saves). It lists the repository's checkouts that track an upstream — defaulting to the current branch in a session — and pulls with `git pull --rebase` (or merge, per the sync setting). Conflicts reuse the sync-conflict dialog, whose "Resolve in chat" now starts a new chat on the folder being synced. A new "Resolve sync conflicts in a chat" setting skips that dialog entirely: a pull or land that stops on conflicts starts a fresh chat on the checkout with the resolution steps already sent
- **Transcript**
  - Copying a selection from an agent message now puts markdown on the clipboard — `**bold**`, `` `code` ``, links, headings, list markers, quotes, and fenced code blocks — instead of flattened rendered text
  - Tables can be resized by dragging a column boundary (or focusing it and using the arrow keys): markdown tables in the transcript, the Keybinding Manager, the Projects page's Worktrees and Branches lists, and the Usage breakdown tables
- **Terminals**
  - Rename sidebar terminals inline — double-click the title or pick Rename from the row's menu, just like sessions
  - Closing the terminal you're viewing now selects a neighbor terminal instead of leaving a dead pane
- **Keyboard**
  - The Keybinding Manager's table now edits bindings in a capture modal with one slot per command, ordered by surface: the on-screen keyboard wears platform glyphs, a tooltipped conflict count cycles through the offending commands, and only true conflicts are marked
  - Menus support the native press-drag-release gesture: hold a menu trigger (or right-click for a context menu), drag onto an item, and release to pick it — releasing over nothing dismisses
- **Appearance**
  - New "Border intensity" slider (Settings → Appearance) fades borders and separators from invisible up to their original contrast — the default lands fainter than before
  - On macOS 26, transparent chrome renders as real Liquid Glass (`NSGlassEffectView`): the sidebar and the chat composer card float on glass that lenses the desktop, tinted by the active theme. Older macOS keeps the existing vibrancy path unchanged.
  - Sidebar transparency gains an Amount slider (Settings → Appearance): dial how much of the desktop shows through the sidebar, 0–60%. The default moves from a barely-visible tint to 25%.
  - The Appearance settings gain a collapsible Preview row showing a miniature transcript — user bubble, assistant reply, and syntax-highlighted code — that opens automatically while a theme selector is open, so palette options can be compared on real content
- ⌘⇧. flips a draft's environment between this Mac and the sandbox VM — the Environment section of the ⌘. mode menu, without opening it
- The file viewer's image preview now pans on scroll and zooms around the cursor with ⌘-scroll
- "New task in…" (⌘⇧N, also in the File menu and command palette) fuzzy-searches directories on disk and starts a task in the pick — the directory becomes a temporary project that appears in the sidebar with a clock-folder icon and leaves the project list once its last task is removed; workspace toggle moves to ⌘⌥N and the branch picker to ⌘⇧⌥N
- Received-file sessions now default to the Sandbox VM environment, so once a transfer is trusted the agent still runs isolated from this Mac
- “Create draft” parks the composer’s contents — text, attachments, and annotations — as a saved draft tied to its chat or project; a count button beside the composer’s access control opens the new Drafts page, where drafts can be searched, edited inline, hidden, deleted, or dropped back into their composer (⌘Z restores a used draft)
- Settings search now matches setting titles and descriptions across all pages: every section with a match renders in one scrollable list with the matching text highlighted, and the sidebar filters to those sections (clicking one scrolls to it)

### Experiments

- **Git**
  - **[Experimental]** The GitHub integration moves behind a Settings → Experiments toggle — the inbox sidebar row, ⌘⇧I page, and notification polling all switch off until it's enabled — and gains two new surfaces: a "New GitHub Issue" command-palette action that scans `.github/ISSUE_TEMPLATE` and opens a native form for Markdown templates and blank issues (YAML forms hand off to the web), and `#`-completion in the composer that resolves issues and pull requests on the workspace's GitHub remote, drawing them as chips in the transcript
  - **[Experimental]** The Git panel's top region — the commit box, or an open commit's file tree — is now split from the commit log by a draggable divider whose position persists, so opening a commit no longer shifts the layout
  - **[Experimental]** New Projects page (⌘⇧P, or the sidebar row beneath Search): each project gets Worktrees, Branches, Issues, and Pull Requests tabs (⌘⌥1–4) backed by the local repo and `gh`. Remote-tracking branches group under collapsible remotes that fetch on expand, rows follow macOS multi-selection with right-click menus and a bulk action bar, and a docked composer chips the current project, tab, filter, and selection
- **Friends**
  - **[Experimental]** Move Friends — the friend-to-friend file transfer page — behind a Settings → Experiments toggle, off by default in release builds
  - Harden friend transfers against lost control messages: a missed done receipt no longer fails a completed download or hides the received file, sends dial with timeouts and stall to Failed instead of sitting at 0 B, and failures log their cause
  - Apply friend-request responses in one click — accepting mirrors the friend into the roster immediately instead of waiting for the protocol task, and repeat responds resolve as no-ops
  - Add a customizable display name (what friends see) and per-friend local nicknames; completed transfers now also get a readable `Name-file` symlink under `~/Documents/Goddard/From Friends/`
- **[Experimental]** Move Computer Use behind an Experiments opt-in: turning the experiment on reveals the Computer Use settings page and lets sessions drive the bundled Cua Driver helper, including in release builds
- **[Experimental]** Auto model routing: opt in under Settings → Experiments to add an Auto entry to the model picker. A task's first prompt is classified by the evaluation model and routed to a provider and model from your routing policy (~/.goddard/route-policy.json), with BYOK evaluation backends for TypeSafe, Vercel AI Gateway, and Cloudflare Workers AI and routine/general/demanding class-level target pickers. Class targets default to session-scoped tiers (`session:tier:*`), which upgrade or downgrade within the provider you already picked; global `tier:*` targets resolve through the policy's preferred-provider order instead.

### Fixed

- **Composer**
  - Large pastes collapse less eagerly (20 lines or 4 KB, up from 4 lines or 500 bytes), and collapsed pastes now show as a compact "Pasted text" chip that previews the leading characters on hover.
  - ⌘Enter now steers a composer draft that only contains comment annotations, instead of doing nothing
- **Providers**
  - On Linux, provider sessions no longer die at launch: the daemon's process guardian handed spawned CLIs `/dev/null` for stdin because dash assigns it before applying `<&0`, so stdio-based providers exited immediately — the child now inherits stdin through a saved descriptor
  - Stopping a turn now stops its live background work at the provider too — a retained runtime no longer keeps running while the transcript claims it halted — and a steer sent just before Stop can no longer acknowledge into the settled session afterward
- **Terminals**
  - A global terminal now remembers its own right panel — switching away from a task no longer leaves the task's panel open over the terminal, and the panel's tabs and visibility return as they were left
  - A sidebar terminal no longer resets into the selected task's worktree after a `cd` — session terminals only respawn when the workspace itself moves, and terminals opened at a chosen directory keep it
- `/land` no longer dead-ends on a plain local checkout — the command palette's "Land changes" only appears for worktree sessions, and running `/land` where it can't apply explains why instead of erroring
- ⌘⇧N now reliably cycles the ⌘N project switcher backward — a fast press can no longer slip through to the draft's workspace toggle, and the chord opens the switcher in reverse on a draft too
- The sidebar peek no longer dismisses when archiving, pinning, or renaming a session from the hover-revealed sidebar

## [0.2.1]

### Features

- **Providers**
  - Add a real compact command: the daemon routes compaction through the provider instead of faking it with a prompt, and Codex and OpenCode 2 show context compaction as its own activity card
  - Add GitHub Copilot as a provider via the official Rust SDK, with rewind and branch through `sessions.fork` and composer attachments sent as structured attachments
- **Git**
  - The Projects page's docked composer gains the chat footer's project, worktree, and branch pickers and a working model selector, so a task is fully configured before it is created
  - New opt-in setting fast-forwards the local default branch — plus any extra branches you list — to its tracking branch before a new worktree is based on it
- **Panels**
  - Preview images and SVGs in the file viewer — refreshed from just-saved bytes — and jump to a line with ctrl-g
  - Open @-mention file references from user prompts in the right panel
- **Terminals**
  - Rebind ⌘T to always open a new terminal rooted in the current context — the on-screen terminal's directory, the selected session's workspace, or ~ — moving the Terminals chord to ⌘⇧T and leaving Toggle Workspace reachable from the menu, command palette, and Work-in chip; ⌘⇧N now toggles the workspace on the new task page
  - Sidebar terminal rows no longer show a checkmark when a command exits cleanly; a terminal that finishes while off-screen now gets an unread dot that clears when the terminal is next focused
- **Navigation**
  - Jump to file:line[:column] straight from the ⌘P finder
  - Retarget ⌘D as "Go to next unread completion": it always picks the topmost unread row, cycles idle sessions once the unread queue drains, skips sessions with queued prompts, and ⌘⇧D is now a positional sweep instead of a next-unread jump
- **Appearance**
  - New "High contrast borders" setting (Appearance) widens border-tier contrast so control outlines meet WCAG's 3:1 non-text floor; it turns on automatically when the OS Increase Contrast accessibility setting is enabled
  - Borders, separators, and outlines are softer by default — hairline rules sit at 1.4:1 and filled surfaces like the composer, cards, menus, and tooltips use a new subtler outline tier
- Archiving a task whose turn is still running now asks for confirmation first instead of silently stopping the turn
- Add a Settings → Friends page for friend-to-friend file transfers: probe-based presence, incoming requests you accept or deny, live byte progress with a sidebar footer ring, and received sessions materialized under a synthetic Friends project behind an explicit trust quarantine
- Rename the product to Goddard and migrate legacy Waku state
- Add a keybinding manager page — a searchable command catalog over a keyboard stage — with a capture editor for live rebinding, conflict surfacing gated behind an explicit confirm, a manual keyboard-layout picker, and overrides persisted to keybindings.json and applied at startup
- Connect to remote hosts over SSH — managed from daemon settings, badged in the sidebar, with masked-password askpass prompts and port forwarding — so their sessions, skills, and usage appear alongside local tasks, and the daemon installs and upgrades itself on the host
- Add a sandbox environment choice to the composer's access menu
- Move worktree and branch settings into a dedicated Settings → Git page
- Cap each sidebar project group at sixteen chats; a "Show more" row reveals the rest in batches instead of folding only chats older than three days

### Experiments

- **[Experimental]** The Projects page (⌘⇧P) — a project's worktrees, branches, issues, and pull requests in one place — moves behind an Experiments opt-in and is now off by default

### Fixed

- **Sidebar**
  - Use the session's display title when dragging it in the sidebar
  - Keep worktree badges, branch labels, and checkout status on sidebar tasks across restarts instead of waiting for each task to be resumed
- **Git**
  - Detect rebase state directories in the git panel instead of relying on a stale REBASE_HEAD
  - `/land` shows a spinner toast while it runs and resolves it to the outcome, instead of giving no feedback until the land finished
  - "Resolve in chat" in the git panel conflict modal now pastes the resolution prompt into the composer instead of sending it, so you can review or edit it before sending
- **Transcript**
  - Round markdown table header corners to match the frame
  - Render backticks glued to shortcut keycaps as literal keycaps instead of breaking inline code
- **Keyboard**
  - Git panel confirmation modals, agent permission prompts, and computer-use approvals are now keyboard-operable — Tab moves between options, Enter or Space activates the focused one, Enter on a modal card runs its primary action, and Escape cancels or denies
  - Restore the ⌘N hint on New Task surfaces
  - Drop the unbound Toggle Workspace row from the shortcuts dialog
- **Appearance**
  - Diff highlights and the scrollbar in the file-diff hover cards no longer paint past the card's rounded bottom corners
  - Paint the sidebar solid when macOS Reduce Transparency is on, and default sidebar transparency off on setups where no backdrop blur exists
- Edit the annotation under an ⌥-click instead of stacking a new one on top
- Computer Use no longer fails with "socket path is too long": its bridge socket now lives in a private directory under `/tmp`, short enough for macOS's 104-byte `sun_path` limit regardless of `TMPDIR`

## [0.2.0]

### Features

- **Sessions**
  - Continue an interrupted session by typing in its empty composer
  - Play a sound when a background task finishes its turn, with a volume slider and in-selector previews, and show an unseen-completion bell in the top bar
  - Recover renamed or moved project folders instead of losing them, and archive projectless workspaces automatically
- **Sidebar**
  - Peek at the closed sidebar by hovering the left window edge
  - Pin, archive, and mark sessions unread from the sidebar, drag sessions into the composer as reference chips, and jump between tasks with ⌘1–9, ⌘D, and ⌘⇧D
- **Composer**
  - Annotate transcript lines and file-editor selections with comments that fold into the next prompt (⌥-click a line, ⌘L on a selection); "Annotation N" references resolve to hover citations
  - Highlight and auto-continue Markdown lists in the composer, collapse large pastes into expandable cards, and accept file drops anywhere in the session
- **Git**
  - Add a Projects page listing worktrees, branches, issues, and pull requests
  - Create named adjective-noun worktrees beside the repository, move a session into a new worktree, and remove an archived task's worktree behind a snapshot ref
- **Terminals**
  - Run project scripts from a ⌘R picker and generate terminal commands with the session's agent
  - Add a Terminals group to the sidebar showing live command status, working directory, and last-activity time; ⌘J focuses the session terminal
- **Navigation**
  - Add user-defined custom commands to the command palette — with custom icons and toast notifications — and let agents manage them through daemon settings
  - Open workspace files in the right panel with a ⌘P file finder and preview Markdown files fullscreen
  - Reshape the ⌃⇥ task switcher into a compact recently-viewed list with session status glyphs
- **Appearance**
  - Add UI and code font family pickers and a separate terminal font size to Appearance settings; right-panel cards adapt cleanly when the UI font size is increased
  - New settings: thick borders, sidebar transparency, a Markdown preview toggle, and an opt-in response token speed readout
  - Add 15 new themes (Dracula, Rosé Pine, Kansō, Gruvbox, GitHub, and more), split the theme preference into separate light and dark slots with a system-following toggle, and preview themes while browsing the selectors
- Add an Experiments settings page where unfinished features — Big Picture, the Git panel, GitHub integration, and subagents — can be turned on individually; all default off
- Hide the app with Cmd+H on macOS
- Add Devin and Droid (Factory) as agent providers
- Surface keyboard shortcuts in menus, tooltips, the command palette, a hold-⌘ overlay, and a cheatsheet next to the sidebar settings icon
- Syntax-highlight Lua, PHP, Zig, Dart, Elixir, and Astro code blocks

### Experiments

- **Git**
  - **[Experimental]** Add a Git panel (⌘⌥G) with a commit graph, expandable diffs, upstream tracking, and a /land command to land a worktree on its base
  - **[Experimental]** Browse a project's GitHub issues and pull requests, start tasks from them, and track check and review status on sidebar rows and in the right panel
- **[Experimental]** Add Big Picture mode on ⌘0 — a full-window grid of session cards with live transcripts, per-card composers, and ⌘1–9 arming
- **[Experimental]** Delegate runs to named subagents with per-provider tiers and cost-labeled routing, shown legibly in the transcript

### Fixed

- **Providers**
  - Keep Amp threads resumable after restarting the app
  - Fix Cursor model discovery and model options
  - Apply OpenCode model and effort changes to the live session instead of the next one
- **Git**
  - Prefer exact matches in the branch selector's filter
  - Stop warning about unpushed commits that are already merged into a branch
- **Transcript**
  - Fix escaped backticks rendering literally inside inline code
  - Stop rendering blank reasoning-only lines in the transcript
  - Fix remote images failing to load in transcripts
  - Fix the transcript segment left behind when steering an in-flight reply
- **Platform**
  - Fix Waku→Goddard migration staging a full copy of `~/.waku` on every launch: workspaces, worktrees, and archives are now linked item-by-item instead of copied, the state database is cloned only when its schema is known, and abandoned `.migrating-*` staging directories are swept on launch
  - Fix startup on Macs without Xcode installed
- Fix the IME candidate popup appearing in the wrong position
- Stop a quick ⌃⇥ chord from flashing the task switcher
- Fix interrupted session saves erasing stored workspace details

- Support the OpenCode 2.0 release, which now installs as `opencode`: OpenCode runs on its shared background service, OpenCode 2 beta and OpenCode 1 tasks continue as OpenCode tasks, and OpenCode's free models work in Waku tasks
- Fix rewinding or branching an OpenCode task after steering it mid-turn, which forked OpenCode's conversation at the wrong turn
- Fix OpenCode tasks going silent when the OpenCode service restarts; a turn it interrupted now continues in place once the service is back

## [0.1.19]

- Render inline and block LaTeX math in Markdown, with a Copy Expression action and a setting to show the source
- Fix OpenCode 2 context usage to reflect the latest request instead of cumulative session totals, and cap the meter at 100%
- Clear model search when selecting a provider or Favorites tab
- Make loading spinners smoother with animations at up to 60 FPS

## [0.1.18]

- Fix Codex session forking
- Add OpenCode 2 support, add reasoning effort option for both OpenCode and OpenCode 2
- Fix memory usage for long-running sessions

## [0.1.17]

- Fix the OpenCode Resume list showing only sessions started outside a git checkout; it now lists sessions from every project
- Hold Claude's turn open while it waits on background work

## [0.1.16]

- Import and continue conversations started in agent CLIs with `/resume` or the command palette across every provider, in both Goddard and Goddard Web
- Linux: add signed in-app updates with clean relaunch and automatic rollback
- Copy Goddard task IDs and agent CLI thread IDs from task info or the command palette
- Keep each response's actions and changed-file summary after its final tool activity
- Keep the selected task visible when navigating the sidebar
- Let nested transcript and command-output scrollers hand wheel gestures to the page only at their boundaries
- Keep multiline background-work titles on one line in summaries and panel headers

## [0.1.15]

- Codex thread goals: type /goal to set a persistent objective the task keeps pursuing — before or after the first message — with its autonomous pursuit streaming into the transcript, a status chip showing live budget or elapsed time, and a dialog to edit, pause, resume, or clear the goal (also in Goddard Web)
- Discover provider-native slash commands and skills from installed agent CLIs, including multiline YAML descriptions
- Add reasoning effort selection for Grok
- Reconnect remote daemon sessions automatically after connection interruptions
- Fix Command/Ctrl+Enter steering after a provider response starts streaming
- Fix transcript file links on Windows
- Fix OpenCode dropping the first streamed event and hanging during cancellation on Windows

## [0.1.14]

- Group sidebar tasks by project or update date, order them newest or oldest first, and collapse sections
- Find in page: Search the full transcript by keywords using cmd-f or ctrl-f
- Switch between recent tasks with Ctrl+Tab and Ctrl+Shift+Tab
- Carry the current access mode into new tasks and remember it between launches
- Fix OpenCode access-mode permissions and restore pending permission prompts when resuming sessions
- Show Codex file reads, listings, and searches as file activity instead of raw commands
- Keep long panel and background-work titles on one truncated line
- Increase the minimum UI text size for better legibility

## [0.1.13]

- Add Vercel Fx support
- Support DeepSeek Harness 0.1.1 without opening its web UI
- Collapse earlier activity groups when a running turn moves on to newer transcript output

## [0.1.12]

- Invoke Codex, Pi, and Oh My Pi skills with their native syntax
- Stream live output from Claude background tasks
- Steer the oldest queued follow-up with Command/Ctrl+Enter in an empty composer
- Fix model and reasoning option selection for Cursor
- Fix npm-installed provider detection on Windows
- Fix daemon terminal sessions hanging during shutdown
- Exclude copied history from forked Codex sessions from usage totals
- Keep separate Codex reasoning sections on separate lines

## [0.1.11]

- Highlight Markdown in the file editor, and toggle between source and a rendered preview
- Add UI and code font size settings
- macOS: Add "Open in.." button to open project folder in selected application

## [0.1.10]

- Add Kimi Code support
- Add Oh My Pi support
- Fix markdown table rendering

## [0.1.8]

- Fix `PATH` resolution on Windows

## [0.1.4]

- Fix text selection in diff view

## [0.1.3]

- Pin Codex and Claude commit message generation to cheap models: gpt-5.6-luna and claude-4.5-haiku
- Animate sidebars
- Render provider file edits as inline diffs in the transcript
- Fix claude task title generation

## [0.1.2]

- Fix regression: user bubble should fit its content width

## [0.1.1]

- Give nested Markdown the full message width
- Cap composer height and scroll overflow with an overlay scrollbar
- Keep drag-selecting text past the input bounds
- Fix char boundary panic when sliding the live reasoning window

## [0.1.0]

- Add standalone Goddard daemon and browser client
- Add Linux support (X11 and Wayland, you need to build from source for now)
- Answer agent questions directly in the composer
- Redesign queued follow-ups as composer cards with per-message steering
- Add DeepSeek agent preset selection (Standard, Code, Minimal, and Creator)
- Add Claude context window and ultracode effort options
- Add /fast command to toggle fast mode for Codex
- Show the latest activity in live transcript headers
- Add soft wrapping and keyboard copy feedback
- Add terminal overlay scrollbar and measure cell width from the font
- Restore window position, size, and display across launches
- Contain wheel scrolling in activity and command output viewports
- Smooth streaming markdown and reduce CPU usage while streaming

## [0.0.13]

- Add DeepSeek Harness provider
- Render user message as Markdown and linkify bare URLs
- Share one resident OpenCode serve per workspace across sessions

## [0.0.12]

- Inherit the login-shell environment for provider commands
- Fix model traits across provider switches
- Keep branch change counts current and include untracked files
- Normalize SIGCHLD for provider children
- Fix Grok model discovery

## [0.0.11]

- Fix provider detection for CLIs installed through shell PATH managers such as
  nvm and fnm
- Show models registered by Pi extensions
- Fix the model picker closing when entering a space in search
- Fix duplicate transcript history when resuming ACP sessions

## [0.0.10]

- Fix crash in due to IME composition
- Fix typo

## [0.0.9]

- Add OpenCode Go support in usage popover
- Fix app icon
- Fix Cursor model detection

## [0.0.8]

- Initial release
