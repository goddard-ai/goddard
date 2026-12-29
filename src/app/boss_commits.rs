use super::*;
use crate::ui::style::{DesktopStyle, NavigationRow, TextRole};
use gpui::{Role, Task};
use waku_client::DaemonKey;
use waku_protocol::landing::SubmittedCommit;

const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

type ProjectKey = (DaemonKey, Uuid);

pub(super) struct BossCommits {
    commits: Vec<Rc<CommitRow>>,
    visible: Rc<Vec<Rc<CommitRow>>>,
    projects: Rc<Vec<(ProjectKey, String)>>,
    project: Option<(ProjectKey, String)>,
    list: ListState,
    scrollbar: Rc<ScrollbarState>,
    query: String,
    loading: bool,
    loaded: bool,
    error: bool,
    refresh: Option<Task<()>>,
}

impl Default for BossCommits {
    fn default() -> Self {
        Self {
            commits: Vec::new(),
            visible: Rc::default(),
            projects: Rc::default(),
            project: None,
            list: ListState::new(0, ListAlignment::Top, px(360.0)),
            scrollbar: ScrollbarState::new(),
            query: String::new(),
            loading: false,
            loaded: false,
            error: false,
            refresh: None,
        }
    }
}

struct CommitRow {
    daemon: DaemonKey,
    commit: SubmittedCommit,
    search_subject: String,
    focus: FocusHandle,
    menu: ContextMenuHandle,
}

impl BossCommits {
    fn update_commits(&mut self, commits: Vec<(DaemonKey, SubmittedCommit)>, cx: &mut App) {
        self.loaded = true;
        if self
            .commits
            .iter()
            .map(|row| (row.daemon, &row.commit))
            .eq(commits.iter().map(|(daemon, commit)| (*daemon, commit)))
        {
            return;
        }
        let previous: HashMap<_, _> = self
            .commits
            .iter()
            .map(|row| ((row.project(), row.commit.sha.as_str()), row))
            .collect();
        let mut projects = HashMap::new();
        self.commits = commits
            .into_iter()
            .map(|(daemon, commit)| {
                let project = (daemon, commit.project_id);
                projects
                    .entry(project)
                    .or_insert_with(|| commit.project_name.clone());
                if let Some(row) = previous.get(&(project, commit.sha.as_str()))
                    && row.commit == commit
                {
                    return Rc::clone(row);
                }
                Rc::new(CommitRow {
                    daemon,
                    search_subject: commit.subject.to_lowercase(),
                    commit,
                    focus: cx.focus_handle(),
                    menu: ContextMenuHandle::new(cx),
                })
            })
            .collect();
        if let Some((key, label)) = &mut self.project {
            let current = projects.entry(*key).or_insert_with(|| label.clone());
            label.clone_from(current);
        }
        let mut projects: Vec<_> = projects.into_iter().collect();
        projects.sort_by_cached_key(|(id, name)| (name.to_lowercase(), *id));
        self.projects = Rc::new(projects);
        self.filter(false);
    }

    fn filter(&mut self, reset: bool) {
        let visible: Vec<_> = self
            .commits
            .iter()
            .filter(|row| {
                self.project
                    .as_ref()
                    .is_none_or(|(key, _)| *key == row.project())
                    && row.search_subject.contains(&self.query)
            })
            .cloned()
            .collect();
        if !reset
            && self
                .visible
                .iter()
                .zip(&visible)
                .all(|(a, b)| Rc::ptr_eq(a, b))
            && self.visible.len() == visible.len()
        {
            return;
        }
        let mut scroll = self.list.logical_scroll_top();
        self.list.reset(visible.len());
        self.list.splice_focusable(
            0..visible.len(),
            visible.iter().map(|row| Some(row.focus.clone())),
        );
        self.list.set_size_hints(
            0..visible.len(),
            std::iter::repeat_n(Some(px(44.0)), visible.len()),
        );
        if !reset && (scroll.item_ix > 0 || scroll.offset_in_item > px(0.0)) {
            if let Some(old) = self.visible.get(scroll.item_ix) {
                scroll.item_ix = visible
                    .iter()
                    .position(|row| {
                        row.project() == old.project() && row.commit.sha == old.commit.sha
                    })
                    .unwrap_or_else(|| scroll.item_ix.min(visible.len().saturating_sub(1)));
            }
            self.list.scroll_to(scroll);
        }
        self.visible = Rc::new(visible);
    }
}

