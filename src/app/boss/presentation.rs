//! Boss page layout and shared presentation helpers.

use super::*;
use crate::ui::style::{DesktopStyle, TextRole};

/// The source label heading one instruction layer — "Inherited —
/// Employee", "Shipped — Researcher", or "Custom".
fn persona_layer_label(layer: &PersonaInstructionLayer) -> String {
    match layer {
        PersonaInstructionLayer::Inherited { name, .. } => {
            tr!("boss.layer_inherited", name = name.clone())
        }
        PersonaInstructionLayer::Shipped { role, .. } => {
            tr!("boss.layer_shipped", name = role.label())
        }
        PersonaInstructionLayer::Custom { .. } => tr!("boss.layer_custom"),
    }
}

/// The persona detail's instruction document: one bullet per effective
/// layer in the agent's composed order — inherited Employee base, the
/// shipped default, the appended customization — each labeled by source
/// with its text nested beneath the bullet so the layering is scannable.
pub(super) fn persona_layers_document(layers: &[PersonaInstructionLayer]) -> String {
    let mut document = String::new();
    for layer in layers {
        document.push_str("- **");
        document.push_str(&persona_layer_label(layer));
        document.push_str("**\n");
        for line in layer.markdown().lines() {
            document.push('\n');
            if !line.trim().is_empty() {
                document.push_str("  ");
                document.push_str(line);
            }
        }
        document.push('\n');
    }
    document
}

