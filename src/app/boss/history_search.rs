//! Search across employee history and present the accumulated results.

use super::*;

/// The History lookup's date filter presets — bounds resolve at request
/// time so "last 30 days" means what it says when the search runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum HistoryDateRange {
    #[default]
    Any,
    Last7,
    Last30,
    Last90,
    Before90,
}

impl HistoryDateRange {
    pub(super) const DAY: u64 = 86_400;

    /// `(after, before)` message-date bounds for the daemon, in unix
    /// seconds.
    pub(super) fn bounds(self, now: u64) -> (Option<u64>, Option<u64>) {
        match self {
            Self::Any => (None, None),
            Self::Last7 => (Some(now.saturating_sub(7 * Self::DAY)), None),
            Self::Last30 => (Some(now.saturating_sub(30 * Self::DAY)), None),
            Self::Last90 => (Some(now.saturating_sub(90 * Self::DAY)), None),
            Self::Before90 => (None, Some(now.saturating_sub(90 * Self::DAY))),
        }
    }
}

/// One host's Employees → History lookup — the filter picks, accumulated
/// hits, and the coverage the last reply reported. Kept per host so
/// leaving a source's transcript and returning restores the same list
/// under the same query.
#[derive(Default)]
pub(super) struct BossHistorySearch {
    /// Project filter for the next request — the daemon-side project id.
    pub project: Option<Uuid>,
    /// Source-kind filter for the next request.
    pub kind: Option<waku_protocol::model::HistorySourceKind>,
    /// Date bounds for the next request.
    pub range: HistoryDateRange,
    /// Hits so far — a fresh lookup replaces them, a continuation appends.
    pub hits: Vec<waku_protocol::model::AgentHistorySearchHit>,
    /// What the last reply scanned and capped — `None` until one lands.
    pub coverage: Option<waku_protocol::model::AgentHistorySearchCoverage>,
    /// A request is in flight or parked for the current selections.
    pub searching: bool,
    /// The in-flight request's page offset — `0` replaces the hits, a
    /// "show more" continuation appends to them.
    pub pending_offset: Option<usize>,
    /// The last failure — prior hits stay on screen beside it.
    pub error: Option<String>,
}

/// Whether the lookup owns the list — field text or any filter pick
/// engages it; empty-on-defaults keeps the finished-roster list.
pub(super) fn boss_history_search_active(query: &str, search: Option<&BossHistorySearch>) -> bool {
    !query.trim().is_empty()
        || search.is_some_and(|search| {
            search.project.is_some()
                || search.kind.is_some()
                || search.range != HistoryDateRange::Any
        })
}

/// The lookup's list rows — one per accumulated hit, then the coverage
/// footer while the search has state worth reporting.
pub(super) fn boss_history_rows(search: &BossHistorySearch) -> Vec<BossItem> {
    let mut rows: Vec<BossItem> = (0..search.hits.len()).map(BossItem::HistoryHit).collect();
    if search.searching || search.error.is_some() || search.coverage.is_some() {
        rows.push(BossItem::HistoryFooter);
    }
    rows
}

/// Append a continuation page to the accumulated hits. A record re-ranked
/// between pages can repeat — dedupe on the excerpted message.
pub(super) fn merge_history_page(
    hits: &mut Vec<waku_protocol::model::AgentHistorySearchHit>,
    page: Vec<waku_protocol::model::AgentHistorySearchHit>,
) {
    let seen: HashSet<(Uuid, Uuid)> = hits
        .iter()
        .map(|hit| (hit.task_id, hit.message_id))
        .collect();
    hits.extend(
        page.into_iter()
            .filter(|hit| !seen.contains(&(hit.task_id, hit.message_id))),
    );
}

/// One hit row's element id — task plus excerpted message keeps entries
/// distinct when two passages land from the same record.
pub(super) fn boss_history_hit_id(task_id: Uuid, message_id: Uuid) -> SharedString {
    SharedString::from(format!("boss-history-hit-{task_id}-{message_id}"))
}

impl Waku {
    pub(super) fn apply_boss_history_search(
        &mut self,
        key: DaemonKey,
        result: waku_protocol::model::AgentHistorySearchResult,
    ) {
        let search = self.boss_ui.history_search.entry(key).or_default();
        let offset = search.pending_offset.take().unwrap_or(0);
        if offset == 0 {
            search.hits = result.hits;
        } else {
            merge_history_page(&mut search.hits, result.hits);
        }
        search.coverage = Some(result.coverage);
        search.searching = false;
        search.error = None;
        self.sync_boss_page_rows();
    }