impl CommitRow {
    fn project(&self) -> ProjectKey {
        (self.daemon, self.commit.project_id)
    }
}

impl Waku {
    pub(super) fn set_boss_commits_query(&mut self, query: String, cx: &mut Context<Self>) {
        let feed = &mut self.boss_ui.commits;
        if query != feed.query {
            feed.query = query;
            feed.filter(true);
            cx.notify();
        }
    }

    pub(super) fn refresh_boss_commits(&mut self, cx: &mut Context<Self>) {
        let feed = &mut self.boss_ui.commits;
        if feed.loading {
            return;
        }
        feed.refresh.take();
        feed.loading = true;
        let daemons = self.daemons.connected();
        let offline = self
            .state
            .remote_hosts
            .iter()
            .any(|host| !self.remote_host_connected(host.id));
        cx.spawn(async move |waku, cx| {
            let responses = futures::future::join_all(daemons.into_iter().map(|(key, daemon)| {
                cx.background_executor().spawn(async move {
                    let result = daemon.client().request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::ListSubmittedCommits,
                    );
                    (key, result)
                })
            }))
            .await;
            let (commits, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut commits = Vec::new();
                    let mut error = offline;
                    for (key, result) in responses {
                        match result {
                            Ok(waku_client::ResponsePayload::SubmittedCommits {
                                commits: rows,
                            }) => {
                                commits.extend(rows.into_iter().map(|row| (key, row)));
                            }
                            _ => error = true,
                        }
                    }
                    commits.sort_by_key(|(_, row)| std::cmp::Reverse(row.submitted_at));
                    (commits, error)
                })
                .await;
            let _ = waku.update(cx, |this, cx| {
                let feed = &mut this.boss_ui.commits;
                feed.loading = false;
                feed.error = error;
                feed.update_commits(commits, cx);
                feed.refresh = Some(cx.spawn(async move |waku, cx| {
                    cx.background_executor().timer(REFRESH_INTERVAL).await;
                    let _ = waku.update(cx, |this, cx| {
                        if this.right_panel_visible
                            && this.active_right_panel_surface()
                                == Some(&RightPanelSurface::BossCommits)
                        {
                            this.refresh_boss_commits(cx);
                        }
                    });
                }));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn focus_boss_commits_neighbor(
        &self,
        backwards: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if self.active_right_panel_surface() != Some(&RightPanelSurface::BossCommits) {
            return false;
        }
        let search = self.boss_commits_search.read(cx).focus_handle(cx);
        let picker = self.project_picker_handle("boss-commits-project", cx);
        let project = picker.menu().trigger_focus_handle();
        let feed = &self.boss_ui.commits;
        let first_visible = feed.visible.get(feed.list.logical_scroll_top().item_ix);
        let target = if !backwards && search.is_focused(window) {
            Some(project)
        } else if backwards && project.is_focused(window) {
            Some(&search)
        } else if !backwards && project.is_focused(window) {
            first_visible.map(|row| &row.focus)
        } else if backwards && first_visible.is_some_and(|row| row.focus.is_focused(window)) {
            Some(project)
        } else {
            None
        };
        if let Some(target) = target {
            window.focus(target, cx);
        }
        target.is_some()
    }

    pub(super) fn render_boss_commits_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let mut panel = div()
            .id("boss-commits-panel")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(12.0));
        let feed = &self.boss_ui.commits;
        panel = panel.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pb(px(8.0))
                .child(
                    TextField::new("boss-commits-search", self.boss_commits_search.clone())
                        .icon("icons/search.svg", 13.0)
                        .flex_1()
                        .min_w_0(),
                )
                .child(self.boss_commits_project_menu(&theme, cx)),
        );
        if feed.error {
            panel = panel.child(commit_feedback(tr!("boss.commits_unavailable"), &theme));
        }
        if feed.visible.is_empty() {
            if !feed.error {
                let label = if !feed.loaded {
                    tr!("boss.commits_loading")
                } else if feed.project.is_some() || !feed.query.is_empty() {
                    tr!("boss.commits_no_matches")
                } else {
                    tr!("boss.commits_empty")
                };
                panel = panel.child(commit_feedback(label, &theme));
            }
            return panel;
        }
        let rows = feed.visible.clone();
        let list_state = feed.list.clone();
        let remote_primary = self.daemon.is_remote();
        let weak = cx.entity().downgrade();
        panel.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    list(list_state.clone(), move |index, _, cx| {
                        render_commit_row(&rows[index], index, remote_primary, &weak, cx)
                    })
                    .size_full(),
                )
                .child(scrollbar::vertical(&list_state, &feed.scrollbar)),
        )
    }

    fn boss_commits_project_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selection = self.boss_ui.commits.project.as_ref();
        let selected = selection.map(|(key, _)| *key);
        let label = selection
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| tr!("boss.history_all_projects"));
        let projects = self.boss_ui.commits.projects.clone();
        let handle = self.project_picker_handle("boss-commits-project", cx);
        let weak = cx.entity().downgrade();
        project_dropdown_menu(
            MenuChip::new("boss-commits-project")
                .label(label)
                .outlined()
                .height(px(28.0))
                .max_w(px(130.0))
                .selected(handle.is_open())
                .background(theme.surface),
            &handle,
            MenuAlign::BelowLeft,
            ProjectPickerVariant::ListFilter,
            move |_| {
                std::iter::once((None, tr!("boss.history_all_projects")))
                    .chain(projects.iter().map(|(id, name)| (Some(*id), name.clone())))
                    .map(|(project, name)| {
                        let weak = weak.clone();
                        MenuItem::new(name.clone(), move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                let feed = &mut this.boss_ui.commits;
                                if feed.project.as_ref().map(|(key, _)| *key) != project {
                                    feed.project = project.map(|key| (key, name.clone()));
                                    feed.filter(true);
                                    cx.notify();
                                }
                            });
                        })
                        .selected(project == selected)
                    })
                    .collect()
            },
        )
        .into_any_element()
    }

    #[cfg(test)]
    pub(super) fn boss_commit_result_count(&self) -> Option<usize> {
        let feed = &self.boss_ui.commits;
        feed.loaded.then_some(feed.visible.len())
    }

    fn review_boss_commit(&mut self, row: &CommitRow, cx: &mut Context<Self>) {
        if self.boss_chat_key().is_some() {
            self.open_right_panel_commit_review_on(
                row.commit.workspace.clone(),
                &row.commit.sha,
                Some(row.daemon),
                cx,
            );
        }
    }
}

