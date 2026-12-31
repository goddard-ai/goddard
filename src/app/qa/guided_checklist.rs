//! Virtualized queue, selection, and checklist actions.
use super::*;
use gpui::list;

pub(super) enum QueueRow {
    Group(String),
    Check {
        index: usize,
        key: CheckKey,
        title: String,
        status: &'static str,
    },
}

impl GuidedShell {
    pub(super) fn rebuild_queue(&mut self) {
        let mut groups = Vec::<(&str, usize, usize, Vec<usize>)>::new();
        let mut group_indices = HashMap::new();
        let (mut deferred, mut blocked, mut completed) = (Vec::new(), Vec::new(), Vec::new());
        for (index, check) in self.snapshot.checks.iter().enumerate() {
            let group_index = *group_indices
                .entry(check.group.as_str())
                .or_insert_with(|| {
                    groups.push((&check.group, 0, 0, Vec::new()));
                    groups.len() - 1
                });
            let (_, passed, total, rows) = &mut groups[group_index];
            *total += 1;
            match check.state {
                CheckState::Runnable(_) => rows.push(index),
                CheckState::Deferred(_) => deferred.push(index),
                CheckState::Blocked(_)
                | CheckState::SetupBlocked(_)
                | CheckState::NeedsRepair(_) => blocked.push(index),
                CheckState::Passed | CheckState::ProvisionalPass => {
                    *passed += 1;
                    completed.push(index);
                }
            }
        }
        self.passed = completed.len();
        self.all_passed = all_checks_passed(&self.snapshot.checks);
        self.has_runnable = groups.iter().any(|(_, _, _, rows)| !rows.is_empty());
        let queue_row = |index: usize| {
            let check = &self.snapshot.checks[index];
            let status = match &check.state {
                CheckState::Runnable(_) => "Ready",
                CheckState::Deferred(_) => "Deferred",
                CheckState::Blocked(_) | CheckState::SetupBlocked(_) => "Blocked",
                CheckState::NeedsRepair(_) => "Needs repair",
                CheckState::Passed => "Passed",
                CheckState::ProvisionalPass => "Passed · Undo available",
            };
            QueueRow::Check {
                index,
                key: check.key.clone(),
                title: check.title.clone(),
                status,
            }
        };
        let mut queue = Vec::new();
        let mut group_progress = Vec::with_capacity(groups.len());
        for (group, passed, total, rows) in groups {
            let label = format!("{group}  {passed}/{total}");
            if !rows.is_empty() {
                queue.push(QueueRow::Group(label.clone()));
                queue.extend(rows.into_iter().map(queue_row));
            }
            group_progress.push(label);
        }
        self.group_progress = group_progress.into();
        for (label, rows) in [
            ("Deferred", deferred),
            ("Blocked and needs repair", blocked),
        ] {
            if !rows.is_empty() {
                queue.push(QueueRow::Group(label.into()));
                queue.extend(rows.into_iter().map(queue_row));
            }
        }
        if self.completed_open && !completed.is_empty() {
            queue.push(QueueRow::Group("Completed".into()));
            queue.extend(completed.into_iter().map(queue_row));
        }
        self.rows = queue.into();
        self.selectable = self
            .rows
            .iter()
            .filter_map(|row| match row {
                QueueRow::Check { index, .. } => Some(*index),
                _ => None,
            })
            .collect();
        self.selected = self
            .selected
            .filter(|index| self.selectable.contains(index));
        self.list.reset(self.rows.len());
        self.reveal_selection();
    }

    pub(super) fn reveal_selection(&self) {
        if let Some(selected) = self.selected
            && let Some(row) = self
                .rows
                .iter()
                .position(|row| matches!(row, QueueRow::Check { index, .. } if *index == selected))
        {
            self.list.scroll_to_reveal_item(row);
        }
    }

    fn queue_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list_focus.is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let movement = match event.keystroke.key.as_str() {
            "up" => MoveSelection::Previous,
            "down" => MoveSelection::Next,
            "home" => MoveSelection::First,
            "end" => MoveSelection::Last,
            "enter" => {
                cx.stop_propagation();
                if !event.is_held {
                    self.start_selected(cx);
                }
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.selected = move_selection(&self.selectable, self.selected, movement);
        self.reveal_selection();
        cx.notify();
    }

    fn toggle_completed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.completed_open = !self.completed_open;
        self.rebuild_queue();
        if self.completed_open {
            self.selected = self
                .snapshot
                .checks
                .iter()
                .position(|check| matches!(check.state, CheckState::Passed));
            self.reveal_selection();
        }
        self.focus_content(window, cx);
        cx.notify();
    }