impl Waku {
    pub(in crate::app) fn render_boss_chat_empty_state(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let identity = self
            .boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
            .map(|state| &state.identity);
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_8()
            .pt(px(HEADER_HEIGHT))
            .pb(px(52.0))
            .children(identity.map(|identity| self.boss_avatar(identity, 54.0, cx)))
            .child(
                div()
                    .mt(px(14.0))
                    .text_size(sp(20.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .text_center()
                    .child(tr!("boss.greeting")),
            )
            .child(div().h(px(38.0)).flex_none())
    }
    pub(in crate::app) fn render_boss_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((key, tab)) = self.boss_ui.page else {
            return div().into_any_element();
        };
        let focus = self
            .boss_ui
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let theme = Theme::current(cx);
        if tab != BossTab::Instructions {
            let rows = self.boss_page_rows(key, tab);
            self.sync_boss_rows(rows);
        }
        let content = match tab {
            BossTab::Memory => self.render_boss_memory_section(key, window, cx),
            BossTab::Personas => self.render_boss_personas_section(key, window, cx),
            BossTab::Employees => self.render_boss_employees_section(key, cx),
            BossTab::Plans => self.render_boss_plans_section(key, cx),
            BossTab::Deliverables => self.render_boss_deliverables_section(key, cx),
            BossTab::Instructions => self.render_instruction_pins(key, cx),
            BossTab::Chains => self.render_boss_chains_section(key, cx),
        };
        let header = self.render_boss_page_header(key, tab, cx);
        div()
            .track_focus(&focus)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.render_header_frame(header, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .bg(theme.sidebar)
                            .border_r_1()
                            .border_color(theme.separator)
                            .child(self.render_boss_section_navigation(key, tab, &theme, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .when(
                                boss_loading_label_visible(self.boss_ui.pending),
                                |element| {
                                    element.child(
                                        div()
                                            .px(px(20.0))
                                            .py(px(4.0))
                                            .text_size(sp(12.0))
                                            .text_color(theme.text_tertiary)
                                            .child(tr!("boss.loading")),
                                    )
                                },
                            )
                            .child(content),
                    ),
            )
            .into_any_element()
    }

    /// The Boss identity in the Brain screen's top bar.
    fn render_boss_page_header(
        &self,
        key: DaemonKey,
        tab: BossTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let state = self.boss_ui.states.get(&key);
        let name = state
            .map(|state| state.identity.name.clone())
            .unwrap_or_else(|| tr!("boss.group"));
        let host = match key {
            DaemonKey::Local => tr!("boss.local_host"),
            DaemonKey::Remote(host) => self
                .remote_host_name(host)
                .unwrap_or_else(|| tr!("boss.remote_host")),
        };
        let session_id = state.and_then(|state| state.session_id);
        let renaming = session_id.is_some_and(|id| self.session_rename == Some(id));
        let name_block: AnyElement = if renaming {
            div()
                .id("boss-header-rename")
                .key_context(sidebar::SESSION_RENAME_PARENT_CONTEXT)
                .on_action(
                    cx.listener(|this, _: &sidebar::CancelSessionRename, window, cx| {
                        this.cancel_session_rename(window, cx);
                    }),
                )
                .h(px(22.0))
                .w_full()
                .min_w_0()
                .px(px(4.0))
                .rounded(px(4.0))
                .border(hairline())
                .border_color(theme.accent)
                .bg(theme.inset)
                .flex()
                .items_center()
                .text_size(sp(13.0))
                .text_color(theme.text)
                .child(self.session_rename_input.clone())
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .ui_text(TextRole::Header)
                .text_color(theme.text)
                .child(name)
                .into_any_element()
        };
        let section = match tab {
            BossTab::Memory => tr!("boss.memory"),
            BossTab::Personas => tr!("boss.personas"),
            BossTab::Employees => tr!("boss.history"),
            BossTab::Plans => tr!("boss.plans"),
            BossTab::Deliverables => tr!("boss.deliverables"),
            BossTab::Instructions => tr!("boss.pinned_instructions"),
            BossTab::Chains => tr!("boss.chains"),
        };
        div()
            .h(px(HEADER_HEIGHT))
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            .when_some(
                state.map(|state| state.identity.clone()),
                |row, identity| row.child(self.boss_avatar_animated(&identity, 24.0, cx)),
            )
            .child(
                div()
                    .max_w(px(240.0))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(name_block)
                    .child(
                        div()
                            .text_size(sp(11.0))
                            .text_color(theme.text_tertiary)
                            .child(host),
                    ),
            )
            .child(icon("icons/chevron-right.svg", 12.0, theme.text_tertiary))
            .child(
                div()
                    .ui_text(TextRole::Detail)
                    .text_color(theme.text_secondary)
                    .child(section),
            )
            .into_any_element()
    }

    /// Vertical section navigation matching the Settings sidebar.
    fn render_boss_section_navigation(
        &self,
        key: DaemonKey,
        tab: BossTab,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        div().flex().flex_col().gap(px(3.0)).p(px(12.0)).children(
            [
                (BossTab::Memory, "boss.memory", "icons/brain.svg"),
                (BossTab::Personas, "boss.personas", "icons/user-round.svg"),
                (BossTab::Employees, "boss.history", "icons/folder-clock.svg"),
                (BossTab::Plans, "boss.plans", "icons/map.svg"),
                (
                    BossTab::Instructions,
                    "boss.pinned_instructions",
                    "icons/file-text.svg",
                ),
                (
                    BossTab::Deliverables,
                    "boss.deliverables",
                    "icons/file-text.svg",
                ),
                (BossTab::Chains, "boss.chains", "icons/link.svg"),
            ]
            .into_iter()
            .map(|(target, label, glyph)| {
                let selected = tab == target;
                div()
                    .id(SharedString::from(format!("boss-section-{label}")))
                    .tab_index(0)
                    .h(px(36.0))
                    .px(px(11.0))
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .ui_text(TextRole::Action)
                    .cursor_pointer()
                    .when(selected, |element| {
                        element
                            .bg(theme.sidebar_item_background)
                            .text_color(theme.text)
                    })
                    .when(!selected, |element| {
                        element.text_color(theme.text_secondary).hover(|style| {
                            style
                                .bg(theme.sidebar_item_background)
                                .text_color(theme.text)
                        })
                    })
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(icon(
                        glyph,
                        15.0,
                        if selected {
                            theme.text_secondary
                        } else {
                            theme.text_tertiary
                        },
                    ))
                    .child(tr!(label))
                    .on_activation(cx, move |this, window, cx| {
                        this.open_boss_page(key, target, window, cx)
                    })
            }),
        )
    }

    /// A section's in-list view switch — the segmented control the
    /// Projects/Git pages use: one inset track, one raised segment for the
    /// current pick.
    pub(super) fn boss_segmented<T: Copy + Eq + 'static>(
        &self,
        id: &str,
        options: Vec<(T, String)>,
        current: T,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let theme = Theme::current(cx);
        let on_pick = Rc::new(on_pick);
        div()
            .flex_none()
            .flex()
            .items_center()
            .rounded(px(6.0))
            .p(px(2.0))
            .bg(theme.inset)
            .children(
                options
                    .into_iter()
                    .enumerate()
                    .map(move |(index, (value, label))| {
                        let selected = value == current;
                        let on_pick = on_pick.clone();
                        div()
                            .id(SharedString::from(format!("{id}-{index}")))
                            .h(px(20.0))
                            .px(px(10.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .text_size(sp(12.5))
                            .tab_index(0)
                            .cursor_default()
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .when(selected, |element| {
                                element.bg(theme.surface).text_color(theme.text)
                            })
                            .when(!selected, |element| {
                                element
                                    .text_color(theme.text_secondary)
                                    .hover(|style| style.text_color(theme.text))
                            })
                            .child(SharedString::from(label))
                            .on_activation(cx, move |this, window, cx| {
                                on_pick(this, value, window, cx)
                            })
                    }),
            )
    }

    /// The section list — virtualized rows plus the shared scrollbar, sized
    /// for whichever column width the caller wraps it in. On the Memory tab
    /// the rows' painted text also registers for selection and note
    /// pinning: a zero-size reset clears the frame's registry ahead of the
    /// rows and a hit-region canvas installs the listeners.
    pub(super) fn boss_item_list(&self, cx: &mut Context<Self>) -> Div {
        let visible_rows = self.boss_ui.rows.clone();
        let weak = cx.entity().downgrade();
        let on_memory = self.boss_ui.page.map(|(_, tab)| tab) == Some(BossTab::Memory);
        let frame_reset = on_memory
            .then(|| md::render::frame_reset(self.memory_feedback_selection()).into_any_element());
        let listeners = on_memory.then(|| {
            let selection = self.memory_feedback_selection();
            let weak = cx.entity().downgrade();
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal).id,
                move |_, region, window, cx| {
                    md::render::install_selection_input(region, window, &selection, None);
                    Waku::install_memory_annotation_input(region, window, cx, &selection, &weak);
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element()
        });
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .when_some(frame_reset, |element, reset| element.child(reset))
            .child(
                list(self.boss_ui.list.clone(), move |visible_index, _, cx| {
                    let Some(item) = visible_rows.get(visible_index).cloned() else {
                        return div().into_any_element();
                    };
                    weak.upgrade()
                        .map(|entity| entity.update(cx, |this, cx| this.render_boss_item(item, cx)))
                        .unwrap_or_else(|| div().into_any_element())
                })
                .size_full(),
            )
            .child(scrollbar::vertical(
                &self.boss_ui.list,
                &self.boss_ui.scrollbar,
            ))
            .when_some(listeners, |element, listeners| element.child(listeners))
    }

    // ── Memory ───────────────────────────────────────────────────────────

    /// The Memory section: one unified feed of original notes across every
    /// accessible bucket — archive-style search and project filter on top,
    /// newest-first rows beneath. Buckets survive as row labels only.
    fn render_boss_memory_section(
        &mut self,
        key: DaemonKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        // A Review "Show memory" asks the feed to reveal its record: clear
        // whatever browse state hides it, reveal the row, scroll it into
        // view.
        if let Some(locate) = self.consume_memory_feedback_locate(key) {
            self.boss_memory_search
                .update(cx, |input, cx| input.set_content(String::new(), cx));
            self.boss_ui.memory_query.clear();
            self.boss_ui.memory_project.remove(&key);
            if let Some(feed) = self.boss_ui.memory_feed.get_mut(&key)
                && let Some(index) = feed.records.iter().position(|record| {
                    record.bucket_id == locate.bucket && record.id == locate.reference
                })
            {
                feed.visible = feed.visible.max(index + 1);
                feed.filter_notice = None;
                self.sync_boss_page_rows();
                if let Some(row_index) = self
                    .boss_ui
                    .rows
                    .iter()
                    .position(|item| matches!(item, BossItem::MemoryRecord(i) if *i == index))
                {
                    self.boss_ui.list.scroll_to(gpui::ListOffset {
                        item_ix: row_index,
                        offset_in_item: px(0.0),
                    });
                }
            }
        }
        let feed = self.boss_ui.memory_feed.get(&key);
        let filter = self
            .boss_ui
            .memory_project
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let options = feed
            .map(|feed| memory_project_options(&feed.records))
            .unwrap_or_default();
        let selected_label = options
            .iter()
            .find(|(option, _)| *option == filter)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| tr!("boss.memory_all_projects"));
        let weak = cx.entity().downgrade();
        let project_handle = self.project_picker_handle("boss-memory-project", cx);
        let project_menu = project_dropdown_menu(
            MenuChip::new("boss-memory-project")
                .icon("icons/folder.svg", theme.text_tertiary)
                .label(selected_label)
                .outlined()
                .height(px(24.0))
                .selected(project_handle.is_open())
                .max_w(px(200.0))
                .flex_none(),
            &project_handle,
            MenuAlign::BelowLeft,
            ProjectPickerVariant::ListFilter,
            move |_| {
                let mut items = Vec::with_capacity(options.len() + 1);
                items.push(
                    MenuItem::new(tr!("boss.memory_all_projects"), {
                        let weak = weak.clone();
                        move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.boss_ui.memory_project.remove(&key);
                                this.reset_boss_memory_view(cx);
                            });
                        }
                    })
                    .selected(filter == MemoryProjectFilter::All),
                );
                items.extend(options.iter().map(|(option, name)| {
                    let option = option.clone();
                    let picked = option == filter;
                    let weak = weak.clone();
                    MenuItem::new(name.clone(), move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.boss_ui.memory_project.insert(key, option.clone());
                            this.reset_boss_memory_view(cx);
                        });
                    })
                    .selected(picked)
                }));
                items
            },
        );
        let toolbar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.separator)
            .child(
                TextField::new("boss-memory-search", self.boss_memory_search.clone())
                    .icon("icons/search.svg", 13.0)
                    .flex_1()
                    .min_w_0(),
            )
            .child(project_menu);

        let mut notices = div().flex_none().flex().flex_col();
        if let Some(notice) = feed.and_then(|feed| feed.filter_notice.clone()) {
            notices = notices.child(
                div()
                    .px(px(16.0))
                    .py(px(4.0))
                    .text_size(sp(12.0))
                    .text_color(theme.text_tertiary)
                    .child(notice),
            );
        }
        if feed.is_some_and(|feed| !feed.pending_refresh.is_empty()) {
            notices = notices.child(
                div()
                    .mx(px(16.0))
                    .my(px(4.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(sp(12.0))
                            .text_color(theme.text_secondary)
                            .child(tr!("boss.memory_new_available")),
                    )
                    .child(
                        boss_button("boss-memory-refresh", tr!("boss.memory_refresh"), &theme)
                            .child(icon("icons/rotate-cw.svg", 12.0, theme.text_secondary))
                            .child(tr!("boss.memory_refresh"))
                            .on_activation(cx, move |this, _, cx| {
                                this.apply_pending_memory_feed(key, cx);
                            }),
                    ),
            );
        }
        if let Some(error) = feed.and_then(|feed| {
            (!feed.records.is_empty())
                .then(|| feed.error.clone())
                .flatten()
        }) {
            notices = notices.child(
                div()
                    .mx(px(16.0))
                    .mb(px(4.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(sp(12.0))
                            .text_color(theme.text_secondary)
                            .child(format!("{}{}", tr!("boss.memory_stale_results"), error)),
                    )
                    .child(
                        boss_button("boss-memory-retry-inline", tr!("boss.retry"), &theme)
                            .child(tr!("boss.retry"))
                            .on_activation(cx, move |this, _, cx| {
                                if let Some(feed) = this.boss_ui.memory_feed.get_mut(&key) {
                                    feed.loading = false;
                                }
                                this.ensure_boss_memory_feed(key, cx);
                            }),
                    ),
            );
        }

        let header = div()
            .flex_none()
            .flex()
            .items_baseline()
            .px(px(16.0))
            .pt(px(10.0))
            .pb(px(4.0))
            .child(
                div()
                    .flex_1()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(tr!("boss.memory_recent")),
            )
            .child(
                div()
                    .text_size(sp(11.0))
                    .text_color(theme.text_tertiary)
                    .child(tr!("boss.memory_newest_first")),
            );

        let query = self.boss_ui.memory_query.trim().to_lowercase();
        let body: AnyElement = match feed {
            _ if feed.is_none_or(|feed| !feed.loaded && feed.error.is_none()) => {
                let mut loading = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(tr!("boss.memory_loading")),
                    );
                // Placeholder rows keep the layout stable while the first
                // page is in flight.
                for index in 0..3 {
                    loading = loading.child(
                        div()
                            .w(px(280.0 + (index as f32) * 40.0))
                            .max_w(px(420.0))
                            .h(px(14.0))
                            .rounded(px(4.0))
                            .bg(theme.inset),
                    );
                }
                loading.into_any_element()
            }
            Some(feed) if !feed.records.is_empty() => {
                if self.boss_ui.rows.is_empty() {
                    // Loaded but filtered empty — the state table's
                    // project/search misses.
                    let mut empty = div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .px(px(40.0));
                    if feed.loading && !query.is_empty() {
                        empty = empty.child(
                            div()
                                .text_size(sp(12.5))
                                .text_color(theme.text_secondary)
                                .child(tr!("boss.memory_searching")),
                        );
                    } else if !query.is_empty() {
                        empty = empty
                            .child(
                                div()
                                    .text_size(sp(13.0))
                                    .text_color(theme.text_secondary)
                                    .text_center()
                                    .child(tr!("boss.memory_no_match")),
                            )
                            .child(
                                boss_button(
                                    "boss-memory-clear-search",
                                    tr!("boss.memory_clear_search"),
                                    &theme,
                                )
                                .child(tr!("boss.memory_clear_search"))
                                .on_activation(
                                    cx,
                                    move |this, _, cx| {
                                        this.boss_memory_search.update(cx, |input, cx| {
                                            input.set_content(String::new(), cx);
                                        });
                                    },
                                ),
                            );
                    } else {
                        empty = empty
                            .child(
                                div()
                                    .text_size(sp(13.0))
                                    .text_color(theme.text_secondary)
                                    .text_center()
                                    .child(tr!("boss.memory_no_project_records")),
                            )
                            .child(
                                boss_button(
                                    "boss-memory-all-projects",
                                    tr!("boss.memory_all_projects"),
                                    &theme,
                                )
                                .child(tr!("boss.memory_all_projects"))
                                .on_activation(
                                    cx,
                                    move |this, _, cx| {
                                        this.boss_ui.memory_project.remove(&key);
                                        this.reset_boss_memory_view(cx);
                                    },
                                ),
                            );
                    }
                    empty.into_any_element()
                } else {
                    self.boss_item_list(cx).into_any_element()
                }
            }
            Some(feed) if feed.error.is_some() => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .px(px(40.0))
                .child(
                    div()
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .text_center()
                        .child(feed.error.clone().unwrap_or_default()),
                )
                .child(
                    boss_button("boss-memory-retry", tr!("boss.retry"), &theme)
                        .child(tr!("boss.retry"))
                        .on_activation(cx, move |this, _, cx| {
                            if let Some(feed) = this.boss_ui.memory_feed.get_mut(&key) {
                                feed.loading = false;
                            }
                            this.ensure_boss_memory_feed(key, cx);
                        }),
                )
                .into_any_element(),
            Some(_) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .px(px(40.0))
                .child(
                    div()
                        .text_size(sp(13.0))
                        .text_color(theme.text)
                        .child(tr!("boss.memory_empty")),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .text_center()
                        .child(tr!("boss.memory_empty_hint")),
                )
                .child(
                    boss_button("boss-memory-remember", tr!("boss.ask_remember"), &theme)
                        .child(tr!("boss.ask_remember"))
                        .on_activation(cx, move |this, _, cx| this.chat_with_boss(key, cx)),
                )
                .into_any_element(),
            None => div().flex_1().into_any_element(),
        };
        // The records the list actually renders right now — the pending
        // count's filter warning is measured against them.
        let visible_keys: HashSet<memory_annotations::MemoryAnnotationKey> = self
            .boss_ui
            .rows
            .iter()
            .filter_map(|item| match item {
                BossItem::MemoryRecord(index) => self
                    .boss_ui
                    .memory_feed
                    .get(&key)
                    .and_then(|feed| feed.records.get(*index)),
                _ => None,
            })
            .map(|record| memory_annotations::MemoryAnnotationKey {
                daemon: key,
                bucket: record.bucket_id.clone(),
                reference: record.id.clone(),
            })
            .collect();
        let supplement = self.render_memory_feedback_supplement(
            window,
            move |key| visible_keys.contains(key),
            cx,
        );
        let offer = self.render_memory_annotation_offer(cx);
        let editor = self.render_memory_annotation_editor(cx);
        let tooltip = self.render_memory_annotation_tooltip(cx);
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(header)
            .child(notices)
            .child(body)
            .when_some(supplement, |element, supplement| element.child(supplement))
            .children([offer, editor, tooltip].into_iter().flatten())
            .into_any_element()
    }

    // ── Employees ────────────────────────────────────────────────────────

    /// Active and History over the whole roster — running and queued work
    /// together on one side, finished and retired records on the other. A
    /// Capacity menu sits beside the switch for the queue's model limits.
    fn render_boss_employees_section(
        &mut self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let view = self
            .boss_ui
            .employees_view
            .get(&key)
            .copied()
            .unwrap_or_default();
        let filter = self.boss_segmented(
            "boss-employees-view",
            vec![
                (BossEmployeesView::Active, tr!("boss.employees_active")),
                (BossEmployeesView::History, tr!("boss.employees_history")),
            ],
            view,
            cx,
            move |this, picked, _, cx| {
                this.boss_ui.employees_view.insert(key, picked);
                this.sync_boss_page_rows();
                if picked == BossEmployeesView::History {
                    this.ensure_boss_history_search(key, cx);
                }
                cx.notify();
            },
        );
        let searching = view == BossEmployeesView::History && self.boss_history_search_active(key);
        let body: AnyElement = if searching {
            self.render_boss_history_body(key, &theme, cx)
        } else if self.boss_ui.rows.is_empty() {
            let (title, hint) = match view {
                BossEmployeesView::Active => (
                    tr!("boss.employees_empty_active"),
                    tr!("boss.employees_empty_active_hint"),
                ),
                BossEmployeesView::History => (
                    tr!("boss.employees_empty_history"),
                    tr!("boss.employees_empty_history_hint"),
                ),
            };
            boss_empty_state(&theme, "icons/folder-clock.svg", title, hint).into_any_element()
        } else {
            self.boss_item_list(cx).into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(filter)
                    .child(div().flex_1())
                    .child(self.render_boss_capacity_menu(key, None, cx)),
            )
            .when(view == BossEmployeesView::History, |page| {
                page.child(self.render_boss_history_toolbar(key, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(CONTENT_MAX_WIDTH + 48.0))
                    .mx_auto()
                    .px(px(16.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .into_any_element()
    }
    /// The read-only Capacity menu — model limits and host resources with
    /// live usage and queued waiters, no editing.
    pub(in crate::app) fn render_boss_capacity_menu(
        &self,
        key: DaemonKey,
        live: Option<&waku_client::resources::ResourcePolicy>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let handle = self.menu_handle("boss-capacity", cx);
        let mut lines = Vec::new();
        let mut host_policy = live;
        if let Some(state) = self.boss_ui.states.get(&key) {
            use waku_protocol::boss::EmployeeLifecycle;
            for limit in &state.resource_policy.model_limits {
                let name =
                    self.model_display_name_on(key, limit.provider, Some(limit.model.as_str()));
                let mut live = 0usize;
                let mut queued = 0usize;
                for employee in &state.employees {
                    let Some(ticket) = &employee.ticket else {
                        continue;
                    };
                    if ticket.provider != limit.provider || ticket.model != limit.model {
                        continue;
                    }
                    match employee.lifecycle() {
                        EmployeeLifecycle::Queued => queued += 1,
                        EmployeeLifecycle::Dispatching
                        | EmployeeLifecycle::Working
                        | EmployeeLifecycle::Finishing => live += 1,
                        EmployeeLifecycle::Expired => {}
                    }
                }
                lines.push(if limit.live_limit == 0 && limit.hard_cap == 0 {
                    tr!("boss.capacity_paused", model = name)
                } else if queued > 0 {
                    tr!(
                        "boss.capacity_line_queued",
                        model = name,
                        used = live,
                        limit = limit.live_limit,
                        queued = queued
                    )
                } else {
                    tr!(
                        "boss.capacity_line",
                        model = name,
                        used = live,
                        limit = limit.live_limit
                    )
                });
            }
            host_policy = host_policy.or(state.resource_policy.host.as_ref());
        }
        let host_line = host_policy.map(|host| {
            tr!(
                "boss.capacity_host_line",
                devices = host.resident_devices,
                builds = host.native_builds,
                desktop = host.desktop_input
            )
        });
        dropdown_menu(
            MenuChip::new("boss-capacity-trigger")
                .icon("icons/gauge.svg", theme.text_tertiary)
                .label(if live.is_some() {
                    tr!("resources.limits")
                } else {
                    tr!("boss.capacity")
                })
                .outlined()
                .background(theme.raised)
                .height(px(24.0))
                .selected(handle.is_open()),
            "boss-capacity-menu",
            &handle,
            MenuAlign::BelowRight,
            move |_| {
                let mut items = vec![MenuItem::Header(tr!("boss.capacity_models").into())];
                if lines.is_empty() {
                    items.push(MenuItem::new(tr!("boss.capacity_none"), |_, _| {}).disabled(true));
                }
                for line in &lines {
                    items.push(MenuItem::new(line.clone(), |_, _| {}).disabled(true));
                }
                if let Some(host_line) = host_line.as_ref() {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::Header(tr!("boss.capacity_host").into()));
                    items.push(MenuItem::new(host_line.clone(), |_, _| {}).disabled(true));
                }
                items
            },
        )
    }

    /// A fixed-height Employees row with aligned identity, job, project,
    /// last update, and icon-only status columns.
    fn render_boss_employee_page_row(
        &self,
        id: Uuid,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.boss_employee_row_data(id, key, cx)
            .map(|row| boss_employee_row_element(&row, &cx.entity().downgrade(), cx))
            .unwrap_or_else(|| div().into_any_element())
    }

    /// The Employees-tab row's prepared paint data — roster record joined
    /// with the cached session, identity, and job lookups.
    fn boss_employee_row_data(
        &self,
        id: Uuid,
        key: DaemonKey,
        cx: &App,
    ) -> Option<BossEmployeeRow> {
        let theme = Theme::current(cx);
        let identity = self.boss_ui.identities.get(&id)?.clone();
        let state = self.boss_ui.states.get(&key);
        let employee = state.and_then(|state| {
            state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|employee| employee.session_id == id)
        });
        let session = self.state.sessions.iter().find(|session| session.id == id);
        let detail = self
            .boss_ui
            .job_titles
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let project = session
            .and_then(|session| {
                self.state
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id)
            })
            .map(|project| project.display_name())
            .or_else(|| {
                employee
                    .and_then(|employee| employee.ticket.as_ref())
                    .map(|ticket| ticket.project.trim().to_owned())
                    .filter(|project| !project.is_empty())
            });
        let project = project.filter(|project| !project.is_empty());
        let (status, status_marker) = employee
            .map(|employee| self.boss_employee_status_label(employee, session, &theme))
            .unwrap_or_else(|| {
                (
                    (tr!("boss.goals_status_unavailable"), theme.text_tertiary),
                    ("icons/hourglass.svg", false),
                )
            });
        let stamp = session.map(|session| session.updated_at).or_else(|| {
            employee.and_then(|employee| {
                [employee.created_at, employee.queued_at, employee.expired_at]
                    .into_iter()
                    .flatten()
                    .max()
            })
        });
        let job_icon = self
            .boss_ui
            .employee_icons
            .get(&id)
            .copied()
            .flatten()
            .map(crate::custom_commands::icon_path)
            .unwrap_or_else(|| job_title_icon(&detail));
        Some(BossEmployeeRow {
            slot: "page".to_owned(),
            session_id: id,
            avatar: self.prepare_boss_employee_avatar(&identity, BOSS_EMPLOYEE_AVATAR, cx),
            name: identity.name.clone(),
            detail,
            job_icon,
            project,
            stamp,
            now: unix_time(),
            status: Some(status),
            status_marker: Some(status_marker),
            attention: self.boss_ui.attention.contains(&id),
            focus: None,
            navigable: true,
            nested: false,
            aria: None,
        })
    }

    /// The Employees row's status tooltip and icon — lifecycle first, then the
    /// live session's verdict. Finished, failed, cancelled, and expired
    /// stay distinct: expiry describes the roster record, not the outcome.
    fn boss_employee_status_label(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        session: Option<&AgentSession>,
        theme: &Theme,
    ) -> ((String, Hsla), (&'static str, bool)) {
        use waku_protocol::boss::EmployeeLifecycle;
        if employee.workspace_transition && !employee.expired() {
            return (
                (tr!("boss.status_switching_workspace"), theme.text_secondary),
                ("icons/loader-circle.svg", true),
            );
        }
        match employee.lifecycle() {
            EmployeeLifecycle::Queued => (
                (tr!("boss.goals_status_queued"), theme.text_secondary),
                ("icons/hourglass.svg", false),
            ),
            EmployeeLifecycle::Dispatching => (
                (tr!("boss.goals_status_starting"), theme.text_secondary),
                ("icons/loader-circle.svg", true),
            ),
            EmployeeLifecycle::Finishing => (
                (tr!("boss.goals_status_finishing"), theme.text_secondary),
                ("icons/loader-circle.svg", true),
            ),
            EmployeeLifecycle::Working => {
                if employee.blocker.is_some() {
                    (
                        (tr!("boss.goals_status_blocked"), theme.warning),
                        ("icons/alert.svg", false),
                    )
                } else {
                    match session.map(|session| session.status) {
                        Some(SessionStatus::Working | SessionStatus::Connecting) => (
                            (
                                tr!("sidebar.status_working"),
                                status_color(theme, SessionStatus::Working),
                            ),
                            ("icons/loader-circle.svg", true),
                        ),
                        Some(SessionStatus::Waiting) => (
                            (
                                tr!("sidebar.status_waiting"),
                                status_color(theme, SessionStatus::Waiting),
                            ),
                            ("icons/alert.svg", false),
                        ),
                        Some(SessionStatus::Background) => (
                            (
                                tr!("sidebar.status_background"),
                                status_color(theme, SessionStatus::Background),
                            ),
                            ("icons/hourglass.svg", false),
                        ),
                        Some(SessionStatus::Failed) => (
                            (tr!("sidebar.status_failed"), theme.danger),
                            ("icons/x-bold.svg", false),
                        ),
                        Some(SessionStatus::Idle) => (
                            (tr!("boss.status_idle"), theme.text_tertiary),
                            ("icons/pause.svg", false),
                        ),
                        None => (
                            (tr!("boss.goals_status_starting"), theme.text_secondary),
                            ("icons/loader-circle.svg", true),
                        ),
                    }
                }
            }
            EmployeeLifecycle::Expired => {
                if employee.cancelled {
                    (
                        (tr!("boss.status_cancelled"), theme.text_tertiary),
                        ("icons/ban.svg", false),
                    )
                } else if session.is_some_and(|session| session.status == SessionStatus::Failed) {
                    (
                        (tr!("sidebar.status_failed"), theme.danger),
                        ("icons/x-bold.svg", false),
                    )
                } else if employee.blocker.is_some() {
                    (
                        (tr!("boss.goals_status_blocked"), theme.warning),
                        ("icons/alert.svg", false),
                    )
                } else if session.is_none() {
                    (
                        (tr!("boss.status_expired"), theme.text_tertiary),
                        ("icons/hourglass.svg", false),
                    )
                } else {
                    (
                        (tr!("boss.employee_finished"), theme.text_tertiary),
                        ("icons/check.svg", false),
                    )
                }
            }
        }
    }

    /// The roster record used by the employee header's plan controls —
    /// live-roster employees and retired entries their transcripts still
    /// resolve to, paired with the daemon that owns the record.
    pub(super) fn boss_employee_record(
        &self,
        session_id: Uuid,
    ) -> Option<(DaemonKey, &waku_protocol::boss::BossEmployee)> {
        self.boss_ui.states.iter().find_map(|(key, state)| {
            state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|employee| employee.session_id == session_id)
                .map(|employee| (*key, employee))
        })
    }

    /// The required plan's chip state for an employee — `None` when the
    /// record binds no plan; the Open target resolves only while the
    /// plan's own session still exists.
    pub(in crate::app) fn employee_plan_recovery(
        &self,
        key: DaemonKey,
        employee: &waku_protocol::boss::BossEmployee,
    ) -> Option<BossEmployeePlanRecovery> {
        let binding = employee.plan_binding.as_ref()?;
        let retry = employee
            .plan_readiness
            .as_ref()
            .is_some_and(|r| r.phase == waku_protocol::boss::PlanReadinessPhase::Blocked);
        let open = self.boss_ui.states.get(&key).and_then(|state| {
            state
                .planning
                .iter()
                .find(|plan| plan.id == binding.plan_id)
                .map(|plan| plan.session_id)
        });
        Some(BossEmployeePlanRecovery { open, retry })
    }

    #[track_caller]
    pub(super) fn employee_plan_recovery_controls(
        &self,
        key: DaemonKey,
        employee: &waku_protocol::boss::BossEmployee,
        slot: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.employee_plan_recovery(key, employee)
            .filter(|recovery| recovery.retry)
            .map(|mut recovery| {
                // The plan title in Assignment owns navigation from the header.
                recovery.open = None;
                boss_employee_plan_chips(
                    &cx.entity().downgrade(),
                    key,
                    employee.session_id,
                    &recovery,
                    slot,
                    theme,
                )
            })
    }

    /// The ellipsis popover an employee's top bar carries after its job
    /// title — the linked plan, custom persona, and granted access.
    /// Hide the trigger when there are no details to show.
    pub(super) fn employee_assignment_popover(
        &self,
        session_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)?;
        if !self.session_is_employee(session) {
            return None;
        }
        let (state, employee) = self.boss_ui.states.values().find_map(|state| {
            state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|employee| employee.session_id == session_id)
                .map(|employee| (state, employee))
        })?;
        let rows = Rc::new(self.employee_assignment_rows(state, employee));
        let plan_id = employee
            .plan_binding
            .as_ref()
            .map(|binding| binding.plan_id)
            .or(employee.plan_id);
        let plan = state
            .planning
            .iter()
            .find(|plan| Some(plan.id) == plan_id)
            .map(|plan| (plan.session_id, plan.idea.clone()));
        if plan.is_none() && rows.is_empty() {
            return None;
        }
        let plan_focus = self.transcript_control_focus("employee-assignment-plan", cx);
        let waku = cx.entity().downgrade();
        let handle = self.menu_handle(format!("employee-assignment-{session_id}"), cx);
        let trigger = div()
            .id(SharedString::from(format!(
                "employee-assignment-trigger-{session_id}"
            )))
            .size(px(22.0))
            .rounded(px(7.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|style| style.bg(theme.overlay))
            .when(handle.is_open(), |style| style.bg(theme.overlay_strong))
            .tooltip(Tooltip::text(tr!("boss.assignment")))
            .child(icon(
                "icons/ellipsis-vertical.svg",
                14.0,
                theme.text_tertiary,
            ));
        Some(popover(
            trigger,
            &handle,
            MenuAlign::BelowRight,
            move |handle, _, cx| {
                let theme = Theme::current(cx);
                let mut content = div()
                    .id(SharedString::from(format!(
                        "employee-assignment-scroll-{session_id}"
                    )))
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .flex()
                    .flex_col();
                if let Some((plan_session, title)) = &plan {
                    let plan_session = *plan_session;
                    let waku = waku.clone();
                    let handle = handle.clone();
                    content = content.child(
                        div()
                            .px(px(8.0))
                            .pb(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(sp(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(icon("icons/map.svg", 13.0, theme.text_tertiary))
                                    .child(tr!("boss.assignment_plan")),
                            )
                            .child(
                                div()
                                    .id("employee-assignment-plan")
                                    .track_focus(&plan_focus)
                                    .tab_index(0)
                                    .rounded(px(4.0))
                                    .text_size(sp(12.5))
                                    .text_color(theme.accent)
                                    .underline()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.overlay))
                                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                                    .on_activation_app(move |window, cx| {
                                        handle.close(window, cx);
                                        let _ = waku.update(cx, |this, cx| {
                                            this.request_session_activation(
                                                plan_session,
                                                SessionActivationTransition::Visit,
                                                cx,
                                            );
                                        });
                                    })
                                    .child(title.clone()),
                            ),
                    );
                }
                for (icon_path, label, value) in rows.iter() {
                    content = content.child(
                        div()
                            .w_full()
                            .px(px(8.0))
                            .pb(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(sp(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(icon(*icon_path, 13.0, theme.text_tertiary))
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .text_color(theme.text_secondary)
                                    .child(value.clone()),
                            ),
                    );
                }
                div()
                    .id(SharedString::from(format!(
                        "employee-assignment-card-{session_id}"
                    )))
                    .track_focus(handle.focus_handle())
                    .w(px(300.0))
                    .rounded(px(15.0))
                    .border(hairline())
                    .border_color(theme.border_subtle)
                    .overflow_hidden()
                    .bg(theme.raised)
                    .shadow_lg()
                    .child(content)
                    .into_any_element()
            },
        ))
    }

    /// Supplemental assignment context, excluding defaults and transcript status.
    fn employee_assignment_rows(
        &self,
        state: &BossState,
        employee: &waku_protocol::boss::BossEmployee,
    ) -> Vec<(&'static str, String, String)> {
        let persona = state
            .personas
            .iter()
            .find(|persona| persona.id == employee.persona_id)
            .filter(|persona| {
                Some(persona.id) != state.employee_persona_id && persona.id != state.persona_id
            });
        let permissions = &employee.permissions;
        let mut access = Vec::new();
        if !permissions.bucket_ids.is_empty() {
            access.push(format!(
                "{}: {}",
                tr!("boss.detail_buckets"),
                permissions.bucket_ids.join(", ")
            ));
        }
        if !permissions.integration_ids.is_empty() {
            access.push(format!(
                "{}: {}",
                tr!("boss.detail_integrations"),
                permissions.integration_ids.join(", ")
            ));
        }
        if permissions.summon_employees {
            access.push(tr!("boss.delegate"));
        }
        if permissions.computer_use {
            access.push(tr!("boss.computer"));
        }
        if employee.boss_authority {
            access.push(tr!("boss.authority"));
        }
        let mut rows = Vec::new();
        if let Some(persona) = persona {
            rows.push((
                "icons/user-round.svg",
                tr!("boss.assignment_persona"),
                persona.name.clone(),
            ));
        }
        if !access.is_empty() {
            rows.push((
                "icons/key-round.svg",
                tr!("boss.assignment_access"),
                access.join("\n"),
            ));
        }
        rows
    }

    // ── Personas ─────────────────────────────────────────────────────────

    /// Personas read first: the boss's own persona sits above the reusable
    /// roles in the list column, and the detail pane shows readable
    /// instructions plus quiet grant metadata. Editing is a deliberate
    /// mode behind the detail's Edit action and the list's New persona.
    fn render_boss_personas_section(
        &mut self,
        key: DaemonKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        if self.boss_ui.persona_search.is_none() {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .tab_index(0)
                    .accessibility_label(tr!("boss.persona_search"))
            });
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Edited) {
                    this.boss_ui.persona_query = input.read(cx).content().to_owned();
                    cx.notify();
                }
            })
            .detach();
            self.boss_ui.persona_search = Some(input);
        }
        let search = self.boss_ui.persona_search.clone();
        let Some(state) = self.boss_ui.states.get(&key).cloned() else {
            return boss_empty_state(
                &theme,
                "icons/user-round.svg",
                tr!("boss.personas_empty"),
                tr!("boss.personas_empty_hint"),
            )
            .into_any_element();
        };
        let query = self.boss_ui.persona_query.trim().to_lowercase();
        let boss_persona = state
            .personas
            .iter()
            .find(|persona| persona.id == state.persona_id)
            .filter(|persona| query.is_empty() || persona.name.to_lowercase().contains(&query))
            .cloned();
        // The detail pane never sits empty while roles exist: the stored
        // selection wins when visible, the first visible row otherwise —
        // the Skills page's rule.
        let visible: Vec<Uuid> = self
            .boss_ui
            .rows
            .iter()
            .filter_map(|row| match row {
                BossItem::Persona(id) => Some(*id),
                _ => None,
            })
            .collect();
        let selected = self
            .boss_ui
            .personas_selected
            .get(&key)
            .copied()
            .filter(|id| visible.contains(id) || boss_persona.as_ref().is_some_and(|p| p.id == *id))
            .or_else(|| {
                visible
                    .first()
                    .copied()
                    .or_else(|| boss_persona.as_ref().map(|persona| persona.id))
            });
        if let Some(id) = selected {
            self.boss_ui.personas_selected.insert(key, id);
        }
        let mut list_column = div()
            .w(px(300.0))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .border_r_1()
            .border_color(theme.separator)
            .child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .children(search.map(|input| {
                        TextField::new("boss-persona-search", input)
                            .icon("icons/search.svg", 13.0)
                            .w_full()
                    })),
            );
        let has_boss_persona = boss_persona.is_some();
        if let Some(ref persona) = boss_persona {
            list_column = list_column
                .child(boss_section_label(&theme, tr!("boss.section_boss"), true))
                .child(self.render_boss_persona_row(key, persona, true, selected, &theme, cx));
        }
        if !visible.is_empty() || !has_boss_persona {
            list_column = list_column.child(boss_section_label(
                &theme,
                tr!("boss.section_roles"),
                has_boss_persona,
            ));
        }
        if state.employee_persona_id.is_none() {
            // The canonical Employee base is awaiting the human's pick —
            // the choice lives on each candidate's detail.
            list_column = list_column.child(
                div()
                    .flex_none()
                    .px(px(12.0))
                    .pb(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon("icons/info.svg", 11.0, theme.info))
                    .child(
                        div()
                            .text_size(sp(11.5))
                            .text_color(theme.info)
                            .child(tr!("boss.base_choice_hint")),
                    ),
            );
        }
        if self.boss_ui.rows.is_empty() {
            list_column = list_column.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .child(if query.is_empty() {
                        tr!("boss.roles_empty")
                    } else {
                        tr!("boss.roles_no_match")
                    }),
            );
        } else {
            list_column = list_column.child(self.boss_item_list(cx));
        }
        list_column = list_column.child(
            div()
                .flex_none()
                .px(px(10.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(theme.separator)
                .child(
                    boss_button("boss-new-persona", tr!("boss.new_persona"), &theme)
                        .child(icon("icons/plus.svg", 13.0, theme.text_secondary))
                        .child(tr!("boss.new_persona"))
                        .on_activation(cx, move |this, window, cx| {
                            this.edit_boss_persona(key, None, window, cx)
                        }),
                ),
        );
        let detail = if self
            .boss_ui
            .editor
            .as_ref()
            .is_some_and(|editor| editor.key == key)
        {
            self.render_boss_editor(cx)
        } else {
            match selected.and_then(|id| {
                state
                    .personas
                    .iter()
                    .find(|persona| persona.id == id)
                    .cloned()
            }) {
                Some(persona) => {
                    let is_boss = persona.id == state.persona_id;
                    self.render_boss_persona_detail(key, &persona, is_boss, &state, cx)
                }
                None => boss_detail_placeholder(
                    &theme,
                    "icons/user-round.svg",
                    tr!("boss.persona_select"),
                ),
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(list_column)
            .child(div().flex_1().min_w_0().flex().flex_col().child(detail))
            .into_any_element()
    }

    /// A persona row in the list column: icon, name, and the first line of
    /// its instructions as the short purpose.
    fn render_boss_persona_row(
        &self,
        key: DaemonKey,
        persona: &BossPersona,
        boss_role: bool,
        selected: Option<Uuid>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = persona.id;
        let selected = selected == Some(id);
        let icon_path = persona
            .icon
            .map(crate::custom_commands::icon_path)
            .unwrap_or("icons/user-round.svg");
        let purpose = persona
            .markdown
            .lines()
            .map(|line| line.trim().trim_start_matches('#').trim())
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned();
        div()
            .id(SharedString::from(format!("boss-persona-{id}")))
            .tab_index(0)
            .h(px(42.0))
            .w_full()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.overlay))
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                if this.boss_editor_dirty(cx) {
                    this.show_toast(tr!("boss.save_first"));
                } else {
                    if this
                        .boss_ui
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.key == key && editor.persona != id)
                    {
                        this.boss_ui.editor = None;
                    }
                    this.boss_ui.personas_selected.insert(key, id);
                }
                cx.notify();
            })
            .child(icon(icon_path, 15.0, theme.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(sp(14.0))
                            .line_height(sp(17.0))
                            .text_color(theme.text)
                            .truncate()
                            .child(persona.name.clone()),
                    )
                    .when(!purpose.is_empty(), |column| {
                        column.child(
                            div()
                                .text_size(sp(12.0))
                                .line_height(sp(15.0))
                                .text_color(theme.text_tertiary)
                                .truncate()
                                .child(purpose),
                        )
                    }),
            )
            .when(boss_role, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(tr!("boss.role_boss")),
                )
            })
            .when(
                self.boss_ui
                    .states
                    .get(&key)
                    .is_some_and(|state| state.employee_persona_id == Some(persona.id)),
                |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(theme.text_tertiary)
                            .child(tr!("boss.role_base")),
                    )
                },
            )
            .when(
                self.boss_ui.states.get(&key).is_some_and(|state| {
                    state.persona_default_role(persona.id).is_some_and(|role| {
                        role != PersonaDefaultRole::Boss && role != PersonaDefaultRole::Employee
                    })
                }),
                |row| {
                    // A canonical specialist's marker — a custom persona
                    // can share its name but never carries this chip.
                    row.child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(theme.text_tertiary)
                            .child(tr!("boss.role_default")),
                    )
                },
            )
            .when(
                self.boss_ui.states.get(&key).is_some_and(|state| {
                    state.employee_persona_id.is_none()
                        && state.persona_default_role(persona.id).is_none()
                }),
                |row| {
                    // The Employee base is awaiting the human's choice —
                    // every candidate gets the same quiet marker.
                    row.child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(theme.info)
                            .child(tr!("boss.base_choice_short")),
                    )
                },
            )
            .when(
                self.boss_ui.states.get(&key).is_some_and(|state| {
                    state.persona_default_role(persona.id).is_some_and(|role| {
                        state.persona_default_notice.as_ref().is_some_and(|notice| {
                            notice
                                .updates
                                .iter()
                                .any(|update| update.role == role && !update.adopted)
                        })
                    })
                }),
                |row| {
                    // The quiet upgrade indicator — text, not color alone.
                    row.child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(theme.info)
                            .child(tr!("boss.default_update_short")),
                    )
                },
            )
            .into_any_element()
    }

    /// The read-first persona detail: identity header, grant metadata as
    /// label/value rows, a deliberate Edit action, then the rendered
    /// instructions.
    fn render_boss_persona_detail(
        &mut self,
        key: DaemonKey,
        persona: &BossPersona,
        boss_role: bool,
        state: &BossState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let icon_path = persona
            .icon
            .map(crate::custom_commands::icon_path)
            .unwrap_or("icons/user-round.svg");
        let permissions = &persona.permissions;
        let bucket_line = if permissions.bucket_ids.is_empty() {
            tr!("boss.detail_none")
        } else {
            permissions.bucket_ids.join(", ")
        };
        let pinned_line = if persona.pinned_files.is_empty() {
            tr!("boss.detail_none")
        } else {
            persona.pinned_files.join(", ")
        };
        let integration_line = if permissions.integration_ids.is_empty() {
            tr!("boss.detail_none")
        } else {
            permissions.integration_ids.join(", ")
        };
        let yes_no = |yes: bool| {
            if yes {
                tr!("boss.detail_yes")
            } else {
                tr!("boss.detail_no")
            }
        };
        let mut rows: Vec<(String, AnyElement)> = vec![
            (
                tr!("boss.detail_buckets"),
                boss_plain_value(&theme, bucket_line),
            ),
            (
                tr!("boss.detail_pinned"),
                boss_plain_value(&theme, pinned_line),
            ),
            (
                tr!("boss.detail_integrations"),
                boss_plain_value(&theme, integration_line),
            ),
            (
                tr!("boss.detail_summon"),
                boss_plain_value(&theme, yes_no(permissions.summon_employees)),
            ),
            (
                tr!("boss.detail_computer"),
                boss_plain_value(&theme, yes_no(permissions.computer_use)),
            ),
        ];
        if persona.id != state.persona_id {
            rows.push((
                tr!("boss.persona_default_purpose_label"),
                boss_plain_value(
                    &theme,
                    match persona.default_purpose {
                        Some(waku_protocol::boss::EmployeePurpose::Building) => {
                            tr!("boss.purpose_building")
                        }
                        Some(waku_protocol::boss::EmployeePurpose::Helping) => {
                            tr!("boss.purpose_helping")
                        }
                        None => tr!("boss.detail_none"),
                    },
                ),
            ));
        }
        let count = rows.len();
        let mut info = div().mt(px(14.0)).flex().flex_col();
        for (index, (label, value)) in rows.into_iter().enumerate() {
            info = info.child(boss_info_row(&theme, label, value, index + 1 == count));
        }
        let palette = MarkdownPalette::from_theme(&theme);
        let layers = state.persona_instruction_layers(persona.id);
        let document: Option<AnyElement> = (!layers.is_empty()).then(|| {
            let mut cache = self.boss_ui.persona_markdown.borrow_mut();
            if !matches!(cache.as_ref(), Some((cached, _)) if *cached == persona.id) {
                *cache = Some((persona.id, MarkdownView::document()));
            }
            let (_, view) = cache.as_mut().expect("entry ensured above");
            view.set_text(&persona_layers_document(&layers), false);
            let ctx = MarkdownCtx::new(
                format!("persona-md-{}", persona.id),
                &palette,
                MarkdownMetrics::document(self.state.ui_font_size, self.state.code_font_size),
                self.boss_ui.persona_selection.clone(),
            )
            .with_families(crate::fonts::current(cx))
            .with_math_enabled(self.state.render_math)
            .with_guided_reading(self.guided_reading())
            .with_link_items(self.markdown_link_menu_items.clone())
            .with_link_handler(self.markdown_link_handler.clone())
            .with_standalone_context_menu(self.menu_handle("persona-detail-math", cx));
            div()
                .mt(px(16.0))
                .pt(px(14.0))
                .border_t_1()
                .border_color(theme.separator)
                .child(
                    div()
                        .text_size(sp(12.5))
                        .text_color(theme.text_ghost)
                        .child(tr!("boss.instructions")),
                )
                .child(
                    div()
                        .mt(px(10.0))
                        .text_color(theme.text)
                        .children(md::render::markdown(view, &ctx)),
                )
                .into_any_element()
        });
        let selection_input = {
            let selection = self.boss_ui.persona_selection.clone();
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal).id,
                move |_, region, window, _| {
                    md::render::install_selection_input(region, window, &selection, None)
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let persona_for_edit = persona.clone();
        let default_role = state.persona_default_role(persona.id);
        let default_card = default_role
            .map(|role| self.render_persona_default_card(key, persona, role, state, cx));
        // While the canonical Employee base is unassigned, every saved
        // non-Boss role is a candidate and offers the human's pick —
        // the marker write keeps the record's content and grants intact.
        let base_choice_card = (state.employee_persona_id.is_none() && default_role.is_none())
            .then(|| self.render_employee_base_choice_card(key, persona, cx));
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                div()
                    .id("boss-persona-detail-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.boss_ui.persona_scroll)
                    .px(px(24.0))
                    .pt(px(18.0))
                    .pb(px(20.0))
                    .child(md::render::frame_reset(
                        self.boss_ui.persona_selection.clone(),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(38.0))
                                    .h(px(38.0))
                                    .flex_none()
                                    .rounded(px(11.0))
                                    .bg(theme.overlay)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(icon_path, 18.0, theme.text_secondary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(sp(15.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(persona.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .mt(px(2.0))
                                            .text_size(sp(12.5))
                                            .text_color(theme.text_tertiary)
                                            .child(if boss_role {
                                                tr!("boss.role_boss")
                                            } else if state.employee_persona_id == Some(persona.id)
                                            {
                                                tr!("boss.role_employee_base")
                                            } else if default_role.is_some() {
                                                tr!("boss.role_employee_shipped")
                                            } else {
                                                tr!("boss.role_employee_custom")
                                            }),
                                    ),
                            )
                            .when(default_role.is_none() && !boss_role, |header| {
                                let persona_id = persona.id;
                                let confirming = self.boss_ui.persona_delete_confirmation
                                    == Some((key, persona_id));
                                let label = if confirming {
                                    tr!("boss.persona_delete_confirm")
                                } else {
                                    tr!("boss.persona_delete")
                                };
                                header
                                    .child(
                                        boss_button("boss-delete-persona", label.clone(), &theme)
                                            .child(icon(
                                                "icons/trash.svg",
                                                13.0,
                                                theme.text_secondary,
                                            ))
                                            .child(label)
                                            .on_activation(cx, move |this, _, cx| {
                                                if confirming {
                                                    this.boss_ui.persona_delete_confirmation = None;
                                                    this.boss_request(
                                                        key,
                                                        BossOperation::DeletePersona { persona_id },
                                                        BossReply::Saved,
                                                        cx,
                                                    );
                                                } else {
                                                    this.boss_ui.persona_delete_confirmation =
                                                        Some((key, persona_id));
                                                    cx.notify();
                                                }
                                            }),
                                    )
                                    .when(confirming, |header| {
                                        header.child(
                                            boss_button(
                                                "boss-delete-persona-cancel",
                                                tr!("common.cancel"),
                                                &theme,
                                            )
                                            .child(tr!("common.cancel"))
                                            .on_activation(cx, |this, _, cx| {
                                                this.boss_ui.persona_delete_confirmation = None;
                                                cx.notify();
                                            }),
                                        )
                                    })
                            })
                            .child(
                                boss_button("boss-edit-persona", tr!("boss.edit"), &theme)
                                    .child(icon("icons/pencil.svg", 13.0, theme.text_secondary))
                                    .child(tr!("boss.edit"))
                                    .on_activation(cx, move |this, window, cx| {
                                        this.edit_boss_persona(
                                            key,
                                            Some(persona_for_edit.clone()),
                                            window,
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    .child(info)
                    .children(default_card)
                    .children(base_choice_card)
                    .children(document),
            )
            .child(scrollbar::vertical(
                &self.boss_ui.persona_scroll,
                &self.boss_ui.persona_scrollbar,
            ))
            .child(selection_input)
            .into_any_element()
    }

    /// The pending Employee-base decision on a candidate's detail — the
    /// reconciler could not tell which saved persona is the canonical
    /// base, so the choice waits on the human. Picking a card records the
    /// marker; the role's instructions, permissions, icon, and pinned
    /// documents stay exactly as saved.
    fn render_employee_base_choice_card(
        &mut self,
        key: DaemonKey,
        persona: &BossPersona,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let persona_id = persona.id;
        div()
            .mt(px(14.0))
            .w_full()
            .rounded(px(10.0))
            .border(hairline())
            .border_color(theme.border)
            .px(px(12.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon("icons/info.svg", 11.0, theme.info))
                    .child(
                        div()
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(tr!("boss.base_choice_title")),
                    ),
            )
            .child(
                div()
                    .text_size(sp(12.0))
                    .text_color(theme.text_secondary)
                    .child(tr!("boss.base_choice_body")),
            )
            .child(
                div().flex().gap(px(8.0)).child(
                    boss_button("boss-base-choice", tr!("boss.base_choice_action"), &theme)
                        .child(icon("icons/check.svg", 12.0, theme.text_secondary))
                        .child(tr!("boss.base_choice_action"))
                        .on_activation(cx, move |this, _, cx| {
                            this.boss_request(
                                key,
                                BossOperation::PersonaDefault {
                                    action: PersonaDefaultAction::ChooseEmployeeBase { persona_id },
                                },
                                BossReply::BaseChoice,
                                cx,
                            );
                        }),
                ),
            )
            .into_any_element()
    }

    /// The shipped-default card on a canonical persona's detail: status
    /// and revision labels, the quiet update indicator, and the inspect /
    /// compare / reset / undo / review controls. Reset runs behind a
    /// preview that names the instruction-only scope and the complete
    /// replacement; proposals and stale baselines surface their state
    /// instead of overwriting intervening edits.
    fn render_persona_default_card(
        &mut self,
        key: DaemonKey,
        persona: &BossPersona,
        role: PersonaDefaultRole,
        state: &BossState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let shipped = shipped_persona_default(role);
        let defaults = state.persona_defaults.get(role);
        let persona_id = persona.id;
        let pane = self
            .boss_ui
            .persona_default_pane
            .get(&persona_id)
            .copied()
            .unwrap_or_default();
        let using_latest = persona.markdown == shipped.markdown;
        let untouched = shipped_persona_revision(role, &persona.markdown);
        let update_pending = state.persona_default_notice.as_ref().is_some_and(|notice| {
            notice
                .updates
                .iter()
                .any(|update| update.role == role && !update.adopted)
        });
        let undo = defaults.undo.clone();
        let undo_applies = undo
            .as_ref()
            .is_some_and(|undo| undo.applied_markdown == persona.markdown);
        let proposal = defaults.proposal.clone();
        let proposal_stale = proposal
            .as_ref()
            .is_some_and(|proposal| proposal.baseline_markdown != persona.markdown);
        let status = if using_latest {
            tr!("boss.default_latest", revision = shipped.revision)
        } else if let Some(revision) = untouched {
            tr!("boss.default_untouched", revision = revision)
        } else if let Some(revision) = defaults.starting_revision {
            tr!("boss.default_customized", revision = revision)
        } else {
            tr!("boss.default_unknown")
        };
        let reviewed_latest = !using_latest && defaults.reviewed_revision == Some(shipped.revision);
        let diff_text = (pane.compare || pane.reset_preview).then(|| {
            let fingerprint = {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                persona.markdown.hash(&mut hasher);
                shipped.revision.hash(&mut hasher);
                hasher.finish()
            };
            let mut cache = self.boss_ui.persona_diff.borrow_mut();
            let stale = !matches!(
                cache.as_ref(),
                Some((id, seen, _)) if *id == persona_id && *seen == fingerprint
            );
            if stale {
                *cache = Some((
                    persona_id,
                    fingerprint,
                    instruction_diff(&persona.markdown, shipped.markdown).unwrap_or_default(),
                ));
            }
            cache
                .as_ref()
                .map(|(_, _, text)| text.clone())
                .unwrap_or_default()
        });
        let diff_block = diff_text.filter(|text| !text.is_empty()).map(|text| {
            let code = crate::fonts::current(cx).code;
            let mut block = div()
                .w_full()
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border)
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col();
            for line in text.lines() {
                let color = if line.starts_with('+') {
                    theme.success
                } else if line.starts_with('-') {
                    theme.danger
                } else if line.starts_with('@') {
                    theme.text_tertiary
                } else {
                    theme.text_secondary
                };
                block = block.child(
                    div()
                        .text_size(sp(11.5))
                        .font(font(code.clone()))
                        .text_color(color)
                        .child(line.to_owned()),
                );
            }
            block
        });
        let shipped_block = (pane.shipped || pane.reset_preview).then(|| {
            let mut block = div()
                .w_full()
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border)
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(sp(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_tertiary)
                        .child(tr!(
                            "boss.default_shipped_label",
                            revision = shipped.revision
                        )),
                );
            for line in shipped.markdown.lines() {
                block = block.child(
                    div()
                        .mt(px(4.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(line.to_owned()),
                );
            }
            block
        });
        let proposal_block = proposal.map(|proposal| {
            let mut block = div()
                .w_full()
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border)
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(sp(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_tertiary)
                        .child(tr!(
                            "boss.default_proposal",
                            revision = proposal.target_revision
                        )),
                )
                .when(proposal_stale, |block| {
                    block.child(
                        div()
                            .mt(px(4.0))
                            .text_size(sp(12.0))
                            .text_color(theme.warning)
                            .child(tr!("boss.default_proposal_stale")),
                    )
                });
            for line in proposal.markdown.lines() {
                block = block.child(
                    div()
                        .mt(px(4.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(line.to_owned()),
                );
            }
            let saved = persona.markdown.clone();
            let approved = proposal.markdown.clone();
            block
                .child(
                    div()
                        .mt(px(8.0))
                        .flex()
                        .gap(px(8.0))
                        .when(!proposal_stale, |row| {
                            row.child(
                                boss_button(
                                    "boss-default-adopt",
                                    tr!("boss.default_adopt"),
                                    &theme,
                                )
                                .child(tr!("boss.default_adopt"))
                                .on_activation(
                                    cx,
                                    move |this, _, cx| {
                                        this.boss_request(
                                            key,
                                            BossOperation::PersonaDefault {
                                                action: PersonaDefaultAction::Adopt {
                                                    role,
                                                    markdown: approved.clone(),
                                                    expected_saved: Some(saved.clone()),
                                                },
                                            },
                                            BossReply::PersonaDefault,
                                            cx,
                                        );
                                    },
                                ),
                            )
                        })
                        .child(
                            boss_button(
                                "boss-default-dismiss",
                                tr!("boss.default_dismiss_proposal"),
                                &theme,
                            )
                            .child(tr!("boss.default_dismiss_proposal"))
                            .on_activation(cx, move |this, _, cx| {
                                this.boss_request(
                                    key,
                                    BossOperation::PersonaDefault {
                                        action: PersonaDefaultAction::DismissProposal { role },
                                    },
                                    BossReply::PersonaDefault,
                                    cx,
                                );
                            }),
                        ),
                )
                .into_any_element()
        });
        let mut card = div()
            .mt(px(14.0))
            .w_full()
            .rounded(px(10.0))
            .border(hairline())
            .border_color(theme.border)
            .px(px(12.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(tr!("boss.default_title")),
                    )
                    .when(update_pending, |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(icon("icons/info.svg", 11.0, theme.info))
                                .child(div().text_size(sp(11.5)).text_color(theme.info).child(
                                    tr!("boss.default_update", revision = shipped.revision),
                                )),
                        )
                    }),
            );
        if pane.reset_preview {
            card = card
                .child(
                    div()
                        .text_size(sp(12.5))
                        .text_color(theme.text)
                        .child(tr!("boss.default_reset_title", name = persona.name.clone())),
                )
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(tr!("boss.default_reset_scope")),
                )
                .when(!using_latest, |card| {
                    card.child(
                        div()
                            .text_size(sp(12.0))
                            .text_color(theme.warning)
                            .child(tr!("boss.default_reset_custom")),
                    )
                })
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(match role {
                            PersonaDefaultRole::Boss => tr!("boss.default_timing_boss"),
                            _ => tr!("boss.default_timing_employee"),
                        }),
                )
                .children(diff_block)
                .children(shipped_block)
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            boss_button(
                                "boss-default-reset-confirm",
                                tr!("boss.default_reset"),
                                &theme,
                            )
                            .child(tr!("boss.default_reset"))
                            .on_activation(cx, move |this, _, cx| {
                                this.boss_ui
                                    .persona_default_pane
                                    .entry(persona_id)
                                    .or_default()
                                    .reset_preview = false;
                                this.boss_request(
                                    key,
                                    BossOperation::PersonaDefault {
                                        action: PersonaDefaultAction::Reset { role },
                                    },
                                    BossReply::PersonaDefault,
                                    cx,
                                );
                            }),
                        )
                        .child(
                            boss_button("boss-default-reset-cancel", tr!("common.cancel"), &theme)
                                .child(tr!("common.cancel"))
                                .on_activation(cx, move |this, _, cx| {
                                    this.boss_ui
                                        .persona_default_pane
                                        .entry(persona_id)
                                        .or_default()
                                        .reset_preview = false;
                                    cx.notify();
                                }),
                        ),
                );
            return card.into_any_element();
        }
        card = card
            .child(
                div()
                    .text_size(sp(12.5))
                    .text_color(theme.text)
                    .child(status)
                    .when(reviewed_latest, |line| {
                        line.child(SharedString::from(format!(
                            " · {}",
                            tr!("boss.default_reviewed")
                        )))
                    }),
            )
            .when(undo.is_some() && !undo_applies, |card| {
                card.child(
                    div()
                        .text_size(sp(11.5))
                        .text_color(theme.text_tertiary)
                        .child(tr!("boss.default_undo_stale")),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        boss_button("boss-default-compare", tr!("boss.default_compare"), &theme)
                            .child(icon("icons/file-diff.svg", 12.0, theme.text_secondary))
                            .child(if update_pending {
                                tr!("boss.default_review")
                            } else {
                                tr!("boss.default_compare")
                            })
                            .on_activation(cx, move |this, _, cx| {
                                this.boss_ui
                                    .persona_default_pane
                                    .entry(persona_id)
                                    .or_default()
                                    .compare = !pane.compare;
                                cx.notify();
                            }),
                    )
                    .child(
                        boss_button(
                            "boss-default-shipped",
                            tr!("boss.default_view_shipped"),
                            &theme,
                        )
                        .child(icon("icons/sparkle.svg", 12.0, theme.text_secondary))
                        .child(tr!("boss.default_view_shipped"))
                        .on_activation(cx, move |this, _, cx| {
                            this.boss_ui
                                .persona_default_pane
                                .entry(persona_id)
                                .or_default()
                                .shipped = !pane.shipped;
                            cx.notify();
                        }),
                    )
                    .when(!using_latest, |row| {
                        row.child(
                            boss_button("boss-default-reset", tr!("boss.default_reset"), &theme)
                                .child(icon("icons/rotate-ccw.svg", 12.0, theme.text_secondary))
                                .child(tr!("boss.default_reset"))
                                .on_activation(cx, move |this, _, cx| {
                                    this.boss_ui
                                        .persona_default_pane
                                        .entry(persona_id)
                                        .or_default()
                                        .reset_preview = true;
                                    cx.notify();
                                }),
                        )
                        .child(
                            boss_button("boss-default-keep", tr!("boss.default_keep"), &theme)
                                .child(icon("icons/check.svg", 12.0, theme.text_secondary))
                                .child(tr!("boss.default_keep"))
                                .on_activation(cx, move |this, _, cx| {
                                    this.boss_request(
                                        key,
                                        BossOperation::PersonaDefault {
                                            action: PersonaDefaultAction::Keep { role },
                                        },
                                        BossReply::PersonaDefault,
                                        cx,
                                    );
                                }),
                        )
                    })
                    .when(undo_applies, |row| {
                        row.child(
                            boss_button("boss-default-undo", tr!("boss.default_undo"), &theme)
                                .child(icon("icons/rotate-ccw.svg", 12.0, theme.text_secondary))
                                .child(tr!("boss.default_undo"))
                                .on_activation(cx, move |this, _, cx| {
                                    this.boss_request(
                                        key,
                                        BossOperation::PersonaDefault {
                                            action: PersonaDefaultAction::Undo { role },
                                        },
                                        BossReply::PersonaDefault,
                                        cx,
                                    );
                                }),
                        )
                    }),
            )
            .children(diff_block)
            .children(shipped_block)
            .children(proposal_block);
        card.into_any_element()
    }

    // ── Plans ────────────────────────────────────────────────────────────

    /// One plan library: the Active/Approved/Archived filter above the
    /// same list/detail split Skills uses, with the document and its state
    /// on the right.
    fn render_boss_plans_section(&mut self, key: DaemonKey, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let filter = self
            .boss_ui
            .plans_filter
            .get(&key)
            .copied()
            .unwrap_or_default();
        let segmented = self.boss_segmented(
            "boss-plans-filter",
            vec![
                (BossPlansFilter::Active, tr!("boss.plans_active")),
                (BossPlansFilter::Approved, tr!("boss.plans_approved")),
                (BossPlansFilter::Archived, tr!("boss.plans_archived")),
            ],
            filter,
            cx,
            move |this, picked, _, cx| {
                this.boss_ui.plans_filter.insert(key, picked);
                this.sync_boss_page_rows();
                cx.notify();
            },
        );
        let visible: Vec<Uuid> = self
            .boss_ui
            .rows
            .iter()
            .filter_map(|row| match row {
                BossItem::Plan(id) => Some(*id),
                _ => None,
            })
            .collect();
        let selected = self
            .boss_ui
            .plans_selected
            .get(&key)
            .copied()
            .filter(|id| visible.contains(id))
            .or_else(|| visible.first().copied());
        if let Some(id) = selected {
            self.boss_ui.plans_selected.insert(key, id);
        }
        let list_column = div()
            .w(px(300.0))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .border_r_1()
            .border_color(theme.separator)
            .child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .child(segmented),
            )
            .child(if self.boss_ui.rows.is_empty() {
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .child(match filter {
                        BossPlansFilter::Active => tr!("boss.plans_empty_active"),
                        BossPlansFilter::Approved => tr!("boss.plans_empty_approved"),
                        BossPlansFilter::Archived => tr!("boss.plans_empty_archived"),
                    })
                    .into_any_element()
            } else {
                self.boss_item_list(cx).into_any_element()
            });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(list_column)
            .child(self.render_boss_plan_detail(key, selected, cx))
            .into_any_element()
    }

    /// The Plans detail — the document through the same read-only markdown
    /// view the plan tab uses, headed by its state and a way back to the
    /// discussion while it is still on record.
    fn render_boss_plan_detail(
        &mut self,
        key: DaemonKey,
        selected: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let empty = |label: String| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .child(div().text_color(theme.text_secondary).child(label))
                .into_any_element()
        };
        let Some(session_id) = selected else {
            return boss_detail_placeholder(&theme, "icons/map.svg", tr!("boss.plan_select"));
        };
        let Some(plan) = self
            .boss_ui
            .states
            .get(&key)
            .and_then(|state| {
                state
                    .planning
                    .iter()
                    .find(|plan| plan.session_id == session_id)
            })
            .cloned()
        else {
            return empty(tr!("boss.plan_select"));
        };
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id);
        let archived = session.is_none_or(|session| session.archived_at.is_some());
        let (state_label, action) = if plan.finalized_at.is_some() {
            (
                tr!(
                    "boss.plan_finalized_ago",
                    ago = sidebar::format_time_ago(
                        unix_time().saturating_sub(plan.finalized_at.unwrap_or(0))
                    )
                ),
                session.map(|_| tr!("boss.plan_view_discussion")),
            )
        } else if archived {
            (tr!("boss.plan_archived"), None)
        } else {
            (
                tr!("boss.plan_in_discussion"),
                session.map(|_| tr!("boss.plan_open_discussion")),
            )
        };
        let mut header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.separator)
            .child(icon("icons/map.svg", 14.0, theme.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(plan.idea.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(11.5))
                            .text_color(theme.text_tertiary)
                            .child(state_label),
                    ),
            )
            .when_some(action, |row, label| {
                row.child(
                    boss_button("boss-plan-discussion", label.clone(), &theme)
                        .child(icon("icons/message-square.svg", 13.0, theme.text_secondary))
                        .child(label)
                        .on_activation(cx, move |this, _, cx| {
                            this.request_session_activation(
                                session_id,
                                SessionActivationTransition::Visit,
                                cx,
                            )
                        }),
                )
            });
        if plan.finalized_at.is_some() && plan.approved_revisions.is_empty() {
            header = header.child(
                boss_button("boss-plan-reconfirm", tr!("boss.plan_reconfirm"), &theme)
                    .child(tr!("boss.plan_reconfirm"))
                    .on_activation(cx, move |this, _, cx| {
                        this.request_plan_reconfirmation(key, session_id, cx);
                    }),
            );
        }
        self.ensure_plan_doc(key, session_id, &plan.plan_file, false, cx);
        let body = match self
            .plan_docs
            .get(&session_id)
            .and_then(|doc| doc.content.as_ref())
        {
            Some(Ok(text)) => {
                let text = text.clone();
                self.plan_document_view(session_id, &text, false, None, cx)
                    .into_any_element()
            }
            Some(Err(error)) => empty(format!("{}\n{error}", tr!("boss.plan_unavailable"))),
            None => empty(tr!("boss.loading")),
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    // ── Deliverables ─────────────────────────────────────────────────────
    /// The Chains section — every durable employee chain on this host with
    /// its lifecycle and pause reason in the list, and the detail pane the
    /// human-only approval flow needs: each required gate records an
    /// explicit approve/reject here, then the owner controls (resume,
    /// retry, cancel) carry the paused chain onward.
    fn render_boss_chains_section(&mut self, key: DaemonKey, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let visible: Vec<Uuid> = self
            .boss_ui
            .rows
            .iter()
            .filter_map(|row| match row {
                BossItem::Chain(id) => Some(*id),
                _ => None,
            })
            .collect();
        let selected = self
            .boss_ui
            .chains_selected
            .get(&key)
            .copied()
            .filter(|id| visible.contains(id))
            .or_else(|| visible.first().copied());
        if let Some(id) = selected {
            self.boss_ui.chains_selected.insert(key, id);
        }
        let list_column = div()
            .w(px(300.0))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .border_r_1()
            .border_color(theme.separator)
            .child(if self.boss_ui.rows.is_empty() {
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .child(tr!("boss.chains_empty"))
                    .into_any_element()
            } else {
                self.boss_item_list(cx).into_any_element()
            });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(list_column)
            .child(self.render_boss_chain_detail(key, selected, cx))
            .into_any_element()
    }

    /// A chain list row — the outcome it serves, plus lifecycle and the
    /// pause reason that tells the human what it is waiting on.
    fn render_boss_chain_row(
        &self,
        key: DaemonKey,
        chain_id: Uuid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(state) = self.boss_ui.states.get(&key) else {
            return div().into_any_element();
        };
        let Some(chain) = state.chains.iter().find(|chain| chain.id == chain_id) else {
            return div().into_any_element();
        };
        let title = state
            .outcomes
            .iter()
            .find(|outcome| outcome.id == chain.request.outcome_id)
            .map(|outcome| outcome.outcome.clone())
            .unwrap_or_else(|| tr!("boss.chain_untitled"));
        let status = chain_status_label(chain.status);
        let detail = match &chain.reason {
            Some(reason) if !reason.trim().is_empty() => format!("{status} · {reason}"),
            _ => status,
        };
        let selected = self.boss_ui.chains_selected.get(&key) == Some(&chain_id);
        div()
            .id(SharedString::from(format!("boss-chain-{chain_id}")))
            .tab_index(0)
            .h(px(42.0))
            .w_full()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.overlay))
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                this.boss_ui.chains_selected.insert(key, chain_id);
                cx.notify();
            })
            .child(icon("icons/link.svg", 15.0, theme.text_secondary))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().text_color(theme.text).child(title))
                    .child(
                        div()
                            .text_size(sp(11.0))
                            .text_color(theme.text_tertiary)
                            .truncate()
                            .child(detail),
                    ),
            )
            .into_any_element()
    }

    /// Every chain mutation goes through the shared contract — the daemon
    /// keeps the human-only approval gate and owner controls authoritative.
    fn boss_chain_operation(
        &mut self,
        key: DaemonKey,
        action: ChainOperation,
        cx: &mut Context<Self>,
    ) {
        self.boss_request(key, BossOperation::Chain { action }, BossReply::List, cx);
    }

    /// The chain detail — status and reason up top, then the controls the
    /// daemon accepts for this exact state, the current step's approval
    /// gates, and the step list. Approval decisions and controls send the
    /// revision the detail was rendered from; a stale write rejects with a
    /// toast and the next state refresh re-arms the buttons.
    fn render_boss_chain_detail(
        &mut self,
        key: DaemonKey,
        selected: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(chain_id) = selected else {
            return boss_detail_placeholder(&theme, "icons/link.svg", tr!("boss.chain_select"));
        };
        let Some((chain, outcome)) = self.boss_ui.states.get(&key).and_then(|state| {
            state
                .chains
                .iter()
                .find(|chain| chain.id == chain_id)
                .map(|chain| {
                    (
                        chain.clone(),
                        state
                            .outcomes
                            .iter()
                            .find(|outcome| outcome.id == chain.request.outcome_id)
                            .map(|outcome| outcome.outcome.clone()),
                    )
                })
        }) else {
            return boss_detail_placeholder(&theme, "icons/link.svg", tr!("boss.chain_select"));
        };
        let revision = chain.revision;
        let title = outcome.unwrap_or_else(|| tr!("boss.chain_untitled"));
        let controls = chain_controls(&chain);
        let mut control_button = |id: &str, label: String, control: ChainControl| {
            boss_button(SharedString::from(id.to_owned()), label.clone(), &theme)
                .child(label)
                .on_activation(cx, move |this, _, cx| {
                    this.boss_chain_operation(
                        key,
                        ChainOperation::Control {
                            chain_id,
                            expected_revision: revision,
                            control,
                            source_revision: None,
                        },
                        cx,
                    );
                })
        };
        let mut header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.separator)
            .child(icon("icons/link.svg", 14.0, theme.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(11.5))
                            .text_color(theme.text_tertiary)
                            .child(format!(
                                "{} · {}",
                                chain_status_label(chain.status),
                                tr!("boss.chain_revision", revision = chain.revision)
                            )),
                    ),
            );
        if controls.pause {
            header = header.child(control_button(
                "boss-chain-pause",
                tr!("boss.chain_pause"),
                ChainControl::Pause,
            ));
        }
        if controls.resume {
            header = header.child(control_button(
                "boss-chain-resume",
                tr!("boss.chain_resume"),
                ChainControl::Resume,
            ));
        }
        if controls.retry {
            header = header.child(control_button(
                "boss-chain-retry",
                tr!("boss.chain_retry"),
                ChainControl::Retry,
            ));
        }
        if controls.accept {
            header = header.child(control_button(
                "boss-chain-accept",
                tr!("boss.chain_accept"),
                ChainControl::Accept,
            ));
        }
        if controls.cancel {
            header = header.child(control_button(
                "boss-chain-cancel",
                tr!("boss.chain_cancel"),
                ChainControl::Cancel,
            ));
        }
        let mut body = div()
            .id("boss-chain-detail-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if let Some(reason) = chain
            .reason
            .as_ref()
            .filter(|reason| !reason.trim().is_empty())
        {
            body = body.child(
                div()
                    .flex_none()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme.separator)
                    .text_size(sp(12.5))
                    .text_color(theme.text_secondary)
                    .child(reason.clone()),
            );
        }
        let step = &chain.steps[chain.current_step];
        if !step.definition.required_approvals.is_empty() {
            let gate_version = step
                .attempts
                .last()
                .map_or(chain.definition_version, |attempt| {
                    attempt.definition_version
                });
            let paused = chain.status == ChainStatus::Paused;
            let mut gates = div()
                .flex_none()
                .px(px(16.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.separator)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(boss_section_label(&theme, tr!("boss.chain_gates"), true));
            for gate in &step.definition.required_approvals {
                let decision = chain_gate_decision(step, gate, gate_version);
                let chip = match decision {
                    Some(true) => tr!("boss.chain_gate_approved"),
                    Some(false) => tr!("boss.chain_gate_rejected"),
                    None => tr!("boss.chain_gate_pending"),
                };
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text)
                            .child(gate.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(11.5))
                            .text_color(theme.text_tertiary)
                            .child(chip),
                    );
                if paused && decision != Some(true) {
                    let gate_name = gate.clone();
                    row = row.child(
                        boss_button(
                            SharedString::from(format!("boss-chain-approve-{gate}")),
                            tr!("boss.chain_approve"),
                            &theme,
                        )
                        .child(tr!("boss.chain_approve"))
                        .on_activation(cx, move |this, _, cx| {
                            this.boss_chain_operation(
                                key,
                                ChainOperation::Approve {
                                    chain_id,
                                    expected_revision: revision,
                                    gate: gate_name.clone(),
                                    approved: true,
                                },
                                cx,
                            );
                        }),
                    );
                }
                if paused && decision != Some(false) {
                    let gate_name = gate.clone();
                    row = row.child(
                        boss_button(
                            SharedString::from(format!("boss-chain-reject-{gate}")),
                            tr!("boss.chain_reject"),
                            &theme,
                        )
                        .child(tr!("boss.chain_reject"))
                        .on_activation(cx, move |this, _, cx| {
                            this.boss_chain_operation(
                                key,
                                ChainOperation::Approve {
                                    chain_id,
                                    expected_revision: revision,
                                    gate: gate_name.clone(),
                                    approved: false,
                                },
                                cx,
                            );
                        }),
                    );
                }
                gates = gates.child(row);
            }
            body = body.child(gates);
        }
        let mut steps = div()
            .flex_none()
            .px(px(16.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(boss_section_label(&theme, tr!("boss.chain_steps"), true));
        for (index, step) in chain.steps.iter().enumerate() {
            let current = index == chain.current_step;
            let mut label = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .text_size(sp(11.5))
                        .text_color(theme.text_tertiary)
                        .w(px(18.0))
                        .child(format!("{}", index + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(sp(12.5))
                        .text_color(theme.text)
                        .child(step.definition.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(sp(11.5))
                        .text_color(theme.text_tertiary)
                        .child(step_status_label(step.status)),
                );
            if current {
                label = label.child(
                    div()
                        .flex_none()
                        .text_size(sp(11.5))
                        .text_color(theme.text_secondary)
                        .child(tr!("boss.chain_current")),
                );
            }
            steps = steps.child(label);
        }
        body = body.child(steps);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }
    fn render_boss_item(&mut self, item: BossItem, cx: &mut Context<Self>) -> AnyElement {
        let Some((key, _)) = self.boss_ui.page else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        match item {
            BossItem::InstructionPin { id, .. } => self.render_instruction_pin_row(key, id, cx),
            BossItem::Employee(id) => self.render_boss_employee_page_row(id, key, cx),
            BossItem::Deliverable(id) => self.render_boss_deliverable_row(key, id, cx),
            BossItem::Chain(id) => self.render_boss_chain_row(key, id, cx),
            BossItem::HistoryHit(index) => self.render_boss_history_hit(key, index, cx),
            BossItem::HistoryFooter => self.render_boss_history_footer(key, cx),
            BossItem::MemoryRecord(index) => self.render_boss_memory_record(key, index, cx),
            BossItem::MemoryFooter { remaining } => {
                // Reveal the next filtered page in place — a tail splice, so
                // the rows above it keep their scroll position.
                div()
                    .id("boss-memory-footer")
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .justify_center()
                    .child(
                        boss_button(
                            "boss-memory-show-more",
                            tr!("boss.memory_show_more", count = remaining),
                            &theme,
                        )
                        .child(tr!("boss.memory_show_more", count = remaining))
                        .on_activation(cx, move |this, _, cx| {
                            if let Some(feed) = this.boss_ui.memory_feed.get_mut(&key) {
                                feed.visible = feed.visible.saturating_add(MEMORY_FEED_PAGE);
                            }
                            this.sync_boss_page_rows();
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            }
            BossItem::Plan(session_id) => {
                let Some(plan) = self
                    .boss_ui
                    .states
                    .get(&key)
                    .and_then(|state| {
                        state
                            .planning
                            .iter()
                            .find(|plan| plan.session_id == session_id)
                    })
                    .cloned()
                else {
                    return div().into_any_element();
                };
                let selected = self.boss_ui.plans_selected.get(&key) == Some(&session_id);
                let session = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id);
                let archived = session.is_none_or(|session| session.archived_at.is_some());
                let detail = if let Some(finalized_at) = plan.finalized_at {
                    tr!(
                        "boss.plan_finalized_ago",
                        ago = sidebar::format_time_ago(unix_time().saturating_sub(finalized_at))
                    )
                } else if archived {
                    tr!("boss.plan_archived")
                } else {
                    tr!("boss.plan_in_discussion")
                };
                div()
                    .id(SharedString::from(format!("boss-plan-{session_id}")))
                    .tab_index(0)
                    .h(px(42.0))
                    .w_full()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(theme.overlay))
                    .hover(|style| style.bg(theme.overlay))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .on_activation(cx, move |this, _, cx| {
                        this.boss_ui.plans_selected.insert(key, session_id);
                        cx.notify();
                    })
                    .child(icon("icons/compass.svg", 15.0, theme.text_secondary))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme.text)
                                    .child(plan.idea.clone()),
                            )
                            .child(
                                div()
                                    .text_size(sp(11.0))
                                    .text_color(theme.text_tertiary)
                                    .truncate()
                                    .child(detail),
                            ),
                    )
                    .into_any_element()
            }
            BossItem::Persona(id) => {
                let Some(state) = self.boss_ui.states.get(&key).cloned() else {
                    return div().into_any_element();
                };
                let Some(persona) = state
                    .personas
                    .iter()
                    .find(|persona| persona.id == id)
                    .cloned()
                else {
                    return div().into_any_element();
                };
                self.render_boss_persona_row(
                    key,
                    &persona,
                    false,
                    self.boss_ui.personas_selected.get(&key).copied(),
                    &theme,
                    cx,
                )
            }
        }
    }

    /// One Memory Records row — bucket label and muted relative creation
    /// time on one line (the exact timestamp rides the tooltip), the note's
    /// text beneath as selectable markdown, the "Add note" affordance at
    /// the row's right edge, and any pending notes pinned on the record
    /// beneath that. Read-only; feedback gathers for Boss chat rather than
    /// editing.
    fn render_boss_memory_record(
        &mut self,
        key: DaemonKey,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(feed) = self.boss_ui.memory_feed.get(&key) else {
            return div().into_any_element();
        };
        let Some(record) = feed.records.get(index).cloned() else {
            return div().into_any_element();
        };
        let record_key = record.key();
        let expanded = feed.expanded.contains(&record_key);
        let group = SharedString::from(format!("boss-memory-row-{record_key}"));
        let age = memory_record_age(unix_time().saturating_sub(record.created_at));
        let exact = memory_record_exact_time(record.created_at);
        let mut provenance = format!("{} · {}", record.bucket, age);
        if let Some(project_name) = record
            .project
            .as_ref()
            .and_then(|project| project.name.as_deref())
            .filter(|name| !name.eq_ignore_ascii_case(&record.bucket))
        {
            provenance.push_str(" · ");
            provenance.push_str(project_name);
        }
        let record_ref = memory_annotations::MemoryRecordRef {
            key: memory_annotations::MemoryAnnotationKey {
                daemon: key,
                bucket: record.bucket_id.clone(),
                reference: record.id.clone(),
            },
            sequence: record.sequence,
            bucket: record.bucket.clone(),
            project: record.project.clone(),
            created_at: record.created_at,
            text: Rc::from(record.text.as_str()),
        };
        let annotate_name = format!(
            "{} — {}",
            tr!("memory.add_note_to_memory"),
            record.text.chars().take(80).collect::<String>()
        );
        // Painted text registers under the record's stable key so a settled
        // selection or a pinned highlight resolves to the record, never the
        // row's position.
        let selection = self.memory_feedback_selection();
        let palette = MarkdownPalette::from_theme(&theme);
        let ctx = MarkdownCtx::new(
            memory_annotations::memory_row_key(&record_ref.key),
            &palette,
            MarkdownMetrics::document(self.state.ui_font_size, self.state.code_font_size),
            selection,
        )
        .with_families(crate::fonts::current(cx));
        let document = {
            let view = self
                .memory_feedback
                .record_views
                .entry(record_ref.key.clone())
                .or_insert_with(MarkdownView::document);
            view.set_text(&record.text, false);
            md::render::markdown(view, &ctx)
        };
        let annotate = self.render_memory_record_annotate_button(
            &record_ref,
            &group,
            annotate_name,
            &theme,
            cx,
        );
        let notes = self.render_memory_record_notes(&record_ref, cx);
        let long_text = record.text.len() > MEMORY_EXPAND_CHARS
            || record.text.lines().nth(MEMORY_EXPAND_LINES).is_some();
        let clamped = long_text && !expanded;
        let mut row = div()
            .id(SharedString::from(format!("boss-memory-{record_key}")))
            .tab_index(0)
            .group(group.clone())
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.separator)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .aria_label(tr!(
                "boss.memory_record_label",
                bucket = record.bucket.clone(),
                when = exact.clone()
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("boss-memory-time-{record_key}")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(11.0))
                            .text_color(theme.text_tertiary)
                            .tooltip(Tooltip::text(exact.clone()))
                            .child(provenance),
                    )
                    .child(annotate),
            )
            .child(
                div()
                    .relative()
                    .pt(px(4.0))
                    .text_size(sp(13.0))
                    .line_height(sp(19.0))
                    .when(!expanded, |element| {
                        element
                            .max_h(px(MEMORY_EXPAND_LINES as f32 * 19.0))
                            .overflow_hidden()
                    })
                    .children(document)
                    .when(clamped, |element| {
                        element.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(px(28.0))
                                .bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(theme.surface.opacity(0.0), 0.0),
                                    linear_color_stop(theme.surface, 1.0),
                                )),
                        )
                    }),
            )
            .children(notes);
        if long_text {
            let expanding = !expanded;
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "boss-memory-expand-{record_key}"
                    )))
                    .tab_index(0)
                    .pt(px(4.0))
                    .text_size(sp(11.5))
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.text))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .aria_label(if expanded {
                        tr!("boss.memory_collapse")
                    } else {
                        tr!("boss.memory_expand")
                    })
                    .child(if expanded {
                        tr!("boss.memory_collapse")
                    } else {
                        tr!("boss.memory_expand")
                    })
                    .on_activation(cx, move |this, _, cx| {
                        if let Some(feed) = this.boss_ui.memory_feed.get_mut(&key) {
                            if expanding {
                                feed.expanded.insert(record_key.clone());
                            } else {
                                feed.expanded.remove(&record_key);
                            }
                        }
                        if let Some(row_index) = this
                            .boss_ui
                            .rows
                            .iter()
                            .position(|item| *item == BossItem::MemoryRecord(index))
                        {
                            this.boss_ui.list.remeasure_items(row_index..row_index + 1);
                        }
                        cx.notify();
                    }),
            );
        }
        row.into_any_element()
    }

    /// The persona form behind the detail pane's Edit action. Saving names
    /// its scope beside the controls — the defaults reach employees
    /// summoned after the save; existing grants change through the boss.
    fn render_boss_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(editor) = &self.boss_ui.editor else {
            return boss_detail_placeholder(
                &theme,
                "icons/user-round.svg",
                tr!("boss.persona_select"),
            );
        };
        if self.boss_ui.page != Some((editor.key, BossTab::Personas)) {
            return boss_detail_placeholder(
                &theme,
                "icons/user-round.svg",
                tr!("boss.persona_select"),
            );
        }
        let canonical = self
            .boss_ui
            .states
            .get(&editor.key)
            .and_then(|state| state.persona_default_role(editor.persona))
            .is_some();
        let mut form = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(tr!("boss.name_path"))
            .child(boss_input(editor.name.clone(), &theme))
            .child(if canonical {
                tr!("boss.markdown_customization")
            } else {
                tr!("boss.markdown")
            })
            .when(canonical, |form| {
                form.child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(tr!("boss.markdown_customization_hint")),
                )
            })
            .child(boss_input(editor.content.clone(), &theme))
            .child(tr!("boss.persona_buckets"))
            .child(boss_input(editor.buckets.clone(), &theme))
            .child(tr!("boss.pinned_files"))
            .child(boss_input(editor.pinned.clone(), &theme))
            .when(
                self.boss_ui
                    .states
                    .get(&editor.key)
                    .is_some_and(|state| state.persona_id != editor.persona),
                |form| {
                    form.child(tr!("boss.persona_default_purpose")).child(
                        div().flex().gap(px(4.0)).children(
                            [
                                (None, tr!("boss.detail_none")),
                                (
                                    Some(waku_protocol::boss::EmployeePurpose::Building),
                                    tr!("boss.purpose_building"),
                                ),
                                (
                                    Some(waku_protocol::boss::EmployeePurpose::Helping),
                                    tr!("boss.purpose_helping"),
                                ),
                            ]
                            .into_iter()
                            .map(|(choice, label)| {
                                boss_button(
                                    format!("persona-purpose-{label}"),
                                    label.clone(),
                                    &theme,
                                )
                                .child(if editor.default_purpose == choice {
                                    format!("✓ {label}")
                                } else {
                                    label
                                })
                                .on_activation(
                                    cx,
                                    move |this, _, cx| {
                                        if let Some(editor) = &mut this.boss_ui.editor {
                                            editor.default_purpose = choice;
                                        }
                                        cx.notify();
                                    },
                                )
                            }),
                        ),
                    )
                },
            )
            .child(tr!("boss.persona_icon_hint"))
            .child(
                div().flex().flex_wrap().gap(px(4.0)).children(
                    std::iter::once(None)
                        .chain(CustomCommandIcon::EMPLOYEE.into_iter().map(Some))
                        .map(|choice| {
                            let selected = editor.icon == choice;
                            let label = choice.map_or("None", CustomCommandIcon::label);
                            let icon_path = choice.map(crate::custom_commands::icon_path);
                            boss_button(format!("persona-icon-{label}"), label, &theme)
                                .child(if let Some(path) = icon_path {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(icon(path, 14.0, theme.text_secondary))
                                        .child(label)
                                } else {
                                    div().child(label)
                                })
                                .when(selected, |button| button.bg(theme.overlay_strong))
                                .on_activation(cx, move |this, _, cx| {
                                    if let Some(editor) = &mut this.boss_ui.editor {
                                        editor.icon = choice;
                                    }
                                    cx.notify();
                                })
                        }),
                ),
            )
            .child(tr!("boss.permissions_hint"));
        for (label, enabled) in [
            ("boss.delegate", editor.permissions.summon_employees),
            ("boss.computer", editor.permissions.computer_use),
        ] {
            form = form.child(
                boss_button(label, tr!(label), &theme)
                    .child(icon(
                        if enabled {
                            "icons/check.svg"
                        } else {
                            "icons/x.svg"
                        },
                        13.0,
                        theme.text_secondary,
                    ))
                    .child(tr!(label))
                    .on_activation(cx, move |this, _, cx| {
                        if let Some(editor) = &mut this.boss_ui.editor {
                            match label {
                                "boss.delegate" => {
                                    editor.permissions.summon_employees =
                                        !editor.permissions.summon_employees;
                                }
                                _ => {
                                    editor.permissions.computer_use =
                                        !editor.permissions.computer_use;
                                }
                            }
                        }
                        cx.notify();
                    }),
            );
        }
        for integration in &editor.integrations {
            let id = integration.clone();
            let enabled = editor.permissions.integration_ids.contains(&id);
            form = form.child(
                boss_button(format!("boss-integration-{id}"), id.clone(), &theme)
                    .child(icon(
                        if enabled {
                            "icons/check.svg"
                        } else {
                            "icons/x.svg"
                        },
                        13.0,
                        theme.text_secondary,
                    ))
                    .child(id.clone())
                    .on_activation(cx, move |this, _, cx| {
                        if let Some(editor) = &mut this.boss_ui.editor {
                            if editor.permissions.integration_ids.contains(&id) {
                                editor
                                    .permissions
                                    .integration_ids
                                    .retain(|value| value != &id);
                            } else {
                                editor.permissions.integration_ids.push(id.clone());
                            }
                        }
                        cx.notify();
                    }),
            );
        }
        let editing_base = self
            .boss_ui
            .states
            .get(&editor.key)
            .is_some_and(|state| state.employee_persona_id == Some(editor.persona));
        let body = div()
            .flex_1()
            .min_h_0()
            .id("boss-editor-scroll")
            .overflow_y_scroll()
            .p(px(20.0))
            .child(
                form.child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(if editing_base {
                            tr!("boss.persona_scope_base_hint")
                        } else {
                            tr!("boss.persona_scope_hint")
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            boss_button("boss-save", tr!("boss.save"), &theme)
                                .child(icon("icons/check.svg", 14.0, theme.text_secondary))
                                .child(tr!("boss.save"))
                                .on_activation(cx, |this, _, cx| this.save_boss_document(cx)),
                        )
                        .child(
                            boss_button("boss-discard", tr!("boss.discard"), &theme)
                                .child(icon("icons/x.svg", 14.0, theme.text_secondary))
                                .child(tr!("boss.discard"))
                                .on_activation(cx, |this, _, cx| {
                                    this.boss_ui.editor = None;
                                    cx.notify();
                                }),
                        ),
                ),
            );
        body.into_any_element()
    }
}