fn commit_feedback(label: String, theme: &Theme) -> Div {
    div()
        .px(px(10.0))
        .py(px(6.0))
        .text_size(sp(12.0))
        .text_color(theme.text_secondary)
        .child(label)
}

fn render_commit_row(
    row: &Rc<CommitRow>,
    index: usize,
    remote_primary: bool,
    weak: &WeakEntity<Waku>,
    cx: &mut App,
) -> AnyElement {
    let theme = Theme::current(cx);
    let commit = &row.commit;
    let key = row.daemon;
    let id = SharedString::from(format!(
        "boss-commit-{key:?}-{}-{}",
        commit.project_id, commit.sha
    ));
    let project_icon = if remote_primary || row.daemon.is_remote() {
        "icons/globe.svg"
    } else {
        "icons/folder.svg"
    };
    let click = weak.clone();
    let clicked = row.clone();
    let keyboard = weak.clone();
    let focused = row.clone();
    let age = relative_submission_time(unix_time(), commit.submitted_at);
    let menu_waku = weak.clone();
    let menu_row = row.clone();
    let spacing = NavigationRow::STANDARD;
    let element = div()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .role(Role::Button)
        .aria_label(commit.subject.clone())
        .aria_description(format!(
            "{} · +{} · −{} · {age}",
            commit.project_name, commit.additions, commit.deletions
        ))
        .track_focus(&row.focus)
        .tab_index(0)
        .w_full()
        .px(px(sidebar::SIDEBAR_ROW_PADDING))
        .py(px(spacing.inset))
        .flex()
        .flex_col()
        .gap(px(spacing.line_gap))
        .hover(|row| row.bg(theme.overlay))
        .focus_visible(|row| row.bg(theme.focus_highlight()))
        .child(
            div()
                .ui_text(TextRole::RowTitle)
                .child(commit.subject.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .ui_text(TextRole::Detail)
                .text_color(theme.text_secondary)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .child(icon(project_icon, 12.0, theme.text_secondary))
                        .child(div().truncate().child(commit.project_name.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.success)
                        .child(format!("+{}", commit.additions)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.danger)
                        .child(format!("−{}", commit.deletions)),
                )
                .child(div().flex_1())
                .child(div().flex_none().child(age)),
        )
        .on_click(move |_, _, cx| {
            let _ = click.update(cx, |this, cx| this.review_boss_commit(&clicked, cx));
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "enter" | "space" if !event.keystroke.modifiers.modified() => {
                    let _ = keyboard.update(cx, |this, cx| this.review_boss_commit(&focused, cx));
                }
                "f10" if event.keystroke.modifiers.shift => {
                    focused.menu.open_context_menu(window, cx);
                }
                "up" | "down" | "home" | "end" if !event.keystroke.modifiers.modified() => {
                    let _ = keyboard.update(cx, |this, cx| {
                        let feed = &this.boss_ui.commits;
                        let last = feed.visible.len().saturating_sub(1);
                        let next = match event.keystroke.key.as_str() {
                            "up" => index.saturating_sub(1),
                            "down" => index.saturating_add(1).min(last),
                            "home" => 0,
                            _ => last,
                        };
                        if let Some(row) = feed.visible.get(next) {
                            feed.list.scroll_to_reveal_item(next);
                            window.focus(&row.focus, cx);
                            cx.notify();
                        }
                    });
                }
                _ => return,
            }
            cx.stop_propagation();
        });
    context_menu(
        div()
            .pb(px(spacing.after))
            .child(element)
            .when(index > 0, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(sidebar::SIDEBAR_ROW_PADDING))
                        .right(px(sidebar::SIDEBAR_ROW_PADDING))
                        .h(hairline())
                        .bg(theme.separator),
                )
            }),
        id,
        &row.menu,
        move |_| commit_menu(&menu_row, &menu_waku),
    )
}