    pub(super) fn fail_boss_history_search(&mut self, key: DaemonKey, error: String) {
        // Prior hits stay on screen beside the error.
        let search = self.boss_ui.history_search.entry(key).or_default();
        search.searching = false;
        search.pending_offset = None;
        search.error = Some(error);
        self.sync_boss_page_rows();
    }

    /// Whether the Employees → History lookup is engaged — any field text
    /// or a set project/kind/date filter swaps the finished roster for
    /// the hit list.
    pub(super) fn boss_history_search_active(&self, key: DaemonKey) -> bool {
        boss_history_search_active(
            &self.boss_ui.history_query,
            self.boss_ui.history_search.get(&key),
        )
    }

    /// The lookup's list rows — one per accumulated hit, then the
    /// coverage footer while the search has state worth reporting.
    pub(super) fn boss_history_rows(&self, key: DaemonKey) -> Vec<BossItem> {
        let Some(search) = self.boss_ui.history_search.get(&key) else {
            return Vec::new();
        };
        boss_history_rows(search)
    }

    /// Enter in the History field — search the host the page shows,
    /// starting from the first page.
    pub(in crate::app) fn submit_boss_history_search(&mut self, cx: &mut Context<Self>) {
        let Some((key, BossTab::Employees)) = self.boss_ui.page else {
            return;
        };
        self.run_boss_history_search(key, 0, cx);
    }

    /// Issue the History lookup with the field's current text and the
    /// host's filter picks. `offset` continues a capped page; `0` starts
    /// fresh and replaces the accumulated hits when the reply lands. The
    /// request parks behind any in-flight boss operation rather than
    /// dropping, so a refinement submitted mid-search still runs.
    fn run_boss_history_search(&mut self, key: DaemonKey, offset: usize, cx: &mut Context<Self>) {
        if !self.state.boss_experiment_enabled {
            return;
        }
        let query = self
            .boss_history_search
            .read(cx)
            .content()
            .trim()
            .to_owned();
        let (project, kind, range) = {
            let search = self.boss_ui.history_search.entry(key).or_default();
            (search.project, search.kind, search.range)
        };
        if query.is_empty() && project.is_none() && kind.is_none() && range == HistoryDateRange::Any
        {
            // Nothing to ask — the view falls back to the finished roster.
            let search = self.boss_ui.history_search.entry(key).or_default();
            search.searching = false;
            search.pending_offset = None;
            return;
        }
        let (after, before) = range.bounds(unix_time());
        {
            let search = self.boss_ui.history_search.entry(key).or_default();
            search.searching = true;
            search.error = None;
            search.pending_offset = Some(offset);
        }
        self.boss_request(
            key,
            BossOperation::HistorySearch {
                query,
                project: project.map(|id| id.to_string()),
                person: None,
                after: after.map(|seconds| seconds.to_string()),
                before: before.map(|seconds| seconds.to_string()),
                kind,
                limit: Some(20),
                offset,
            },
            BossReply::HistorySearch,
            cx,
        );
        self.sync_boss_page_rows();
        cx.notify();
    }

    /// Arm the lookup when the History view opens with text or set
    /// filters but nothing resolved yet — a host the user already
    /// searched stays put.
    pub(super) fn ensure_boss_history_search(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        let history_view = self
            .boss_ui
            .employees_view
            .get(&key)
            .copied()
            .unwrap_or_default()
            == BossEmployeesView::History;
        if !history_view || !self.boss_history_search_active(key) {
            return;
        }
        let needs = self.boss_ui.history_search.get(&key).is_none_or(|search| {
            !search.searching && search.coverage.is_none() && search.error.is_none()
        });
        if needs {
            self.run_boss_history_search(key, 0, cx);
        }
    }

    /// The projects the host's retained work spans — the filter menu's
    /// options in name order, the boss's own project included.
    pub(in crate::app) fn boss_history_project_options(
        &self,
        key: DaemonKey,
    ) -> Vec<(Uuid, String)> {
        let mut options: Vec<(Uuid, String)> = self
            .state
            .projects
            .iter()
            .filter(|project| self.daemons.project_owner(project.id) == key)
            .map(|project| (project.id, project.display_name()))
            .collect();
        for project in self.boss_ui.projects.values() {
            if options.iter().all(|(id, _)| *id != project.id) {
                options.push((project.id, project.display_name()));
            }
        }
        options.sort_by_cached_key(|(_, name)| name.to_lowercase());
        options
    }