/// One label/value line of a detail pane's info table — the Skills
/// detail's pattern.
fn boss_info_row(theme: &Theme, label: String, value: AnyElement, last: bool) -> Div {
    div()
        .py(px(8.0))
        .when(!last, |element| {
            element.border_b_1().border_color(theme.separator)
        })
        .flex()
        .items_baseline()
        .gap(px(12.0))
        .child(
            div()
                .w(px(110.0))
                .flex_none()
                .text_size(sp(12.5))
                .text_color(theme.text_tertiary)
                .child(SharedString::from(label)),
        )
        .child(div().flex_1().min_w_0().flex().child(value))
}

fn boss_plain_value(theme: &Theme, value: String) -> AnyElement {
    div()
        .text_size(sp(12.5))
        .text_color(theme.text_secondary)
        .child(SharedString::from(value))
        .into_any_element()
}

/// A section list's small group label — the Skills list's section
/// headers without the count.
fn boss_section_label(theme: &Theme, label: String, first: bool) -> Div {
    div()
        .w_full()
        .pt(px(if first { 6.0 } else { 14.0 }))
        .pb(px(4.0))
        .px(px(10.0))
        .flex()
        .items_baseline()
        .child(
            div()
                .text_size(sp(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_tertiary)
                .child(SharedString::from(label.to_uppercase())),
        )
}

/// The quiet whole-section empty state — centered icon tile, title, and a
/// line of explanation, the Skills page's version.
pub(super) fn boss_empty_state(
    theme: &Theme,
    icon_path: &'static str,
    title: String,
    hint: String,
) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(40.0))
        .py(px(40.0))
        .child(
            div()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(13.0))
                .bg(theme.overlay)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icon_path, 21.0, theme.text_tertiary)),
        )
        .child(
            div()
                .text_size(sp(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .text_center()
                .child(title),
        )
        .child(
            div()
                .max_w(px(420.0))
                .text_size(sp(12.5))
                .line_height(sp(17.0))
                .text_color(theme.text_secondary)
                .text_center()
                .child(hint),
        )
}

/// The quiet right-pane placeholder for a list/detail section with no
/// selection — centered glyph and one line.
fn boss_detail_placeholder(theme: &Theme, icon_path: &'static str, label: String) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(icon(icon_path, 22.0, theme.text_ghost))
        .child(
            div()
                .text_size(sp(12.5))
                .text_color(theme.text_ghost)
                .child(label),
        )
        .into_any_element()
}

fn boss_loading_label_visible(pending: bool) -> bool {
    pending
}

/// The owner controls a chain accepts from its current lifecycle — the same
/// transitions the reducer enforces, derived here so the detail pane only
/// offers what cannot reject on arrival.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ChainControls {
    pub(super) pause: bool,
    pub(super) resume: bool,
    pub(super) retry: bool,
    pub(super) cancel: bool,
    pub(super) accept: bool,
}

