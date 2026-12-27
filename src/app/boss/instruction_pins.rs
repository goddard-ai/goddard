//! The source-backed, revision-aware instruction list and human editor.
use super::*;
use waku_protocol::boss_chat::ReplyTarget;
use waku_protocol::instruction_pins::{
    InstructionPin, InstructionPinOperation as Action, InstructionPinRetirement,
    InstructionPinState,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PinView {
    #[default]
    Active,
    Review,
    History,
}

impl PinView {
    pub(super) fn includes(self, pin: &InstructionPin, project: Option<Uuid>) -> bool {
        match self {
            Self::Active => {
                pin.state == InstructionPinState::Active
                    && project
                        .is_none_or(|id| pin.project_id.is_none() || pin.project_id == Some(id))
            }
            Self::Review => pin.state == InstructionPinState::Candidate,
            Self::History => matches!(
                pin.state,
                InstructionPinState::Retired | InstructionPinState::Superseded
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PinVerification {
    Loading,
    Ready,
    Unavailable,
}

pub(super) struct InstructionPinEditor {
    pub(super) key: DaemonKey,
    pub(super) id: Option<Uuid>,
    pub(super) revision: u64,
    pub(super) instruction: Entity<TextInput>,
    pub(super) condition: Entity<TextInput>,
    pub(super) project_id: Option<Uuid>,
    pub(super) retire_on: Option<InstructionPinRetirement>,
    automatic_condition: Option<String>,
    project_label: Option<String>,
    outcome_label: Option<String>,
    projects: Arc<Vec<(Uuid, String)>>,
    outcomes: Arc<Vec<(Uuid, String)>>,
    original_state: Option<InstructionPinState>,
    scope_chosen: bool,
    pub(super) resolving: bool,
    replacement: Option<Uuid>,
}

impl Waku {
    fn edit_instruction_pin(
        &mut self,
        key: DaemonKey,
        pin: Option<InstructionPin>,
        resolving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boss_ui.pin_editor.is_some() {
            self.show_toast(tr!("boss.instruction_finish_edit"));
            return;
        }
        let mut input = |label: String, value: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(window, cx)
                    .tab_index(0)
                    .accessibility_label(label)
                    .multi_line()
                    .auto_height()
                    .max_lines(6);
                input.set_content(value, cx);
                input
            })
        };
        let instruction = input(
            if resolving {
                if pin
                    .as_ref()
                    .is_some_and(|pin| pin.state == InstructionPinState::Candidate)
                {
                    tr!("boss.instruction_dismiss_reason")
                } else {
                    tr!("boss.instruction_evidence")
                }
            } else {
                tr!("boss.instruction_text")
            },
            pin.as_ref()
                .filter(|_| !resolving)
                .map(|pin| pin.instruction.clone())
                .unwrap_or_default(),
            cx,
        );
        let condition = input(
            tr!("boss.instruction_condition"),
            pin.as_ref()
                .map(|pin| pin.retire_when.clone())
                .unwrap_or_default(),
            cx,
        );
        cx.subscribe(&condition, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Edited) {
                if let Some(editor) = &mut this.boss_ui.pin_editor {
                    if editor.condition.entity_id() == input.entity_id()
                        && editor.retire_on.is_some()
                        && editor.automatic_condition.as_deref() != Some(input.read(cx).content())
                    {
                        // A compound or edited condition requires judgment;
                        // completion of one outcome no longer proves release.
                        editor.retire_on = None;
                        editor.automatic_condition = None;
                        editor.outcome_label = None;
                    }
                }
                cx.notify();
            }
        })
        .detach();
        let projects: Arc<Vec<(Uuid, String)>> = Arc::new(
            self.state
                .projects
                .iter()
                .filter(|project| {
                    self.daemons.project_owner(project.id) == key
                        && self
                            .boss_ui
                            .states
                            .get(&key)
                            .is_none_or(|boss| boss.identity.id != project.id)
                })
                .map(|project| (project.id, project.name.clone()))
                .collect(),
        );
        let outcomes: Arc<Vec<(Uuid, String)>> = Arc::new(
            self.boss_ui
                .states
                .get(&key)
                .into_iter()
                .flat_map(|state| state.outcomes.iter())
                .filter(|outcome| !outcome.terminal())
                .map(|outcome| (outcome.id, outcome.outcome.clone()))
                .collect(),
        );
        let project_label = pin.as_ref().and_then(|pin| pin.project_id).and_then(|id| {
            projects
                .iter()
                .find(|(project, _)| *project == id)
                .map(|(_, label)| label.clone())
        });
        let outcome_label = pin.as_ref().and_then(|pin| pin.retire_on).and_then(
            |InstructionPinRetirement::OutcomeCompleted { outcome_id }| {
                outcomes
                    .iter()
                    .find(|(id, _)| *id == outcome_id)
                    .map(|(_, label)| label.clone())
            },
        );
        self.boss_ui.pin_editor = Some(InstructionPinEditor {
            key,
            id: pin.as_ref().map(|pin| pin.id),
            revision: pin.as_ref().map_or(0, |pin| pin.revision),
            instruction: instruction.clone(),
            condition,
            project_id: pin.as_ref().and_then(|pin| pin.project_id),
            retire_on: pin.as_ref().and_then(|pin| pin.retire_on),
            automatic_condition: pin
                .as_ref()
                .filter(|pin| pin.retire_on.is_some())
                .map(|pin| pin.retire_when.clone()),
            project_label,
            outcome_label,
            projects,
            outcomes,
            scope_chosen: pin.as_ref().is_some_and(|pin| {
                pin.state == InstructionPinState::Active || pin.project_id.is_some()
            }),
            original_state: pin.map(|pin| pin.state),
            resolving,
            replacement: None,
        });
        window.focus(&instruction.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn save_instruction_pin(&mut self, activate: bool, cx: &mut Context<Self>) {
        let Some(editor) = &self.boss_ui.pin_editor else {
            return;
        };
        let key = editor.key;
        if self.boss_ui.pending {
            self.show_toast(tr!("boss.instruction_saving"));
            return;
        }
        if !editor.resolving && !editor.scope_chosen && (activate || editor.id.is_none()) {
            self.show_toast(tr!("boss.instruction_choose_scope"));
            return;
        }
        let instruction = editor.instruction.read(cx).content().to_owned();
        if editor.resolving {
            let Some(id) = editor.id else { return };
            self.boss_request(
                key,
                BossOperation::InstructionPin {
                    action: Action::Retire {
                        id,
                        expected_revision: editor.revision,
                        evidence: instruction,
                        superseded_by: editor.replacement,
                    },
                },
                BossReply::InstructionsSaved,
                cx,
            );
            return;
        }
        let retire_when = editor.condition.read(cx).content().to_owned();
        let action = match editor.id {
            Some(id) if activate => Action::Activate {
                id,
                expected_revision: editor.revision,
                instruction,
                retire_when,
                project_id: editor.project_id,
                all_projects: editor.project_id.is_none().then_some(true),
                retire_on: editor.retire_on,
            },
            Some(id) => Action::Edit {
                id,
                expected_revision: editor.revision,
                instruction,
                retire_when,
                project_id: editor.project_id,
                retire_on: editor.retire_on,
            },
            None => Action::Pin {
                instruction,
                retire_when,
                project_id: editor.project_id,
                all_projects: editor.project_id.is_none().then_some(true),
                retire_on: editor.retire_on,
                source_session_id: None,
                source_message_id: None,
            },
        };
        self.boss_request(
            key,
            BossOperation::InstructionPin { action },
            BossReply::InstructionsSaved,
            cx,
        );
    }

    pub(super) fn verify_instruction_pins(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        if self.boss_ui.pin_verification.get(&key) == Some(&PinVerification::Loading) {
            return;
        }
        let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
            self.boss_ui
                .pin_verification
                .insert(key, PinVerification::Unavailable);
            cx.notify();
            return;
        };
        self.boss_ui
            .pin_verification
            .insert(key, PinVerification::Loading);
        let read = client.clone();
        let task = cx
            .background_executor()
            .spawn(async move { read.boss_chat_state(false).ok() });
        cx.spawn(async move |weak, cx| {
            let state = task.await;
            let _ = weak.update(cx, |this, cx| {
                let state = state.filter(|_| {
                    this.daemons
                        .supervisor(key)
                        .is_some_and(|daemon| daemon.client().same_connection(&client))
                });
                let verification = if let Some(state) = state {
                    let _ = this.boss_tx.send((key, state));
                    this.drain_boss_events(cx);
                    if this.boss_ui.page == Some((key, BossTab::Instructions))
                        && let Some((host, id)) = this.boss_ui.pin_reveal.take()
                        && host == key
                    {
                        this.reveal_instruction_pin(key, id, cx);
                    }
                    PinVerification::Ready
                } else {
                    PinVerification::Unavailable
                };
                this.boss_ui.pin_verification.insert(key, verification);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_instruction_pin_link(
        &mut self,
        target: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = target.strip_prefix("goddard://instruction-pin/") else {
            return false;
        };
        let key = self
            .state
            .selected_session
            .map(|id| self.daemons.session_owner(id))
            .unwrap_or(DaemonKey::Local);
        if self.state.boss_experiment_enabled
            && let Ok(id) = id.parse::<Uuid>()
        {
            self.session_navigation.visit(
                self.navigation_location(),
                NavigationLocation::BossPage(key, BossTab::Instructions),
            );
            self.select_boss_page(key, BossTab::Instructions, cx);
            self.boss_ui.pin_reveal = Some((key, id));
            self.verify_instruction_pins(key, cx);
        } else {
            self.show_toast(tr!("boss.instruction_unavailable"));
            cx.notify();
        }
        true
    }

    fn reveal_instruction_pin(&mut self, key: DaemonKey, id: Uuid, cx: &mut Context<Self>) {
        let Some(pin) = self.boss_ui.pin_rows.get(&(key, id)) else {
            self.show_toast(tr!("boss.instruction_unavailable"));
            return;
        };
        let view = match pin.state {
            InstructionPinState::Active => {
                if !PinView::Active.includes(pin, self.boss_ui.pin_project) {
                    self.boss_ui.pin_project = None;
                }
                PinView::Active
            }
            InstructionPinState::Candidate => PinView::Review,
            InstructionPinState::Retired | InstructionPinState::Superseded => PinView::History,
        };
        self.boss_ui.pin_expanded.insert((key, id));
        self.show_instruction_pin_view(view, cx);
        if let Some(index) = self.boss_ui.rows.iter().position(
            |item| matches!(item, BossItem::InstructionPin { id: row_id, .. } if *row_id == id),
        ) {
            self.boss_ui.list.scroll_to_reveal_item(index);
        }
    }

    fn show_instruction_pin_view(&mut self, view: PinView, cx: &mut Context<Self>) {
        self.boss_ui.pin_view = view;
        self.sync_boss_page_rows();
        cx.notify();
    }

    fn render_instruction_project_filter(
        &self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let choices: Vec<_> = std::iter::once((None, tr!("boss.instruction_all_projects")))
            .chain(
                self.state
                    .projects
                    .iter()
                    .filter(|project| {
                        self.daemons.project_owner(project.id) == key
                            && self.boss_ui.states[&key].identity.id != project.id
                    })
                    .map(|project| (Some(project.id), project.name.clone())),
            )
            .collect();
        let selected = self.boss_ui.pin_project;
        let label = choices
            .iter()
            .find(|(id, _)| *id == selected)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| tr!("boss.instruction_unknown_project"));
        let weak = cx.entity().downgrade();
        let id = "instruction-project-filter";
        let handle = self.project_picker_handle(id, cx);
        project_dropdown_menu(
            MenuChip::new(id)
                .label(label)
                .outlined()
                .background(theme.raised)
                .selected(handle.is_open()),
            &handle,
            MenuAlign::BelowLeft,
            ProjectPickerVariant::ListFilter,
            move |_| {
                choices
                    .iter()
                    .map(|(id, label)| {
                        let weak = weak.clone();
                        let id = *id;
                        MenuItem::new(label.clone(), move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.boss_ui.pin_project = id;
                                this.sync_boss_page_rows();
                                cx.notify();
                            });
                        })
                        .selected(id == selected)
                    })
                    .collect()
            },
        )
        .into_any_element()
    }

    fn render_instruction_pin_details(
        &self,
        key: DaemonKey,
        pin: &InstructionPin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let scope = self
            .boss_ui
            .pin_scope_labels
            .get(&(key, pin.id))
            .cloned()
            .unwrap_or_else(|| {
                if pin.state == InstructionPinState::Candidate {
                    tr!("boss.instruction_choose_scope")
                } else {
                    tr!("boss.instruction_all_projects")
                }
            });
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .text_size(sp(12.0))
            .text_color(theme.text_secondary)
            .child(tr!("boss.instruction_revision", revision = pin.revision))
            .child(pin.instruction.clone())
            .child(format!("{} {scope}", tr!("boss.instruction_scope")))
            .child(format!(
                "{} {}",
                tr!("boss.instruction_condition"),
                pin.retire_when
            ))
            .when_some(pin.source.as_ref(), |details, source| {
                let target = ReplyTarget {
                    event_id: source.message_id,
                    appearance_id: source.message_id,
                };
                let session = source.session_id;
                details
                    .child(if source.quote_truncated {
                        tr!("boss.instruction_source_excerpt")
                    } else {
                        tr!("boss.instruction_source")
                    })
                    .child(source.quote.clone())
                    .when(
                        self.boss_ui
                            .states
                            .get(&key)
                            .and_then(|boss| boss.session_id)
                            == Some(session)
                            && self.state.sessions.iter().any(|task| task.id == session),
                        |details| {
                            details.child(
                                boss_button(
                                    format!("instruction-source-{}", pin.id),
                                    tr!("boss.instruction_open_source"),
                                    &theme,
                                )
                                .child(tr!("boss.instruction_open_source"))
                                .on_activation(
                                    cx,
                                    move |this, _, cx| {
                                        this.request_session_activation(
                                            session,
                                            SessionActivationTransition::Inspect,
                                            cx,
                                        );
                                        this.jump_to_boss_reply_source(key, target, cx);
                                    },
                                ),
                            )
                        },
                    )
            })
            .when_some(
                pin.retire_on,
                |details, InstructionPinRetirement::OutcomeCompleted { outcome_id }| {
                    let name = self
                        .boss_ui
                        .states
                        .get(&key)
                        .into_iter()
                        .flat_map(|state| &state.outcomes)
                        .find(|outcome| outcome.id == outcome_id)
                        .map(|outcome| outcome.outcome.clone())
                        .unwrap_or_else(|| outcome_id.to_string());
                    details.child(format!("{} {name}", tr!("boss.instruction_auto_release")))
                },
            )
            .into_any_element()
    }

    fn render_instruction_replacement_picker(
        &self,
        editor: &InstructionPinEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = editor.key;
        let choices: Vec<_> = std::iter::once((None, tr!("boss.instruction_no_replacement")))
            .chain(
                self.boss_ui.states[&key]
                    .instruction_pins
                    .iter()
                    .filter(|pin| {
                        pin.state == InstructionPinState::Active && Some(pin.id) != editor.id
                    })
                    .map(|pin| {
                        (
                            Some(pin.id),
                            waku_protocol::model::truncate_chars(&pin.instruction, 100),
                        )
                    }),
            )
            .collect();
        let selected = editor.replacement;
        let label = choices
            .iter()
            .find(|(id, _)| *id == selected)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| tr!("boss.instruction_unknown_replacement"));
        let id = "instruction-replacement";
        let handle = self.menu_handle(id, cx);
        let weak = cx.entity().downgrade();
        dropdown_menu(
            MenuChip::new(id)
                .label(label)
                .outlined()
                .selected(handle.is_open()),
            id,
            &handle,
            MenuAlign::BelowLeft,
            move |_| {
                choices
                    .iter()
                    .map(|(id, label)| {
                        let weak = weak.clone();
                        let id = *id;
                        MenuItem::new(label.clone(), move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if let Some(editor) = &mut this.boss_ui.pin_editor {
                                    editor.replacement = id;
                                }
                                cx.notify();
                            });
                        })
                        .selected(id == selected)
                    })
                    .collect()
            },
        )
        .into_any_element()
    }

    pub(super) fn render_instruction_pins(
        &self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let verification = self.boss_ui.pin_verification.get(&key).copied();
        if verification == Some(PinVerification::Loading) {
            return boss_empty_state(
                &theme,
                "icons/file-text.svg",
                tr!("boss.instructions_checking"),
                String::new(),
            )
            .into_any_element();
        }
        if verification != Some(PinVerification::Ready)
            || !self.boss_ui.states.contains_key(&key)
            || self
                .daemons
                .supervisor(key)
                .is_none_or(|daemon| daemon.client().is_disconnected())
        {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .child(boss_empty_state(
                    &theme,
                    "icons/file-text.svg",
                    tr!("boss.instructions_unavailable"),
                    String::new(),
                ))
                .child(
                    boss_button("instructions-retry", tr!("boss.instructions_retry"), &theme)
                        .child(tr!("boss.instructions_retry"))
                        .on_activation(cx, move |this, _, cx| {
                            this.verify_instruction_pins(key, cx)
                        }),
                )
                .into_any_element();
        }
        let review_count = self
            .boss_ui
            .pin_review_counts
            .get(&key)
            .copied()
            .unwrap_or_default();
        let view = self.boss_ui.pin_view;
        let filter = self.boss_segmented(
            "instruction-view",
            vec![
                (PinView::Active, tr!("boss.instructions_active")),
                (
                    PinView::Review,
                    tr!("boss.instructions_review_count", count = review_count),
                ),
            ],
            view,
            cx,
            |this, picked, _, cx| this.show_instruction_pin_view(picked, cx),
        );
        let mut page = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(20.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(filter)
                    .when(view == PinView::Active, |bar| {
                        bar.child(self.render_instruction_project_filter(key, cx))
                    })
                    .child(div().flex_1())
                    .child(
                        boss_button(
                            "instruction-history",
                            tr!("boss.instructions_history"),
                            &theme,
                        )
                        .child(tr!("boss.instructions_history"))
                        .on_activation(cx, |this, _, cx| {
                            this.show_instruction_pin_view(PinView::History, cx)
                        }),
                    )
                    .child(
                        boss_button("instruction-new", tr!("boss.instruction_new"), &theme)
                            .child(tr!("boss.instruction_new"))
                            .on_activation(cx, move |this, window, cx| {
                                this.edit_instruction_pin(key, None, false, window, cx)
                            }),
                    ),
            )
            .when(view == PinView::Review, |page| {
                page.child(
                    div()
                        .px(px(20.0))
                        .pb(px(8.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(tr!("boss.instructions_suggestions_only")),
                )
            });
        if self
            .boss_ui
            .pin_editor
            .as_ref()
            .is_some_and(|editor| editor.key == key)
        {
            page = page.child(self.render_instruction_pin_editor(cx));
        }
        if self.boss_ui.rows.is_empty() {
            page = page.child(boss_empty_state(
                &theme,
                "icons/file-text.svg",
                match view {
                    PinView::Active if self.boss_ui.pin_project.is_some() => {
                        tr!("boss.instructions_project_empty")
                    }
                    PinView::Active => tr!("boss.instructions_active_empty"),
                    PinView::Review => tr!("boss.instructions_review_empty"),
                    PinView::History => tr!("boss.instructions_history_empty"),
                },
                String::new(),
            ));
        } else {
            page = page.child(self.boss_item_list(cx));
        }
        page.into_any_element()
    }

    pub(super) fn render_instruction_pin_row(
        &self,
        key: DaemonKey,
        id: Uuid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pin) = self.boss_ui.pin_rows.get(&(key, id)).cloned() else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let label = match pin.state {
            InstructionPinState::Candidate => tr!("boss.instruction_candidate"),
            InstructionPinState::Active => tr!("boss.instruction_active"),
            InstructionPinState::Retired => tr!("boss.instruction_retired"),
            InstructionPinState::Superseded => tr!("boss.instruction_superseded"),
        };
        let live = matches!(
            pin.state,
            InstructionPinState::Candidate | InstructionPinState::Active
        );
        let mut row = div()
            .px(px(20.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .border_b_1()
            .border_color(theme.separator)
            .child(
                div()
                    .text_size(sp(11.0))
                    .text_color(theme.text_secondary)
                    .child(label),
            )
            .child(
                div()
                    .text_size(sp(13.0))
                    .text_color(theme.text)
                    .child(pin.instruction.clone()),
            );
        if !pin.retire_when.is_empty() {
            row = row.child(
                div()
                    .text_size(sp(12.0))
                    .text_color(theme.text_secondary)
                    .child(format!(
                        "{} {}",
                        tr!("boss.instruction_condition"),
                        pin.retire_when
                    )),
            );
        }
        let scope = self
            .boss_ui
            .pin_scope_labels
            .get(&(key, id))
            .cloned()
            .unwrap_or_else(|| {
                if pin.state == InstructionPinState::Candidate {
                    tr!("boss.instruction_choose_scope")
                } else {
                    tr!("boss.instruction_all_projects")
                }
            });
        row = row.child(
            div()
                .text_size(sp(11.0))
                .text_color(theme.text_tertiary)
                .child(format!("{} {scope}", tr!("boss.instruction_scope"))),
        );
        if let Some(resolution) = &pin.resolution {
            row = row.child(
                div()
                    .text_size(sp(12.0))
                    .text_color(theme.text_secondary)
                    .child(format!(
                        "{} {}",
                        tr!("boss.instruction_evidence"),
                        resolution.evidence
                    )),
            );
        }
        let expanded = self.boss_ui.pin_expanded.contains(&(key, id));
        let details_label = if expanded {
            tr!("boss.instruction_hide_details")
        } else {
            tr!("boss.instruction_details")
        };
        row = row.child(
            boss_button(
                format!("instruction-details-{id}"),
                details_label.clone(),
                &theme,
            )
            .child(details_label)
            .on_activation(cx, move |this, _, cx| {
                if !this.boss_ui.pin_expanded.remove(&(key, id)) {
                    this.boss_ui.pin_expanded.insert((key, id));
                }
                this.sync_boss_page_rows();
                cx.notify();
            }),
        );
        if expanded {
            row = row.child(self.render_instruction_pin_details(key, &pin, cx));
        }
        if let Some(replacement) = pin
            .resolution
            .as_ref()
            .and_then(|resolution| resolution.superseded_by)
        {
            if let Some(next) = self.boss_ui.pin_rows.get(&(key, replacement)) {
                let label = tr!(
                    "boss.instruction_replaced_by",
                    instruction = waku_protocol::model::truncate_chars(&next.instruction, 100)
                );
                row = row.child(
                    boss_button(
                        format!("instruction-replacement-{id}"),
                        label.clone(),
                        &theme,
                    )
                    .child(label)
                    .on_activation(cx, move |this, _, cx| {
                        this.reveal_instruction_pin(key, replacement, cx);
                    }),
                );
            }
        }
        if live {
            let editable = pin.clone();
            let edit_label = if pin.state == InstructionPinState::Candidate {
                tr!("boss.instruction_review")
            } else {
                tr!("boss.instruction_edit")
            };
            let retire_label = if pin.state == InstructionPinState::Candidate {
                tr!("boss.instruction_dismiss")
            } else {
                tr!("boss.instruction_retire")
            };
            row = row.child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        boss_button(format!("instruction-edit-{id}"), edit_label.clone(), &theme)
                            .child(edit_label)
                            .on_activation(cx, move |this, window, cx| {
                                this.edit_instruction_pin(
                                    key,
                                    Some(editable.clone()),
                                    false,
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .child(
                        boss_button(
                            format!("instruction-retire-{id}"),
                            retire_label.clone(),
                            &theme,
                        )
                        .child(retire_label)
                        .on_activation(cx, move |this, window, cx| {
                            this.edit_instruction_pin(key, Some(pin.clone()), true, window, cx);
                        }),
                    ),
            );
        }
        row.into_any_element()
    }

    fn render_instruction_pin_picker(&self, scope: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = &self.boss_ui.pin_editor else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let (id, options, selected, default) = if scope {
            (
                "instruction-scope",
                editor.projects.clone(),
                editor.project_id,
                tr!("boss.instruction_all_projects"),
            )
        } else {
            (
                "instruction-trigger",
                editor.outcomes.clone(),
                editor
                    .retire_on
                    .map(|InstructionPinRetirement::OutcomeCompleted { outcome_id }| outcome_id),
                tr!("boss.instruction_manual_release"),
            )
        };
        let label = if scope {
            editor.project_label.clone()
        } else {
            editor.outcome_label.clone()
        }
        .unwrap_or_else(|| {
            if scope && !editor.scope_chosen {
                tr!("boss.instruction_choose_scope")
            } else {
                default.clone()
            }
        });
        let weak = cx.entity().downgrade();
        let trigger = MenuChip::new(id)
            .label(label)
            .outlined()
            .background(theme.raised);
        let items = move |_: &mut App| {
            std::iter::once((None, default.clone()))
                .chain(options.iter().map(|(id, label)| (Some(*id), label.clone())))
                .map(|(choice, label)| {
                    let weak = weak.clone();
                    MenuItem::new(label.clone(), move |_, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| {
                                if let Some(editor) = &mut this.boss_ui.pin_editor {
                                    if scope {
                                        editor.scope_chosen = true;
                                        editor.project_id = choice;
                                        editor.project_label = choice.map(|_| label.clone());
                                    } else {
                                        editor.retire_on = choice.map(|outcome_id| {
                                            InstructionPinRetirement::OutcomeCompleted {
                                                outcome_id,
                                            }
                                        });
                                        editor.outcome_label = choice.map(|_| label.clone());
                                        editor.automatic_condition = choice
                                            .map(|_| format!("Outcome '{label}' is completed"));
                                        if let Some(condition) = &editor.automatic_condition {
                                            editor.condition.update(cx, |input, cx| {
                                                input.set_content(condition.clone(), cx)
                                            });
                                        }
                                    }
                                }
                                cx.notify();
                            });
                        }
                    })
                    .selected(choice == selected)
                })
                .collect()
        };
        if scope {
            let handle = self.project_picker_handle(id, cx);
            project_dropdown_menu(
                trigger.selected(handle.is_open()),
                &handle,
                MenuAlign::BelowLeft,
                ProjectPickerVariant::ListFilter,
                items,
            )
        } else {
            let handle = self.menu_handle(id, cx);
            dropdown_menu(
                trigger.selected(handle.is_open()),
                id,
                &handle,
                MenuAlign::BelowLeft,
                items,
            )
        }
    }

    fn render_instruction_pin_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = &self.boss_ui.pin_editor else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let latest = editor
            .id
            .and_then(|id| self.boss_ui.pin_rows.get(&(editor.key, id)));
        let stale = editor.id.is_some() && latest.is_none_or(|pin| pin.revision != editor.revision);
        let candidate = editor.original_state == Some(InstructionPinState::Candidate);
        let save_label = if editor.resolving {
            if candidate {
                tr!("boss.instruction_dismiss")
            } else {
                tr!("boss.instruction_retire")
            }
        } else if editor.id.is_none() {
            tr!("boss.instruction_activate")
        } else {
            tr!("boss.instruction_save")
        };
        div()
            .id("instruction-editor")
            .flex_none()
            .max_h(px(420.0))
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .bg(theme.inset)
            .when(stale, |form| form.child(tr!("boss.instruction_stale")))
            .child(
                div()
                    .flex()
                    .gap(px(16.0))
                    .when_some(latest, |comparison, pin| {
                        comparison.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(tr!("boss.instruction_current"))
                                .child(self.render_instruction_pin_details(editor.key, pin, cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .when(editor.id.is_some() && !editor.resolving, |form| {
                                form.child(tr!("boss.instruction_proposed"))
                            })
                            .child(if editor.resolving {
                                if candidate {
                                    tr!("boss.instruction_dismiss_reason")
                                } else {
                                    tr!("boss.instruction_evidence")
                                }
                            } else {
                                tr!("boss.instruction_text")
                            })
                            .child(boss_input(editor.instruction.clone(), &theme))
                            .when(editor.resolving && !candidate, |form| {
                                form.child(self.render_instruction_replacement_picker(editor, cx))
                            })
                            .when(!editor.resolving, |form| {
                                form.child(tr!("boss.instruction_scope"))
                                    .child(self.render_instruction_pin_picker(true, cx))
                                    .child(tr!("boss.instruction_auto_release"))
                                    .child(self.render_instruction_pin_picker(false, cx))
                                    .child(
                                        div()
                                            .text_size(sp(11.0))
                                            .text_color(theme.text_tertiary)
                                            .child(tr!("boss.instruction_release_hint")),
                                    )
                                    .child(tr!("boss.instruction_condition"))
                                    .child(boss_input(editor.condition.clone(), &theme))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .when(!stale, |buttons| {
                        buttons.child(
                            boss_button("instruction-save", save_label.clone(), &theme)
                                .child(save_label)
                                .on_activation(cx, |this, _, cx| {
                                    this.save_instruction_pin(false, cx)
                                }),
                        )
                    })
                    .when(candidate && !stale && !editor.resolving, |buttons| {
                        buttons.child(
                            boss_button(
                                "instruction-activate",
                                tr!("boss.instruction_activate"),
                                &theme,
                            )
                            .child(tr!("boss.instruction_activate"))
                            .on_activation(cx, |this, _, cx| this.save_instruction_pin(true, cx)),
                        )
                    })
                    .child(
                        boss_button("instruction-cancel", tr!("boss.instruction_cancel"), &theme)
                            .child(tr!("boss.instruction_cancel"))
                            .on_activation(cx, |this, window, cx| {
                                this.boss_ui.pin_editor = None;
                                if let Some(focus) = &this.boss_ui.focus {
                                    window.focus(focus, cx);
                                }
                                cx.notify();
                            }),
                    ),
            )
            .into_any_element()
    }
}