    /// Open a hit's record on its matched passage. `Inspect` keeps
    /// archived sources archived — the lookup is read-only end to end —
    /// and a record the task list no longer carries reports instead of
    /// failing silently.
    pub(in crate::app) fn open_history_hit(
        &mut self,
        task_id: Uuid,
        message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if !self
            .state
            .sessions
            .iter()
            .any(|session| session.id == task_id)
        {
            self.show_toast(tr!("boss.history_source_missing"));
            cx.notify();
            return;
        }
        self.pending_transcript_match = Some(PendingTranscriptMatch {
            session_id: task_id,
            message_id,
            query: String::new(),
        });
        self.navigate_to_session(task_id, SessionActivationTransition::Inspect, cx);
    }
    /// The History lookup's controls — a topic-or-name field plus the
    /// project, source-kind, and date filters — beside the plain scope
    /// statement the plan asks the view to carry.
    pub(super) fn render_boss_history_toolbar(
        &mut self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let search = self.boss_ui.history_search.get(&key);
        let project_filter = search.and_then(|search| search.project);
        let kind_filter = search.and_then(|search| search.kind);
        let range = search.map(|search| search.range).unwrap_or_default();

        let project_options = self.boss_history_project_options(key);
        let weak = cx.entity().downgrade();
        let project_handle = self.project_picker_handle("boss-history-project", cx);
        let project_label = project_filter
            .and_then(|id| {
                project_options
                    .iter()
                    .find(|(option, _)| *option == id)
                    .map(|(_, name)| name.clone())
                    .or_else(|| {
                        self.state
                            .projects
                            .iter()
                            .find(|project| project.id == id)
                            .map(|project| project.display_name())
                    })
            })
            .unwrap_or_else(|| tr!("boss.history_all_projects"));
        let project_menu = project_dropdown_menu(
            MenuChip::new("boss-history-project")
                .icon("icons/folder.svg", theme.text_tertiary)
                .label(project_label)
                .outlined()
                .height(px(24.0))
                .selected(project_handle.is_open())
                .max_w(px(180.0))
                .flex_none(),
            &project_handle,
            MenuAlign::BelowLeft,
            ProjectPickerVariant::ListFilter,
            move |_| {
                let mut items = Vec::with_capacity(project_options.len() + 1);
                items.push(
                    MenuItem::new(tr!("boss.history_all_projects"), {
                        let weak = weak.clone();
                        move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.boss_ui.history_search.entry(key).or_default().project = None;
                                this.run_boss_history_search(key, 0, cx);
                            });
                        }
                    })
                    .selected(project_filter.is_none()),
                );
                items.extend(project_options.iter().map(|(id, name)| {
                    let id = *id;
                    let weak = weak.clone();
                    MenuItem::new(name.clone(), move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.boss_ui.history_search.entry(key).or_default().project = Some(id);
                            this.run_boss_history_search(key, 0, cx);
                        });
                    })
                    .selected(project_filter == Some(id))
                }));
                items
            },
        );

        let weak = cx.entity().downgrade();
        let kind_handle = self.menu_handle("boss-history-kind", cx);
        let kind_options: Vec<(Option<waku_protocol::model::HistorySourceKind>, String)> = vec![
            (None, tr!("boss.history_all_sources")),
            (
                Some(waku_protocol::model::HistorySourceKind::Task),
                tr!("boss.history_kind_task"),
            ),
            (
                Some(waku_protocol::model::HistorySourceKind::Employee),
                tr!("boss.history_kind_employee"),
            ),
            (
                Some(waku_protocol::model::HistorySourceKind::Boss),
                tr!("boss.history_kind_boss"),
            ),
            (
                Some(waku_protocol::model::HistorySourceKind::Plan),
                tr!("boss.history_kind_plan"),
            ),
        ];
        let kind_label = kind_options
            .iter()
            .find(|(kind, _)| *kind == kind_filter)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| tr!("boss.history_all_sources"));
        let kind_menu = dropdown_menu(
            MenuChip::new("boss-history-kind")
                .icon("icons/list-filter.svg", theme.text_tertiary)
                .label(kind_label)
                .outlined()
                .height(px(24.0))
                .selected(kind_handle.is_open())
                .max_w(px(160.0))
                .flex_none(),
            "boss-history-kind-menu",
            &kind_handle,
            MenuAlign::BelowLeft,
            move |_| {
                kind_options
                    .iter()
                    .map(|(kind, label)| {
                        let kind = *kind;
                        let weak = weak.clone();
                        MenuItem::new(label.clone(), move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.boss_ui.history_search.entry(key).or_default().kind = kind;
                                this.run_boss_history_search(key, 0, cx);
                            });
                        })
                        .selected(kind == kind_filter)
                    })
                    .collect()
            },
        );

        let weak = cx.entity().downgrade();
        let date_handle = self.menu_handle("boss-history-date", cx);
        let date_options: Vec<(HistoryDateRange, String)> = vec![
            (HistoryDateRange::Any, tr!("boss.history_date_any")),
            (HistoryDateRange::Last7, tr!("boss.history_date_7")),
            (HistoryDateRange::Last30, tr!("boss.history_date_30")),
            (HistoryDateRange::Last90, tr!("boss.history_date_90")),
            (HistoryDateRange::Before90, tr!("boss.history_date_older")),
        ];
        let date_label = date_options
            .iter()
            .find(|(option, _)| *option == range)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| tr!("boss.history_date_any"));
        let date_menu = dropdown_menu(
            MenuChip::new("boss-history-date")
                .icon("icons/hourglass.svg", theme.text_tertiary)
                .label(date_label)
                .outlined()
                .height(px(24.0))
                .selected(date_handle.is_open())
                .max_w(px(160.0))
                .flex_none(),
            "boss-history-date-menu",
            &date_handle,
            MenuAlign::BelowLeft,
            move |_| {
                date_options
                    .iter()
                    .map(|(option, label)| {
                        let option = *option;
                        let weak = weak.clone();
                        MenuItem::new(label.clone(), move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.boss_ui.history_search.entry(key).or_default().range = option;
                                this.run_boss_history_search(key, 0, cx);
                            });
                        })
                        .selected(option == range)
                    })
                    .collect()
            },
        );

        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.separator)
            .child(
                TextField::new("boss-history-search", self.boss_history_search.clone())
                    .icon("icons/search.svg", 13.0)
                    .w(px(230.0))
                    .flex_none(),
            )
            .child(project_menu)
            .child(kind_menu)
            .child(date_menu)
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_size(sp(11.5))
                    .text_color(theme.text_ghost)
                    .child(tr!("boss.history_scope_hint")),
            )
    }

    /// The lookup's body states — searching, failure with retry, an honest
    /// no-match inside the searched scope, and the unsubmitted hint — or
    /// the hit list itself.
    pub(super) fn render_boss_history_body(
        &self,
        key: DaemonKey,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search = self.boss_ui.history_search.get(&key);
        if !self.boss_ui.rows.is_empty() {
            return self.boss_item_list(cx).into_any_element();
        }
        if search.is_some_and(|search| search.searching) {
            return boss_empty_state(
                theme,
                "icons/search.svg",
                tr!("boss.history_searching"),
                tr!("boss.history_searching_hint"),
            )
            .into_any_element();
        }
        if let Some(error) = search.and_then(|search| search.error.clone()) {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .px(px(40.0))
                .child(
                    div()
                        .text_size(sp(13.0))
                        .text_color(theme.text_secondary)
                        .text_center()
                        .child(error),
                )
                .child(
                    boss_button("boss-history-retry", tr!("boss.retry"), theme)
                        .child(tr!("boss.retry"))
                        .on_activation(cx, move |this, _, cx| {
                            this.run_boss_history_search(key, 0, cx);
                        }),
                )
                .into_any_element();
        }
        if let Some(coverage) = search.and_then(|search| search.coverage.as_ref()) {
            // A resolved search with zero hits says what it covered rather
            // than implying the work never happened.
            return boss_empty_state(
                theme,
                "icons/search.svg",
                tr!("boss.history_no_match"),
                tr!("boss.history_no_match_hint", scope = coverage.scope.clone()),
            )
            .into_any_element();
        }
        boss_empty_state(
            theme,
            "icons/search.svg",
            tr!("boss.history_submit_hint"),
            tr!("boss.history_scope_hint"),
        )
        .into_any_element()
    }

    /// A History hit: source kind, subject, person, project and date up
    /// top, archive state labelled, and the excerpt that earned the row —
    /// flagged as orientation when the title matched instead of a passage.
    pub(super) fn render_boss_history_hit(
        &self,
        key: DaemonKey,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(hit) = self
            .boss_ui
            .history_search
            .get(&key)
            .and_then(|search| search.hits.get(index))
            .cloned()
        else {
            return div().into_any_element();
        };
        use waku_protocol::model::HistorySourceKind;
        let (kind_label, kind_icon) = match hit.kind {
            HistorySourceKind::Task => (tr!("boss.history_kind_task"), "icons/message-square.svg"),
            HistorySourceKind::Employee => (tr!("boss.history_kind_employee"), "icons/bot.svg"),
            HistorySourceKind::Boss => (tr!("boss.history_kind_boss"), "icons/goddard-logo.svg"),
            HistorySourceKind::Plan => (tr!("boss.history_kind_plan"), "icons/file-text.svg"),
        };
        let mut meta = vec![kind_label];
        if let Some(person) = hit
            .person
            .as_ref()
            .filter(|person| person.as_str() != hit.title.as_str())
        {
            meta.push(person.clone());
        }
        if let Some(job) = hit.job_title.as_ref().filter(|job| !job.is_empty()) {
            meta.push(job.clone());
        }
        if !hit.project.is_empty() {
            meta.push(hit.project.clone());
        }
        if let Some(recorded_by) = hit.recorded_by.as_ref() {
            meta.push(tr!("boss.history_recorded_by", name = recorded_by.clone()));
        }
        if hit.archived {
            meta.push(tr!("session.archived"));
        }
        if hit.employee_expired == Some(true) {
            meta.push(tr!("boss.status_expired"));
        }
        if hit.matched_messages > 1 {
            meta.push(tr!(
                "boss.history_passages",
                count = hit.matched_messages as usize
            ));
        }
        let task_id = hit.task_id;
        let message_id = hit.message_id;
        div()
            .id(boss_history_hit_id(task_id, message_id))
            .tab_index(0)
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                this.open_history_hit(task_id, message_id, cx)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(icon(kind_icon, 13.0, theme.text_tertiary).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(14.0))
                            .line_height(sp(17.0))
                            .text_color(theme.text)
                            .child(hit.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(12.0))
                            .text_color(theme.text_ghost)
                            .child(components::format_message_time(hit.updated_at)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .pl(px(19.0))
                    .text_size(sp(12.0))
                    .line_height(sp(15.0))
                    .text_color(theme.text_tertiary)
                    .truncate()
                    .child(meta.join(" · ")),
            )
            .child(
                div()
                    .pl(px(19.0))
                    .min_w_0()
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .text_color(theme.text_secondary)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(if hit.excerpt_matched {
                        format!("“{}”", hit.excerpt.trim())
                    } else {
                        tr!(
                            "boss.history_excerpt_unmatched",
                            excerpt = hit.excerpt.trim().to_owned()
                        )
                    }),
            )
            .into_any_element()
    }

    /// The lookup's coverage row — what the reply says it searched, what
    /// the cap cut, and the caveats worth repeating — plus the Show more
    /// continuation while pages remain.
    pub(super) fn render_boss_history_footer(
        &self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(search) = self.boss_ui.history_search.get(&key) else {
            return div().into_any_element();
        };
        let mut lines: Vec<AnyElement> = Vec::new();
        if let Some(coverage) = search.coverage.as_ref() {
            lines.push(
                div()
                    .truncate()
                    .child(
                        tr!(
                            "boss.history_coverage",
                            shown = search.hits.len(),
                            matched = coverage.sources_matched as usize,
                            scanned = coverage.sources_scanned as usize,
                            scope = coverage.scope.clone()
                        )
                        .to_string(),
                    )
                    .into_any_element(),
            );
            for note in &coverage.notes {
                lines.push(div().truncate().child(note.clone()).into_any_element());
            }
        }
        if let Some(error) = search.error.as_ref() {
            lines.push(
                div()
                    .text_color(theme.warning)
                    .truncate()
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if search.searching {
            lines.push(
                div()
                    .child(tr!("boss.history_searching").to_string())
                    .into_any_element(),
            );
        }
        let next_offset = search
            .coverage
            .as_ref()
            .and_then(|coverage| coverage.next_offset);
        let show_more = next_offset.map(|offset| {
            boss_button(
                format!("boss-history-more-{key:?}"),
                tr!("boss.history_show_more"),
                &theme,
            )
            .child(tr!("boss.history_show_more"))
            .on_activation(cx, move |this, _, cx| {
                this.run_boss_history_search(key, offset as usize, cx);
            })
            .into_any_element()
        });
        let retry = (search.error.is_some() && !search.searching).then(|| {
            boss_button("boss-history-footer-retry", tr!("boss.retry"), &theme)
                .child(tr!("boss.retry"))
                .on_activation(cx, move |this, _, cx| {
                    this.run_boss_history_search(key, 0, cx);
                })
                .into_any_element()
        });
        div()
            .w_full()
            .px(px(8.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .text_size(sp(11.5))
            .line_height(sp(14.0))
            .text_color(theme.text_ghost)
            .children(lines)
            .when(show_more.is_some() || retry.is_some(), |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .children(show_more)
                        .children(retry),
                )
            })
            .into_any_element()
    }
}