pub(super) fn chain_controls(chain: &EmployeeChain) -> ChainControls {
    if matches!(
        chain.status,
        ChainStatus::Completed | ChainStatus::Cancelled
    ) {
        return ChainControls::default();
    }
    let paused = chain.status == ChainStatus::Paused;
    let attempt = chain.steps[chain.current_step].attempts.last();
    // The reducer's released check: a bound employee must report both
    // halves released before resume/retry/accept may run.
    let released = attempt.is_none_or(|attempt| {
        attempt.employee_id.is_none() || (attempt.execution_released && attempt.workspace_released)
    });
    ChainControls {
        pause: !matches!(
            chain.status,
            ChainStatus::Paused | ChainStatus::Pausing | ChainStatus::Cancelling
        ),
        resume: paused && released,
        retry: paused && released && attempt.is_some(),
        cancel: true,
        accept: paused
            && attempt.is_some_and(|attempt| attempt.sealed.is_some() && !attempt.handoff_accepted),
    }
}

/// The latest recorded decision on one approval gate at the live attempt's
/// definition version — `gate_reason`'s read, mirrored so the detail shows
/// exactly what the daemon will evaluate on resume.
pub(super) fn chain_gate_decision(
    step: &ChainStep,
    gate: &str,
    definition_version: u64,
) -> Option<bool> {
    step.approvals
        .iter()
        .rev()
        .find(|approval| approval.gate == gate && approval.definition_version == definition_version)
        .map(|approval| approval.approved)
}