    fn queue_row(
        row: &QueueRow,
        selected: Option<usize>,
        owner: &WeakEntity<Self>,
        t: Theme,
    ) -> AnyElement {
        match row {
            QueueRow::Group(label) => div()
                .pt(px(12.))
                .pb(px(5.))
                .ui_text(TextRole::Action)
                .child(label.clone())
                .into_any_element(),
            QueueRow::Check {
                index,
                key,
                title,
                status,
            } => {
                let (index, key, owner) = (*index, key.clone(), owner.clone());
                let selected = selected == Some(index);
                let label = if selected {
                    format!("Selected · {status}")
                } else {
                    (*status).into()
                };
                div()
                    .id(("guided-qa-row", index))
                    .py(px(8.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .hover(|s| s.bg(t.overlay))
                    .when(selected, |row| row.bg(t.focus_highlight()))
                    .child(title.clone())
                    .child(
                        div()
                            .ui_text(TextRole::Detail)
                            .text_color(t.text_secondary)
                            .child(label),
                    )
                    .on_click(move |_, window, app| {
                        let _ = owner.update(app, |this, cx| {
                            if let Some(index) = this
                                .snapshot
                                .checks
                                .iter()
                                .position(|check| check.key == key)
                            {
                                this.selected = Some(index);
                                this.focus_content(window, cx);
                                cx.notify();
                            }
                        });
                    })
                    .into_any_element()
            }
        }
    }

    pub(super) fn checklist(&self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().downgrade();
        let rows = self.rows.clone();
        let selected = self.selected;
        div()
            .id("guided-qa-checklist")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.list_focus)
            .tab_index(0)
            .border(hairline())
            .border_color(t.border_strong)
            .focus_visible(|s| s.border_color(t.accent))
            .on_key_down(cx.listener(Self::queue_key))
            .child(
                list(self.list.clone(), move |index, _, _| {
                    rows.get(index).map_or_else(
                        || div().into_any_element(),
                        |row| Self::queue_row(row, selected, &entity, t),
                    )
                })
                .size_full(),
            )
            .into_any_element()
    }

    pub(super) fn checklist_actions(&self, t: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut footer = div().flex().flex_col().gap(px(8.));
        if let Some(check) = self
            .selected
            .and_then(|index| self.snapshot.checks.get(index))
        {
            let affordance = match &check.state {
                CheckState::Runnable(kind) => Some((
                    "guided-qa-start",
                    format!("{}  ↵", kind.label()),
                    Action::Start(check.key.clone(), *kind),
                )),
                CheckState::Passed => Some((
                    "guided-qa-retest",
                    "Retest".into(),
                    Action::Retest(check.key.clone()),
                )),
                CheckState::NeedsRepair(_) => Some((
                    "guided-qa-view-report",
                    "View report".into(),
                    Action::ViewReport(check.key.clone()),
                )),
                CheckState::Deferred(_) => Some((
                    "guided-qa-reopen",
                    "Make ready".into(),
                    Action::Reopen(check.key.clone()),
                )),
                CheckState::SetupBlocked(_) => Some((
                    "guided-qa-retry-setup",
                    "Make ready".into(),
                    Action::Reopen(check.key.clone()),
                )),
                CheckState::Blocked(_) | CheckState::ProvisionalPass => None,
            };
            if let Some(reason) = check
                .state
                .unresolved_reason()
                .filter(|_| check.state.start_kind().is_none())
            {
                footer = footer.child(div().truncate().child(reason.to_owned()));
            }
            if let Some((id, label, action)) = affordance {
                footer = footer.child(self.action_button(id, &label, true, action, t, cx));
            }
            if check.has_draft
                || (check.has_report && !matches!(check.state, CheckState::NeedsRepair(_)))
            {
                footer = footer.child(self.action_button(
                    "guided-qa-history-report",
                    if check.has_draft {
                        "View saved report draft"
                    } else {
                        "View report"
                    },
                    true,
                    Action::ViewReport(check.key.clone()),
                    t,
                    cx,
                ));
            }
        }
        if self.passed > 0 {
            footer = footer.child(settings::settings_button(
                "guided-qa-completed",
                if self.completed_open {
                    "Hide completed"
                } else {
                    "Show completed"
                }
                .into(),
                !self.pending,
                false,
                true,
                t,
                cx,
                |this, window, cx| this.toggle_completed(window, cx),
            ));
        }
        if self.has_results() || !self.has_runnable {
            footer = footer.child(settings::settings_button(
                "guided-qa-results",
                "View QA results".into(),
                !self.pending,
                false,
                false,
                t,
                cx,
                |this, window, cx| {
                    if !this.pending && matches!(this.snapshot.phase, Phase::Checklist) {
                        this.snapshot.phase = Phase::Results;
                        window.focus(&this.detail_focus, cx);
                        cx.notify();
                    }
                },
            ));
        }
        footer.into_any_element()
    }
}