fn commit_menu(row: &Rc<CommitRow>, weak: &WeakEntity<Waku>) -> Vec<MenuItem> {
    let commit = &row.commit;
    let open = weak.clone();
    let opened = row.clone();
    let mut items = vec![MenuItem::new(
        tr!("git_panel.open_commit_diff"),
        move |_, cx| {
            let _ = open.update(cx, |this, cx| this.review_boss_commit(&opened, cx));
        },
    )];
    if let Some(task_id) = commit.task_id {
        let weak = weak.clone();
        let key = row.daemon;
        items.push(MenuItem::new(
            tr!("boss.commits_source_task"),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.daemons.session_owner(task_id) == key
                        && this
                            .state
                            .sessions
                            .iter()
                            .any(|session| session.id == task_id)
                    {
                        this.request_session_activation(
                            task_id,
                            SessionActivationTransition::Inspect,
                            cx,
                        );
                    }
                });
            },
        ));
    }
    let sha = commit.sha.clone();
    let message = if commit.body.is_empty() {
        commit.subject.clone()
    } else {
        format!("{}\n\n{}", commit.subject, commit.body)
    };
    items.push(MenuItem::Separator);
    items.push(MenuItem::new(
        tr!("git_panel.copy_commit_hash"),
        move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(sha.clone()));
        },
    ));
    items.push(MenuItem::new(
        tr!("git_panel.copy_commit_message"),
        move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(message.clone()));
        },
    ));
    if let Some(url) = commit.web_url.clone() {
        items.push(MenuItem::new(
            tr!("boss.commits_open_in_browser"),
            move |_, cx| cx.open_url(&url),
        ));
    }
    items
}

fn relative_submission_time(now: u64, submitted_at: u64) -> String {
    let seconds = now.saturating_sub(submitted_at);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}