fn chain_status_label(status: ChainStatus) -> String {
    match status {
        ChainStatus::Paused => tr!("boss.chain_status_paused"),
        ChainStatus::Pausing => tr!("boss.chain_status_pausing"),
        ChainStatus::Cancelling => tr!("boss.chain_status_cancelling"),
        ChainStatus::Cancelled => tr!("boss.chain_status_cancelled"),
        ChainStatus::Completed => tr!("boss.chain_status_completed"),
        _ => tr!("boss.chain_status_active"),
    }
}

fn step_status_label(status: StepStatus) -> String {
    match status {
        StepStatus::NotStarted => tr!("boss.chain_step_pending"),
        StepStatus::Succeeded => tr!("boss.chain_step_succeeded"),
        StepStatus::Failed => tr!("boss.chain_step_failed"),
        StepStatus::Cancelled => tr!("boss.chain_step_cancelled"),
        _ => tr!("boss.chain_step_active"),
    }
}

#[cfg(test)]
mod loading_indicator_tests {
    use super::boss_loading_label_visible;

    #[test]
    fn pending_request_shows_loading_label() {
        assert!(boss_loading_label_visible(true));
        assert!(!boss_loading_label_visible(false));
    }
}

#[track_caller]
pub(in crate::app) fn boss_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id.into())
        .tab_index(0)
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .border(hairline())
        .border_color(theme.border)
        .bg(theme.inset)
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(sp(12.0))
        .text_color(theme.text)
        .cursor_pointer()
        .hover(|style| style.bg(theme.overlay))
        .focus_visible(|style| style.bg(theme.focus_highlight()))
}

#[track_caller]
pub(super) fn boss_input(input: Entity<TextInput>, theme: &Theme) -> Div {
    div()
        .w_full()
        .rounded(px(8.0))
        .border(hairline())
        .border_color(theme.border)
        .bg(theme.inset)
        .p(px(8.0))
        .child(input)
}
