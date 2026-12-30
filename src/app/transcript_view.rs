use super::boss::QueuedCardPhase;
use super::right_panel::{DiffRowStyle, render_diff_code_row};
use super::transcript::{BOSS_CHAT_GROUP_GAP, BOSS_EVENT_GROUP, request_notice_kind};
use super::transcript_window::TranscriptJump;
use super::*;
use crate::ui::ActivationExt;
use crate::ui::style::{Card, DesktopStyle, TextRole};
use base64::Engine as _;

struct ToolLabelShimmer {
    text: gpui::StyledText,
    phase: f32,
    base: Hsla,
    highlight: Hsla,
}

#[track_caller]
fn shimmering_tool_text(text: SharedString, base: Hsla, highlight: Hsla) -> AnyElement {
    motion::pulse(Duration::from_secs(2), move |phase| {
        ToolLabelShimmer {
            text: gpui::StyledText::new(text),
            phase,
            base,
            highlight,
        }
        .into_any_element()
    })
    .every(2)
    .into_any_element()
}

impl gpui::Element for ToolLabelShimmer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .prepaint(id, inspector_id, bounds, layout, window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut (),
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let text_layout = self.text.layout();
        let lines = text_layout.line_layouts();
        let line = match lines.as_slice() {
            [line] if line.wrap_boundaries.is_empty() => &line.unwrapped_layout,
            _ => {
                self.text
                    .paint(id, inspector_id, bounds, layout, prepaint, window, cx);
                return;
            }
        };
        // Use the shaped, truncated line so the sweep follows the visible
        // glyphs without changing the label's width or reshaping it for color.
        let half_band = (line.width * 0.18).clamp(px(14.0), px(44.0));
        let center = (line.width + half_band * 2.0) * self.phase - half_band;
        let runs: Vec<_> = text_layout
            .text()
            .grapheme_indices(true)
            .map(|(index, grapheme)| {
                let distance = (line.x_for_index(index) - center).abs();
                let strength = (1.0 - distance / half_band).max(0.0);
                gpui::DecorationRun {
                    len: grapheme.len() as u32,
                    color: self.base.blend(self.highlight.opacity(strength)),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }
            })
            .collect();
        let _ = line.paint(
            bounds.origin,
            text_layout.line_height(),
            gpui::TextAlign::Left,
            Some(bounds.size.width),
            &runs,
            window,
            cx,
        );
    }
}

#[derive(Default)]
struct EventContext<T = String> {
    project: Option<String>,
    outcome: Option<T>,
}

#[track_caller]
fn unread_divider(theme: &Theme) -> Div {
    let rule = || div().flex_1().h(hairline()).bg(theme.accent);
    div()
        .h(px(super::transcript::BOSS_DIVIDER_HEIGHT))
        .flex()
        .items_center()
        .gap(px(BOSS_CHAT_GROUP_GAP))
        .child(rule())
        .child(
            div()
                .px(px(9.) - hairline())
                .min_w(px(44.))
                .min_h(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.surface)
                .border(hairline())
                .border_color(theme.accent)
                .ui_text(TextRole::Compact)
                .text_color(theme.accent_text)
                .child(tr!("boss.chat_new_divider")),
        )
        .child(rule())
}

const BOSS_EVENT_TAG_OUTDENT: f32 = 3.;
const CHANGED_FILES_PREVIEW_LIMIT: usize = 3;
/// Keep one virtualized transcript row bounded even when a generator touches
/// hundreds of files. The full immutable list remains one click away in the
/// right panel.
const CHANGED_FILES_EXPANDED_LIMIT: usize = 12;
/// An expanded edit stays one transcript row tall; past this the diff scrolls
/// in place, the same as long command output.
const ACTIVITY_DIFF_MAX_HEIGHT: f32 = 400.0;
/// Aligns a hunk separator with the line numbers in the rows below it; see
/// `DiffRowStyle::ACTIVITY`.
const ACTIVITY_DIFF_GUTTER_WIDTH: f32 = 52.0;
/// Hover must hold this long before a changed-file row opens its diff
/// preview, so dragging the pointer across the card never flashes one.
const CHANGED_FILES_DIFF_OPEN_DELAY: Duration = Duration::from_millis(350);
/// A wheel scroll this recent still counts as "scrolling": it slides rows
/// under a stationary pointer, and those hover transitions are not intent to
/// inspect a file. The preview opens only after the transcript holds still
/// for this long.
const CHANGED_FILES_DIFF_SCROLL_QUIET: Duration = Duration::from_millis(400);
/// The preview survives this long after the pointer leaves both the row and
/// the card — enough to cross the overlap between them.
const CHANGED_FILES_DIFF_CLOSE_DELAY: Duration = Duration::from_millis(150);
/// The preview card stays inside the changed-files card's width with this
/// much margin on each side.
const CHANGED_FILES_DIFF_SIDE_INSET: f32 = 30.0;
/// The card's edge overlaps its anchor row slightly, giving the pointer an
/// unbroken hover path between them.
const CHANGED_FILES_DIFF_ROW_OVERLAP: f32 = 2.0;
/// Past this height the preview's diff scrolls inside the card.
const CHANGED_FILES_DIFF_MAX_HEIGHT: f32 = 360.0;
/// Height of one file row; the preview cap derives from it so the card can
/// always fit on one side of its anchor.
const CHANGED_FILES_ROW_HEIGHT: f32 = 31.0;
/// The preview card's fixed header row.
const CHANGED_FILES_DIFF_HEADER_HEIGHT: f32 = 32.0;
/// The preview card's corner radius — also the diff body's bottom inset.
/// `overflow_hidden` clips to a rectangle, not the card's corner curve, so a
/// full-bleed row fill painted to the card's bottom edge would overrun the
/// rounded corners; the scroll viewport and its overlays stop short of the
/// corner curve instead.
const CHANGED_FILES_DIFF_CARD_RADIUS: f32 = 12.0;
/// The margin passed with the preview's `FloatingSurface` anchor: placement
/// keeps the card this far off every viewport edge.
const CHANGED_FILES_DIFF_FLOATING_MARGIN: f32 = 8.0;
/// Below this body height the preview stops being useful; the fit guarantee
/// is ceded only in windows too short to matter.
const CHANGED_FILES_DIFF_MIN_BODY_HEIGHT: f32 = 72.0;
/// A preview is a summary like an activity diff: past this many rows, Review
/// is where the change should be read.
const CHANGED_FILES_DIFF_MAX_ROWS: usize = 400;
/// The new-content marker's diameter — the sidebar's unseen dot, moved beside
/// the newest reply in the transcript it describes.
const NEW_CONTENT_DOT_SIZE: f32 = 7.0;
/// Clearance between the marker and the content column's left edge.
const NEW_CONTENT_DOT_GAP: f32 = 12.0;
/// The first scroll gesture dismisses the marker over this long.
const NEW_CONTENT_DOT_FADE: Duration = Duration::from_millis(150);
/// Space kept below the last transcript row for floating composer chips:
/// their 8px inset, 24px height, and 8px clearance. The same offset lifts the
/// jump button above them when status markers or suggestions are visible.
/// Reserved whether or not a chip is showing so the transcript never shifts.
pub(super) const TRANSCRIPT_SUGGESTION_CLEARANCE: f32 = 40.0;
/// The task-loading placeholder's muted logo stays hidden this long — a
/// hydration that finishes inside the delay never flashes the mark at all.
const LOADING_LOGO_DELAY: Duration = Duration::from_secs(1);
/// The revealed logo's breathing period — the other pulse loaders' cadence.
const LOADING_LOGO_FLASH_PERIOD: Duration = Duration::from_millis(1600);

#[derive(Clone, Debug)]
struct ConversationNavigationRailSnapshot {
    visible: bool,
    /// Shared with the `Waku` cache: the turns only change when the row-kinds
    /// fingerprint moves, so the per-frame equality check here is a pointer
    /// comparison rather than a walk over every turn's snippets.
    turns: Rc<Vec<TranscriptNavigationTurn>>,
    viewport_height: f32,
    active_turn: Option<Uuid>,
    reset_generation: u64,
    theme_is_dark: bool,
}

impl PartialEq for ConversationNavigationRailSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.visible == other.visible
            && Rc::ptr_eq(&self.turns, &other.turns)
            && self.viewport_height == other.viewport_height
            && self.active_turn == other.active_turn
            && self.reset_generation == other.reset_generation
            && self.theme_is_dark == other.theme_is_dark
    }
}

impl Default for ConversationNavigationRailSnapshot {
    fn default() -> Self {
        Self {
            visible: false,
            turns: Rc::new(Vec::new()),
            viewport_height: 0.0,
            active_turn: None,
            reset_generation: 0,
            theme_is_dark: true,
        }
    }
}

pub(super) struct ConversationNavigationRail {
    waku: Option<WeakEntity<Waku>>,
    snapshot: ConversationNavigationRailSnapshot,
    turn_list_state: ListState,
    turn_indexes: HashMap<Uuid, usize>,
    hovered_turn: Option<Uuid>,
    focused_turn: Option<Uuid>,
    focus_handles: HashMap<Uuid, FocusHandle>,
    visual_state: NavigationRailVisualState,
    transition_from: NavigationRailVisualState,
    animation_generation: u64,
}

impl ConversationNavigationRail {
    pub(super) fn new() -> Self {
        let turn_list_state = ListState::new(0, ListAlignment::Top, px(48.0))
            .with_uniform_item_height(px(NAVIGATION_RAIL_TURN_HEIGHT));
        turn_list_state.set_scroll_handler(|_, window, _| window.refresh());
        Self {
            waku: None,
            snapshot: ConversationNavigationRailSnapshot::default(),
            turn_list_state,
            turn_indexes: HashMap::new(),
            hovered_turn: None,
            focused_turn: None,
            focus_handles: HashMap::new(),
            visual_state: NavigationRailVisualState::default(),
            transition_from: NavigationRailVisualState::default(),
            animation_generation: 0,
        }
    }

    pub(super) fn set_waku(&mut self, waku: WeakEntity<Waku>) {
        self.waku = Some(waku);
    }

    fn set_snapshot(
        &mut self,
        snapshot: ConversationNavigationRailSnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.snapshot == snapshot {
            return;
        }
        let reset = self.snapshot.reset_generation != snapshot.reset_generation;
        let turn_identity_changed = !Rc::ptr_eq(&self.snapshot.turns, &snapshot.turns)
            && (self.snapshot.turns.len() != snapshot.turns.len()
                || self
                    .snapshot
                    .turns
                    .iter()
                    .zip(snapshot.turns.iter())
                    .any(|(previous, next)| previous.message_id != next.message_id));
        let active_turn_changed = self.snapshot.active_turn != snapshot.active_turn;
        if reset {
            self.hovered_turn = None;
            self.focused_turn = None;
            self.focus_handles.clear();
            self.visual_state = NavigationRailVisualState::default();
            self.transition_from = NavigationRailVisualState::default();
            self.animation_generation = self.animation_generation.wrapping_add(1);
        } else if turn_identity_changed {
            self.focus_handles.retain(|message_id, _| {
                snapshot
                    .turns
                    .iter()
                    .any(|turn| turn.message_id == *message_id)
            });
            if self
                .focused_turn
                .is_some_and(|message_id| !self.focus_handles.contains_key(&message_id))
            {
                self.focused_turn = None;
            }
        }
        if reset || turn_identity_changed {
            self.turn_list_state
                .reset_with_uniform_height(snapshot.turns.len(), px(NAVIGATION_RAIL_TURN_HEIGHT));
            self.turn_indexes.clear();
            self.turn_indexes.extend(
                snapshot
                    .turns
                    .iter()
                    .enumerate()
                    .map(|(index, turn)| (turn.message_id, index)),
            );
        }
        self.snapshot = snapshot;
        if (reset || turn_identity_changed || active_turn_changed)
            && let Some(active_index) = self
                .snapshot
                .active_turn
                .and_then(|message_id| self.turn_indexes.get(&message_id).copied())
        {
            self.turn_list_state.scroll_to_reveal_item(active_index);
        }
        cx.notify();
    }
}

impl Waku {
    // ── Transcript ─────────────────────────────────────────────────────────

    /// The muted mark standing in while a task's detail hydrates. The pane
    /// stays blank for [`LOADING_LOGO_DELAY`] past the hydration's start — a
    /// load that finishes faster never flashes chrome, and a long-running
    /// hydration selected late shows the mark on its first frame — then the
    /// logo breathes on the shared pulse clock. A navigation that exhausted
    /// its grace period reveals the mark immediately. The parked clock under
    /// reduce-motion holds the pulse's midpoint, and the armed reveal timer
    /// still unhides it on schedule.
    fn render_loading_task_mark(
        &mut self,
        session_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let started = self
            .session_hydrations
            .since(session_id)
            .or_else(|| self.task_loading_reveal.filter(|(id, _)| *id == session_id).map(|(_, started)| started))
            .unwrap_or_else(Instant::now);
        if self.task_loading_reveal != Some((session_id, started)) {
            self.task_loading_reveal = Some((session_id, started));
            if let Some(delay) = LOADING_LOGO_DELAY.checked_sub(started.elapsed()) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
        let color = theme.text_tertiary;
        let show_loading = self
            .pending_session_activation
            .is_some_and(|pending| pending.session_id == session_id && pending.show_loading);
        motion::pulse(LOADING_LOGO_FLASH_PERIOD, move |phase| {
            if !show_loading && started.elapsed() < LOADING_LOGO_DELAY {
                div().into_any_element()
            } else {
                goddard_logo_tinted(color)
                    .opacity(pulsating_between(0.3, 1.0)(phase))
                    .into_any_element()
            }
        })
        .into_any_element()
    }

    pub(super) fn transcript_control_focus(
        &self,
        key: impl Into<String>,
        cx: &mut App,
    ) -> FocusHandle {
        self.transcript_control_focuses
            .borrow_mut()
            .entry(key.into())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    pub(super) fn render_transcript(
        &mut self,
        window: &mut Window,
        chat_viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(session_id) = self
            .transcript_session()
            .filter(|session| !session.detail_loaded)
            .map(|session| session.id)
        {
            if !self.session_hydrations.contains(session_id) {
                // A catalog or runtime update can invalidate detail after
                // navigation. The facade must start a read even when no
                // activation is pending; defer it outside the render lease.
                let waku = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = waku.update(cx, |waku, cx| {
                        waku.ensure_session_loaded(session_id, cx);
                    });
                });
            }
            let theme = Theme::current(cx);
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(self.render_loading_task_mark(session_id, &theme, cx))
                .into_any_element();
        }
        self.begin_transcript_frame();
        self.prefetch_checkpoint_refs(cx);
        self.resolve_transcript_commit_refs(cx);
        self.index_boss_chat_rows();
        if let Some(session_id) = self.prepare_boss_chat_landing(cx) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(self.render_loading_task_mark(session_id, &Theme::current(cx), cx))
                .into_any_element();
        }
        self.task_loading_reveal = None;
        self.sync_transcript_rows();
        self.load_boss_history_at_top(cx);
        // Use this frame's completed layout, including the first open and
        // resizes, so short windows fill without waiting for a scroll gesture.
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.load_transcript_history_at_top(cx);
                this.load_transcript_navigation(cx);
                let active = window.is_window_active();
                this.place_boss_reply(active, cx);
                // The transcript can still lay out at the tail while another
                // app is active. A background frame isn't a read receipt.
                if active {
                    this.update_boss_chat_reading(cx);
                } else {
                    this.send_boss_chat_viewport(None, cx);
                }
            });
        });
        self.retire_fading_working_indicator(cx);
        self.retire_fading_queued_card(cx);
        self.sync_transcript_layout_width(chat_viewport_width);
        self.apply_pending_transcript_search_reveal(window, cx);
        self.apply_pending_transcript_match_reveal(window, cx);
        self.prune_transcript_annotations(cx);
        let search_bar = self.render_transcript_search_bar(chat_viewport_width, cx);
        let annotation_offer = self.render_annotation_offer(window, cx);
        let annotation_editor = self.render_annotation_editor(cx);
        let annotation_tooltip = self.render_annotation_tooltip(cx);
        let annotation_ref_tooltip = self.render_annotation_ref_tooltip(cx);
        let commit_popover = self.render_transcript_commit_popover(cx);
        let daemon_request = self.render_daemon_request(cx);
        let employee_requests = self.render_employee_requests(window, cx);
        let transcript_rows = self.active_transcript_rows().clone();
        // A scrollbar drag owns the position for as long as it lasts, and the
        // bar writes offsets straight into the list rather than through its
        // scroll handler, so nothing else reports one. Release following as the
        // thumb is taken — otherwise the pins below haul the view back on every
        // frame of the drag — and hand back the same question a wheel scroll
        // asks when the thumb is let go: did the reader come to rest on the
        // tail?
        let scrollbar_dragging = self.transcript_scrollbar.is_grabbed();
        if self
            .transcript_scrollbar_dragging
            .replace(scrollbar_dragging)
            != scrollbar_dragging
        {
            if scrollbar_dragging {
                self.transcript_anchor_following.set(false);
                self.transcript_is_scrolled.set(true);
                self.transcript_tail_recheck.set(false);
            } else {
                self.transcript_tail_recheck.set(true);
            }
        }
        // The first scroll gesture — wheel or thumb drag — dismisses the
        // new-content dot. `transcript_is_scrolled` can't stand in for the
        // gesture: a landing restore writes it before the first frame.
        if let Some(dot) = &mut self.transcript_new_content_dot
            && dot.fade_started.is_none()
            && (scrollbar_dragging
                || self
                    .transcript_last_wheel_scroll
                    .get()
                    .is_some_and(|at| at > dot.armed_at))
        {
            dot.fade_started = Some(Instant::now());
        }
        let anchor_end_space = self.update_transcript_anchor_end_space(window);
        let end_space = anchor_end_space + px(TRANSCRIPT_SUGGESTION_CLEARANCE);
        if self.transcript_anchor_following.get()
            && anchor_end_space <= Pixels::ZERO
            && self
                .selected_transcript_anchor_row()
                .is_some_and(|anchor_row| anchor_row + 1 < transcript_rows.item_count())
        {
            transcript_rows.scroll_to(ListOffset {
                item_ix: transcript_rows.item_count(),
                offset_in_item: Pixels::ZERO,
            });
            self.transcript_is_scrolled.set(false);
        }
        let entity = cx.entity().downgrade();
        let scrollbar_handle = transcript_rows.clone();
        let viewport_bounds = transcript_rows.viewport_bounds();
        let scroll_max = transcript_rows.max_offset_for_scrollbar().y;
        let transcript_scrollable =
            viewport_bounds.size.height > Pixels::ZERO && scroll_max > px(0.5);
        let viewport_bottom = viewport_bounds.bottom();
        let scroll_top = -transcript_rows.scroll_px_offset_for_scrollbar().y;
        let tail_bottom = transcript_rows
            .item_count()
            .checked_sub(1)
            .and_then(|last_row| transcript_rows.bounds_for_item(last_row))
            .map(|bounds| bounds.bottom());
        // Scrolling back down onto the tail by hand re-engages following, just
        // as the affordance below does. GPUI re-engages its own tail pin when a
        // bottom-aligned list reaches the end, but a turn renders through the
        // top-aligned anchored list and the pin there is ours, so without this
        // the reader is stranded mid-stream after a round trip up and back —
        // watching the reply grow past the bottom edge with no way but the
        // button to rejoin it.
        let has_more_after = self
            .transcript_session_id()
            .and_then(|id| self.transcript_views.get(&id))
            .is_some_and(|view| view.has_more_after);
        if self.transcript_tail_recheck.get()
            && let Some(rests_at_tail) =
                transcript_rests_at_tail(viewport_bottom, tail_bottom, end_space)
        {
            self.transcript_tail_recheck.set(false);
            if rests_at_tail && !has_more_after && self.transcript_boss_chat_key().is_none() {
                self.pin_transcript_to_tail();
            }
        }
        let scroll_to_bottom_visible = has_more_after
            || should_show_scroll_to_bottom(
                self.transcript_is_scrolled.get(),
                self.transcript_anchor_following.get(),
                transcript_scrollable,
                viewport_bottom,
                tail_bottom,
                end_space,
                scroll_top,
                scroll_max,
            );
        const NAVIGATION_RAIL_ENABLED: bool = true;
        let navigation_rail_fits = navigation_rail_fits_width(chat_viewport_width);
        let navigation_rail = NAVIGATION_RAIL_ENABLED.then(|| {
            let viewport_size = viewport_bounds.size;
            let navigation_turns = self.navigation_turns();
            let navigation_rail_visible = should_show_navigation_rail(
                transcript_scrollable
                    || self
                        .transcript_session_id()
                        .is_some_and(|id| self.session_transcript_is_partial(id)),
                navigation_turns.len(),
                chat_viewport_width,
            );
            let scroll_top_row = transcript_rows.logical_scroll_top().item_ix;
            let at_full_tail = !self.transcript_is_scrolled.get() && !has_more_after;
            let active_turn = self
                .active_navigation_turn(scroll_top_row, at_full_tail)
                .map(|index| navigation_turns[index].message_id);
            let navigation_rail_snapshot = ConversationNavigationRailSnapshot {
                visible: navigation_rail_visible,
                turns: navigation_turns,
                viewport_height: f32::from(viewport_size.height),
                active_turn,
                reset_generation: self.navigation_rail_reset_generation.get(),
                theme_is_dark: Theme::current(cx).is_dark,
            };
            if self.navigation_rail.read(cx).snapshot != navigation_rail_snapshot {
                self.navigation_rail.update(cx, |rail, cx| {
                    rail.set_snapshot(navigation_rail_snapshot, cx)
                });
            }
            self.navigation_rail.clone().cached(
                StyleRefinement::default()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
        });
        let transcript_focus = self.transcript_focus.clone();
        let theme = Theme::current(cx);
        let status_marker_float = self.render_floating_status_markers(&transcript_rows, &theme, cx);
        let floating_chip_row_visible =
            status_marker_float.is_some() || self.action_suggestion_row_visible(cx);
        let in_boss_chat = self.transcript_boss_chat_key().is_some();
        let reading_space = if in_boss_chat { self.boss_ui.chat_reading.space } else { Pixels::ZERO };
        let new_messages = (in_boss_chat && scroll_to_bottom_visible
            && self.boss_ui.chat_reading.next_below.get().is_some())
            .then(|| {
                let focus = self.transcript_control_focus("boss-next-message", cx);
                div()
                    .id("boss-next-message")
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(32.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border(hairline())
                    .border_color(theme.border_strong)
                    .bg(theme.composer)
                    .ui_text(TextRole::Compact)
                    .text_color(theme.text)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.bg(theme.raised))
                    .child(tr!("boss.chat_new_messages"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.jump_to_next_boss_message(cx);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.jump_to_next_boss_message(cx);
                            cx.stop_propagation();
                        }
                    }))
            });
        let scroll_to_bottom = scroll_to_bottom_visible.then(|| {
            let focus = self.transcript_control_focus("transcript-scroll-to-bottom", cx);
            div()
                .id("transcript-scroll-to-bottom-layer")
                .absolute()
                .left_0()
                .bottom(if floating_chip_row_visible {
                    px(TRANSCRIPT_SUGGESTION_CLEARANCE)
                } else {
                    px(8.0)
                })
                .w_full()
                .flex()
                .justify_center()
                .gap(px(6.))
                .children(new_messages)
                .child(
                    div()
                        .id("transcript-scroll-to-bottom")
                        .debug_selector(|| "transcript-scroll-to-bottom".into())
                        .track_focus(&focus)
                        .tab_index(0)
                        .size(px(32.0))
                        .rounded_full()
                        .border(hairline())
                        .border_color(theme.border_strong)
                        .bg(theme.composer)
                        .shadow_xs()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_default()
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.raised))
                        .active(|style| style.bg(theme.overlay_strong))
                        .child(icon("icons/arrow-down.svg", 16.0, theme.text))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scroll_transcript_to_bottom(cx);
                            cx.stop_propagation();
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.scroll_transcript_to_bottom(cx);
                                cx.stop_propagation();
                            }
                        })),
                )
        });
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .key_context("Transcript")
            .track_focus(&transcript_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if matches!(event.keystroke.key.as_str(), "up" | "down" | "pageup" | "pagedown" | "home" | "end") {
                    this.boss_ui.chat_reading.waiting = None;
                }
            }))
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, _| {
                this.boss_ui.chat_reading.waiting = None;
                if let Some(id) = this.transcript_session_id()
                    && let Some(view) = this.transcript_views.get_mut(&id)
                {
                    view.record_scroll(event.delta.pixel_delta(px(20.0)).y);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.boss_ui.chat_reading.waiting = None;
                    window.focus(&this.transcript_focus, cx);
                }),
            )
            // Painted before any row, so the frame's selection registry holds
            // exactly the text elements this frame put on screen, in order.
            .child(md::render::frame_reset(self.transcript_selection.clone()))
            .child(
                list(transcript_rows, move |index, window, cx| {
                    entity
                        .upgrade()
                        .map(|entity| {
                            entity.update(cx, |this, cx| {
                                this.transcript_row(index, navigation_rail_fits, window, cx)
                            })
                        })
                        .unwrap_or_else(|| div().into_any_element())
                })
                .size_full()
                .pb(end_space + reading_space),
            )
            // Rows dissolve into the column surface just above the composer
            // while more content waits below the fold.
            .child(scrollbar::edge_fade(
                scrollbar_handle.clone(),
                scrollbar::FadeEdge::Bottom,
                theme.surface,
            ))
            .children(navigation_rail)
            .children({
                let strip = daemon_request.into_iter()
                    .chain(employee_requests)
                    .collect::<Vec<_>>();
                (!strip.is_empty()).then(|| {
                    div()
                        .id("transcript-top-strip")
                        .debug_selector(|| "transcript-top-strip".into())
                        .absolute()
                        .top(px(8.0))
                        .left_0()
                        .right_0()
                        .px(px(20.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children(strip)
                })
            })
            .children(scroll_to_bottom)
            .children(status_marker_float)
            .child(if self.transcript_boss_chat_key().is_some() {
                let bar = self.boss_ui.chat_reading.scrollbar(scrollbar_handle, end_space);
                scrollbar::vertical(&bar, &self.transcript_scrollbar).into_any_element()
            } else {
                scrollbar::vertical(&scrollbar_handle, &self.transcript_scrollbar).into_any_element()
            })
            .child(self.transcript_selection_input())
            // Paints after the selection's listener canvas so annotation hit
            // tests see this frame's registry. Bubble listeners run in reverse
            // paint order, so the annotation handlers fire first — the drag
            // check reads `spans`, which a real drag has already populated.
            .child(self.transcript_annotation_input(cx))
            .children(search_bar)
            .children(annotation_offer)
            .children(annotation_editor)
            .children(annotation_tooltip)
            .children(annotation_ref_tooltip)
            .children(commit_popover)
            .into_any_element()
    }

    /// The daemon-owned `agentRenameSelf`/`agentProposeArchive` request,
    /// pinned to the top of the transcript viewport. It is an overlay, not a
    /// row — scrolling and turn folds can never hide it — and it stays until
    /// the user answers or the daemon settles the request, whichever happens
    /// first.
    pub(super) fn render_daemon_request(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session_id = self.attention_session_id()?;
        let permission = self
            .attention_runtime()?
            .pending_daemon_request
            .as_ref()?
            .clone();
        Some(
            div()
                .id("daemon-request-layer")
                .child(self.daemon_request_card(session_id, &permission, None, cx))
                .into_any_element(),
        )
    }

    /// A daemon request's options card, shared by the selected session's
    /// pinned request and a supervisor's inline employee card. Actions are
    /// bound to the owning session and request id.
    fn daemon_request_card(
        &self,
        session_id: Uuid,
        permission: &PendingPermission,
        attribution: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let request_id = permission.request_id.clone();
        // Escape answers with the first deny option — a real response, not
        // a hide, so the parked CLI call settles instead of hanging on a
        // card that is no longer reachable.
        let deny_option = permission
            .options
            .iter()
            .find(|option| !option.allow)
            .map(|option| option.id.clone());
        let mut buttons = div().flex().items_center().gap(px(8.0)).mt(px(10.0));
        for option in &permission.options {
            let request_id = request_id.clone();
            let option_id = option.id.clone();
            let allow = option.allow;
            let focus = self.transcript_control_focus(
                format!(
                    "daemon-request-{session_id}-{}-{}",
                    permission.request_id, option.id
                ),
                cx,
            );
            buttons = buttons.child(
                div()
                    .id(SharedString::from(format!(
                        "daemon-request-{session_id}-{}-{}",
                        permission.request_id, option.id
                    )))
                    .debug_selector(|| {
                        format!(
                            "daemon-option-{session_id}-{}-{}",
                            permission.request_id, option.id
                        )
                    })
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(13.0))
                    .rounded(px(9.0))
                    .border(hairline())
                    .border_color(if allow {
                        theme.inverse
                    } else {
                        theme.border_strong
                    })
                    .flex()
                    .items_center()
                    .cursor_default()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(allow, |element| {
                        element
                            .bg(theme.inverse)
                            .text_color(theme.on_inverse)
                            .hover(|element| element.opacity(0.9))
                    })
                    .when(!allow, |element| {
                        element
                            .text_color(theme.text_secondary)
                            .hover(|element| element.bg(theme.overlay).text_color(theme.text))
                    })
                    .active(|element| element.opacity(0.8))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(SharedString::from(
                        option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| option.label.clone()),
                    ))
                    .on_activation(cx, move |this, _, cx| {
                        this.respond_daemon_request(
                            session_id,
                            request_id.clone(),
                            option_id.clone(),
                            cx,
                        );
                    }),
            );
        }
        let deny_request_id = request_id.clone();
        div()
            .id(SharedString::from(format!(
                "daemon-request-{session_id}-{}",
                permission.request_id
            )))
            .w_full()
            .max_w(px(CONTENT_MAX_WIDTH))
            .mx_auto()
            .p(px(12.0))
            .rounded(px(15.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.raised)
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && let Some(option_id) = deny_option.clone()
                {
                    this.respond_daemon_request(session_id, deny_request_id.clone(), option_id, cx);
                    cx.stop_propagation();
                }
            }))
            .children(attribution)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon("icons/alert.svg", 13.0, theme.warning))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from(
                                permission
                                    .title_i18n
                                    .as_ref()
                                    .map(waku_client::WireTranslation::render)
                                    .unwrap_or_else(|| permission.title.clone()),
                            )),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "daemon-request-detail-{session_id}-{}",
                        permission.request_id
                    )))
                    .mt(px(8.0))
                    .max_h(px(92.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.inset)
                    .font_family(crate::fonts::current(cx).code)
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .text_color(theme.text_secondary)
                    .whitespace_normal()
                    .child(SharedString::from(
                        permission
                            .detail_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| permission.detail.clone()),
                    )),
            )
            .child(buttons)
    }

    /// The free-text field an employee question card edits, created lazily
    /// per session — the shared `user_input_answer` belongs to the selected
    /// session's card, so each employee's mounts its own.
    fn employee_answer_input(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(input) = self.employee_input_answers.get(&session_id) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .accessibility_label(tr!("a11y.answer"))
                .placeholder(tr!("user_input.other_placeholder"))
        });
        cx.subscribe(
            &input,
            move |this: &mut Self, input, event: &InputEvent, cx| match event {
                InputEvent::Submit(answer) => {
                    this.submit_user_input_custom_answer(session_id, answer.clone(), cx);
                }
                InputEvent::Edited => {
                    let answer = input.read(cx).content().to_owned();
                    this.update_user_input_custom_answer(session_id, answer, cx);
                }
                InputEvent::Focus
                | InputEvent::BackspaceOnEmpty
                | InputEvent::InlineAtomClicked(_)
                | InputEvent::InlineAtomActivated(_) => {}
            },
        )
        .detach();
        self.employee_input_answers
            .insert(session_id, input.clone());
        input
    }

    fn request_attribution(
        &self,
        session: Uuid,
        name: &str,
        job: &str,
        permission: bool,
        lane: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let attribution = self.employee_attribution(name, job, cx);
        let Some(state) = self
            .transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
        else {
            return attribution;
        };
        let theme = Theme::current(cx);
        let request = state.chat_requests.iter().find(|request| {
            request.coordinator_session == Some(session) || request.employees.contains(&session)
        });
        let project = request.and_then(|request| self.boss_chat_context_label(request.project_id));
        let reply = request.and_then(|request| {
            let index = *self.boss_ui.chat_reading.prompts.get(&request.id)?;
            let prompt = state.chat_prompts.get(index)?;
            let key = self.transcript_boss_chat_key()?;
            let target = waku_protocol::boss_chat::ReplyTarget {
                event_id: prompt.id,
                appearance_id: prompt.id,
            };
            Some(self.chat_reply_control(
                key,
                target,
                format!("boss-permission-reply-{session}-{lane}"),
                &prompt.text,
                &theme,
                cx,
            ))
        });
        let (symbol, label) = if permission {
            ("icons/lock.svg", tr!("boss.chat_permission"))
        } else {
            ("icons/circle-help.svg", tr!("boss.chat_blocker"))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(sp(13.0))
                    .text_color(theme.warning)
                    .child(icon(symbol, 14.0, theme.warning))
                    .child(label)
                    .when_some(project, |row, project| {
                        row.child(
                            div()
                                .truncate()
                                .text_color(theme.text_secondary)
                                .child(project),
                        )
                    }),
            )
            .child(attribution)
            .children(reply)
    }

    fn boss_session_needs_input(&self, session: Uuid) -> bool {
        self.runtimes.get(&session).is_some_and(|runtime| {
            runtime.pending_daemon_request.is_some()
                || runtime.pending_user_input.is_some()
                || runtime.pending_computer_approval.is_some()
                || runtime.pending_permission.is_some()
        })
    }

    /// Live provider approvals can arrive before a request status update.
    pub(super) fn boss_request_display_status(
        &self,
        request: &waku_protocol::boss_chat::Request,
    ) -> waku_protocol::boss_chat::RequestStatus {
        use waku_protocol::boss_chat::RequestStatus;
        if request.status == RequestStatus::Active
            && request.coordinator_session.iter()
                .chain(request.employees.iter().skip(request.current_employees_from))
                .any(|&session| self.boss_session_needs_input(session))
        {
            return RequestStatus::Blocked;
        }
        request.status
    }

    /// Pending approvals an employee's supervisor can answer without
    /// leaving this transcript — rendered as pinned overlay cards like the
    /// daemon request, so an ask never hides behind a scroll position or a
    /// task switch. Each card names its employee and binds its actions to
    /// the employee session's own runtime, so the answer resolves the
    /// original request wherever it was raised.
    pub(super) fn render_employee_requests(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(selected) = self.transcript_session_id() else {
            return Vec::new();
        };
        // Answer fields for requests that settled or vanished go with them.
        let keep: HashSet<Uuid> = self
            .employee_input_answers
            .keys()
            .copied()
            .filter(|session_id| {
                self.runtimes
                    .get(session_id)
                    .is_some_and(|runtime| runtime.pending_user_input.is_some())
            })
            .collect();
        self.employee_input_answers
            .retain(|session_id, _| keep.contains(session_id));
        // The Boss chat also owns attention from its request coordinators
        // and their employees. Other transcripts keep their own supervisor's
        // requests.
        let mut participants: Vec<(Uuid, String, String)> = Vec::new();
        let mut seen = HashSet::new();
        let reader = &self.boss_ui.chat_reading;
        for (key, state) in &self.boss_ui.states {
            let coordinator_rows = if state.session_id == Some(selected)
                && reader.indexed_state == Some((*key, state.revision, state.chat_appearances.len()))
            {
                reader.coordinators.as_slice()
            } else {
                &[]
            };
            let coordinators: HashSet<_> = coordinator_rows.iter().map(|&(id, _)| id).collect();
            for &(session_id, index) in coordinator_rows {
                if !self.boss_session_needs_input(session_id) || !seen.insert(session_id) {
                    continue;
                }
                let request = &state.chat_requests[index];
                let job_title = reader.prompts.get(&request.id)
                    .and_then(|&index| state.chat_prompts.get(index))
                    .map(|prompt| crate::model::truncate_chars(prompt.text.trim(), 100))
                    .unwrap_or_default();
                participants.push((session_id, state.identity.name.clone(), job_title));
            }
            for employee in &state.employees {
                if employee.expired()
                    || (employee.supervisor_id != selected
                        && !coordinators.contains(&employee.supervisor_id))
                    || !seen.insert(employee.session_id)
                {
                    continue;
                }
                participants.push((
                    employee.session_id,
                    employee.identity.name.clone(),
                    employee.job_title.clone(),
                ));
            }
        }
        let mut cards: Vec<AnyElement> = Vec::new();
        for (session_id, name, job_title) in participants {
            let Some(runtime) = self.runtimes.get(&session_id) else {
                continue;
            };
            let daemon = runtime.pending_daemon_request.clone();
            // One interactive card per employee — the same precedence the
            // session's own composer lane gives a pending question, a
            // computer approval, then a provider permission.
            enum Primary {
                Questions(PendingUserInput),
                Computer(PendingComputerApproval),
                Permission(PendingPermission),
            }
            let primary = runtime
                .pending_user_input
                .clone()
                .map(Primary::Questions)
                .or_else(|| {
                    runtime
                        .pending_computer_approval
                        .clone()
                        .map(Primary::Computer)
                })
                .or_else(|| runtime.pending_permission.clone().map(Primary::Permission));
            if daemon.is_none() && primary.is_none() {
                continue;
            }
            if let Some(permission) = daemon {
                let attribution = self.request_attribution(session_id, &name, &job_title, true, "daemon", cx);
                cards.push(
                    self.daemon_request_card(session_id, &permission, Some(attribution), cx)
                        .into_any_element(),
                );
            }
            let Some(primary) = primary else {
                continue;
            };
            let attribution = self.request_attribution(session_id, &name, &job_title, !matches!(primary, Primary::Questions(_)), "primary", cx);
            let card = match primary {
                Primary::Questions(pending) => {
                    let input = self.employee_answer_input(session_id, window, cx);
                    self.render_user_input(session_id, pending, input, Some(attribution), cx)
                        .into_any_element()
                }
                Primary::Computer(pending) => self
                    .render_computer_permission(session_id, &pending, Some(attribution), cx)
                    .into_any_element(),
                Primary::Permission(pending) => self
                    .permission_request_card(session_id, &pending, Some(attribution), cx)
                    .into_any_element(),
            };
            // The card floats over transcript rows — keep its clicks out of
            // the selection surface the way the daemon request does.
            cards.push(
                div()
                    .id(SharedString::from(format!("employee-request-{session_id}")))
                    .debug_selector(|| format!("employee-request-{session_id}"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card)
                    .into_any_element(),
            );
        }
        cards
    }

    pub(super) fn scroll_transcript_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.boss_ui.chat_reading.waiting = None;
        self.boss_ui.chat_reading.space = Pixels::ZERO;
        if let Some(session_id) = self.transcript_session_id()
            && let Some(view) = self.transcript_views.get_mut(&session_id)
        {
            if view.has_more_after {
                self.load_transcript_jump(TranscriptJump::End, cx);
                return;
            }
            view.navigation_request = None;
        }
        self.transcript_landing = None;
        self.sync_transcript_rows();
        self.pin_transcript_to_tail();
        cx.notify();
    }

    /// Re-engage tail following from wherever the transcript sits now.
    ///
    /// What actually survives a growing reply is GPUI's past-the-end anchor,
    /// not the follow flag: `scroll_to_end` parks the list on `item_count`, and
    /// the layout walks backwards from there, so the last row's bottom stays
    /// against the viewport as that row grows. The flag alone only re-pins in
    /// the phase where the anchor's end space has already collapsed to zero —
    /// while that space remains, re-arming it would hold the sent prompt at
    /// the viewport top and yank a reader who just scrolled to the bottom
    /// back up the transcript.
    pub(super) fn pin_transcript_to_tail(&self) {
        self.transcript_anchor_following
            .set(tail_rejoin_follows_anchor(
                self.transcript_anchor.get().is_some(),
                self.transcript_anchor_end_space.get(),
            ));
        self.active_transcript_rows().scroll_to_end();
        self.transcript_is_scrolled.set(false);
    }

    /// Copy the transcript's text selection.
    ///
    /// This is the fallback leg of the copy shortcut: the composer holds focus almost
    /// always, so it handles the keystroke first and propagates when it has
    /// nothing selected of its own.
    pub(super) fn copy_selection_action(
        &mut self,
        _: &CopySelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.big_picture.rush_session_id().is_some() {
            if let Some(item) = self
                .transcript_selection
                .selection
                .borrow()
                .clipboard_item()
            {
                cx.write_to_clipboard(item);
            }
            return;
        }
        let reviewing_diff = self.right_panel_visible
            && self
                .right_panel_active_surface
                .and_then(|index| self.right_panel_surfaces.get(index))
                .is_some_and(|surface| matches!(surface, RightPanelSurface::Diff));
        let reviewing_background_work = self.right_panel_visible
            && self
                .right_panel_active_surface
                .and_then(|index| self.right_panel_surfaces.get(index))
                .is_some_and(|surface| matches!(surface, RightPanelSurface::BackgroundWork { .. }));
        let selected = reviewing_diff
            .then(|| {
                self.right_panel_diff_selection
                    .selection
                    .borrow()
                    .selected_text()
            })
            .flatten()
            .or_else(|| {
                reviewing_background_work
                    .then(|| {
                        self.state
                            .selected_session
                            .and_then(|session_id| self.background_work.get(&session_id))
                            .and_then(BackgroundWorkRegistry::selected_text)
                    })
                    .flatten()
            })
            .map(ClipboardItem::new_string)
            .or_else(|| {
                // The visible lane's registry — its rows paint into a
                // separate selection state from the session column's.
                self.active_right_panel_surface()
                    .and_then(|surface| match surface {
                        RightPanelSurface::SideChat(session_id) => {
                            self.side_chat_views.get(session_id)
                        }
                        _ => None,
                    })
                    .and_then(|view| view.selection.selection.borrow().clipboard_item())
            })
            .or_else(|| {
                // The scratchpad owns the column while it's up — its
                // registry holds this frame's scratchpad text.
                self.voice_scratchpad_visible()
                    .then(|| {
                        self.selected_voice_scratchpad().and_then(|scratchpad| {
                            scratchpad.selection.selection.borrow().clipboard_item()
                        })
                    })
                    .flatten()
            })
            .or_else(|| self.toast_selection.selection.borrow().clipboard_item())
            .or_else(|| self.skills_selection.selection.borrow().clipboard_item())
            .or_else(|| {
                self.transcript_selection
                    .selection
                    .borrow()
                    .clipboard_item()
            });
        match selected {
            Some(item) => cx.write_to_clipboard(item),
            None => cx.propagate(),
        }
    }

    /// Shared chip links and clipboard payloads for every user-message surface.
    pub(super) fn message_atom_markdown_ctx<'a>(
        &self,
        ctx: md::render::Ctx<'a>,
        message: &Message,
        cx: &Context<Self>,
    ) -> md::render::Ctx<'a> {
        if message.role != MessageRole::User || message.atoms.is_empty() {
            return ctx;
        }
        let atoms = Rc::new(message.atoms.clone());
        let tooltip_atoms = atoms.clone();
        let message_id = message.id;
        let waku = cx.entity().downgrade();
        let links = self.markdown_link_handler.clone();
        ctx.with_pasted_text_payloads(atoms.clone())
            .with_link_handler(Rc::new(move |url, window, cx| {
                if let Some(index) = url.strip_prefix(md::render::PASTED_TEXT_LINK_PREFIX) {
                    if let Some((index, atom)) = index
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| atoms.get(index).map(|atom| (index, atom)))
                    {
                        let _ = waku.update(cx, |this, cx| {
                            this.open_sent_pasted_text(message_id, index, atom.payload.clone(), cx);
                        });
                    }
                } else {
                    links(url, window, cx);
                }
            }))
            .with_link_tooltip(Rc::new(move |url, window, cx| {
                let index = url
                    .strip_prefix(md::render::PASTED_TEXT_LINK_PREFIX)?
                    .parse::<usize>()
                    .ok()?;
                let atom = tooltip_atoms.get(index)?;
                Some(composer::pasted_text_tooltip(
                    composer::pasted_text_preview(&atom.payload).into(),
                )(window, cx))
            }))
    }

    /// A full-size canvas that installs the frame's selection mouse listeners.
    /// One set for the whole transcript: the registry already knows every
    /// painted element's geometry, so per-element listeners would be
    /// redundant. Its bounds mark the selectable region — see
    /// [`md::render::install_selection_input`].
    fn transcript_selection_input(&self) -> impl IntoElement {
        let selection = self.transcript_selection.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal).id,
            move |_, region, window, _| {
                // ⌥-click selects the pressed line and opens the annotation
                // editor — or reopens an existing highlight's editor when the
                // click lands on one; ⌥-drag annotates a custom range. The
                // action is ⌘L either way, fired on mouse-up once the
                // selection settles.
                md::render::install_selection_input(
                    region,
                    window,
                    &selection,
                    Some(Box::new(AddToChat)),
                )
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(super) fn toast_selection_input(&self) -> impl IntoElement {
        let selection = self.toast_selection.clone();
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
    }
}

impl Render for ConversationNavigationRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.snapshot.visible {
            return div().into_any_element();
        }
        let theme = Theme::current(cx);
        let turns = self.snapshot.turns.clone();
        let turn_count = turns.len();
        let viewport_height = self.snapshot.viewport_height;
        if turn_count == 0 {
            return div().into_any_element();
        }
        let rail_height = navigation_rail_height(turn_count, viewport_height);
        if rail_height <= 0.0 {
            return div().into_any_element();
        }
        let rail_top = (viewport_height - rail_height).max(0.0) / 2.0;
        // The rail keeps a true one-to-one scroll position for every turn. Its
        // `ListState` only asks the builder for visible ticks plus overdraw, so
        // hover and scroll work remain bounded by the viewport even for a very
        // long conversation.
        let emphasized_turn = self.hovered_turn.or_else(|| {
            window
                .last_input_was_keyboard()
                .then_some(self.focused_turn)
                .flatten()
        });
        let emphasized_turn_index =
            emphasized_turn.and_then(|message_id| self.turn_indexes.get(&message_id).copied());
        let active_turn_index = self
            .snapshot
            .active_turn
            .and_then(|message_id| self.turn_indexes.get(&message_id).copied());
        let visual_state = NavigationRailVisualState { emphasized_turn };
        let previous_visual_state = self.visual_state;
        if previous_visual_state != visual_state {
            self.transition_from = previous_visual_state;
            self.visual_state = visual_state;
            self.animation_generation = self.animation_generation.wrapping_add(1);
        }
        let transition_from = self.transition_from;
        let from_emphasized_turn_index = transition_from
            .emphasized_turn
            .and_then(|message_id| self.turn_indexes.get(&message_id).copied());
        let animation_generation = self.animation_generation;
        let entity = cx.entity().downgrade();
        let turn_list_state = self.turn_list_state.clone();
        let tick_list = list(turn_list_state.clone(), move |turn_index, window, cx| {
            entity
                .upgrade()
                .map(|entity| {
                    entity.update(cx, |this, cx| {
                        this.render_navigation_rail_tick(
                            turn_index,
                            from_emphasized_turn_index,
                            emphasized_turn_index,
                            active_turn_index,
                            animation_generation,
                            window,
                            cx,
                        )
                    })
                })
                .unwrap_or_else(|| div().into_any_element())
        })
        .size_full();

        let (show_top_fade, show_bottom_fade) = navigation_rail_fade_visibility(
            self.turn_list_state.scroll_px_offset_for_scrollbar().y,
            self.turn_list_state.max_offset_for_scrollbar().y,
        );
        let transparent_surface = theme.surface.opacity(0.0);

        let rail = div()
            .id("conversation-navigation-rail")
            .absolute()
            .left(px(NAVIGATION_RAIL_LEFT))
            .top(px(rail_top))
            .w(px(NAVIGATION_RAIL_WIDTH))
            .h(px(rail_height))
            .relative()
            .overflow_hidden()
            .tab_index(0)
            .tab_group()
            .tab_stop(false)
            // The rail is an independent scroll surface over the transcript.
            // Its list handles the wheel first; stop the same gesture here so
            // it never falls through to the transcript, including when the
            // rail is already at either end.
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(tick_list)
            .when(show_top_fade, |rail| {
                rail.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(NAVIGATION_RAIL_FADE_HEIGHT))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(theme.surface, 0.0),
                            linear_color_stop(transparent_surface, 1.0),
                        )),
                )
            })
            .when(show_bottom_fade, |rail| {
                rail.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w_full()
                        .h(px(NAVIGATION_RAIL_FADE_HEIGHT))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(transparent_surface, 0.0),
                            linear_color_stop(theme.surface, 1.0),
                        )),
                )
            });

        let preview = emphasized_turn_index.map(|turn_index| {
            let turn = &turns[turn_index];
            let scroll_top = -self.turn_list_state.scroll_px_offset_for_scrollbar().y;
            let preview_height = 126.0;
            let max_preview_top = (viewport_height - preview_height - 12.0).max(12.0);
            let preview_top = (rail_top + turn_index as f32 * NAVIGATION_RAIL_TURN_HEIGHT
                - f32::from(scroll_top)
                + NAVIGATION_RAIL_TURN_HEIGHT / 2.0
                - preview_height / 2.0)
                .clamp(12.0, max_preview_top);
            div()
                .absolute()
                .left(px(NAVIGATION_RAIL_LEFT
                    + NAVIGATION_RAIL_WIDTH
                    + NAVIGATION_RAIL_CONTENT_GAP))
                .top(px(preview_top))
                .w(px(320.0))
                .max_h(px(preview_height))
                .overflow_hidden()
                .rounded(px(17.0))
                .border(hairline())
                .border_color(theme.border_subtle)
                .bg(theme.raised)
                .shadow_lg()
                .px(px(15.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(sp(14.0))
                        .line_height(sp(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(turn.prompt.clone())),
                )
                .when(!turn.response.is_empty(), |preview| {
                    preview.child(
                        div()
                            .w_full()
                            .max_h(px(60.0))
                            .overflow_hidden()
                            .whitespace_normal()
                            .text_size(sp(13.0))
                            .line_height(sp(20.0))
                            .text_color(theme.text_tertiary)
                            .child(SharedString::from(turn.response.clone())),
                    )
                })
        });

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(rail)
            .children(preview)
            .into_any_element()
    }
}

impl ConversationNavigationRail {
    #[allow(clippy::too_many_arguments)]
    fn render_navigation_rail_tick(
        &mut self,
        turn_index: usize,
        from_emphasized_turn_index: Option<usize>,
        emphasized_turn_index: Option<usize>,
        active_turn_index: Option<usize>,
        animation_generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(turn) = self.snapshot.turns.get(turn_index) else {
            return div().into_any_element();
        };
        let message_id = turn.message_id;
        let theme = Theme::current(cx);
        let focus_handle = self.navigation_rail_focus_handle(message_id, window, cx);
        let from_width = NAVIGATION_RAIL_TICK_WIDTH
            * navigation_rail_scale(turn_index, from_emphasized_turn_index);
        let to_width =
            NAVIGATION_RAIL_TICK_WIDTH * navigation_rail_scale(turn_index, emphasized_turn_index);
        let prominent =
            active_turn_index == Some(turn_index) || emphasized_turn_index == Some(turn_index);
        let tick_color = if prominent {
            if theme.is_dark {
                rgb(0xFFFFFF).into()
            } else {
                theme.text
            }
        } else {
            theme.text_ghost.opacity(NAVIGATION_RAIL_INACTIVE_OPACITY)
        };
        let click_focus = focus_handle.clone();
        let animation_id = SharedString::from(format!(
            "conversation-navigation-tick-animation-{message_id}-{animation_generation}"
        ));
        let tick = div()
            .h(px(NAVIGATION_RAIL_TICK_HEIGHT))
            .rounded_full()
            .bg(tick_color)
            .with_animation(
                animation_id,
                Animation::new(NAVIGATION_RAIL_ANIMATION_DURATION).with_easing(ease_out_quint()),
                move |element, delta| element.w(px(from_width + (to_width - from_width) * delta)),
            );

        div()
            .id(SharedString::from(format!(
                "conversation-navigation-turn-hit-{message_id}"
            )))
            .w(px(NAVIGATION_RAIL_WIDTH))
            .h(px(NAVIGATION_RAIL_TURN_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .cursor_default()
            .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                if *hovering {
                    this.hovered_turn = Some(message_id);
                } else if this.hovered_turn == Some(message_id) {
                    this.hovered_turn = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                click_focus.focus(window, cx);
                this.activate_turn(message_id, cx);
            }))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "conversation-navigation-turn-focus-{message_id}"
                    )))
                    .w(px(NAVIGATION_RAIL_TICK_WIDTH + 4.0))
                    .h(px(8.0))
                    .ml(px(-2.0))
                    .pl(px(2.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .track_focus(&focus_handle)
                    .tab_index(turn_index as isize)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .on_key_down(cx.listener(move |this, event, window, cx| {
                        this.navigation_rail_key_down(message_id, event, window, cx);
                    }))
                    .child(tick),
            )
            .into_any_element()
    }

    fn navigation_rail_focus_handle(
        &mut self,
        message_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        if let Some(focus_handle) = self.focus_handles.get(&message_id).cloned() {
            return focus_handle;
        }

        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, move |this: &mut Self, _, cx| {
            this.focused_turn = Some(message_id);
            cx.notify();
        })
        .detach();
        cx.on_blur(&focus_handle, window, move |this: &mut Self, _, cx| {
            if this.focused_turn == Some(message_id) {
                this.focused_turn = None;
            }
            cx.notify();
        })
        .detach();
        self.focus_handles.insert(message_id, focus_handle.clone());
        focus_handle
    }

    fn navigation_rail_key_down(
        &mut self,
        message_id: Uuid,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let turns = &self.snapshot.turns;
        let turn_count = turns.len();
        if turn_count == 0 {
            return;
        }
        let Some(turn_index) = self.turn_indexes.get(&message_id).copied() else {
            return;
        };

        let target_turn = match event.keystroke.key.as_str() {
            "up" => Some(turn_index.saturating_sub(1)),
            "down" => Some((turn_index + 1).min(turn_count - 1)),
            "home" => Some(0),
            "end" => Some(turn_count - 1),
            "enter" | "space" => {
                self.activate_turn(message_id, cx);
                cx.stop_propagation();
                return;
            }
            _ => None,
        };
        let Some(target_turn) = target_turn else {
            return;
        };
        self.turn_list_state.scroll_to_reveal_item(target_turn);
        let target_message_id = turns[target_turn].message_id;
        let focus_handle = self.navigation_rail_focus_handle(target_message_id, window, cx);
        focus_handle.focus(window, cx);
        cx.notify();
        cx.stop_propagation();
    }

    fn activate_turn(&self, message_id: Uuid, cx: &mut Context<Self>) {
        if let Some(waku) = &self.waku {
            let _ = waku.update(cx, |waku, cx| {
                waku.scroll_to_navigation_turn(message_id, cx)
            });
        }
    }
}

impl Waku {
    pub(super) fn scroll_to_navigation_turn(&mut self, message_id: Uuid, cx: &mut Context<Self>) {
        self.boss_ui.chat_reading.waiting = None;
        self.boss_ui.chat_reading.opening_landing = None;
        let target = self
            .navigation_turns()
            .iter()
            .find(|turn| turn.message_id == message_id)
            .cloned();
        let Some(target) = target else { return };
        if let Some(id) = self.transcript_session_id()
            && let Some(view) = self.transcript_views.get_mut(&id)
        {
            view.navigation_request = None;
        }
        if let Some(row_index) = target.row_index {
            self.transcript_anchor_following.set(false);
            self.active_transcript_rows().scroll_to(ListOffset {
                item_ix: row_index,
                offset_in_item: Pixels::ZERO,
            });
            self.transcript_is_scrolled.set(true);
            cx.notify();
        } else if let Some(session_id) = self
            .transcript_session()
            .filter(|session| {
                session
                    .messages
                    .iter()
                    .any(|message| message.id == message_id)
            })
            .map(|session| session.id)
        {
            self.reveal_transcript_match(
                &PendingTranscriptMatch {
                    session_id,
                    message_id,
                    query: String::new(),
                },
                cx,
            );
            cx.notify();
        } else {
            self.load_transcript_jump(TranscriptJump::Turn(message_id), cx);
        }
    }

    /// ⌘⌥↑: land on the turn boundary above the scroll top.
    pub(super) fn go_to_previous_turn_action(
        &mut self,
        _: &GoToPreviousTurn,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_page.is_some() {
            return;
        }
        self.sync_transcript_rows();
        let turns = self.navigation_turns();
        let scroll = self.active_transcript_rows().logical_scroll_top();
        let Some(active) = self.active_navigation_turn(scroll.item_ix, false) else {
            return;
        };
        let target = if turns.iter().all(|turn| turn.row_index.is_some()) {
            previous_navigation_turn_index(
                &turns
                    .iter()
                    .filter_map(|turn| turn.row_index)
                    .collect::<Vec<_>>(),
                scroll.item_ix,
                scroll.offset_in_item == Pixels::ZERO,
            )
            .unwrap_or(active)
        } else if turns[active].row_index == Some(scroll.item_ix)
            && scroll.offset_in_item == Pixels::ZERO
        {
            active.saturating_sub(1)
        } else {
            active
        };
        self.scroll_to_navigation_turn(turns[target].message_id, cx);
    }

    /// ⌘⌥↓: the first turn boundary below the scroll top, or the pinned
    /// tail once no turn remains — the press doubles as "back to live".
    pub(super) fn go_to_next_turn_action(
        &mut self,
        _: &GoToNextTurn,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_page.is_some() {
            return;
        }
        self.sync_transcript_rows();
        let turns = self.navigation_turns();
        let scroll = self.active_transcript_rows().logical_scroll_top();
        let target = if turns.iter().all(|turn| turn.row_index.is_some()) {
            next_navigation_turn_index(
                &turns
                    .iter()
                    .filter_map(|turn| turn.row_index)
                    .collect::<Vec<_>>(),
                scroll.item_ix,
            )
        } else {
            self.active_navigation_turn(scroll.item_ix, false)
                .map(|active| {
                    if turns[active]
                        .row_index
                        .is_some_and(|row| row > scroll.item_ix)
                    {
                        active
                    } else {
                        active + 1
                    }
                })
        };
        if let Some(turn) = target.and_then(|index| turns.get(index)) {
            self.scroll_to_navigation_turn(turn.message_id, cx);
        } else {
            self.scroll_transcript_to_bottom(cx);
        }
    }

    /// Open or close one turn-block disclosure, holding the reader's place.
    ///
    /// Re-measuring the row changes its height, and a bottom-aligned list keeps
    /// its pixel offset across that change — which lands the viewport past the
    /// end of the content and shows nothing until you scroll. Capturing the
    /// logical position before the change and restoring it after keeps the row
    /// exactly where it was.
    fn toggle_block_disclosure(
        &mut self,
        block_index: usize,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self),
    ) {
        self.pin_transcript_for_disclosure();
        apply(self);
        // `remeasure_transcript_block` preserves the reader's scroll position
        // across the row's height change on its own.
        self.remeasure_transcript_block(block_index);
        cx.notify();
    }

    fn keep_activity_visible(&mut self, session_id: Uuid, block_index: usize) {
        let Some(turn) = self
            .state
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.transcript_blocks.get(block_index))
            .and_then(|block| block.turn_id)
        else {
            return;
        };
        if self.transcript_session_id() == Some(session_id) {
            self.expanded_turns.insert(turn);
        } else if let Some(view) = self.side_chat_views.get_mut(&session_id) {
            view.expanded_turns.insert(turn);
        }
    }

    pub(super) fn toggle_activities(
        &mut self,
        session_id: Uuid,
        block_index: usize,
        member: Uuid,
        current: bool,
        cx: &mut Context<Self>,
    ) {
        if !current {
            self.keep_activity_visible(session_id, block_index);
        }
        if self.transcript_session_id() != Some(session_id) {
            let row_kind = TranscriptRowKind::TurnBlock(block_index);
            let Some(view) = self.side_chat_views.get_mut(&session_id) else {
                return;
            };
            view.expanded_activity_blocks.insert(member, !current);
            let row_index = view.kinds.1.iter().position(|kind| *kind == row_kind);
            if let Some(row_index) = row_index {
                let scroll_top = view.rows.logical_scroll_top();
                view.rows.remeasure_items(row_index..row_index + 1);
                view.rows.scroll_to(scroll_top);
            }
            cx.notify();
            return;
        }
        self.toggle_block_disclosure(block_index, cx, |this| {
            this.activities_expanded.insert(member, !current);
        });
    }

    pub(super) fn toggle_activity_item(
        &mut self,
        session_id: Uuid,
        id: Uuid,
        current: bool,
        cx: &mut Context<Self>,
    ) {
        let block_index = if self.transcript_session_id() == Some(session_id) {
            self.selected_transcript_blocks()
                .iter()
                .position(|block| block.activities.iter().any(|activity| activity.id == id))
        } else {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .and_then(|session| {
                    session
                        .transcript_blocks
                        .iter()
                        .position(|block| block.activities.iter().any(|activity| activity.id == id))
                })
        };
        let Some(block_index) = block_index else {
            return;
        };
        if !current {
            self.keep_activity_visible(session_id, block_index);
        }
        if self.transcript_session_id() != Some(session_id) {
            let row_kind = TranscriptRowKind::TurnBlock(block_index);
            self.expanded_activity_items.insert(id, !current);
            if current {
                self.activity_diffs.borrow_mut().remove(&id);
                self.activity_diff_viewports.borrow_mut().remove(&id);
            }
            if let Some(view) = self.side_chat_views.get_mut(&session_id) {
                let row_index = view.kinds.1.iter().position(|kind| *kind == row_kind);
                if let Some(row_index) = row_index {
                    let scroll_top = view.rows.logical_scroll_top();
                    view.rows.remeasure_items(row_index..row_index + 1);
                    view.rows.scroll_to(scroll_top);
                }
            }
            cx.notify();
            return;
        }
        // Opening an activity on a windowed session schedules its lazy field
        // reads — the head clip already renders, the range read fills the
        // rest. Collected ahead because the closure cannot borrow `cx`.
        let lazy_fields: Vec<_> = if current {
            Vec::new()
        } else {
            self.transcript_views
                .get(&session_id)
                .map(|view| {
                    view.payloads
                        .keys()
                        .filter(|(entry_id, _)| *entry_id == id)
                        .map(|(_, field)| *field)
                        .collect()
                })
                .unwrap_or_default()
        };
        self.toggle_block_disclosure(block_index, cx, |this| {
            this.expanded_activity_items.insert(id, !current);
            if current {
                // Collapsed: the rows would only be rebuilt from the same
                // changes if it reopens, so do not keep them alive for every
                // edit the session ever made.
                this.activity_diffs.borrow_mut().remove(&id);
                this.activity_diff_viewports.borrow_mut().remove(&id);
            }
        });
        for field in lazy_fields {
            self.ensure_transcript_payload(session_id, id, field, cx);
        }
    }

    /// Opens a file a tool changed in the right panel's viewer.
    ///
    /// Sits inside a row that toggles on click, so it stops the press from
    /// reaching that toggle, and answers the keyboard on its own.
    fn render_activity_open_file_button(
        &self,
        id: String,
        path: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.transcript_control_focus(id.clone(), cx);
        let key_path = path.clone();
        div()
            .id(SharedString::from(id))
            .track_focus(&focus)
            .tab_index(0)
            .size(px(20.0))
            .flex_none()
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .focus_visible(|button| button.bg(theme.focus_highlight()))
            .hover(|button| button.bg(theme.overlay_strong))
            .child(icon(
                "icons/file-bottom-left-arrow.svg",
                14.0,
                theme.text_ghost,
            ))
            .tooltip(Tooltip::text(tr!("activity.open_file")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_activity_file(&path, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.open_activity_file(&key_path, cx);
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }

    /// Diff rows for an expanded file-change activity, built on first sight and
    /// held until the activity collapses or its changes are replaced.
    fn activity_diff_rows(&self, activity: &ActivityItem) -> Rc<activity_diff::Diff> {
        if let Some(diff) = self.activity_diffs.borrow().get(&activity.id) {
            return diff.clone();
        }
        let diff = Rc::new(activity_diff::build(activity));
        self.activity_diffs
            .borrow_mut()
            .insert(activity.id, diff.clone());
        diff
    }

    pub(super) fn toggle_turn_fold(
        &mut self,
        turn_id: Uuid,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        self.pin_transcript_for_disclosure();
        let scroll_top = self.active_transcript_rows().logical_scroll_top();
        let previous_kinds = self.transcript_row_kinds.borrow().clone();
        let anchor_kind = previous_kinds.get(scroll_top.item_ix).copied();
        if expanded {
            self.expanded_turns.remove(&turn_id);
        } else {
            self.expanded_turns.insert(turn_id);
        }
        self.transcript_anchor_following.set(false);
        self.splice_transcript_rows_after_visibility_change(&previous_kinds);

        let next_kinds = self.transcript_row_kinds.borrow();
        let anchored_target =
            anchor_kind.and_then(|kind| next_kinds.iter().position(|candidate| *candidate == kind));
        let target = anchored_target.or_else(|| {
            next_kinds.iter().position(
                |kind| matches!(kind, TranscriptRowKind::TurnFold(id, _) if *id == turn_id),
            )
        });
        drop(next_kinds);
        if let Some(item_ix) = target {
            self.active_transcript_rows().scroll_to(ListOffset {
                item_ix,
                offset_in_item: if anchored_target.is_some() {
                    scroll_top.offset_in_item
                } else {
                    Pixels::ZERO
                },
            });
            self.transcript_is_scrolled.set(true);
        }
        cx.notify();
    }

    /// A single transcript row, self-centered to the content column so the
    /// list can measure it at its true wrap width. Current-turn reasoning and
    /// activity blocks are anchored at the exact boundary between assistant
    /// text segments where their provider events arrived.
    pub(super) fn user_message_action_for_message(
        &self,
        message_index: usize,
    ) -> Option<UserMessageAction> {
        let session = self.transcript_session()?;
        let message = session.messages.get(message_index)?;
        if message.role != MessageRole::User
            || message.hidden
            || !matches!(session.status, SessionStatus::Idle | SessionStatus::Failed)
        {
            return None;
        }
        let turn_id = message.turn_id?;
        let turn = session.turns.iter().find(|turn| turn.id == turn_id)?;
        if !session.provider.supports_conversation_rollback() {
            return None;
        }
        // A steer joins the running turn as another user message. Rewinding
        // restores the turn's checkpoint and resubmits the prompt that opened
        // it, so only that prompt can carry the affordance.
        if !message_opens_turn(&session.messages, message_index) {
            return None;
        }
        let retained_turn_count = turn.turn_count.saturating_sub(1);
        // Cache only — the ref lives in git, and this runs for every visible
        // user message on every frame. `prefetch_checkpoint_refs` fills the
        // cache off-thread and notifies.
        if !self
            .checkpoint_ref_cache
            .borrow()
            .get(&(session.id, retained_turn_count))
            .copied()
            .unwrap_or(false)
        {
            return None;
        }
        let rollback_turns = session.provider_turns_after(retained_turn_count);
        if rollback_turns > 0 && session.provider_cursor.is_none() {
            return None;
        }
        Some(UserMessageAction {
            session_id: session.id,
            message_id: message.id,
            turn_count: turn.turn_count,
        })
    }

    /// Forget cached checkpoint-ref existence after refs changed. The next
    /// transcript frame schedules a fresh background prefetch.
    pub(super) fn invalidate_checkpoint_refs(&self) {
        self.checkpoint_ref_cache.borrow_mut().clear();
        self.checkpoint_ref_generation
            .set(self.checkpoint_ref_generation.get().wrapping_add(1));
    }

    /// Resolve the selected session's checkpoint refs on the background
    /// executor — one `git for-each-ref` per session per invalidation — and
    /// cache which retained turn counts have one. The rewind affordance
    /// appears once the result lands and notifies.
    fn prefetch_checkpoint_refs(&self, cx: &mut Context<Self>) {
        let Some(session) = self.transcript_session() else {
            return;
        };
        let generation = self.checkpoint_ref_generation.get();
        if self.checkpoint_ref_prefetch.get() == Some((session.id, generation)) {
            return;
        }
        let Some(project_path) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let session_id = session.id;
        let retained_turn_counts = session
            .turns
            .iter()
            .map(|turn| turn.turn_count.saturating_sub(1))
            .collect::<Vec<_>>();
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            return;
        };
        self.checkpoint_ref_prefetch
            .set(Some((session_id, generation)));
        cx.spawn(async move |this, cx| {
            let existing = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::SessionTurnRefs {
                        cwd: project_path,
                        session_id,
                    }) {
                        Ok(waku_client::WorkspaceResult::TurnRefs { turn_counts }) => {
                            turn_counts.into_iter().collect::<HashSet<_>>()
                        }
                        Ok(_) | Err(_) => HashSet::new(),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.checkpoint_ref_generation.get() != generation {
                    return;
                }
                let mut cache = this.checkpoint_ref_cache.borrow_mut();
                for turn_count in retained_turn_counts {
                    cache.insert((session_id, turn_count), existing.contains(&turn_count));
                }
                drop(cache);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn assistant_message_action_for_message(
        &self,
        message_index: usize,
    ) -> Option<AssistantMessageAction> {
        let session = self.transcript_session()?;
        let message = session.messages.get(message_index)?;
        if message.role != MessageRole::Assistant
            || assistant_response_footer_index(session, message_index) != Some(message_index)
            || !matches!(session.status, SessionStatus::Idle | SessionStatus::Failed)
            || !session.provider.supports_conversation_fork()
            || session
                .provider_cursor
                .as_ref()
                .is_none_or(|cursor| cursor.provider() != session.provider)
        {
            return None;
        }
        let turn_id = message.turn_id?;
        let turn = session
            .turns
            .iter()
            .find(|turn| turn.id == turn_id && turn.provider_turn_started)?;
        let pending_turn = self.response_fork_preparations.get(&session.id).copied();
        Some(AssistantMessageAction {
            session_id: session.id,
            turn_count: turn.turn_count,
            enabled: pending_turn.is_none(),
            preparing: pending_turn == Some(turn.turn_count),
        })
    }

    /// `metrics` rescaled to the user's UI and code font size settings.
    pub(super) fn scaled_markdown_metrics(&self, metrics: MarkdownMetrics) -> MarkdownMetrics {
        metrics.scaled(self.state.ui_font_size, self.state.code_font_size)
    }

    /// Mono text scale for plain tool-output sections: the code font size
    /// itself, the way every dedicated code surface takes it.
    fn activity_mono_text(&self) -> (f32, f32) {
        let size = self.state.code_font_size;
        (size, (size * 1.5 * 2.0).round() / 2.0)
    }

    /// The markdown render context for one transcript row. Element keys are
    /// scoped to the row, so a virtualized remount recreates the same keys and
    /// an in-progress selection survives scrolling. `session` is the task the
    /// row belongs to — a side chat's own id, not the selected parent's — so
    /// the code-block run control lands in the right workspace, and
    /// `code_run_message` the row's message so a boss chat's run resolves
    /// the project from the turn that produced it. `selection` is the
    /// surface's own registry — the transcript's, or a side chat's.
    pub(super) fn markdown_ctx<'a>(
        &self,
        row: String,
        palette: &'a MarkdownPalette,
        metrics: MarkdownMetrics,
        animate_streaming: bool,
        session: Option<Uuid>,
        code_run_message: Option<Uuid>,
        selection: &TranscriptSelection,
        cx: &App,
    ) -> MarkdownCtx<'a> {
        let ctx = MarkdownCtx::new(row, palette, metrics, selection.clone())
            .with_families(crate::fonts::current(cx))
            .with_math_enabled(self.state.render_math)
            .with_guided_reading(self.guided_reading())
            .with_link_handler(self.markdown_link_handler.clone())
            .with_file_ref_items(self.markdown_file_menu_items.clone())
            .with_commit_ref_items(self.markdown_commit_menu_items.clone())
            .with_link_items(self.markdown_link_menu_items.clone())
            .with_streaming_animation(animate_streaming);
        // A desktop PTY only opens on a local workspace — a remote
        // session's blocks keep the copy control alone. A boss chat
        // archives into history sessions, which count here too.
        if session
            .and_then(|id| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == id)
            })
            .and_then(|session| self.workspace_path_for_session(session))
            .is_some_and(|workspace| !self.is_remote_path(workspace))
        {
            ctx.with_code_run(
                session,
                code_run_message,
                self.markdown_code_run_handler.clone(),
            )
        } else {
            ctx
        }
    }

    /// The menu handle for `id`, created on first use.
    ///
    /// Every menu holds the composer's *visual* focus while it is open, so
    /// opening one never looks like it defocused the input — the composer owns
    /// real focus almost all the time, and the menu has to take it to see keys.
    pub(super) fn menu_handle(
        &self,
        id: impl Into<SharedString>,
        cx: &mut App,
    ) -> ContextMenuHandle {
        self.menu_handle_with(id, cx, |_, _, _| {})
    }

    /// [`Self::menu_handle`] with an extra toggle observer, run after the
    /// composer's. `extra` is only consulted the first time a given id is seen.
    pub(super) fn menu_handle_with(
        &self,
        id: impl Into<SharedString>,
        cx: &mut App,
        extra: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> ContextMenuHandle {
        let id = id.into();
        if let Some(handle) = self.menus.borrow().get(&id) {
            return handle.clone();
        }
        let composer = self.composer.clone();
        let handle = ContextMenuHandle::new(cx)
            .on_toggle(move |open, window, cx| {
                composer.update(cx, |composer, cx| {
                    if open {
                        composer.preserve_visual_focus_for_context_menu(window, cx);
                    } else {
                        composer.release_visual_focus_for_context_menu(window, cx);
                    }
                });
            })
            .on_toggle(extra);
        self.menus.borrow_mut().insert(id, handle.clone());
        handle
    }

    /// Align transcript gutter markers with the message's first rendered line.
    fn message_marker_geometry(&self, message: &Message) -> (f32, f32) {
        let geometry = (|| {
            let content = message.visible_content();
            if matches!(
                message.notice.as_ref(),
                Some(TranscriptNotice::Status { .. })
            ) {
                Some((8.0, 16.0)) // notice row padding + centered text line
            } else if message.role == MessageRole::Assistant {
                let heading_level = content
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .and_then(|line| {
                        let hashes = line.chars().take_while(|ch| *ch == '#').count();
                        (1..=6)
                            .contains(&hashes)
                            .then(|| line[hashes..].starts_with(' ').then_some(hashes as u8))
                            .flatten()
                    });
                heading_level.map_or_else(
                    || {
                        Some((
                            4.0,
                            self.scaled_markdown_metrics(MarkdownMetrics::BODY)
                                .line_height,
                        ))
                    },
                    |level| {
                        let metrics = self.scaled_markdown_metrics(MarkdownMetrics::BODY);
                        let scale = match level {
                            1 => 1.45,
                            2 => 1.28,
                            3 => 1.14,
                            4 => 1.05,
                            _ => 1.0,
                        };
                        let size = (metrics.text_size * scale).round();
                        let line_height = (size * 1.42).round();
                        Some((4.0 + if level <= 2 { 4.0 } else { 0.0 }, line_height))
                    },
                )
            } else {
                None
            }
        })();
        geometry.unwrap_or((
            4.0,
            self.scaled_markdown_metrics(MarkdownMetrics::BODY)
                .line_height,
        ))
    }

    pub(super) fn transcript_row(
        &mut self,
        index: usize,
        navigation_rail_fits: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = self.transcript_row_kinds.borrow().get(index).copied();
        match kind {
            Some(TranscriptRowKind::HistoryBoundary) => {
                let Some(session_id) = self.transcript_session_id() else {
                    return div().into_any_element();
                };
                return self.render_transcript_history_boundary(session_id, false, cx);
            }
            Some(TranscriptRowKind::FutureBoundary) => {
                let Some(session_id) = self.transcript_session_id() else {
                    return div().into_any_element();
                };
                return self.render_transcript_history_boundary(session_id, true, cx);
            }
            _ => self.transcript_content_row(index, index, navigation_rail_fits, window, cx),
        }
    }

    fn transcript_content_row(
        &mut self,
        index: usize,
        content_index: usize,
        navigation_rail_fits: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let palette = MarkdownPalette::from_theme(&theme);
        let composer = self.composer.clone();
        let waku = cx.entity().downgrade();
        let boss_chat_key = self.transcript_boss_chat_key();
        // Both from the cache `sync_transcript_rows` refreshed at the top of
        // this frame. Recomputing the row list here would rebuild the whole
        // transcript's row kinds — several allocations proportional to the
        // session — once for every visible row, every frame.
        let (
            row_count,
            kind,
            boss_padding,
            starts_followup_turn,
            opening_trigger,
            follows_opening_trigger,
        ) = {
            let cached = self.transcript_row_kinds.borrow();
            let kinds = cached.as_slice();
            let kind = kinds
                .get(content_index)
                .copied()
                .unwrap_or(TranscriptRowKind::Message(index));
            let session = self.transcript_session();
            let boss_padding = boss_chat_key.map(|key| {
                let previous = index.checked_sub(1).and_then(|i| cached.get(i)).copied();
                self.boss_chat_top_padding(
                    key,
                    previous,
                    cached.get(index).copied().unwrap_or(kind),
                )
            });
            let starts_followup_turn = boss_chat_key.is_none() && session.is_some_and(|session| {
                row_starts_followup_turn(session, kinds, content_index)
                    || boss_trigger_starts_followup_turn(session, kind)
            });
            let is_opening_trigger = |candidate: TranscriptRowKind| {
                let TranscriptRowKind::BossTrigger(anchor) = candidate else {
                    return false;
                };
                session
                    .and_then(|session| boss_trigger_boundary(session, anchor))
                    .is_some_and(|boundary| {
                        boundary == crate::model::ReportTriggerBoundary::Opening
                    })
            };
            let opening_trigger = is_opening_trigger(kind);
            let follows_opening_trigger = content_index
                .checked_sub(1)
                .and_then(|previous| kinds.get(previous))
                .is_some_and(|previous| is_opening_trigger(*previous));
            (
                cached.len(),
                kind,
                boss_padding,
                starts_followup_turn,
                opening_trigger,
                follows_opening_trigger,
            )
        };
        let response_turn_id = self
            .transcript_session()
            .and_then(|session| response_row_turn_id(session, kind));
        let boss_message_id = match kind {
            TranscriptRowKind::Message(index) => self
                .transcript_session()
                .and_then(|session| session.messages.get(index))
                .map(|message| message.id),
            TranscriptRowKind::BossChatContext(id) => Some(id),
            _ => None,
        };
        let reader = &self.boss_ui.chat_reading;
        let settled = boss_message_id.filter(|id| reader.settled_cards.contains(id));
        let collapsed = settled.is_some_and(|id| !reader.expanded_cards.contains(&id));
        let hide_event_details = collapsed && settled.is_some_and(|id| reader.events.contains_key(&id));
        let boss_header = self.boss_chat_header(kind, &theme, cx)
            .map(|header| div().when(!hide_event_details, |row| row.pb(px(BOSS_CHAT_GROUP_GAP))).child(header));
        let card_id = boss_message_id.filter(|id| {
            boss_chat_key.is_some() && !self.boss_chat_row_positions.borrow().hidden_request_cards.contains(id)
        });
        let boss_routing_notice =
            card_id.and_then(|id| self.boss_chat_routing_notice(id, kind, &theme, cx));
        let started_boss_outcomes = card_id.filter(|_| !collapsed)
            .map(|id| self.boss_chat_started_outcomes(id, &theme, cx))
            .unwrap_or_default();
        let inner = match kind {
            _ if hide_event_details => div().into_any_element(),
            TranscriptRowKind::BossChatContext(id) if self.boss_context_is_quote(id) => {
                self.boss_quote(id, &theme, window, cx)
            }
            TranscriptRowKind::BossChatContext(id)
                if self.boss_context_event(id).is_some_and(|event| {
                    matches!(event.content, waku_protocol::boss_chat::EventContent::Planning { .. })
                }) =>
            {
                self.render_boss_planning_work(id, &theme, cx)
            }
            TranscriptRowKind::BossUnreadDivider(_) => unread_divider(&theme).into_any_element(),
            TranscriptRowKind::BossChatDeliverable(id) => {
                self.render_chat_deliverable(id, &theme, cx)
            }
            | TranscriptRowKind::HistoryBoundary
            | TranscriptRowKind::FutureBoundary => div().into_any_element(),
            TranscriptRowKind::Message(_) | TranscriptRowKind::PendingPrompt(_)
            | TranscriptRowKind::BossChatContext(_) => self
                .transcript_session()
                .and_then(|session| {
                    if let TranscriptRowKind::BossChatContext(id) = kind {
                        return Some((self.boss_context_message(id)?, None, session.provider));
                    }
                    let message_index = match kind {
                        TranscriptRowKind::Message(index) => Some(index),
                        _ => None,
                    };
                    let message = self.transcript_prompt_message(session, kind)?;
                    Some((message.clone(), message_index, session.provider))
                })
                .map(|(message, message_index, provider)| {
                    if self
                        .landing_operations
                        .get(&message.id)
                        .is_some_and(|entry| entry.operation.transcript_session.is_some())
                        || self.git_panel_operation.as_ref().is_some_and(|op| {
                            op.id == message.id
                                && op.pending == git_panel::GitPanelPending::Landing
                                && op.transcript_session.is_some()
                        })
                    {
                        return self.render_landing_status(message.id, &message.content, cx);
                    }
                    if let Some(card) = self.render_boss_event_card(&message, &theme, cx) {
                        let reply = self.boss_reply_button_for(
                            message.id, message.id, &message.content, &theme, cx,
                        );
                        if reply.is_none() {
                            return card;
                        }
                        let footer = render_message_footer(
                            &theme, &message, message.created_at, message.content.clone().into(),
                            self.copied_message_feedback.contains_key(&message.id), false,
                            BOSS_EVENT_GROUP.into(), false, false,
                            None, None, None, reply, cx.entity().downgrade(),
                        );
                        return div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(BOSS_CHAT_GROUP_GAP))
                            .child(card)
                            .child(footer)
                            .into_any_element();
                    }
                    let display_content = super::transcript::display_message_content(&message);
                    let copied = self.copied_message_feedback.contains_key(&message.id);
                    let (assistant_footer_copy_content, assistant_footer_time) = match message_index {
                        Some(index) => self.assistant_response_footer_cached(index),
                        None if matches!(kind, TranscriptRowKind::BossChatContext(_)) =>
                            (Some(display_content.clone().into()), Some(message.created_at)),
                        None => (None, None),
                    };
                    let assistant_message_action = message_index
                        .and_then(|index| self.assistant_message_action_for_message(index));
                    let user_message_action =
                        message_index.and_then(|index| self.user_message_action_for_message(index));
                    let message_edit_input = user_message_action.and_then(|action| {
                        self.message_edit
                            .as_ref()
                            .filter(|edit| {
                                edit.session_id == action.session_id
                                    && edit.message_id == action.message_id
                            })
                            .map(|edit| edit.input.clone())
                    });
                    let attachment_menus = (0..message.attachments.len())
                        .map(|index| {
                            self.menu_handle(
                                format!("message-{}-attachment-{index}", message.id),
                                cx,
                            )
                        })
                        .collect();
                    let attachment_images = message
                        .attachments
                        .iter()
                        .map(|attachment| {
                            if !attachment.is_image {
                                return None;
                            }
                            let Some(reference) = attachment.blob_reference.as_deref() else {
                                return None;
                            };
                            self.image_for_reference(
                                reference,
                                Some(&attachment.path),
                                Some(&attachment.name),
                                cx,
                            )
                        })
                        .collect();
                    let attachments_can_reveal = !self
                        .transcript_session_id()
                        .is_some_and(|id| self.is_remote_session(id));
                    let menu = self.menu_handle(format!("message-{}", message.id), cx);
                    let user_message_viewport = (message.role == MessageRole::User).then(|| {
                        self.user_message_viewports
                            .borrow_mut()
                            .entry(message.id)
                            .or_default()
                            .clone()
                    });
                    let user_message_expanded = message.role == MessageRole::User
                        && self.expanded_user_messages.contains(&message.id);
                    let user_message_expand_focus =
                        (message.role == MessageRole::User).then(|| {
                            self.user_message_expand_focuses
                                .borrow_mut()
                                .entry(message.id)
                                .or_insert_with(|| cx.focus_handle())
                                .clone()
                        });
                    let metrics =
                        self.scaled_markdown_metrics(if message.role == MessageRole::User {
                            MarkdownMetrics::USER_MESSAGE
                        } else {
                            MarkdownMetrics::BODY
                        });
                    let animate_streaming = message.streaming && !cx.reduce_motion();
                    let mut ctx = self
                        .markdown_ctx(
                            format!("message-{}", message.id),
                            &palette,
                            metrics,
                            animate_streaming,
                            self.transcript_session().map(|session| session.id),
                            Some(message.id),
                            &self.transcript_selection,
                            cx,
                        )
                        .with_context_menu(menu.clone())
                        // Structured notices carry SHAs too — the landed
                        // row's commits get the same link treatment.
                        .with_commit_refs(
                            message.role == MessageRole::Assistant || message.notice.is_some(),
                        );
                    ctx = self.message_atom_markdown_ctx(ctx, &message, cx);
                    if message.role == MessageRole::Assistant {
                        let reference_context = message
                            .reference_context
                            .clone()
                            .or_else(|| {
                                let turn = message.turn_id?;
                                self.transcript_reference_contexts.borrow().get(&turn).cloned()
                            })
                            .or_else(|| self.boss_event_reference_context(message.id));
                        ctx = ctx.with_reference_context(reference_context);
                    }
                    if message.role == MessageRole::User {
                        ctx = ctx
                            .with_file_link_root(
                                self.transcript_workspace_path()
                                    .map(std::path::Path::to_path_buf),
                            )
                            // Tables in a user bubble fade into its raised fill,
                            // not the transcript surface.
                            .with_surface(theme.raised);
                    }
                    // Planning chips paint the compass everywhere. On a
                    // boss surface — the chat, a planning session, a
                    // deliverable page — roster names in prose also chip
                    // with the member's avatar and a link to its chat;
                    // elsewhere a typed `@` chip still paints the face,
                    // just without the bare-name matching.
                    ctx = ctx.with_mention_glyphs(self.mention_glyphs());
                    if let Some(key) = self
                        .transcript_boss_chat_key()
                        .or_else(|| self.selected_surface_boss_key())
                    {
                        let (mentions, avatars) = self.boss_session_mentions(key);
                        if !mentions.is_empty() {
                            ctx = ctx.with_session_mentions(mentions, avatars);
                        }
                    } else {
                        let avatars = self.all_mention_avatars();
                        if !avatars.is_empty() {
                            ctx = ctx.with_session_mentions(Rc::default(), avatars);
                        }
                    }
                    if let Some(highlights) = self.transcript_search_highlights(message.id, message_index)
                    {
                        ctx = ctx.with_search_highlights(highlights);
                    }
                    // Replies may cite the annotations their prompt carried
                    // as "Annotation N"; the resolved set's size bounds which
                    // labels get the dotted-underline affordance.
                    if message.role == MessageRole::Assistant
                        && let Some(set) = self.annotation_ref_set(message.id)
                    {
                        ctx = ctx.with_annotation_labels(set.len());
                    }
                    // Human and assistant messages share the Markdown path.
                    // Parse only visible rows rather than doing work for every
                    // driver delta or every off-screen prompt.
                    let work_item_refs = (message.role == MessageRole::User)
                        .then(|| {
                            self.work_item_refs_for_content(
                                self.transcript_session()
                                    .and_then(|session| self.workspace_path_for_session(session)),
                                &display_content,
                            )
                        })
                        .unwrap_or_default();
                    let mut markdown = self.message_markdown.borrow_mut();
                    let view = matches!(message.role, MessageRole::User | MessageRole::Assistant)
                        .then(|| {
                            let view = markdown.entry(message.id).or_default();
                            view.set_transcript_text_with_atom_links(
                                &display_content,
                                message.streaming,
                                message.role == MessageRole::User,
                                !message.atoms.is_empty(),
                            );
                            &*view
                        });
                    let landed_push = match &message.notice {
                        Some(TranscriptNotice::Landed { base, .. }) => {
                            self.landed_push_for_base(base, cx)
                        }
                        _ => push_base::LandedPush::Hidden,
                    };
                    let landed_notice = matches!(
                        message.notice,
                        Some(TranscriptNotice::Landed { .. })
                    )
                    .then(|| LandedNoticeState {
                        expanded: self.expanded_landed_notices.contains(&message.id),
                        show_all: self.landed_notice_show_all.contains(&message.id),
                        header_focus: self
                            .transcript_control_focus(format!("landed-notice-{}", message.id), cx),
                        commits_focus: self
                            .transcript_control_focus(format!("landed-commits-{}", message.id), cx),
                        push: landed_push,
                        push_focus: self
                            .transcript_control_focus(format!("landed-push-{}", message.id), cx),
                        archive_session_id: self.transcript_session().and_then(|session| {
                            (session.archived_at.is_none() && !session.is_side_chat())
                                .then_some(session.id)
                        }),
                        archive_focus: self
                            .transcript_control_focus(format!("landed-archive-{}", message.id), cx),
                    });
                    let transfer_notice = self
                        .transcript_session()
                        .and_then(|session| self.transfer_notice_state(session, &message, cx));
                    let rendered = render_message(
                        MessageRender {
                            boss_chat: boss_chat_key.is_some(),
                            theme: &theme,
                            message: &message,
                            provider,
                            assistant_footer_copy_content,
                            assistant_footer_time,
                            copied,
                            show_response_token_speed: self.state.show_response_token_speed,
                            assistant_message_action,
                            user_message_action,
                            voice_briefing: self.message_voice_briefing_footer(message.id),
                            reply_button: self.boss_reply_button_for(
                                message.id, message.id, &display_content, &theme, cx,
                            ),
                            reply_reference: self.boss_reply_reference(message.id, &theme, cx),
                            user_message_viewport: user_message_viewport.as_ref(),
                            user_message_expanded,
                            user_message_expand_focus,
                            message_edit_input,
                            attachment_menus,
                            attachment_images,
                            pasted_text_attachments: (0..message.attachments.len())
                                .map(|index| self.pasted_text_attachment_view(message.id, index))
                                .collect(),
                            attachments_can_reveal,
                            assistant_body_override: boss_chat_key.and_then(|_| {
                                let request = self.boss_title_only_event_request(message.id, &display_content)?;
                                Some(self.boss_outcome_label(
                                    Some(request), format!("boss-outcome-body-{}", message.id),
                                    display_content.to_string(), &theme, cx,
                                ))
                            }),
                            markdown: view,
                            display_content: &display_content,
                            work_item_refs,
                            ctx: &ctx,
                            menu,
                            sent_by_task_link: message
                                .sent_by_task
                                .filter(|id| self.sent_by_task_openable(*id)),
                            sent_by_boss: message.sent_by_task.and_then(|id| {
                                self.boss_session_identity(id).map(|identity| {
                                    (self.boss_avatar(&identity, 18.0, cx), identity.name.clone())
                                })
                            }),
                            auto_prompt_rule: self
                                .enabled_auto_prompt_for_content(message.visible_content()),
                            waku,
                            composer,
                            landed_notice,
                            transfer_notice,
                        },
                        cx,
                    );
                    if animate_streaming && view.is_some_and(MarkdownView::is_fading) {
                        // Advance the dissolve from the shared pulse clock,
                        // not `request_animation_frame`: chunks land every
                        // stream commit, so a fade is active for essentially
                        // the whole response and a display-rate re-arm held
                        // the window at 120 Hz — and every one of those
                        // frames rebuilds each visible row. ~30 fps across a
                        // 120-400 ms dissolve is visually equivalent at a
                        // quarter of the redraws, the same trade the loaders
                        // make, and the lease parks once the last chunk
                        // settles. Leasing `current_view` (the transcript
                        // pane) keeps the tick from busting sibling islands.
                        motion::pulse_lease(window, cx);
                    }
                    if let Some(TranscriptNotice::BossAnswer { prompt, excerpt }) = &message.notice
                    {
                        let prompt = *prompt;
                        let focus = self
                            .transcript_control_focus(format!("boss-answer-{}", message.id), cx);
                        return div()
                            .w_full()
                            .min_w_0()
                            .border_l(hairline())
                            .border_color(theme.border_subtle)
                            .pl(px(12.0))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(BOSS_CHAT_GROUP_GAP))
                            .child(
                                div()
                                    .id(SharedString::from(format!("boss-answer-{}", message.id)))
                                    .track_focus(&focus)
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .max_w_full()
                                    .gap(px(6.0))
                                    .px(px(6.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .hover(|style| style.bg(theme.overlay))
                                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                                    .on_activation(cx, move |this, _, cx| {
                                        this.scroll_to_navigation_turn(prompt, cx);
                                    })
                                    .text_size(sp(12.0))
                                    .text_color(theme.text_secondary)
                                    .child(
                                        icon(
                                            "icons/arrow-up-right.svg",
                                            11.0,
                                            theme.text_secondary,
                                        )
                                        .flex_none(),
                                    )
                                    .child(div().flex_none().child(if excerpt.is_empty() {
                                        tr!("boss.answer_original_prompt")
                                    } else {
                                        tr!("boss.answer_in_reply_to")
                                    }))
                                    .when(!excerpt.is_empty(), |link| {
                                        link.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(SharedString::from(excerpt.clone())),
                                        )
                                    }),
                            )
                            .child(rendered)
                            .into_any_element();
                    }
                    rendered
                })
                .unwrap_or_else(|| div().into_any_element()),
            TranscriptRowKind::TurnBlock(block_index) => self
                .transcript_session()
                .and_then(|session| {
                    session.transcript_blocks.get(block_index).map(|block| {
                        self.render_activities_row(
                            session.id,
                            &block.activities,
                            block_index,
                            &theme,
                            window,
                            cx,
                        )
                    })
                })
                .unwrap_or_else(|| div().into_any_element()),
            TranscriptRowKind::TurnFold(turn_id, failures) => {
                self.render_turn_fold_row(turn_id, failures, &theme, cx)
            }
            TranscriptRowKind::ResponseFooter(turn_id, message_index) => {
                self.render_response_footer_row(turn_id, message_index, &theme, window, cx)
            }
            TranscriptRowKind::ChangedFiles(turn_id) => self
                .render_changed_files_row(turn_id, &theme, window, cx)
                .unwrap_or_else(|| div().into_any_element()),
            TranscriptRowKind::WorkingIndicator => self.render_working_indicator_row(&theme),
            TranscriptRowKind::QueuedEmployee => self.render_queued_employee_row(&theme, cx),
            TranscriptRowKind::BossTrigger(anchor) => {
                self.render_boss_trigger_row(anchor, &theme, cx)
            }
            TranscriptRowKind::CounselRecommendation(id) => {
                let session_id = self.transcript_session().map(|session| session.id);
                session_id
                    .map(|session_id| {
                        self.render_counsel_recommendation_row(session_id, id, &theme, cx)
                    })
                    .unwrap_or_else(|| div().into_any_element())
            }
        };
        let new_content_dot = self
            .transcript_new_content_dot
            .filter(|dot| {
                self.transcript_boss_chat_key().is_none() && navigation_rail_fits && {
                    matches!(kind, TranscriptRowKind::Message(message_index)
                    if self
                        .transcript_session()
                        .and_then(|session| session.messages.get(message_index))
                        .is_some_and(|message| message.id == dot.message_id))
                }
            })
            .and_then(|dot| {
                // Once the exit fade has run its course the dot unmounts, so a
                // row leaving and re-entering the viewport can't replay it.
                if dot
                    .fade_started
                    .is_some_and(|at| at.elapsed() >= NEW_CONTENT_DOT_FADE)
                {
                    return None;
                }
                // Follow the first rendered line, which may be a heading or
                // compact status notice rather than body-sized Markdown.
                let (top_inset, line_height) = self
                    .transcript_session()
                    .and_then(|session| {
                        session
                            .messages
                            .iter()
                            .find(|message| message.id == dot.message_id)
                    })
                    .map(|message| self.message_marker_geometry(message))
                    .unwrap_or((
                        4.0,
                        self.scaled_markdown_metrics(MarkdownMetrics::BODY)
                            .line_height,
                    ));
                let element = div()
                    .absolute()
                    .left(px(-(NEW_CONTENT_DOT_GAP + NEW_CONTENT_DOT_SIZE)))
                    .top(px(top_inset + (line_height - NEW_CONTENT_DOT_SIZE) / 2.0))
                    .size(px(NEW_CONTENT_DOT_SIZE))
                    .rounded_full()
                    .bg(theme.info);
                Some(if dot.fade_started.is_some() {
                    element
                        .with_animation(
                            "transcript-new-content-dot",
                            Animation::new(NEW_CONTENT_DOT_FADE),
                            |element, delta| element.opacity(1.0 - delta),
                        )
                        .into_any_element()
                } else {
                    element.into_any_element()
                })
            });
        // A landed search hit flashes its row once — the wash and ring fade
        // out under the flash's fade window. The overlay registers no
        // hitbox, so it never blocks the message's text selection or menu.
        let match_flash_overlay = self
            .transcript_match_flash
            .as_ref()
            .filter(|flash| {
                flash.armed_at.elapsed() < transcript_search::MATCH_FLASH_FADE
                    && self.transcript_session_id() == Some(flash.session_id)
                    && !cx.reduce_motion()
                    && matches!(kind, TranscriptRowKind::Message(row_message) if row_message == flash.message_index)
                    && self
                        .transcript_session()
                        .and_then(|session| session.messages.get(flash.message_index))
                        .is_some_and(|message| message.id == flash.message_id)
            })
            .map(|flash| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.0))
                    .border(px(1.0))
                    .border_color(theme.info)
                    .bg(theme.info.opacity(0.12))
                    .with_animation(
                        SharedString::from(format!(
                            "transcript-match-flash-{}",
                            flash.message_id
                        )),
                        Animation::new(transcript_search::MATCH_FLASH_FADE).with_easing(ease_out_quint()),
                        |element, delta| element.opacity(1.0 - delta),
                    )
                    .into_any_element()
            });
        let reply_destination = self.boss_ui.reply_highlight.as_ref().filter(|highlight| {
            Some(highlight.key) == boss_chat_key
                && self.boss_chat_row_positions.borrow().appearances
                    .get(&highlight.appearance) == Some(&index)
        });
        let reply_visibility_probe = reply_destination
            .filter(|highlight| highlight.hold.is_none())
            .map(|highlight| {
                let (key, appearance) = (highlight.key, highlight.appearance);
                let view = cx.weak_entity();
                // The list can paint a short transcript while its logical
                // scroll position is at the end. Check the painted row.
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        if bounds.intersects(&window.content_mask().bounds) {
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.start_visible_reply_highlight(key, appearance, cx);
                                });
                            });
                        }
                    },
                )
                .absolute()
                .inset_0()
            });
        let reply_highlight = reply_destination
            .filter(|highlight| highlight.hold.is_some())
            .and_then(|highlight| {
                let opacity = if let Some(fade) = highlight.fade_started {
                    let elapsed = fade.elapsed();
                    let duration = super::boss_history::REPLY_HIGHLIGHT_FADE;
                    if cx.reduce_motion() || elapsed >= duration {
                        return None;
                    }
                    motion::pulse_lease(window, cx);
                    1.0 - elapsed.as_secs_f32() / duration.as_secs_f32()
                } else {
                    1.0
                };
                Some(div()
                    .absolute()
                    .inset_0()
                    .rounded(px(6.0))
                    .border_l_2()
                    .border_color(theme.accent.opacity(0.65 * opacity))
                    .bg(theme.accent.opacity(0.10 * opacity)))
            });
        let mut row = div()
            .id(("transcript-row", index))
            .w_full()
            .flex()
            .justify_center()
            .px(px(CHAT_GUTTER))
            .py(px(8.0))
            .when(
                matches!(kind, TranscriptRowKind::ResponseFooter(_, _)),
                |element| element.pt(px(0.0)),
            )
            // An opening marker owns the turn boundary: the gap lands on it
            // alone, and it hugs the turn it woke.
            .when(opening_trigger, |element| element.pb(px(4.0)))
            .when(index == 0, |element| element.pt(px(22.0)))
            .when(starts_followup_turn, |element| {
                element.pt(px(FOLLOWUP_TURN_TOP_GAP))
            })
            .when_some(boss_padding, |element, top| {
                element.pt(px(top)).pb(px(0.0))
            })
            .when(follows_opening_trigger, |element| element.pt(px(0.0)))
            .when(index + 1 == row_count, |element| element.pb(px(22.0)))
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT_MAX_WIDTH))
                    .min_w_0()
                    .when_some(reply_visibility_probe, |column, probe| column.relative().child(probe))
                    .when_some(reply_highlight, |column, highlight| column.relative().child(highlight))
                    .when_some(new_content_dot, |column, dot| column.relative().child(dot))
                    .when(boss_chat_key.is_some(), |event| event.group(BOSS_EVENT_GROUP))
                    .children(boss_header)
                    .child(inner)
                    .children(boss_routing_notice)
                    .children(started_boss_outcomes.into_iter().map(|context| {
                        div().pt(px(BOSS_CHAT_GROUP_GAP)).child(Self::boss_event_header(
                            "icons/target.svg",
                            tr!("boss.outcome_started"),
                            context,
                            theme.text_secondary,
                            theme.event_background,
                            &theme,
                        ))
                    }))
                    .when_some(match_flash_overlay, |column, overlay| {
                        column.relative().child(overlay)
                    }),
            );
        if let Some(turn_id) = response_turn_id {
            let hover_target = (turn_id, kind);
            row = row.on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                let previous = this.hovered_response_row;
                if *hovering {
                    this.hovered_response_row = Some(hover_target);
                } else if previous == Some(hover_target) {
                    this.hovered_response_row = None;
                }
                if this.hovered_response_row != previous {
                    cx.notify();
                }
            }));
        }
        if boss_chat_key.is_some()
            && !cx.reduce_motion()
            && let TranscriptRowKind::BossChatContext(id) | TranscriptRowKind::BossChatDeliverable(id) =
                kind
            && let Some(started) = self.boss_ui.chat_reading.arrivals.get(&id)
        {
            let duration = super::boss::BOSS_CHAT_ARRIVAL_FADE;
            let elapsed = started.elapsed();
            if elapsed < duration {
                motion::pulse_lease(window, cx);
                let progress = elapsed.as_secs_f32() / duration.as_secs_f32();
                row = row.opacity(1.0 - (1.0 - progress).powi(2));
            }
        }
        row.into_any_element()
    }

    fn render_response_footer_row(
        &self,
        turn_id: Uuid,
        message_index: usize,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.transcript_session();
        let group_name = SharedString::from(format!("assistant-response-footer-{turn_id}"));
        let boss_chat = self.transcript_boss_chat_key().is_some();
        let mut column = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(if boss_chat { BOSS_CHAT_GROUP_GAP } else { 3.0 }))
            .group(group_name.clone());
        if let Some(changed_files) = self.render_changed_files_row(turn_id, theme, window, cx) {
            column = column.child(
                div()
                    .w_full()
                    .when(!boss_chat, |row| row.mb(px(3.0)))
                    .child(changed_files),
            );
        }
        let Some(message) = session
            .and_then(|session| session.messages.get(message_index))
            .cloned()
        else {
            return column.into_any_element();
        };
        let (copy_content, footer_time) = self.assistant_response_footer_cached(message_index);
        let Some(copy_content) = copy_content else {
            return column.into_any_element();
        };
        let copied = self.copied_message_feedback.contains_key(&message.id);
        let action = self.assistant_message_action_for_message(message_index);
        let force_visible = self
            .hovered_response_row
            .is_some_and(|(hovered_turn_id, _)| hovered_turn_id == turn_id);
        let footer = render_message_footer(
            theme,
            &message,
            footer_time.unwrap_or(message.created_at),
            copy_content,
            copied,
            self.state.show_response_token_speed,
            group_name,
            force_visible,
            false,
            action,
            None,
            self.message_voice_briefing_footer(message.id),
            self.boss_reply_button(message.id, message.visible_content(), theme, cx),
            cx.entity().downgrade(),
        );
        column
            .child(self.render_status_marker_footer(turn_id, footer, theme, window, cx))
            .into_any_element()
    }

    pub(super) fn toggle_changed_files(
        &mut self,
        turn_id: Uuid,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        self.pin_transcript_for_disclosure();
        if expanded {
            self.expanded_changed_files.remove(&turn_id);
        } else {
            self.expanded_changed_files.insert(turn_id);
        }
        self.remeasure_changed_files(turn_id);
        cx.notify();
    }

    /// A landed notice renders its card on its own `Message` row, so both of
    /// its disclosures remeasure that row.
    pub(super) fn toggle_landed_notice(&mut self, message_id: Uuid, cx: &mut Context<Self>) {
        self.pin_transcript_for_disclosure();
        if !self.expanded_landed_notices.remove(&message_id) {
            self.expanded_landed_notices.insert(message_id);
        }
        self.remeasure_notice_message(message_id);
        cx.notify();
    }

    pub(super) fn toggle_landed_notice_commits(
        &mut self,
        message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.pin_transcript_for_disclosure();
        if !self.landed_notice_show_all.remove(&message_id) {
            self.landed_notice_show_all.insert(message_id);
        }
        self.remeasure_notice_message(message_id);
        cx.notify();
    }

    /// Live state for a `TranscriptNotice::TransferReceived` row — `None`
    /// for every other notice. Quarantine gates file access (a skeleton
    /// session fails closed until its detail hydrates the flag), `show_all`
    /// lifts the folder listing's preview cap, and `image` starts the
    /// trusted thumbnail's background read on a cache miss.
    pub(super) fn transfer_notice_state(
        &self,
        session: &AgentSession,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<TransferNoticeState> {
        let Some(TranscriptNotice::TransferReceived {
            path,
            is_image,
            entries,
            ..
        }) = &message.notice
        else {
            return None;
        };
        let quarantined = session.quarantined || !session.detail_loaded;
        let can_open = !self.is_remote_session(session.id);
        let entry_focuses = entries
            .iter()
            .enumerate()
            .map(|(index, _)| {
                self.transcript_control_focus(format!("transfer-entry-{}-{index}", message.id), cx)
            })
            .collect();
        Some(TransferNoticeState {
            quarantined,
            session_id: session.id,
            can_open,
            show_all: self.transfer_notice_show_all.contains(&message.id),
            image: (*is_image && !quarantined && can_open)
                .then(|| self.local_image_for_path(path, cx))
                .flatten(),
            open_focus: self.transcript_control_focus(format!("transfer-open-{}", message.id), cx),
            reveal_focus: self
                .transcript_control_focus(format!("transfer-reveal-{}", message.id), cx),
            trust_focus: self
                .transcript_control_focus(format!("transfer-trust-{}", message.id), cx),
            entries_focus: self
                .transcript_control_focus(format!("transfer-entries-{}", message.id), cx),
            entry_focuses,
            image_focus: self
                .transcript_control_focus(format!("transfer-image-{}", message.id), cx),
        })
    }

    /// A transfer receipt's entry list lives on its own `Message` row, same
    /// remeasure path as the landed notice's disclosures.
    pub(super) fn toggle_transfer_notice_entries(
        &mut self,
        message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.pin_transcript_for_disclosure();
        if !self.transfer_notice_show_all.remove(&message_id) {
            self.transfer_notice_show_all.insert(message_id);
        }
        self.remeasure_notice_message(message_id);
        cx.notify();
    }

    fn remeasure_notice_message(&self, message_id: Uuid) {
        if let Some(message_index) = self.transcript_session().and_then(|session| {
            session
                .messages
                .iter()
                .position(|message| message.id == message_id)
        }) {
            self.remeasure_transcript_message(message_index);
        }
    }

    /// Track the pointer over a changed-files row. A dwell opens the row's
    /// diff preview; once open, gliding to a sibling row retargets the card
    /// immediately rather than closing and re-arming the delay.
    fn changed_files_diff_row_hovered(
        &mut self,
        turn_id: Uuid,
        path: String,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            let leaving = self
                .changed_files_diff_hover
                .as_ref()
                .is_some_and(|hover| hover.targets(turn_id, &path) && hover.row_hovered);
            if !leaving {
                return;
            }
            if let Some(hover) = self.changed_files_diff_hover.as_mut() {
                hover.row_hovered = false;
            }
            self.schedule_changed_files_diff_close(cx);
            return;
        }

        // While a scroll is fresh the rows under the pointer keep changing;
        // an open preview must not chase them. A preview that is still closed
        // falls through — the delayed open below waits out the scroll instead.
        if self
            .changed_files_diff_hover
            .as_ref()
            .is_some_and(|hover| hover.open)
            && self
                .transcript_last_wheel_scroll
                .get()
                .is_some_and(|at| at.elapsed() < CHANGED_FILES_DIFF_SCROLL_QUIET)
        {
            return;
        }

        self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
        let generation = self.changed_files_diff_generation;
        let mut retargeted_turn = None;
        match self.changed_files_diff_hover.as_mut() {
            Some(hover) if hover.open => {
                if !hover.targets(turn_id, &path) {
                    hover.turn_id = turn_id;
                    hover.path = path;
                    hover.scroll_handle = ScrollHandle::new();
                    retargeted_turn = Some(turn_id);
                }
                hover.row_hovered = true;
                hover.card_hovered = false;
            }
            _ => {
                self.changed_files_diff_hover = Some(ChangedFilesDiffHover {
                    turn_id,
                    path,
                    row_hovered: true,
                    card_hovered: false,
                    open: false,
                    scroll_handle: ScrollHandle::new(),
                    scrollbar: ScrollbarState::new(),
                });
            }
        }
        if let Some(turn_id) = retargeted_turn {
            self.ensure_changed_files_diff(turn_id, cx);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut delay = CHANGED_FILES_DIFF_OPEN_DELAY;
            loop {
                cx.background_executor().timer(delay).await;
                let Ok(wait) = this.update(cx, |this, cx| {
                    if this.changed_files_diff_generation != generation {
                        return None;
                    }
                    let Some(hover) = this.changed_files_diff_hover.as_mut() else {
                        return None;
                    };
                    if !hover.row_hovered || hover.open {
                        return None;
                    }
                    let quiet_remaining = this
                        .transcript_last_wheel_scroll
                        .get()
                        .and_then(|at| CHANGED_FILES_DIFF_SCROLL_QUIET.checked_sub(at.elapsed()));
                    if quiet_remaining.is_some() {
                        return quiet_remaining;
                    }
                    hover.open = true;
                    let turn_id = hover.turn_id;
                    this.ensure_changed_files_diff(turn_id, cx);
                    cx.notify();
                    None
                }) else {
                    break;
                };
                let Some(next_delay) = wait else { break };
                delay = next_delay;
            }
        })
        .detach();
    }

    /// The preview card keeps its row's hover alive while the pointer is on
    /// the card, and starts the close grace when it leaves.
    fn changed_files_diff_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let Some(hover) = self.changed_files_diff_hover.as_mut() else {
            return;
        };
        if hover.card_hovered == hovered {
            return;
        }
        hover.card_hovered = hovered;
        self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
        if !hovered {
            self.schedule_changed_files_diff_close(cx);
        }
    }

    /// Close the preview unless the pointer re-enters the row or the card
    /// within the grace period.
    fn schedule_changed_files_diff_close(&mut self, cx: &mut Context<Self>) {
        self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
        let generation = self.changed_files_diff_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(CHANGED_FILES_DIFF_CLOSE_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.changed_files_diff_generation != generation {
                    return;
                }
                let close = this
                    .changed_files_diff_hover
                    .as_ref()
                    .is_some_and(|hover| !hover.row_hovered && !hover.card_hovered);
                if close {
                    this.changed_files_diff_hover = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Fetch the hovered turn's diff once; every file row in its card reads
    /// the same parsed snapshot. Git, patch parsing, and syntax tokenization
    /// stay off the UI thread, and a superseded fetch cannot land over a
    /// cleared or restarted entry.
    fn ensure_changed_files_diff(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        if self.changed_files_diffs.contains_key(&turn_id) {
            return;
        }
        let Some((session_id, turn_count)) =
            self.transcript_session_for_turn(turn_id)
                .and_then(|session| {
                    session
                        .turns
                        .iter()
                        .find(|turn| turn.id == turn_id)
                        .map(|turn| (session.id, turn.turn_count))
                })
        else {
            return;
        };
        let Some(project_path) = self
            .transcript_workspace_path()
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };

        self.changed_files_diffs
            .insert(turn_id, ChangedFilesDiff::Loading);
        let source = ReviewDiffSource::LastTurn {
            session_id,
            turn_id,
            turn_count,
        };
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            self.changed_files_diffs.insert(
                turn_id,
                ChangedFilesDiff::Failed(tr!("errors.daemon_disconnected").into()),
            );
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::CollectReviewDiff {
                        cwd: project_path.clone(),
                        source: crate::review_diff::wire_source(source),
                    })? {
                        waku_client::WorkspaceResult::ReviewDiff { data } => {
                            let attrs = crate::gitattributes::load_for_paths(
                                &workspace,
                                &project_path,
                                crate::gitattributes::numstat_paths(&data.numstat),
                            );
                            let snapshot = crate::review_diff::parse_collected(
                                source,
                                &data.numstat,
                                &data.patch,
                                data.complete_context,
                                attrs.as_ref(),
                            );
                            let file_lines = changed_files_diff_file_lines(&snapshot);
                            Ok((snapshot, file_lines))
                        }
                        _ => anyhow::bail!("the daemon returned an invalid diff response"),
                    }
                })
                .await;
            waku.update(cx, |waku, cx| {
                if !matches!(
                    waku.changed_files_diffs.get(&turn_id),
                    Some(ChangedFilesDiff::Loading)
                ) {
                    return;
                }
                let state = match result {
                    Ok((snapshot, file_lines)) => ChangedFilesDiff::Ready {
                        snapshot: Arc::new(snapshot),
                        file_lines: Rc::new(file_lines),
                    },
                    Err(error) => ChangedFilesDiff::Failed(error.to_string().into()),
                };
                waku.changed_files_diffs.insert(turn_id, state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The immutable file delta captured when a response settles. Small
    /// summaries stay useful at a glance; larger ones disclose in place and
    /// always offer the complete per-turn list in the right panel.
    fn render_changed_files_row(
        &self,
        turn_id: Uuid,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.transcript_session()?;
        let Some(checkpoint) = session
            .turns
            .iter()
            .find(|turn| turn.id == turn_id)
            .and_then(|turn| turn.checkpoint.as_ref())
            .filter(|checkpoint| checkpoint.status == CheckpointStatus::Ready)
            .filter(|checkpoint| !checkpoint.files.is_empty())
        else {
            // The settled turn's capture is still running and holding a
            // queued send: show the card in a pending state so it explains
            // the wait and fills in place rather than popping in.
            return (self.blocked_checkpoint_turn(session.id) == Some(turn_id))
                .then(|| self.render_changed_files_pending_card(turn_id, theme));
        };

        let files = checkpoint.files.as_slice();
        let additions = checkpoint.additions;
        let deletions = checkpoint.deletions;
        let expanded = self.expanded_changed_files.contains(&turn_id);
        let visible_limit = if expanded {
            CHANGED_FILES_EXPANDED_LIMIT
        } else {
            CHANGED_FILES_PREVIEW_LIMIT
        };
        let visible_count = files.len().min(visible_limit);
        let can_expand = files.len() > CHANGED_FILES_PREVIEW_LIMIT;
        let clipped = expanded && files.len() > CHANGED_FILES_EXPANDED_LIMIT;

        let review_focus =
            self.transcript_control_focus(format!("changed-files-review-{turn_id}"), cx);
        let review = div()
            .id(SharedString::from(format!(
                "changed-files-review-{turn_id}"
            )))
            .track_focus(&review_focus)
            .tab_index(0)
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .border(hairline())
            .border_color(theme.border_strong)
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_default()
            .text_size(sp(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
            .active(|style| style.bg(theme.overlay))
            .child(icon("icons/file-diff.svg", 12.0, theme.text_tertiary))
            .child(tr_cow!("transcript.review_changes"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_turn_diff(turn_id, None, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.open_turn_diff(turn_id, None, cx);
                    cx.stop_propagation();
                }
            }));

        let title = if files.len() == 1 {
            tr!("transcript.changed_file", count = files.len())
        } else {
            tr!("transcript.changed_files", count = files.len())
        };
        let mut card = div()
            .id(SharedString::from(format!("changed-files-card-{turn_id}")))
            .w_full()
            .min_w_0()
            .rounded(px(15.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.overlay)
            .tab_index(0)
            .tab_group()
            .tab_stop(false)
            .overflow_hidden()
            .child(
                div()
                    .min_h(px(58.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(36.0))
                            .flex_none()
                            .rounded(px(11.0))
                            .bg(theme.overlay_strong)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/file-diff.svg", 16.0, theme.text_tertiary)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(sp(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(sp(12.5))
                                    .line_height(sp(14.0))
                                    .child(
                                        div()
                                            .text_color(theme.success)
                                            .child(format!("+{additions}")),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.danger)
                                            .child(format!("-{deletions}")),
                                    ),
                            ),
                    )
                    .child(review),
            );

        let mut file_rows = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_t(hairline())
            .border_color(theme.separator);
        for (index, file) in files.iter().take(visible_count).enumerate() {
            let preview_open = self
                .changed_files_diff_hover
                .as_ref()
                .is_some_and(|hover| hover.open && hover.targets(turn_id, &file.path));
            // The last row's hover fill reaches the card's rounded bottom edge
            // only when no expander row sits beneath it, and `overflow_hidden`
            // does not clip to a parent's corner radius.
            let last_row = index + 1 == visible_count && !can_expand;
            let hovered_path = file.path.clone();
            let click_path = file.path.clone();
            let key_path = file.path.clone();
            let row_focus = self
                .transcript_control_focus(format!("changed-file-row-{turn_id}-{}", file.path), cx);
            let mut row = div()
                .id(SharedString::from(format!(
                    "changed-file-row-{turn_id}-{}",
                    file.path
                )))
                .track_focus(&row_focus)
                .tab_index(0)
                .relative()
                .h(px(CHANGED_FILES_ROW_HEIGHT))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(last_row, |row| row.rounded_b(px(13.0)))
                .hover(|style| style.bg(theme.overlay_strong))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    this.changed_files_diff_row_hovered(
                        turn_id,
                        hovered_path.clone(),
                        *hovering,
                        cx,
                    );
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_turn_diff(turn_id, Some(click_path.clone()), cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.open_turn_diff(turn_id, Some(key_path.clone()), cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "changed-file-path-{turn_id}-{}",
                            file.path
                        )))
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .child(file.path.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(sp(12.5))
                        .text_color(theme.success)
                        .child(format!("+{}", file.additions)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(sp(12.5))
                        .text_color(theme.danger)
                        .child(format!("-{}", file.deletions)),
                );
            if preview_open {
                row = row.child(
                    self.render_changed_files_diff_preview(turn_id, file, theme, window, cx),
                );
            }
            file_rows = file_rows.child(row);
        }
        card = card.child(file_rows);

        if can_expand {
            let toggle_focus =
                self.transcript_control_focus(format!("changed-files-toggle-{turn_id}"), cx);
            let label = if expanded {
                tr!("transcript.show_fewer_files")
            } else {
                tr!(
                    "transcript.show_more_files",
                    count = files.len() - CHANGED_FILES_PREVIEW_LIMIT
                )
            };
            card = card.child(
                div()
                    .id(SharedString::from(format!(
                        "changed-files-toggle-{turn_id}"
                    )))
                    .track_focus(&toggle_focus)
                    .tab_index(0)
                    .h(px(34.0))
                    .px(px(12.0))
                    .border_t(hairline())
                    .border_color(theme.separator)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_default()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
                    .active(|style| style.bg(theme.overlay))
                    .child(SharedString::from(label))
                    .when(clipped, |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.text_ghost)
                                .child(tr!(
                                    "transcript.showing_first_files",
                                    count = CHANGED_FILES_EXPANDED_LIMIT,
                                    total = files.len()
                                )),
                        )
                    })
                    .child(div().flex_1())
                    .child(icon(
                        if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        11.0,
                        theme.affordance_icon(),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_changed_files(turn_id, expanded, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_changed_files(turn_id, expanded, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }

        Some(card.into_any_element())
    }

    /// The floating diff card for one hovered changed-files row. It anchors
    /// to the row — inset to the card's side margins — preferring the space
    /// above and flipping below when that does not fit. Rendered deferred so
    /// it escapes the card's `overflow_hidden` and paints above the
    /// transcript.
    fn render_changed_files_diff_preview(
        &self,
        turn_id: Uuid,
        file: &crate::model::CheckpointFile,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(hover) = self
            .changed_files_diff_hover
            .as_ref()
            .filter(|hover| hover.targets(turn_id, &file.path))
        else {
            return div().into_any_element();
        };
        let scroll_handle = hover.scroll_handle.clone();
        let scrollbar_state = hover.scrollbar.clone();
        let wheel_scroll = scroll_handle.clone();
        let code_family = crate::fonts::current(cx).code;
        let row_style = DiffRowStyle::activity(self.state.code_font_size, code_family.clone());
        let key_prefix = format!("changed-files-diff-{turn_id}");
        let body_max_height = changed_files_diff_body_max_height(window);

        let header = div()
            .h(px(CHANGED_FILES_DIFF_HEADER_HEIGHT))
            .flex_none()
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_b(hairline())
            .border_color(theme.separator)
            .child(icon("icons/file-diff.svg", 12.0, theme.text_tertiary))
            .child(file_link(
                div()
                    .id(SharedString::from(format!(
                        "changed-files-preview-path-{turn_id}-{}",
                        file.path
                    )))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(file.path.clone()),
                &self.transcript_control_focus(
                    format!("changed-files-preview-{turn_id}-{}", file.path),
                    cx,
                ),
                file.path.clone(),
                self,
                &cx.entity().downgrade(),
                format!(
                    "file-link-menu-changed-files-preview-{turn_id}-{}",
                    file.path
                ),
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .text_size(sp(12.5))
                    .text_color(theme.success)
                    .child(format!("+{}", file.additions)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(sp(12.5))
                    .text_color(theme.danger)
                    .child(format!("-{}", file.deletions)),
            );

        let body = match self.changed_files_diffs.get(&turn_id) {
            Some(ChangedFilesDiff::Ready {
                snapshot,
                file_lines,
            }) => {
                let line_indexes = snapshot
                    .files
                    .iter()
                    .position(|entry| entry.path == file.path)
                    .and_then(|index| file_lines.get(index));
                match line_indexes {
                    Some(indexes) if !indexes.is_empty() => {
                        use crate::review_diff::LineKind;

                        let mut rows = div().w_full().min_w_0().flex().flex_col();
                        let hidden = indexes.len().saturating_sub(CHANGED_FILES_DIFF_MAX_ROWS);
                        for &line_index in indexes.iter().take(CHANGED_FILES_DIFF_MAX_ROWS) {
                            let line = &snapshot.lines[line_index];
                            rows = rows.child(match &line.kind {
                                LineKind::Gap(gap) => activity_diff_break_row(
                                    Some(tr!("diff.unmodified_lines", count = gap.count())),
                                    code_family.clone(),
                                    theme,
                                ),
                                LineKind::HunkHeader | LineKind::Meta => activity_diff_break_row(
                                    (!line.content.is_empty()).then(|| line.content.clone()),
                                    code_family.clone(),
                                    theme,
                                ),
                                _ => render_diff_code_row(
                                    line,
                                    line_index,
                                    &key_prefix,
                                    &self.transcript_selection,
                                    row_style.clone(),
                                    theme,
                                ),
                            });
                        }
                        if hidden > 0 {
                            let note = if hidden == 1 {
                                tr!("diff.rows_hidden_one")
                            } else {
                                tr!("diff.rows_hidden", count = hidden)
                            };
                            rows = rows.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(12.0))
                                    .py(px(4.0))
                                    .text_size(sp(12.5))
                                    .text_color(theme.text_tertiary)
                                    .child(SharedString::from(note)),
                            );
                        }
                        div()
                            .w_full()
                            .min_w_0()
                            .relative()
                            .max_h(body_max_height)
                            .overflow_hidden()
                            .pb(px(CHANGED_FILES_DIFF_CARD_RADIUS))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "changed-files-diff-scroll-{turn_id}"
                                    )))
                                    .w_full()
                                    .min_w_0()
                                    .max_h(body_max_height - px(CHANGED_FILES_DIFF_CARD_RADIUS))
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll_handle)
                                    .flex()
                                    .flex_col()
                                    .on_scroll(move |_, _, cx| contain_scroll(&wheel_scroll, cx))
                                    .child(rows),
                            )
                            // Overlays ride a layer that ends at the scroll
                            // viewport's bottom edge, so neither the bottom
                            // fade nor the scrollbar thumb can paint into the
                            // card's corner curve either.
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bottom(px(CHANGED_FILES_DIFF_CARD_RADIUS))
                                    .child(scrollbar::edge_fade(
                                        scroll_handle.clone(),
                                        scrollbar::FadeEdge::Top,
                                        theme.raised,
                                    ))
                                    .child(scrollbar::edge_fade(
                                        scroll_handle.clone(),
                                        scrollbar::FadeEdge::Bottom,
                                        theme.raised,
                                    ))
                                    .child(scrollbar::vertical(&scroll_handle, &scrollbar_state)),
                            )
                            .into_any_element()
                    }
                    // A binary or mode-only change produces no textual body.
                    _ => changed_files_diff_message(tr!("diff.no_changes"), theme),
                }
            }
            Some(ChangedFilesDiff::Failed(error)) => {
                changed_files_diff_message(error.to_string(), theme)
            }
            _ => div()
                .w_full()
                .h(px(72.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(sp(12.5))
                .text_color(theme.text_tertiary)
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    12.0,
                    theme.text_tertiary,
                )))
                .child(tr!("diff.loading"))
                .into_any_element(),
        };

        let card = div()
            .id(SharedString::from(format!(
                "changed-files-diff-card-{turn_id}"
            )))
            .occlude()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(CHANGED_FILES_DIFF_CARD_RADIUS))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.raised)
            .shadow_lg()
            .overflow_hidden()
            .child(header)
            .child(body)
            .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                this.changed_files_diff_card_hovered(*hovering, cx);
            }))
            .on_click(|_, _, cx| cx.stop_propagation());

        // The surface stretches over the row and reads that rect at prepaint,
        // so retargeting to a sibling row never anchors a frame behind; the
        // side inset lands on the card through padding instead.
        deferred(FloatingSurface::anchored_to_parent(
            div()
                .w_full()
                .px(px(CHANGED_FILES_DIFF_SIDE_INSET))
                .child(card)
                .into_any_element(),
            MenuAlign::AboveLeft,
            px(-CHANGED_FILES_DIFF_ROW_OVERLAP),
            px(CHANGED_FILES_DIFF_FLOATING_MARGIN),
        ))
        .with_priority(1)
        .into_any_element()
    }

    /// Settled reasoning, tool activity, and interim assistant commentary are
    /// folded into a compact divider while the terminal response stays visible.
    pub(super) fn render_turn_fold_row(
        &self,
        turn_id: Uuid,
        failures: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.expanded_turns.contains(&turn_id);
        let focus = self.transcript_control_focus(format!("turn-fold-{turn_id}"), cx);
        let label = self
            .transcript_session()
            .map(|session| turn_fold_label(session, turn_id, failures))
            .unwrap_or_else(|| tr!("transcript.worked"));
        div()
            .w_full()
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().h(hairline()).flex_1().bg(theme.separator))
            .child(
                div()
                    .id(SharedString::from(format!("turn-fold-{turn_id}")))
                    .track_focus(&focus)
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .h(px(24.0))
                    .px(px(2.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_default()
                    .text_size(sp(13.5))
                    .line_height(sp(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_tertiary)
                    .child(SharedString::from(label))
                    .child(icon(
                        if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        11.5,
                        theme.affordance_icon(),
                    ))
                    .on_activation(cx, move |this, _, cx| {
                        this.toggle_turn_fold(turn_id, expanded, cx);
                    }),
            )
            .child(div().h(hairline()).flex_1().bg(theme.separator))
            .into_any_element()
    }

    /// The "what woke this turn" marker: a quiet left-aligned row standing
    /// in for the hidden employee report a supervisor turn opened on, or —
    /// mid-turn — for the reports the provider accepted as steers. A burst
    /// of reports collapses into one disclosure header.
    fn render_boss_trigger_row(
        &mut self,
        anchor: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = self
            .transcript_session()
            .map(|session| {
                boss_trigger_group(session, anchor)
                    .into_iter()
                    .filter_map(|message| message.report_trigger.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let Some(anchor_trigger) = group.first() else {
            return div().into_any_element();
        };
        let during_turn = anchor_trigger.boundary == crate::model::ReportTriggerBoundary::Steer;
        if group.len() == 1 {
            return self.render_boss_trigger_entry(anchor_trigger, during_turn, 0.0, theme, cx);
        }
        let group_id = anchor_trigger.event_id;
        let expanded = self.expanded_trigger_groups.contains(&group_id);
        let label = boss_trigger_burst_label(&group);
        let tooltip = label.clone();
        let focus_id = format!("boss-trigger-{group_id}");
        let focus = self.transcript_control_focus(focus_id.clone(), cx);
        let (status_icon, status_color) = boss_trigger_group_status(&group, theme);
        let header_focus = focus.clone();
        let header = div()
            .id(SharedString::from(focus_id))
            .track_focus(&focus)
            .tab_index(0)
            .w_full()
            .min_w_0()
            .min_h(px(BOSS_TRIGGER_ROW_HEIGHT))
            .px(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .active(|style| style.opacity(0.8))
            .tooltip(Tooltip::text(tooltip))
            .child(icon(
                if expanded {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                11.5,
                theme.affordance_icon(),
            ))
            .child(icon(status_icon, 12.0, status_color).self_center())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.5))
                    .line_height(sp(18.0))
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(label)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_boss_trigger_group(anchor, group_id, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.toggle_boss_trigger_group(anchor, group_id, cx);
                    cx.stop_propagation();
                }
            }));
        let mut column = div().w_full().min_w_0().flex().flex_col().child(header);
        if expanded {
            let entries = group
                .iter()
                .map(|trigger| {
                    self.render_boss_trigger_entry(
                        trigger,
                        during_turn,
                        BOSS_TRIGGER_ENTRY_INDENT,
                        theme,
                        cx,
                    )
                })
                .collect::<Vec<_>>();
            column = column.child(
                div()
                    .id(SharedString::from(format!(
                        "boss-trigger-entries-{group_id}"
                    )))
                    .w_full()
                    .min_w_0()
                    .mt(px(4.0))
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(entries)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            this.toggle_boss_trigger_group(anchor, group_id, cx);
                            header_focus.focus(window, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        column.into_any_element()
    }

    /// One report entry: a status glyph, the event-time label, and a
    /// navigation affordance while the employee's transcript remains
    /// reachable. `indent` tucks burst entries under the header's text.
    fn render_boss_trigger_entry(
        &self,
        trigger: &crate::model::ReportTrigger,
        during_turn: bool,
        indent: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let openable = self.sent_by_task_openable(trigger.employee);
        let label = boss_trigger_entry_label(trigger, during_turn);
        let focus_id = format!("boss-trigger-{}", trigger.event_id);
        let focus = self.transcript_control_focus(focus_id.clone(), cx);
        let employee = trigger.employee;
        let (status_icon, status_color) = boss_trigger_status(trigger.kind, theme);
        let mut entry = div()
            .id(SharedString::from(focus_id))
            .w_full()
            .min_w_0()
            .min_h(px(BOSS_TRIGGER_ROW_HEIGHT))
            .px(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .child(
                div()
                    .flex_none()
                    .when(indent > 0.0, |element| element.ml(px(indent)))
                    .child(icon(status_icon, 12.0, status_color)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .child(
                        div()
                            .flex_none()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(12.5))
                            .line_height(sp(18.0))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(label)),
                    )
                    .when(!trigger.job_title.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(sp(12.5))
                                .line_height(sp(18.0))
                                .text_color(theme.text_tertiary)
                                .child(SharedString::from(format!(" · {}", trigger.job_title))),
                        )
                    }),
            );
        let tooltip = if openable {
            boss_trigger_entry_tooltip(trigger, during_turn)
        } else {
            match trigger.kind {
                crate::model::ReportTriggerKind::PlanFinalized => {
                    tr!("boss.trigger_plan_unavailable")
                }
                _ => tr!("boss.trigger_unavailable"),
            }
        };
        entry = entry.tooltip(Tooltip::text(tooltip));
        if openable {
            entry = entry
                .track_focus(&focus)
                .tab_index(0)
                .cursor_pointer()
                .hover(|style| style.bg(theme.overlay))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .active(|style| style.opacity(0.8))
                .child(div().flex_none().child(icon(
                    "icons/arrow-up-right.svg",
                    11.0,
                    theme.affordance_icon(),
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_sent_by_task(employee, cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.open_sent_by_task(employee, cx);
                        cx.stop_propagation();
                    }
                }));
        }
        entry.into_any_element()
    }

    /// Disclosure for a burst marker — local UI state keyed by the group's
    /// anchor event id, so reopening the chat defaults to collapsed.
    fn toggle_boss_trigger_group(&mut self, anchor: Uuid, group_id: Uuid, cx: &mut Context<Self>) {
        self.pin_transcript_for_disclosure();
        if !self.expanded_trigger_groups.remove(&group_id) {
            self.expanded_trigger_groups.insert(group_id);
        }
        self.remeasure_transcript_row(TranscriptRowKind::BossTrigger(anchor));
        cx.notify();
    }

    /// The live turn's closing row: the thinking mark and "Working for Ns". It is
    /// on screen from the moment the prompt lands — before the provider has
    /// produced a single chunk — and stays below whatever streams in until
    /// the turn settles into its "Worked for N" fold, then lingers for a
    /// [`WORKING_INDICATOR_FADE_OUT`] fade rather than a jump cut.
    fn render_working_indicator_row(&self, theme: &Theme) -> AnyElement {
        let session = self.transcript_session();
        let fade = self
            .working_indicator_fade
            .get()
            .filter(|fade| session.is_some_and(|session| session.id == fade.session_id));
        // A sandboxed launch spends its Connecting window building the guest;
        // name that work instead of the ordinary working/routing labels.
        let setup = session
            .and_then(|session| self.runtimes.get(&session.id))
            .and_then(|runtime| runtime.sandbox_setup.as_ref());
        // A parked turn is waiting on detached work, not working; a
        // submission still preparing reads as its live stage — workspace,
        // checkpoint, routing, or provider start — not connecting.
        let tasks = self.boss_ui.transcript_task_count.get();
        let label = if session.is_some_and(|session| self.transcript_prompt_is_sending(session.id)) {
            tr!("transcript.sending_prompt")
        } else if tasks == 1 {
            tr!("transcript.task_in_progress")
        } else if tasks > 1 {
            tr!("transcript.tasks_in_progress", count = tasks)
        } else if let Some(started) = self.boss_chat_working_since() {
            tr!("transcript.working_for", duration = super::transcript::format_working_elapsed(unix_time().saturating_sub(started)))
        } else if let Some(status) = setup {
            match status {
                crate::model::SandboxSetupStatus::DownloadingImage => {
                    tr!("sandbox.setup_downloading")
                }
                crate::model::SandboxSetupStatus::BuildingToolchain { toolchain } => {
                    tr!("sandbox.setup_building", toolchain = toolchain.clone())
                }
                crate::model::SandboxSetupStatus::BootingVm => tr!("sandbox.setup_booting"),
                crate::model::SandboxSetupStatus::NeedsAuth => tr!(
                    "sandbox.setup_needs_auth",
                    provider = session
                        .map(|session| session.provider.display_name())
                        .unwrap_or_default()
                ),
                crate::model::SandboxSetupStatus::Ready => unreachable!("cleared on store"),
            }
        } else if fade.is_none()
            && session.is_some_and(|session| {
                session.status == SessionStatus::Working
                    && session
                        .turns
                        .last()
                        .is_some_and(|turn| turn.provider_turn_started)
                    && session.compaction_hint(Instant::now()).is_none()
            })
        {
            tr!("transcript.thinking")
        } else {
            working_indicator_label(
                session,
                session
                    .and_then(|session| self.submission_stages.get(&session.id))
                    .map(|slot| SubmissionStage::current(slot)),
                unix_time(),
            )
        };
        let row = div()
            .h(px(22.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(thinking::goddard_thinking(theme.text_tertiary))
            .child(
                div()
                    .text_size(sp(13.5))
                    .line_height(sp(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_tertiary)
                    .child(SharedString::from(label)),
            );
        let Some(fade) = fade else {
            return row.into_any_element();
        };
        row.with_animation(
            SharedString::from(format!("working-indicator-fade-{}", fade.turn_id)),
            Animation::new(WORKING_INDICATOR_FADE_OUT),
            |element, delta| element.opacity(1.0 - delta),
        )
        .into_any_element()
    }

    /// A queued employee's live status card — the transcript's tail row while
    /// the ticket waits on admission. Summon-card density: one leading glyph,
    /// a terse reason, and the human's `Start now`, which commits through the
    /// summon scheduler rather than a parallel spawn. Once the ticket leaves
    /// `Queued` the model is gone and the row only exists to fade out — it
    /// reads `Starting` for that window, the state dispatch already implies.
    fn render_queued_employee_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let fade = self
            .queued_card_fade
            .get()
            .filter(|fade| Some(fade.session_id) == self.transcript_session_id());
        let card = self.queued_employee_card();
        let local_project = card.as_ref().and_then(|card| card.local_project.clone());
        let approving_edits = local_project.is_some();
        let (phase, headline, secondary, session_id, key) = match (card, fade) {
            (Some(card), _) => (
                card.phase,
                card.headline,
                card.secondary,
                card.session_id,
                Some(card.key),
            ),
            (None, Some(fade)) => (
                QueuedCardPhase::Starting,
                tr!("boss.goals_status_starting"),
                None,
                fade.session_id,
                None,
            ),
            (None, None) => return div().into_any_element(),
        };
        let glyph = match phase {
            QueuedCardPhase::Waiting => {
                icon("icons/hourglass.svg", 12.0, theme.text_secondary).into_any_element()
            }
            QueuedCardPhase::Starting => {
                motion::spin_slow(icon("icons/loader-circle.svg", 12.0, theme.text_secondary))
            }
            QueuedCardPhase::Declined => {
                icon("icons/circle-alert.svg", 12.0, theme.warning).into_any_element()
            }
        };
        let start_now = {
            let focus =
                self.transcript_control_focus(format!("queued-card-start-now-{session_id}"), cx);
            let enabled = phase != QueuedCardPhase::Starting;
            let button = div()
                .id(SharedString::from(format!(
                    "queued-card-start-now-{session_id}"
                )))
                .track_focus(&focus)
                .tab_index(0)
                .h(px(26.0))
                .px(px(11.0))
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.inverse)
                .bg(theme.inverse)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_default()
                .text_size(sp(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.on_inverse)
                .child(icon("icons/play.svg", 10.0, theme.on_inverse))
                .child(if approving_edits {
                    tr!("boss.allow_local_writes")
                } else {
                    tr!("boss.queue_card_start_now")
                });
            if enabled {
                button
                    .hover(|element| element.opacity(0.9))
                    .active(|element| element.opacity(0.8))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .on_activation(cx, move |this, _, cx| {
                        if let Some(key) = key {
                            this.start_queued_employee_now(
                                local_project.clone(),
                                key,
                                session_id,
                                cx,
                            );
                        }
                    })
            } else {
                // Committed, awaiting dispatch — the `Starting` headline
                // carries the state, so the button only dims.
                button
                    .opacity(0.6)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
            }
        };
        let card_surface = theme.surface.blend(theme.overlay.opacity(0.7));
        let row = div()
            .id("queued-employee-card")
            .w_full()
            .min_w_0()
            .rounded(px(11.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(card_surface)
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .size(px(12.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(approving_edits, |row| row.flex_col().gap(px(2.0)))
                    .when(!approving_edits, |row| row.items_center().gap(px(8.0)))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(headline),
                    )
                    .when_some(secondary, |row, secondary| {
                        row.child(
                            div()
                                .min_w_0()
                                .when(!approving_edits, |text| text.truncate())
                                .text_size(sp(11.5))
                                .text_color(theme.text_tertiary)
                                .child(secondary),
                        )
                    }),
            )
            .child(start_now);
        let Some(fade) = fade else {
            return row.into_any_element();
        };
        row.with_animation(
            SharedString::from(format!("queued-card-fade-{}", fade.session_id)),
            Animation::new(WORKING_INDICATOR_FADE_OUT),
            |element, delta| element.opacity(1.0 - delta),
        )
        .into_any_element()
    }

    /// The changed-files card while its capture is still running — the same
    /// shell the landed card uses, so the snapshot reads as the card arriving
    /// rather than as separate background work.
    fn render_changed_files_pending_card(&self, turn_id: Uuid, theme: &Theme) -> AnyElement {
        div()
            .id(SharedString::from(format!("changed-files-card-{turn_id}")))
            .w_full()
            .min_w_0()
            .rounded(px(15.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.overlay)
            .overflow_hidden()
            .child(
                div()
                    .min_h(px(58.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(36.0))
                            .flex_none()
                            .rounded(px(11.0))
                            .bg(theme.overlay_strong)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(motion::spin_slow(icon(
                                "icons/loader-circle.svg",
                                14.0,
                                theme.text_tertiary,
                            ))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(sp(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(SharedString::from(tr!("transcript.checking_changes"))),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(sp(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(SharedString::from(tr!(
                                        "transcript.checking_changes_detail"
                                    ))),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Schedule the splice that retires a fading working indicator. This runs
    /// from `render_transcript` rather than the row itself because the list is
    /// virtualized: a reader parked mid-transcript never paints the tail row,
    /// and its timer must not depend on the row being visible.
    fn retire_fading_working_indicator(&self, cx: &mut Context<Self>) {
        let Some(fade) = self.working_indicator_fade.get() else {
            return;
        };
        if fade.removal_scheduled {
            return;
        }
        self.working_indicator_fade.set(Some(WorkingIndicatorFade {
            removal_scheduled: true,
            ..fade
        }));
        let turn_id = fade.turn_id;
        // Reduce-motion renders the fade's end state, so the row retires
        // immediately rather than lingering invisible.
        let delay = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            WORKING_INDICATOR_FADE_OUT.saturating_sub(fade.started.elapsed())
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                // Only the fade this timer belongs to retires the row; a
                // re-armed or already-cleared fade leaves it alone.
                if this
                    .working_indicator_fade
                    .get()
                    .is_some_and(|fade| fade.turn_id == turn_id)
                {
                    let previous_kinds = this.transcript_row_kinds.borrow().clone();
                    this.working_indicator_fade.set(None);
                    // Without this the forced refold sees "same session,
                    // indicator dropped" and arms a fresh fade — the row
                    // would re-fade every 300ms instead of retiring.
                    this.working_indicator_session.set(None);
                    // The transcript itself did not change, so the fold cache
                    // must be forced to drop the ghost row.
                    this.transcript_row_kinds_fingerprint.set(None);
                    this.splice_active_transcript_rows_after_visibility_change(&previous_kinds);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Schedule the splice that retires a fading queued card. Like the
    /// working indicator's, it runs from `render_transcript` rather than the
    /// row — the list is virtualized, so a reader parked mid-transcript
    /// never paints the tail row and its timer must not wait for one.
    fn retire_fading_queued_card(&self, cx: &mut Context<Self>) {
        let Some(fade) = self.queued_card_fade.get() else {
            return;
        };
        if fade.removal_scheduled {
            return;
        }
        self.queued_card_fade.set(Some(QueuedCardFade {
            removal_scheduled: true,
            ..fade
        }));
        let session_id = fade.session_id;
        let delay = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            WORKING_INDICATOR_FADE_OUT.saturating_sub(fade.started.elapsed())
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .queued_card_fade
                    .get()
                    .is_some_and(|fade| fade.session_id == session_id)
                {
                    let previous_kinds = this.transcript_row_kinds.borrow().clone();
                    this.queued_card_fade.set(None);
                    this.queued_card_session.set(None);
                    this.transcript_row_kinds_fingerprint.set(None);
                    this.splice_active_transcript_rows_after_visibility_change(&previous_kinds);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The turn's tool activity as a disclosure: the summary line toggles the
    /// row list, and each row with detail expands to its full content.
    fn show_activity_section_copied(
        &mut self,
        activity_id: Uuid,
        section_kind: ActivityDisclosureSectionKind,
        cx: &mut Context<Self>,
    ) {
        self.copied_activity_generation = self.copied_activity_generation.wrapping_add(1);
        let generation = self.copied_activity_generation;
        let key = (activity_id, section_kind);
        self.copied_activity_feedback.insert(key, generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_activity_feedback.get(&key) == Some(&generation) {
                    this.copied_activity_feedback.remove(&key);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn render_activities_row(
        &self,
        session_id: Uuid,
        activities: &[ActivityItem],
        block_index: usize,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(member) = activities.first().map(|item| item.id) else {
            return div().into_any_element();
        };
        let session = self
            .state
            .sessions
            .iter()
            .find(|item| item.id == session_id);
        let running_turn = session.is_some_and(|session| {
            session.active_turn_id().is_some_and(|turn_id| {
                session
                    .transcript_blocks
                    .get(block_index)
                    .is_some_and(|block| block.turn_id == Some(turn_id))
            })
        });
        let visibility = self.transcript_tool_call_visibility();
        let boss_chat = self.transcript_boss_chat_key().is_some()
            && self
                .transcript_session()
                .is_some_and(|session| session.id == session_id);
        let allowed = |activity: &ActivityItem| transcript_activity_allowed(activity, boss_chat);
        let standalone = activities
            .iter()
            .filter(|activity| allowed(activity))
            .filter_map(|activity| {
                if crate::model::is_context_compaction(activity) {
                    Some(render_compaction_activity(activity, theme))
                } else if let Some(card) = boss_summon_card(activity) {
                    Some(self.render_summon_card(session_id, &card, theme, cx))
                } else {
                    memory_record_card(activity).map(|card| {
                        self.render_memory_card(session_id, block_index, &card, theme, cx)
                    })
                }
            })
            .collect::<Vec<_>>();
        let original = activities;
        let activities: Vec<&ActivityItem> = original
            .iter()
            .filter(|item| {
                allowed(item)
                    && activity_visible(item, visibility, running_turn)
                    && !crate::model::is_context_compaction(item)
                    && boss_summon_session_id(item).is_none()
                    && memory_record_card(item).is_none()
            })
            .collect();
        if activities.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(standalone)
                .into_any_element();
        }
        // A completed child is not a group boundary: providers commonly emit
        // the next tool after the previous result. The group leaves the live
        // tail only when answer text is appended (so `after_message` falls
        // behind) or when the turn itself settles.
        let live_group = session.is_some_and(|session| {
            session
                .transcript_blocks
                .get(block_index)
                .is_some_and(|block| {
                    activity_group_is_live(
                        session
                            .active_turn_id()
                            .is_some_and(|turn_id| block.turn_id == Some(turn_id)),
                        block_index + 1 == session.transcript_blocks.len(),
                        block.after_message,
                        session.messages.len(),
                    )
                })
        });
        let active = running_turn && session.is_some_and(|s| s.status.is_busy());
        let choice = |choices: &HashMap<Uuid, bool>| {
            choices
                .get(&member)
                .copied()
                .or_else(|| original.iter().find_map(|a| choices.get(&a.id).copied()))
        };
        let override_open = if self.transcript_session_id() == Some(session_id) {
            choice(&self.activities_expanded)
        } else {
            self.side_chat_views
                .get(&session_id)
                .and_then(|view| choice(&view.expanded_activity_blocks))
        };
        // Keep the existing disclosure and its focus when an explicitly
        // opened or closed live group settles with one visible activity.
        let single_settled = !live_group && activities.len() == 1 && override_open.is_none();
        let expanded = single_settled
            || override_open.unwrap_or_else(|| {
                !live_group
                    && activities
                        .iter()
                        .any(|a| a.tool_name.as_deref() == Some("image_gen"))
            });
        let live_reasoning_id = (self
            .runtimes
            .get(&session_id)
            .is_some_and(|runtime| runtime.stream_phase == Some(StreamPhase::Reasoning))
            && session.is_some_and(|session| session.status == SessionStatus::Working)
            && block_index + 1 == session.map_or(0, |session| session.transcript_blocks.len()))
        .then(|| {
            activities
                .iter()
                .rev()
                .find(|activity| activity.reasoning.is_some())
                .map(|activity| activity.id)
        })
        .flatten();
        let highlighted = (live_group && active)
            .then(|| live_activity_item(activities.iter().copied(), live_reasoning_id))
            .flatten();
        let mut header_title = if let Some(activity) = highlighted {
            compact_live_activity_title(activity)
        } else if let [activity] = activities.as_slice() {
            activity_display_title(activity)
        } else {
            activity_summary(activities.iter().copied())
        };
        let failed = activities.iter().filter(|a| a.failed).count();
        if failed > 0 && !expanded {
            header_title.push_str(&format!(" · {} {failed}", tr!("status_markers.failed")));
        }
        let lead_icon = highlighted
            .or_else(|| (activities.len() == 1).then(|| activities[0]))
            .map_or("icons/list.svg", activity_row_icon);
        let header_runs = highlighted
            .filter(|activity| activity.reasoning.is_some())
            .and_then(|_| markdown_preview_runs(&header_title));
        let header_palette = MarkdownPalette::from_theme(theme);
        let header_fonts = crate::fonts::current(cx);
        let header_label = move |color: Hsla, shimmer: Option<Hsla>| {
            let text = if let Some(runs) = header_runs {
                let flat = md::render::flatten(
                    &runs,
                    &header_palette,
                    &header_fonts,
                    FontWeight::MEDIUM,
                    color,
                    &[],
                );
                gpui::StyledText::new(flat.text)
                    .with_runs(flat.runs)
                    .into_any_element()
            } else if let Some(highlight) = shimmer {
                shimmering_tool_text(header_title.into(), color, highlight)
            } else {
                SharedString::from(header_title).into_any_element()
            };
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let running = highlighted.filter(|activity| !activity.complete && !activity.failed);
        let base = theme.text_secondary;
        let label = if let Some(activity) = running.filter(|_| !cx.reduce_motion()) {
            if activity.reasoning.is_some() {
                motion::pulse(Duration::from_millis(2200), move |phase| {
                    header_label(base.opacity(pulsating_between(0.72, 1.0)(phase)), None)
                })
                .every(2)
                .into_any_element()
            } else {
                header_label(base, Some(theme.text))
            }
        } else {
            header_label(base, None)
        };
        let header_id = format!("activity-toggle-{session_id}-{member}");
        let header_focus = self.transcript_control_focus(header_id.clone(), cx);
        let cluster = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id(SharedString::from(header_id))
                    .track_focus(&header_focus)
                    .tab_index(0)
                    .w_full()
                    .min_w_0()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .cursor_default()
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.text_color(theme.text))
                    .child(icon(lead_icon, 14.0, theme.text_tertiary))
                    .child(label)
                    .child(icon(
                        if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        10.0,
                        theme.affordance_icon(),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_activities(session_id, block_index, member, expanded, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_activities(session_id, block_index, member, expanded, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        if !expanded {
            return cluster.children(standalone).into_any_element();
        }
        // `Theme::overlay` is 5% alpha and GPUI's `opacity` multiplies it.
        let activity_surface = theme.surface.blend(theme.overlay.opacity(0.7));
        let activity_hover_surface = theme.surface.blend(theme.overlay);
        let activity_active_surface = theme.surface.blend(theme.overlay_strong.opacity(0.72));
        let mut items = div().w_full().min_w_0().flex().flex_col();
        for (index, activity) in activities.iter().copied().enumerate() {
            let id = activity.id;
            let background_work = activity
                .source_id
                .as_deref()
                .map(|source_id| (session_id, source_id))
                .and_then(|(session_id, source_id)| {
                    self.background_work_for_activity(session_id, source_id)
                        .map(|item| (session_id, item.key.clone(), item.status))
                });
            let background_badge = background_work.map(|(session_id, key, status)| {
                let click_key = key.clone();
                let focus = self.transcript_control_focus(format!("activity-background-{id}"), cx);
                let color = work_status_color(status, *theme);
                div()
                    .id(SharedString::from(format!("activity-background-{id}")))
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .border(hairline())
                    .border_color(theme.border_strong)
                    .flex_none()
                    .flex()
                    .items_center()
                    .cursor_default()
                    .text_size(sp(12.5))
                    .text_color(color)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.bg(theme.overlay_strong))
                    .child(work_status_label(status))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_background_work_surface(session_id, click_key.clone(), cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.open_background_work_surface(session_id, key.clone(), cx);
                            cx.stop_propagation();
                        }
                    }))
            });
            let reasoning = activity.reasoning.as_ref();
            let reasoning_live = live_reasoning_id == Some(id);
            let sections = if reasoning.is_some() {
                Vec::new()
            } else {
                activity_disclosure_sections(activity)
            };
            let preview = if reasoning.is_some() {
                String::new()
            } else {
                activity_preview(activity)
            };
            let mcp_status = activity.mcp_status_server();
            let unavailable = mcp_status.filter(|_| activity.failed);
            let action_label = if let Some(server) = unavailable {
                tr!("transcript.mcp_unavailable", name = server.to_owned()).to_string()
            } else if let Some(server) = mcp_status {
                tr!("transcript.mcp_connected", name = server.to_owned()).to_string()
            } else {
                activity_action_label(activity)
            };
            let mut row_detail = activity_row_detail(activity, reasoning_live);
            if unavailable.is_some() {
                // Transport diagnostics belong only in the expandable output.
                row_detail = tr!("transcript.mcp_details").to_string();
            } else if row_detail.trim().is_empty() {
                row_detail = preview;
            }
            let file_change_stats = activity_file_change_stats(activity);
            // One changed file is unambiguous, so the row itself can offer to
            // open it. A change touching several names each file in the diff
            // below, and each of those rows opens its own.
            let open_file_button = match activity.file_changes.as_slice() {
                [change] if activity.kind == ActivityKind::FileChange => {
                    Some(self.render_activity_open_file_button(
                        format!("activity-open-{id}"),
                        change.path.clone(),
                        theme,
                        cx,
                    ))
                }
                _ => None,
            };
            // When the detail text is a filename it doubles as a link to the
            // file's default app — separate from the in-app viewer the icon
            // button opens.
            let open_file_path = activity_file_link_path(activity);
            let detail_focus = self.transcript_control_focus(format!("activity-detail-{id}"), cx);
            let weak = cx.entity().downgrade();
            let shows_diff = reasoning.is_none() && activity_shows_diff(activity);
            let has_detail = activity.sources.len() > 3
                || reasoning.is_some_and(|reasoning| !reasoning.content.trim().is_empty())
                || !sections.is_empty()
                || shows_diff;
            let item_expanded = has_detail
                && self.expanded_activity_items.get(&id).copied().unwrap_or(
                    reasoning_live
                        || (activity.tool_name.as_deref() == Some("image_gen")
                            && !activity.image_urls.is_empty()),
                );
            let item_focus = self.transcript_control_focus(format!("activity-item-{id}"), cx);
            let live = reasoning_live
                || (active && reasoning.is_none() && !activity.complete && !activity.failed);
            let shimmer_command =
                live && activity.kind == ActivityKind::Command && !cx.reduce_motion();
            let mut item = div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(11.0))
                .when(item_expanded, |el| el.bg(activity_surface))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("activity-item-{id}")))
                        .h(px(28.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded_tl(px(10.0))
                        .rounded_tr(px(10.0))
                        .when(!item_expanded, |element| {
                            element.rounded_bl(px(10.0)).rounded_br(px(10.0))
                        })
                        .text_size(sp(12.5))
                        .line_height(sp(16.0))
                        .when(has_detail, |element| {
                            element
                                .track_focus(&item_focus)
                                .tab_index(0)
                                .cursor_default()
                                .focus_visible(|element| element.bg(theme.focus_highlight()))
                                .hover(|element| element.bg(activity_hover_surface))
                                .active(|element| element.bg(activity_active_surface))
                        })
                        .when(activity.failed, |el| {
                            el.child(icon("icons/x-bold.svg", 10.0, theme.danger))
                        })
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(action_label)),
                        )
                        .when(!row_detail.is_empty(), |element| {
                            let text = SharedString::from(row_detail);
                            let text = if shimmer_command {
                                shimmering_tool_text(text, theme.text_secondary, theme.text)
                            } else {
                                text.into_any_element()
                            };
                            let detail = div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.text_secondary)
                                .child(text);
                            element.child(match &open_file_path {
                                Some(path) => file_link(
                                    detail.id(SharedString::from(format!("activity-detail-{id}"))),
                                    &detail_focus,
                                    path.clone(),
                                    self,
                                    &weak,
                                    format!("file-link-menu-activity-detail-{id}"),
                                    cx,
                                ),
                                None => detail.into_any_element(),
                            })
                        })
                        .when_some(file_change_stats, |row, (additions, deletions)| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_color(theme.success)
                                    .child(SharedString::from(format!("+{additions}"))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme.danger)
                                    .child(SharedString::from(format!("-{deletions}"))),
                            )
                        })
                        .children(background_badge)
                        .when_some(unavailable, |element, server| {
                            let mut element = element;
                            let sketch =
                                cfg!(target_os = "macos") && server.eq_ignore_ascii_case("sketch");
                            for open in [true, false] {
                                if (open && !sketch)
                                    || (!open && !self.runtimes.contains_key(&session_id))
                                {
                                    continue;
                                }
                                let key = format!("mcp-{id}-{open}");
                                let focus = self.transcript_control_focus(key.clone(), cx);
                                let label = if open {
                                    tr!("transcript.mcp_open_sketch")
                                } else {
                                    tr!("transcript.mcp_retry")
                                };
                                element = element.child(
                                    div()
                                        .id(SharedString::from(key))
                                        .track_focus(&focus)
                                        .tab_index(0)
                                        .flex_none()
                                        .px(px(6.0))
                                        .rounded(px(5.0))
                                        .bg(theme.inset)
                                        .hover(|style| style.bg(theme.overlay))
                                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                                        .child(label)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_activation(cx, move |this, _, cx| {
                                            cx.stop_propagation();
                                            if open {
                                                cx.background_executor()
                                                    .spawn(async {
                                                        let _ = std::process::Command::new(
                                                            "/usr/bin/open",
                                                        )
                                                        .args(["-b", "com.bohemiancoding.sketch3"])
                                                        .status();
                                                    })
                                                    .detach();
                                            } else if let Some(runtime) =
                                                this.runtimes.get(&session_id)
                                            {
                                                runtime.driver.reload_mcp_servers();
                                            }
                                        }),
                                );
                            }
                            element
                        })
                        .when(live, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_size(sp(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(tr!("background.status.running")),
                            )
                        })
                        .children(open_file_button)
                        .when(has_detail, |element| {
                            element.child(icon(
                                if item_expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                },
                                10.0,
                                theme.affordance_icon(),
                            ))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if has_detail {
                                this.toggle_activity_item(session_id, id, item_expanded, cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            if has_detail
                                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            {
                                this.toggle_activity_item(session_id, id, item_expanded, cx);
                                cx.stop_propagation();
                            }
                        })),
                );
            if activity.complete && !activity.sources.is_empty() {
                let mut links = div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .pb(px(6.0))
                    .min_w_0();
                let count = if item_expanded {
                    activity.sources.len()
                } else {
                    3
                };
                for (n, source) in activity.sources.iter().take(count).enumerate() {
                    let key = format!("activity-source-{id}-{n}");
                    let focus = self.transcript_control_focus(key.clone(), cx);
                    let url = source.url.clone();
                    let label = match source.title.as_deref() {
                        Some(title) => format!("{} · {title}", source.host),
                        None => source.host.clone(),
                    };
                    links = links.child(
                        div()
                            .id(SharedString::from(key))
                            .track_focus(&focus)
                            .tab_index(0)
                            .max_w_full()
                            .truncate()
                            .rounded(px(11.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .text_size(sp(11.5))
                            .text_color(theme.text_secondary)
                            .bg(theme.overlay)
                            .cursor_pointer()
                            .hover(|el| el.bg(theme.overlay_strong))
                            .focus_visible(|el| el.bg(theme.focus_highlight()))
                            .child(label)
                            .on_activation(cx, move |_, _, cx| {
                                cx.stop_propagation();
                                if url.starts_with("https://") || url.starts_with("http://") {
                                    cx.open_url(&url);
                                }
                            }),
                    );
                }
                if !item_expanded && activity.sources.len() > count {
                    let key = format!("activity-sources-more-{id}");
                    let focus = self.transcript_control_focus(key.clone(), cx);
                    links = links.child(
                        div()
                            .id(SharedString::from(key))
                            .track_focus(&focus)
                            .tab_index(0)
                            .rounded(px(10.0))
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_size(sp(11.5))
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(|el| el.bg(theme.overlay_strong))
                            .focus_visible(|el| el.bg(theme.focus_highlight()))
                            .child(format!(
                                "{} (+{})",
                                tr!("transcript.show_more"),
                                activity.sources.len() - count
                            ))
                            .on_activation(cx, move |this, window, cx| {
                                item_focus.focus(window, cx);
                                this.toggle_activity_item(session_id, id, false, cx);
                            }),
                    );
                }
                item = item.child(links);
            }
            if item_expanded && let Some(reasoning) = reasoning {
                // Reasoning remains model prose even though it now shares the
                // activity stream, so keep selectable markdown rather than
                // presenting it as monospace tool output.
                let mut palette = MarkdownPalette::from_theme(theme);
                palette.text = theme.text_secondary;
                palette.secondary = theme.text_tertiary;
                let ctx = self
                    .markdown_ctx(
                        format!("reasoning-{id}"),
                        &palette,
                        self.scaled_markdown_metrics(MarkdownMetrics::COMPACT),
                        reasoning_live && !cx.reduce_motion(),
                        Some(session_id),
                        None,
                        &self.transcript_selection,
                        cx,
                    )
                    .with_standalone_context_menu(
                        self.menu_handle(format!("reasoning-math-{id}"), cx),
                    );
                let reasoning_viewport = self
                    .activity_scroll_viewports
                    .borrow_mut()
                    .entry(id)
                    .or_default()
                    .clone();
                let mut views = self.activity_markdown.borrow_mut();
                let view = views.entry(id).or_default();
                if reasoning_live {
                    let start = self.live_reasoning_window_start(id, &reasoning.content, view);
                    view.set_text(&reasoning.content[start..], true);
                } else {
                    self.reasoning_window_starts.borrow_mut().remove(&id);
                    view.set_text(&reasoning.content, false);
                }
                let wheel_scroll = reasoning_viewport.scroll_handle.clone();
                let wheel_follow_tail = reasoning_viewport.follow_tail.clone();
                let markdown = if reasoning_live {
                    // The live peek pins to the tail of a growing document;
                    // building every block of a long think per pulse tick was
                    // the remaining 40%-CPU streaming path.
                    md::render::markdown_tail(view, &ctx, LIVE_REASONING_TAIL_BLOCKS)
                } else {
                    md::render::markdown(view, &ctx)
                };
                if reasoning_live && !cx.reduce_motion() && view.is_fading() {
                    // The reasoning dissolve rides the half-rate lease: fast
                    // thinking keeps a fade active for the whole phase, every
                    // tick rebuilds each visible transcript row, and 15 fps
                    // alpha on the dim compact peek is indistinguishable. The
                    // answer text keeps the full-rate dissolve.
                    motion::pulse_lease_slow(window, cx);
                }
                item = item.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .relative()
                        .max_h(px(400.0))
                        .overflow_hidden()
                        .border_t(hairline())
                        .border_color(theme.separator)
                        .child(
                            div()
                                .id(SharedString::from(format!("reasoning-scroll-{id}")))
                                .w_full()
                                .min_w_0()
                                .max_h(px(400.0))
                                .overflow_y_scroll()
                                .track_scroll(&reasoning_viewport.scroll_handle)
                                .px(px(12.0))
                                .py(px(8.0))
                                .children(markdown)
                                .on_scroll(move |_, window, cx| {
                                    contain_scroll(&wheel_scroll, cx);
                                    let scroll = wheel_scroll.clone();
                                    let follow_tail = wheel_follow_tail.clone();
                                    window.defer(cx, move |_, _| {
                                        follow_tail.set(activity_scroll_at_bottom(&scroll));
                                    });
                                }),
                        )
                        .child(scrollbar::edge_fade(
                            reasoning_viewport.scroll_handle.clone(),
                            scrollbar::FadeEdge::Top,
                            activity_surface,
                        ))
                        .child(scrollbar::edge_fade(
                            reasoning_viewport.scroll_handle.clone(),
                            scrollbar::FadeEdge::Bottom,
                            activity_surface,
                        ))
                        .child(scrollbar::vertical(
                            &reasoning_viewport.scroll_handle,
                            &reasoning_viewport.scrollbar,
                        ))
                        .child(activity_scroll_guard(reasoning_viewport, reasoning_live)),
                );
            }
            if item_expanded && shows_diff {
                let diff = self.activity_diff_rows(activity);
                if !diff.is_empty() {
                    item = item.child(self.render_activity_diff(
                        id,
                        &diff,
                        activity_surface,
                        theme,
                        cx,
                    ));
                }
            }
            if item_expanded
                && reasoning.is_none()
                && (!sections.is_empty() || !activity.image_urls.is_empty())
            {
                let palette = MarkdownPalette::from_theme(theme);
                let ctx = self.markdown_ctx(
                    format!("activity-{id}"),
                    &palette,
                    self.scaled_markdown_metrics(MarkdownMetrics::COMPACT),
                    false,
                    Some(session_id),
                    None,
                    &self.transcript_selection,
                    cx,
                );
                let (mono_size, mono_line) = self.activity_mono_text();
                let mut detail_card = div()
                    .w_full()
                    .min_w_0()
                    .border_t(hairline())
                    .border_color(theme.separator)
                    .px(px(12.0))
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .font_family(ctx.families().code.clone())
                    .text_size(px(mono_size))
                    .line_height(px(mono_line))
                    .text_color(theme.text_secondary)
                    .whitespace_normal()
                    .overflow_hidden();
                for section in sections {
                    let section_kind = section.kind;
                    let content = section.content;
                    if matches!(
                        section_kind,
                        ActivityDisclosureSectionKind::McpServer
                            | ActivityDisclosureSectionKind::ToolName
                    ) {
                        detail_card = detail_card.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(div().flex_none().text_color(theme.text_tertiary).child(
                                    format!("{}:", section_kind.label().unwrap_or_default()),
                                ))
                                .child(div().flex_1().min_w_0().child(md::render::plain_text(
                                    content,
                                    ctx.families().code.clone(),
                                    FontWeight::NORMAL,
                                    theme.text_secondary,
                                    &ctx,
                                ))),
                        );
                        continue;
                    }
                    let mut section_view = div().w_full().min_w_0().flex().flex_col().gap(px(3.0));
                    if let Some(label) = section_kind.label() {
                        let copy_content = content.clone();
                        let copied = self
                            .copied_activity_feedback
                            .contains_key(&(id, section_kind));
                        let copy_waku = cx.entity().downgrade();
                        let copy_tooltip = SharedString::from(if copied {
                            tr!("common.copied")
                        } else {
                            tr!("common.copy_named", name = label.to_lowercase())
                        });
                        section_view = section_view.child(
                            div()
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child(label),
                                )
                                .when(!content.is_empty(), |header| {
                                    header.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "copy-activity-{}-{}",
                                                id,
                                                section_kind.id()
                                            )))
                                            .size(px(20.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_default()
                                            .hover(|button| button.bg(theme.overlay_strong))
                                            .child(icon(
                                                if copied {
                                                    "icons/check.svg"
                                                } else {
                                                    "icons/copy.svg"
                                                },
                                                11.0,
                                                theme.text_ghost,
                                            ))
                                            .tooltip(Tooltip::text(copy_tooltip.clone()))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_content.clone(),
                                                ));
                                                let _ = copy_waku.update(cx, |this, cx| {
                                                    this.show_activity_section_copied(
                                                        id,
                                                        section_kind,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                }),
                        );
                    }
                    if !content.is_empty() {
                        if activity.kind == ActivityKind::Command
                            && section_kind == ActivityDisclosureSectionKind::Output
                        {
                            let output_viewport = self
                                .activity_scroll_viewports
                                .borrow_mut()
                                .entry(id)
                                .or_default()
                                .clone();
                            let wheel_scroll = output_viewport.scroll_handle.clone();
                            let wheel_follow_tail = output_viewport.follow_tail.clone();
                            section_view = section_view.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .relative()
                                    .max_h(px(400.0))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "activity-output-scroll-{id}"
                                            )))
                                            .w_full()
                                            .min_w_0()
                                            .max_h(px(400.0))
                                            .overflow_y_scroll()
                                            .track_scroll(&output_viewport.scroll_handle)
                                            .py(px(4.0))
                                            .pr(px(8.0))
                                            .child(md::render::plain_text(
                                                content.clone(),
                                                ctx.families().code.clone(),
                                                FontWeight::NORMAL,
                                                theme.text_secondary,
                                                &ctx,
                                            ))
                                            .on_scroll(move |_, window, cx| {
                                                contain_scroll(&wheel_scroll, cx);
                                                let scroll = wheel_scroll.clone();
                                                let follow_tail = wheel_follow_tail.clone();
                                                window.defer(cx, move |_, _| {
                                                    follow_tail
                                                        .set(activity_scroll_at_bottom(&scroll));
                                                });
                                            }),
                                    )
                                    .child(scrollbar::edge_fade(
                                        output_viewport.scroll_handle.clone(),
                                        scrollbar::FadeEdge::Top,
                                        activity_surface,
                                    ))
                                    .child(scrollbar::edge_fade(
                                        output_viewport.scroll_handle.clone(),
                                        scrollbar::FadeEdge::Bottom,
                                        activity_surface,
                                    ))
                                    .child(scrollbar::vertical(
                                        &output_viewport.scroll_handle,
                                        &output_viewport.scrollbar,
                                    ))
                                    .child(activity_scroll_guard(
                                        output_viewport,
                                        !activity.complete,
                                    )),
                            );
                        } else {
                            section_view = section_view.child(div().w_full().min_w_0().child(
                                md::render::plain_text(
                                    content.clone(),
                                    ctx.families().code.clone(),
                                    FontWeight::NORMAL,
                                    theme.text_secondary,
                                    &ctx,
                                ),
                            ));
                        }
                    }
                    detail_card = detail_card.child(section_view);
                }
                for (image_index, image_url) in activity.image_urls.iter().enumerate() {
                    let daemon_path =
                        session.and_then(|session| self.workspace_path_for_session(session));
                    let image = self.image_for_reference(image_url, daemon_path, None, cx);
                    detail_card = detail_card.child(render_activity_image(
                        image_url,
                        image,
                        id,
                        image_index,
                        theme,
                    ));
                }
                item = item.child(detail_card);
            }
            let mut rail = div()
                .w(px(20.0))
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(5.0));
            let node = icon(
                activity_row_icon(activity),
                13.0,
                if live {
                    theme.accent
                } else {
                    theme.text_tertiary
                },
            );
            rail = rail.child(
                div()
                    .h(px(18.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(node),
            );
            if index + 1 < activities.len() {
                let line = div().mt(px(3.0)).w(hairline()).flex_1().relative();
                rail = if live_group
                    && !cx.reduce_motion()
                    && index + 2 == activities.len()
                    && !activities[index + 1].complete
                {
                    // Animate inside the measured rail so the transcript height
                    // stays constant as the connector draws toward the new node.
                    rail.child(
                        line.child(
                            div()
                                .absolute()
                                .top_0()
                                .w_full()
                                .bg(theme.separator)
                                .with_animation(
                                    SharedString::from(format!("activity-thread-{id}")),
                                    Animation::new(Duration::from_millis(350))
                                        .with_easing(ease_out_quint()),
                                    |el, progress| el.h(gpui::relative(progress)),
                                ),
                        ),
                    )
                } else {
                    rail.child(line.bg(theme.separator))
                };
            }
            items = items.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_stretch()
                    .child(rail)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .pb(px(5.0))
                            .child(item),
                    ),
            );
        }
        if single_settled {
            div().child(items).children(standalone).into_any_element()
        } else {
            cluster.child(items).children(standalone).into_any_element()
        }
    }

    #[track_caller]
    fn boss_reply_button(
        &self,
        event_id: Uuid,
        content: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.boss_reply_button_for(event_id, event_id, content, theme, cx)
    }

    #[track_caller]
    fn boss_reply_button_for(
        &self,
        event_id: Uuid,
        appearance_id: Uuid,
        content: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.transcript_boss_chat_key()?;
        let reader = &self.boss_ui.chat_reading;
        let state = self.boss_ui.states.get(&key)?;
        let appearance = state
            .chat_appearances
            .get(*reader.appearances.get(&appearance_id)?)?;
        if appearance.id != appearance_id
            || state.chat_timeline.live.contains(&event_id)
            || appearance.event_id != event_id
            || !reader.events.contains_key(&event_id)
        {
            return None;
        }
        let target = waku_protocol::boss_chat::ReplyTarget {
            event_id,
            appearance_id,
        };
        let reply = self.chat_reply_control(
            key,
            target,
            format!("boss-reply-{appearance_id}"),
            content,
            theme,
            cx,
        );
        if self.state.qa_sessions_enabled && key == waku_client::DaemonKey::Local
            && let Some(event) = state.chat_events.get(*reader.events.get(&event_id)?)
            && let Some(project) = event.project_id
            && self.state.projects.iter().any(|p| p.id == project)
            && (reader.deliverable_completions.contains(&event.id)
                || matches!(event.content, waku_protocol::boss_chat::EventContent::Outcome { .. })
                    && state.outcomes.iter().any(|o| Some(o.id) == event.outcome_id
                        && o.state == waku_protocol::boss::OutcomeState::Completed))
        {
            let label = if let Some(record) = self.state.qa_sessions.values().find(|r| r.project_id == project) {
                Some(match self.qa_progress.get(&record.session_id) {
                    Some((passed, total)) if passed == total => "Review & promote".to_string(),
                    Some((passed, total)) => format!("Resume QA ({passed}/{total})"),
                    None if record.config.ready_branch.trim().is_empty() => "Close previous QA session".to_string(),
                    None => "Resume QA".to_string(),
                })
            } else if self.state.qa_configs.get(&project).is_none_or(|c| c.ready_branch.trim().is_empty()) {
                Some("Set up QA".to_string())
            } else {
                match self.qa_counts.get(&project) {
                    Some(Some(n)) => Some(format!("Start QA ({n})")),
                    Some(None) => None,
                    None => Some("Start QA".to_string()),
                }
            };
            if let Some(label) = label {
                let action = settings::settings_button(
                    SharedString::from(format!("qa-{appearance_id}")), label, true,
                    false, true, *theme, cx, move |this, window, cx| {
                        this.begin_qa(project, false, window, cx);
                    },
                );
                return Some(div().flex().items_center().gap(px(6.0)).child(reply).child(action).into_any_element());
            }
        }
        if reader.superseded_proposals.contains(&event_id) {
            return Some(reply);
        }
        use waku_protocol::boss_chat::CoordinatorTurn;

        let prompt = reader.proposal_approval_prompts.get(&event_id)
            .and_then(|&index| state.chat_prompts.get(index));
        let receipt = prompt.and_then(|prompt| {
            let request = reader.request_turns.get(&prompt.id)
                .and_then(|&index| state.chat_requests.get(index));
            super::transcript::proposal_approval_receipt(prompt, request)
        });
        let in_flight = self.boss_ui.proposal_approvals_in_flight.contains(&(key, event_id));
        let status = if in_flight {
            Some((
                motion::spin_slow(icon("icons/loader-circle.svg", 14.0, theme.text_secondary)),
                tr!("boss.proposal_approving"),
            ))
        } else {
            receipt.map(|receipt| {
                let (glyph, label) = match receipt {
                    CoordinatorTurn::Pending => return (
                        motion::spin_slow(icon("icons/loader-circle.svg", 14.0, theme.text_secondary)),
                        tr!("boss.proposal_approving"),
                    ),
                    CoordinatorTurn::Settled(true) => {
                        ("icons/check.svg", tr!("boss.proposal_approved"))
                    }
                    CoordinatorTurn::Settled(false) => {
                        ("icons/circle-alert.svg", tr!("boss.proposal_approval_failed"))
                    }
                    CoordinatorTurn::Unconfirmed => {
                        ("icons/circle-alert.svg", tr!("boss.proposal_approval_unconfirmed"))
                    }
                };
                (icon(glyph, 14.0, theme.text_secondary).into_any_element(), label)
            })
        };
        if status.is_none() && !reader.approvable_proposals.contains(&event_id) {
            return Some(reply);
        }
        let actions = div().flex().items_center().gap(px(4.0)).child(reply);
        let approval = div()
            .h(px(27.0))
            .px(px(7.0))
            .gap(px(5.0))
            .ui_text(TextRole::Compact)
            .text_color(theme.text_secondary)
            .flex()
            .items_center();
        if let Some((icon, label)) = status {
            return Some(actions.child(approval.child(icon).child(label)).into_any_element());
        }

        let session = state.session_id?;
        // Retry the durable input with its original quote, even from another
        // appearance of the proposal or after reopening Boss Chat.
        let (target, prompt_id) = prompt.and_then(|prompt| Some((
            waku_protocol::boss_chat::ReplyTarget {
                event_id,
                appearance_id: prompt.reply_appearance?,
            },
            prompt.id,
        ))).map_or((target, None), |(target, id)| (target, Some(id)));
        let id = format!("boss-approve-{appearance_id}");
        let focus = self.transcript_control_focus(id.clone(), cx);
        let approve = approval
            .text_color(theme.text_ghost)
            .id(SharedString::from(id))
            .track_focus(&focus)
            .tab_index(0)
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay_strong))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                let mut submission = super::ComposerSubmission::plain(
                    waku_protocol::boss_chat::APPROVE_PROPOSAL.into(),
                );
                submission.boss_reply = Some(target);
                submission.queued_id = prompt_id;
                this.submit_routed_boss_chat(key, session, submission, cx);
            })
            .child(icon("icons/check.svg", 14.0, theme.text_ghost))
            .child(if prompt_id.is_some() {
                tr!("boss.proposal_approval_retry")
            } else {
                tr!("boss.approve_proposal")
            });
        Some(actions.child(approve).into_any_element())
    }

    #[track_caller]
    fn boss_reply_reference(
        &self,
        message_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.transcript_boss_chat_key()?;
        let state = self.boss_ui.states.get(&key)?;
        let reader = &self.boss_ui.chat_reading;
        let prompt = reader.prompts.get(&message_id)
            .and_then(|index| state.chat_prompts.get(*index))
            .filter(|prompt| prompt.id == message_id);
        let (target, excerpt) = if let Some(prompt) = prompt {
            (prompt.reply_target()?, prompt.reply_excerpt.as_deref())
        } else {
            let (target, excerpt) = self.boss_ui.chat_previews.get(&key)?
                .iter().find(|preview| preview.message.id == message_id)?
                .reply.as_ref()?;
            (*target, excerpt.as_deref())
        };
        let reference = div()
            .min_w_0()
            .flex_none()
            .mb(px(5.0))
            .pl(px(7.0))
            .border_l_2()
            .border_color(theme.border_subtle)
            .ui_text(TextRole::Compact)
            .text_color(theme.text_secondary);
        let source_visible = self.boss_chat_row_positions.borrow()
            .appearances.contains_key(&target.appearance_id);
        let source_in_older_page = state.chat_timeline.has_older
            && !reader.appearances.contains_key(&target.appearance_id);
        let excerpt = excerpt.filter(|_| source_visible || source_in_older_page);
        let Some(excerpt) = excerpt else {
            return Some(reference.child(tr!("boss.reply_original_unavailable")).into_any_element());
        };
        let excerpt = md::parser::reply_quote_text(excerpt);
        let label = tr!("boss.reply_original");
        let id = format!("boss-reply-reference-{message_id}");
        let focus = self.transcript_control_focus(id.clone(), cx);
        Some(reference
            .id(SharedString::from(id))
            .track_focus(&focus)
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay_strong))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .aria_label(format!("{label}: {excerpt}"))
            .on_activation(cx, move |this, _, cx| {
                this.jump_to_boss_reply(key, target, true, cx);
            })
            .child(
                div()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_overflow(gpui::TextOverflow::Truncate("...".into()))
                    .overflow_hidden()
                    .child(excerpt),
            )
            .into_any_element())
    }

    fn chat_reply_control(
        &self,
        key: waku_client::DaemonKey,
        target: waku_protocol::boss_chat::ReplyTarget,
        id: String,
        content: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let excerpt = super::composer::boss_composer_reply_excerpt(content);
        let focus = self.transcript_control_focus(id.clone(), cx);
        div()
            .id(SharedString::from(id))
            .track_focus(&focus)
            .tab_index(0)
            .h(px(27.0))
            .px(px(7.0))
            .gap(px(5.0))
            .ui_text(TextRole::Compact)
            .ml(px(2.))
            .text_color(theme.text_ghost)
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(theme.overlay_strong))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(tr!("boss.reply_to_event")))
            .on_activation(cx, move |this, window, cx| {
                this.boss_ui
                    .reply_drafts
                    .insert(key, (target, excerpt.clone()));
                window.focus(&this.composer.read(cx).focus(), cx);
                cx.notify();
            })
            .child(icon("icons/undo.svg", 14.0, theme.text_ghost))
            .child(tr!("boss.reply_to_event"))
            .into_any_element()
    }

    #[track_caller]
    fn boss_card_disclosure(
        &self,
        id: Uuid,
        kind: TranscriptRowKind,
        tag: (&'static str, String),
        label: Option<String>,
        summary: &str,
        summary_color: Option<Hsla>,
        faded: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (symbol, tag_label) = tag;
        let expanded = self.boss_ui.chat_reading.expanded_cards.contains(&id);
        let control = format!("boss-disclosure-{id}");
        let focus = self.transcript_control_focus(control.clone(), cx);
        let arrow = if expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" };
        let summary = crate::model::truncate_chars(summary.trim(), 160).replace(['\r', '\n'], " ");
        let aria = match &label {
            Some(label) => format!("{tag_label} · {label} · {summary}"),
            None => format!("{tag_label} · {summary}"),
        };
        let overhang = px(5.);
        let detail_color = if faded { theme.text_tertiary } else { theme.text_secondary };
        div()
            .id(SharedString::from(control.clone()))
            .debug_selector(move || control.clone())
            .track_focus(&focus)
            .tab_index(0)
            // Stretch past both ends without shrinking the heading.
            .ml(-overhang - px(BOSS_EVENT_TAG_OUTDENT))
            .mr(-overhang)
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .p(overhang - hairline())
            .raised_card(theme, Card::File)
            .when(faded, |row| row.bg(theme.surface.opacity(0.55)))
            .ui_text(TextRole::Compact)
            .text_color(detail_color)
            .cursor_pointer()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .aria_label(aria)
            .on_activation(cx, move |this, _, cx| {
                this.toggle_boss_chat_disclosure(kind, id, false);
                cx.notify();
            })
            .child(Self::boss_event_tag(
                symbol, tag_label, theme.text_secondary, theme.event_background,
            ))
            .when_some(label, |row, label| row.child(div().flex_none().child(label)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(summary_color.unwrap_or(detail_color))
                    .child(summary),
            )
            .child(icon(arrow, 14.0, detail_color).flex_none())
            .into_any_element()
    }

    #[track_caller]
    fn render_boss_planning_work(
        &self,
        id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use waku_protocol::boss_chat::EventContent;
        let Some(key) = self.transcript_boss_chat_key() else {
            return div().into_any_element();
        };
        let Some(event) = self.boss_context_event(id) else {
            return div().into_any_element();
        };
        let (EventContent::Planning { text, .. }, Some(session_id)) = (&event.content, event.task_id) else {
            return div().into_any_element();
        };
        let state = &self.boss_ui.states[&key];
        let plan = state.planning.iter().find(|plan| plan.id == id);
        let approved = plan.is_some_and(|plan| plan.finalized_at.is_some());
        if approved && !self.boss_ui.chat_reading.expanded_cards.contains(&id) {
            return div().into_any_element();
        }

        let link_id = format!("boss-planning-session-{id}");
        let link_focus = self.transcript_control_focus(link_id.clone(), cx);
        let link = transcript_employee_card(theme)
            .id(SharedString::from(link_id))
            .track_focus(&link_focus)
            .tab_index(0)
            .aria_label(format!("{} · {text}", tr!("boss.open_planning_session")))
            .tooltip(Tooltip::text(tr!("boss.open_planning_session")))
            .on_activation(cx, move |this, _, cx| {
                this.open_right_panel_surface(RightPanelSurface::SideChat(session_id), cx);
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon("icons/map.svg", 16.0, theme.text_secondary))
                    .child(div().min_w_0().truncate().child(text.clone())),
            );
        let mut card = div().flex().flex_col().gap(px(6.0)).child(link);
        let available = self.state.sessions.iter().find(|session| session.id == session_id)
            .is_none_or(|session| session.archived_at.is_none() && !self.plan_execution_locked(session));
        if self.plan_approval_in_flight(session_id) && !approved {
            card = card.child(div().ui_text(TextRole::Compact).child(tr!("boss.plan_approving")));
        } else if let Some(plan) = plan.filter(|_| !approved && available) {
            let control = format!("boss-approve-plan-{id}");
            let focus = self.transcript_control_focus(control.clone(), cx);
            let plan_file = plan.plan_file.clone();
            let reviewed = self.reviewed_plan(key, session_id, &plan_file).is_some();
            let hint = if reviewed {
                tr!("boss.plan_approve_hint")
            } else {
                tr!("boss.plan_review_hint")
            };
            card = card.child(
                div()
                    .id(SharedString::from(control))
                    .track_focus(&focus)
                    .tab_index(0)
                    .self_start()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(theme.raised)
                    .ui_text(TextRole::Compact)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.raised.blend(theme.overlay_strong)))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .tooltip(Tooltip::text(hint))
                    .on_activation(cx, move |this, _, cx| {
                        this.review_or_approve_plan(key, session_id, plan_file.clone(), reviewed, cx);
                    })
                    .child(icon("icons/check.svg", 12.0, theme.text_secondary))
                    .child(tr!("boss.plan_finalize")),
            );
        }
        card.into_any_element()
    }

    #[track_caller]
    fn boss_request_notice(
        &self,
        key: waku_client::DaemonKey,
        prompt: &waku_protocol::boss_chat::Prompt,
        kind: TranscriptRowKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use waku_protocol::boss_chat::{ReplyTarget, RequestNotice, RequestStatus};
        let state = self.boss_ui.states.get(&key)?;
        let reader = &self.boss_ui.chat_reading;
        let request = reader.request_turns.get(&prompt.id).and_then(|&i| state.chat_requests.get(i));
        let saved = state.chat_timeline.notices.get(&prompt.id).copied();
        let notice = request_notice_kind(prompt, request, saved)?;
        let approval = super::transcript::is_admitted_proposal_approval(prompt, request);
        let settled = reader.settled_cards.contains(&prompt.id);
        let approval_settled = settled
            || request.is_some_and(|request| {
                matches!(
                    request.status,
                    RequestStatus::Completed | RequestStatus::Failed | RequestStatus::Cancelled
                )
            });
        let label = match (approval, notice, settled) {
            (true, _, _) if approval_settled => tr!("boss.request_started_approved"),
            (true, _, _) => tr!("boss.request_starting_approved"),
            (false, RequestNotice::Started, false) => tr!("boss.request_started"),
            (false, RequestNotice::Resumed, false) => tr!("boss.request_resumed"),
            (false, RequestNotice::Updated, false) => tr!("boss.request_updated"),
            (false, RequestNotice::Started, true) => tr!("boss.request_delegated"),
            (false, RequestNotice::Resumed, true) => tr!("boss.request_did_resume"),
            (false, RequestNotice::Updated, true) => tr!("boss.request_did_update"),
        };
        let project =
            self.boss_chat_context_label(request.and_then(|r| r.project_id).or(prompt.project_id));
        let header = |label, project| {
            Self::boss_event_header(
                "icons/message-square.svg",
                label,
                EventContext { project, outcome: None },
                theme.text_secondary,
                theme.event_background,
                theme,
            )
        };
        let Some((request, session)) = request.and_then(|r| Some((r, r.coordinator_session?)))
        else {
            return Some(header(label, project));
        };
        let title = self
            .state
            .sessions
            .iter()
            .find(|task| task.id == session)
            .and_then(|task| {
                // Older coordinators stored "Boss request" as a manual title.
                match task.title.as_str() {
                    "Boss request" | AgentSession::DEFAULT_TITLE | "" => {
                        task.auto_title.as_deref().filter(|_| !task.auto_title_is_prompt)
                    }
                    title => Some(title),
                }
            })
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let origin = reader
                    .prompts
                    .get(&request.id)
                    .and_then(|&i| state.chat_prompts.get(i))
                    .unwrap_or(prompt);
                crate::model::truncate_chars(origin.text.trim(), 100).replace(['\r', '\n'], " ")
            });
        let display_status = self.boss_request_display_status(request);
        let status = match display_status {
            RequestStatus::Received => tr!("sidebar.status_waiting"),
            RequestStatus::Active if request.following_up() => tr!("boss.chat_following_up"),
            RequestStatus::Active => tr!("background.status.running"),
            RequestStatus::Blocked => tr!("boss.chat_blocker"),
            RequestStatus::Completed => tr!("background.status.completed"),
            RequestStatus::Failed => tr!("sidebar.status_failed"),
            RequestStatus::Cancelled => tr!("session.stopped"),
        };
        let header = if settled {
            let expanded = reader.expanded_cards.contains(&prompt.id);
            let summary = match &project {
                Some(project) => format!("{title} · {project}"),
                None => title.clone(),
            };
            let disclosure = self.boss_card_disclosure(
                prompt.id,
                kind,
                ("icons/message-square.svg", label),
                None,
                &summary,
                None,
                request.status == RequestStatus::Completed,
                theme,
                cx,
            );
            if !expanded {
                return Some(div().pt(px(BOSS_CHAT_GROUP_GAP)).child(disclosure).into_any_element());
            }
            disclosure
        } else {
            header(label, project)
        };
        let id = format!("boss-request-{}", prompt.id);
        let focus = self.transcript_control_focus(id.clone(), cx);
        let aria_label = format!("{} · {title} · {status}", tr!("boss.open_request"));
        let status_indicator = match display_status {
            RequestStatus::Active if !request.following_up() => motion::spin_slow(icon(
                "icons/loader-circle.svg",
                12.0,
                theme.text_secondary,
            )),
            RequestStatus::Completed => icon("icons/check.svg", 14.0, theme.text_secondary)
                .flex_none()
                .into_any_element(),
            _ => div()
                .flex_none()
                .text_size(sp(12.0))
                .line_height(sp(16.0))
                .text_color(theme.text_secondary)
                .child(status)
                .into_any_element(),
        };
        let link = transcript_employee_card(theme)
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .track_focus(&focus)
            .tab_index(0)
            .focus_visible(|style| {
                style
                    .bg(theme.focus_highlight())
                    .border_color(theme.text_secondary)
            })
            .aria_label(aria_label)
            .tooltip(Tooltip::text(tr!("boss.open_request")))
            .on_activation(cx, move |this, _, cx| {
                this.select_session(session, cx);
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.boss_avatar_animated(&state.identity, 28.0, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(sp(13.0))
                                            .line_height(sp(16.0))
                                            .child(state.identity.name.clone()),
                                    )
                                    .child(status_indicator),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(sp(12.0))
                                    .line_height(sp(16.0))
                                    .child(title),
                            ),
                    ),
            );
        let target = ReplyTarget { event_id: prompt.id, appearance_id: prompt.id };
        let mut actions = div().flex().items_center().gap(px(4.0)).child(self.chat_reply_control(
            key, target, format!("boss-request-reply-{}", prompt.id), &prompt.text, theme, cx,
        ));
        if matches!(request.status, RequestStatus::Active | RequestStatus::Blocked) {
            let request_id = request.id;
            let expected_version = request.version;
            let id = format!("boss-request-stop-{}", prompt.id);
            let focus = self.transcript_control_focus(id.clone(), cx);
            actions = actions.child(div()
                .id(SharedString::from(id))
                .track_focus(&focus)
                .tab_index(0)
                .flex().items_center().gap(px(5.0)).h(px(27.0)).px(px(7.0))
                .rounded(px(8.0)).text_size(sp(12.0)).text_color(theme.text_ghost)
                .cursor_pointer()
                .hover(|style| style.bg(theme.overlay_strong))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .tooltip(Tooltip::text(tr!("boss.stop_request")))
                .on_activation(cx, move |this, _, cx| {
                    this.stop_boss_request(key, request_id, expected_version, cx);
                })
                .child(icon("icons/stop.svg", 14.0, theme.text_ghost))
                .child(tr!("composer.stop")));
        }
        Some(
            div()
                .pt(px(BOSS_CHAT_GROUP_GAP))
                .flex()
                .flex_col()
                .gap(px(BOSS_CHAT_GROUP_GAP))
                .child(header)
                .child(link)
                .child(actions)
                .into_any_element(),
        )
    }

    #[track_caller]
    fn boss_chat_routing_notice(
        &self,
        message_id: Uuid,
        kind: TranscriptRowKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use waku_protocol::boss_chat::Routing;
        let key = self.transcript_boss_chat_key()?;
        let state = self.boss_ui.states.get(&key)?;
        let prompt = state.chat_prompts.get(*self.boss_ui.chat_reading.prompts.get(&message_id)?)?;
        if prompt.id != message_id {
            return None;
        }
        let (explanation, retry) = match &prompt.routing {
            Routing::Retry { message } => (message, true),
            Routing::Clarify { message } => (message, false),
            Routing::Classified { .. } | Routing::Routed { .. } => {
                return self.boss_request_notice(key, prompt, kind, theme, cx);
            }
            _ => return None,
        };
        let mut notice = div().flex().flex_wrap().items_center().gap(px(8.0)).pt(px(BOSS_CHAT_GROUP_GAP))
            .text_size(sp(12.0)).text_color(theme.text_secondary).child(explanation.clone());
        if retry && prompt.text != waku_protocol::boss_chat::APPROVE_PROPOSAL
            && !self.boss_ui.chat_retries_in_flight.contains(&prompt.id)
        {
            let id = format!("boss-chat-retry-{}", prompt.id);
            let focus = self.transcript_control_focus(id.clone(), cx);
            let prompt = prompt.clone();
            let message = self.boss_timeline_message(message_id)?.clone();
            notice = notice.child(div()
                .id(SharedString::from(id))
                .track_focus(&focus)
                .tab_index(0)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme.overlay_strong))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .on_activation(cx, move |this, _, cx| {
                    this.retry_boss_chat_prompt(key, prompt.clone(), message.clone(), cx);
                })
                .child(tr!("common.retry")));
        }
        Some(notice.into_any_element())
    }

    fn boss_chat_started_outcomes(
        &self,
        message_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<EventContext<AnyElement>> {
        let Some(key) = self.transcript_boss_chat_key() else {
            return Vec::new();
        };
        let Some(state) = self.boss_ui.states.get(&key) else {
            return Vec::new();
        };
        let reader = &self.boss_ui.chat_reading;
        let source = self.boss_chat_row_positions.borrow().outcome_sources
            .get(&message_id).copied().unwrap_or(message_id);
        let Some(outcomes) = reader.started_outcomes.get(&source) else {
            return Vec::new();
        };
        let project = reader
            .prompts
            .get(&message_id)
            .and_then(|&i| state.chat_prompts.get(i))
            .and_then(|prompt| self.boss_chat_context_label(prompt.project_id));
        outcomes
            .iter()
            .filter_map(|&index| state.outcomes.get(index))
            .map(|outcome| EventContext {
                project: project.clone(),
                outcome: Some(self.boss_outcome_label(
                    reader.outcome_requests.get(&outcome.id).copied(),
                    format!("boss-started-outcome-{message_id}-{}", outcome.id),
                    outcome.outcome.clone(),
                    theme,
                    cx,
                )),
            })
            .collect()
    }

    fn boss_context_is_quote(&self, id: Uuid) -> bool {
        let reader = &self.boss_ui.chat_reading;
        self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
            .and_then(|state| state.chat_appearances.get(*reader.appearances.get(&id)?))
            .is_some_and(|row| row.repeated_context)
    }

    pub(super) fn boss_context_message(&self, id: Uuid) -> Option<Message> {
        if let Some(message) = self.boss_timeline_message(id)
            && !matches!(message.notice, Some(TranscriptNotice::BossOutcomeCompleted { .. }))
        {
            return Some(message.clone());
        }
        let event = self.boss_context_event(id)?;
        let mut message = Message::new(MessageRole::Assistant, boss_event_message_text(event)?);
        message.id = id;
        message.created_at = event.created_at / 1000;
        message.streaming = self.boss_ui.states.get(&self.transcript_boss_chat_key()?)?
            .chat_timeline.live.contains(&id);
        Some(message)
    }

    pub(super) fn boss_context_text(&self, id: Uuid) -> Option<&str> {
        boss_event_message_text(self.boss_context_event(id)?)
    }

    pub(super) fn boss_context_event(&self, id: Uuid) -> Option<&waku_protocol::boss_chat::Event> {
        let state = self.boss_ui.states.get(&self.transcript_boss_chat_key()?)?;
        state
            .chat_events
            .get(*self.boss_ui.chat_reading.events.get(&id)?)
            .filter(|e| e.id == id)
    }

    fn boss_event_reference_context(&self, id: Uuid) -> Option<crate::model::ReferenceContext> {
        let event = self.boss_context_event(id)?;
        let state = self.boss_ui.states.get(&self.transcript_boss_chat_key()?)?;
        let reader = &self.boss_ui.chat_reading;
        let prompt = |id| state.chat_prompts.get(*reader.prompts.get(&id)?);
        let parent = event.parent_id.and_then(prompt);
        let origin = prompt(event.request_id);
        let task = event
            .task_id
            .and_then(|id| self.state.sessions.iter().find(|session| session.id == id));
        let boss_project = self.transcript_session()?.project_id;
        let project_id = event
            .project_id
            .or_else(|| {
                task.map(|task| task.project_id)
                    .filter(|id| *id != boss_project)
            })
            .or_else(|| parent.and_then(|prompt| prompt.project_id))
            .or_else(|| origin.and_then(|prompt| prompt.project_id));
        if let Some(project_id) = project_id {
            let project = self
                .state
                .projects
                .iter()
                .find(|project| project.id == project_id)
                .or_else(|| self.boss_ui.projects.get(&project_id))?;
            return Some(crate::model::ReferenceContext {
                project_root: project.path.clone(),
                worktree: task
                    .filter(|task| task.project_id == project_id)
                    .and_then(|task| task.workspace.path())
                    .map(Path::to_path_buf),
            });
        }
        parent
            .or(origin)
            .and_then(|prompt| super::transcript::single_project_prompt_context(&prompt.text))
    }

    #[track_caller]
    fn boss_chat_header(
        &self,
        kind: TranscriptRowKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use waku_protocol::boss_chat::EventContent;
        let key = self.transcript_boss_chat_key()?;
        let state = self.boss_ui.states.get(&key)?;
        let reader = &self.boss_ui.chat_reading;
        let event = match kind {
            TranscriptRowKind::Message(index) => {
                let id = self.transcript_session()?.messages.get(index)?.id;
                self.boss_context_event(id)?
            }
            TranscriptRowKind::BossChatContext(id) | TranscriptRowKind::BossChatDeliverable(id) => {
                self.boss_context_event(id)?
            }
            _ => return None,
        };
        if reader.settled_cards.contains(&event.id)
            && event.content.is_proposal()
            && let Some(text) = boss_event_message_text(event)
        {
            let tag = if reader.superseded_proposals.contains(&event.id) {
                ("icons/replace.svg", tr!("boss.proposal_superseded"))
            } else if reader.approved_proposals.contains(&event.id) {
                ("icons/circle-check.svg", tr!("boss.proposal_approved"))
            } else {
                ("icons/undo.svg", tr!("boss.chat_replied"))
            };
            return Some(self.boss_card_disclosure(
                event.id,
                kind,
                tag,
                None,
                &md::parser::reply_quote_text(text),
                Some(theme.text_tertiary),
                false,
                theme,
                cx,
            ));
        }
        let mut background = theme.event_background;
        let (symbol, label, color) = match &event.content {
            _ if event.content.is_proposal() => (
                "icons/sparkle.svg", tr!("boss.chat_proposal"), theme.text_secondary,
            ),
            EventContent::Planning { text, .. } => {
                if state.planning.iter().any(|plan| plan.id == event.id && plan.finalized_at.is_some()) {
                    return Some(self.boss_card_disclosure(
                        event.id,
                        kind,
                        ("icons/circle-check.svg", tr!("boss.plan_approved")),
                        None,
                        text,
                        None,
                        false,
                        theme,
                        cx,
                    ));
                }
                ("icons/map.svg", tr!("boss.planning_work"), theme.text_secondary)
            }
            EventContent::Answer { intent, .. } => {
                use waku_protocol::boss_chat::AnswerIntent;
                let (icon, label) = match intent {
                    None => ("icons/message-square.svg", tr!("boss.chat_answer")),
                    Some(AnswerIntent::Proposal) => ("icons/sparkle.svg", tr!("boss.chat_proposal")),
                    Some(AnswerIntent::Plan) => ("icons/map.svg", tr!("boss.chat_plan")),
                    Some(AnswerIntent::Findings) => ("icons/search.svg", tr!("boss.chat_findings")),
                    Some(AnswerIntent::Review) => ("icons/git-pull-request.svg", tr!("boss.chat_answer_review")),
                    Some(AnswerIntent::Summary) => ("icons/list.svg", tr!("boss.chat_summary")),
                };
                (icon, label, theme.text_secondary)
            }
            EventContent::Decision { .. } => (
                "icons/corner-down-right.svg",
                tr!("boss.decision_card"),
                theme.text_secondary,
            ),
            EventContent::Blocker { text, .. } if reader.settled_cards.contains(&event.id) => {
                let summary = reader.replies.get(&event.id)
                    .and_then(|&index| state.chat_prompts.get(index))
                    .map_or(text, |reply| &reply.text);
                return Some(self.boss_card_disclosure(
                    event.id,
                    kind,
                    ("icons/circle-check.svg", tr!("boss.chat_unblocked")),
                    None,
                    summary,
                    None,
                    true,
                    theme,
                    cx,
                ));
            }
            EventContent::Blocker { urgent, .. } => {
                if reader.replies.contains_key(&event.id) {
                    (
                        "icons/undo.svg",
                        tr!("boss.chat_replied"),
                        theme.text_secondary,
                    )
                } else {
                    background = gpui::rgba(0xCC820F1C).into();
                    if *urgent {
                        (
                            "icons/circle-alert.svg",
                            tr!("boss.chat_urgent"),
                            theme.warning,
                        )
                    } else {
                        (
                            "icons/circle-help.svg",
                            tr!("boss.chat_blocker"),
                            theme.warning,
                        )
                    }
                }
            }
            EventContent::Deliverable { .. } if reader.revised_plan_events.contains(&event.id) => (
                "icons/book-open.svg",
                tr!("boss.chat_revised_plan"),
                theme.text_secondary,
            ),
            EventContent::Deliverable { deliverable_id }
                if state
                    .deliverables
                    .iter()
                    .any(|file| file.id == *deliverable_id && file.plan_id.is_some()) =>
            {
                ("icons/book-open.svg", tr!("boss.chat_plan"), theme.text_secondary)
            }
            EventContent::Deliverable { .. }
                if !reader.deliverable_completions.contains(&event.id) =>
            {
                ("icons/paperclip.svg", tr!("boss.chat_file"), theme.text_secondary)
            }
            EventContent::Outcome {
                completion: Some(waku_protocol::boss_chat::CompletionScope::Assignment), ..
            } => (
                "icons/check.svg",
                tr!("boss.chat_assignment_finished"),
                theme.success,
            ),
            EventContent::Outcome { completion: None, .. }
                if !state.outcomes.iter().any(|outcome| {
                    Some(outcome.id) == event.outcome_id
                        && outcome.state == waku_protocol::boss::OutcomeState::Completed
                }) =>
            {
                (
                    "icons/message-square.svg",
                    tr!("boss.chat_update"),
                    theme.text_secondary,
                )
            }
            EventContent::Outcome { .. } => {
                background = theme.success.opacity(0.12);
                ("icons/check.svg", tr!("boss.chat_completed"), theme.success)
            }
            _ => {
                background = theme.success.opacity(0.12);
                ("icons/circle-check.svg", tr!("boss.chat_completed"), theme.success)
            }
        };
        let mut context =
            self.boss_chat_event_context(state, event.project_id, event.outcome_id, event.task_id);
        // Older completions and agents without a final message carry only the title.
        if let EventContent::Outcome { text, .. } = &event.content
            && context.outcome.as_ref() == Some(text)
            && (!reader.settled_cards.contains(&event.id) || reader.expanded_cards.contains(&event.id))
        {
            context.outcome = None;
        }
        let request = event.outcome_id
            .filter(|id| state.outcomes.iter().any(|outcome| outcome.id == *id))
            .and_then(|_| self.boss_event_outcome_request(event));
        let context = EventContext {
            project: context.project,
            outcome: context.outcome.map(|title| self.boss_outcome_label(
                request, format!("boss-event-outcome-{}", event.id), title, theme, cx,
            )),
        };
        Some(Self::boss_event_header(
            symbol, label, context, color, background, theme,
        ))
    }

    fn boss_event_outcome_request(&self, event: &waku_protocol::boss_chat::Event) -> Option<Uuid> {
        let outcome = event.outcome_id?;
        self.boss_ui.chat_reading.outcome_requests.get(&outcome).copied()
            .or_else(|| (!event.request_id.is_nil()).then_some(event.request_id))
    }

    fn boss_title_only_event_request(&self, id: Uuid, content: &str) -> Option<Uuid> {
        let event = self.boss_context_event(id)?;
        let waku_protocol::boss_chat::EventContent::Outcome { text, .. } = &event.content else {
            return None;
        };
        let state = self.boss_ui.states.get(&self.transcript_boss_chat_key()?)?;
        let outcome = state.outcomes.iter().find(|outcome| Some(outcome.id) == event.outcome_id)?;
        (text == &outcome.outcome && content == text)
            .then(|| self.boss_event_outcome_request(event))
            .flatten()
            .filter(|id| self.boss_ui.chat_reading.request_sessions.contains_key(id))
    }

    #[track_caller]
    fn boss_outcome_label(
        &self,
        request: Option<Uuid>,
        id: String,
        title: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = div().min_w_0();
        let Some(session) = request.and_then(|id| self.boss_ui.chat_reading.request_sessions.get(&id).copied()) else {
            return label.child(title).into_any_element();
        };
        let focus = self.transcript_control_focus(id.clone(), cx);
        label
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .track_focus(&focus)
            .tab_index(0)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(4.0))
            .tooltip(Tooltip::text(tr!("boss.open_request")))
            .hover(|style| style.text_color(theme.text))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                this.select_session(session, cx);
            })
            .child(div().min_w_0().child(title))
            .child(icon("icons/chevron-right.svg", 10.0, theme.text_secondary).flex_none())
            .into_any_element()
    }

    #[track_caller]
    fn boss_event_header(
        symbol: &'static str,
        label: impl IntoElement,
        context: EventContext<AnyElement>,
        color: Hsla,
        background: Hsla,
        theme: &Theme,
    ) -> AnyElement {
        let has_both = context.project.is_some() && context.outcome.is_some();
        div()
            .ml(px(-BOSS_EVENT_TAG_OUTDENT))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(13.))
            .ui_text(TextRole::Compact)
            .child(Self::boss_event_tag(symbol, label, color, background))
            .when(
                context.project.is_some() || context.outcome.is_some(),
                |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .text_color(theme.text_secondary)
                            .when_some(context.project, |line, project| {
                                line.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(project),
                                )
                            })
                            .when(has_both, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .w(px(1.))
                                        .h(px(13.))
                                        .bg(theme.metadata_rule),
                                )
                            })
                            .when_some(context.outcome, |line, outcome| {
                                line.child(outcome)
                            }),
                    )
                },
            )
            .into_any_element()
    }

    fn boss_event_tag(
        symbol: &'static str,
        label: impl IntoElement,
        color: Hsla,
        background: Hsla,
    ) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .pl(px(8.))
            .pr(px(9.))
            .py(px(4.))
            .gap(px(6.))
            .rounded_full()
            .bg(background)
            .text_color(color)
            .child(icon(symbol, 15., color))
            .child(label)
    }

    fn boss_chat_context_label(&self, project_id: Option<Uuid>) -> Option<String> {
        let id = project_id?;
        self.state
            .projects
            .iter()
            .find(|project| project.id == id)
            .map(Project::display_name)
    }

    fn boss_chat_event_context(
        &self,
        state: &waku_protocol::boss::BossState,
        project_id: Option<Uuid>,
        outcome_id: Option<Uuid>,
        task_id: Option<Uuid>,
    ) -> EventContext {
        let project = self.boss_chat_context_label(project_id);
        let task = outcome_id
            .and_then(|id| {
                state
                    .outcomes
                    .iter()
                    .find(|outcome| outcome.id == id)
                    .map(|outcome| &outcome.outcome)
            })
            .or_else(|| {
                let id = task_id?;
                state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .find(|employee| employee.session_id == id)
                    .map(|employee| &employee.job_title)
            });
        EventContext {
            project: project.filter(|name| !name.trim().is_empty()),
            outcome: task.filter(|task| !task.trim().is_empty()).cloned(),
        }
    }

    fn boss_quote(
        &self,
        id: Uuid,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use waku_protocol::boss_chat::EventContent;
        let reader = &self.boss_ui.chat_reading;
        let content = self.transcript_boss_chat_key().and_then(|key| {
            let state = self.boss_ui.states.get(&key)?;
            let row = state.chat_appearances.get(*reader.appearances.get(&id)?)?;
            if let Some(&index) = reader.prompts.get(&row.event_id) {
                return Some(state.chat_prompts.get(index)?.text.clone());
            }
            let event = state.chat_events.get(*reader.events.get(&row.event_id)?)?;
            match &event.content {
                EventContent::Deliverable { deliverable_id } => {
                    Some(self.boss_deliverable(key, *deliverable_id)?.name.clone())
                }
                EventContent::Answer { text, .. }
                | EventContent::Decision { text }
                | EventContent::Outcome { text, .. }
                | EventContent::Planning { text, .. }
                | EventContent::Blocker { text, .. } => Some(text.clone()),
            }
        });
        let Some(text) = content else {
            return div().into_any_element();
        };
        if let Some(request) = self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
            .and_then(|state| state.chat_appearances.get(*reader.appearances.get(&id)?))
            .and_then(|row| self.boss_title_only_event_request(row.event_id, &text))
        {
            return self.boss_outcome_label(
                Some(request), format!("boss-quoted-outcome-{id}"), text, theme, cx,
            );
        }
        let preview = SharedString::from(text.replace(['\r', '\n'], " "));
        let padding = px(8.0);
        let font_size = sp(13.0);
        // Measure before reserving space for the chevron so it never causes
        // the very truncation that makes it appear.
        let width = self.transcript_layout_width.get() - padding - px(2.0);
        let line = window.text_system().layout_line(
            preview.clone(),
            font_size.to_pixels(window.rem_size()),
            &[window.text_style().to_run(preview.len())],
            None,
        );
        let quote = div()
            .w_full()
            .pl(padding)
            .border_l_2()
            .border_color(theme.border_subtle)
            .text_size(font_size)
            .text_color(theme.text_secondary);
        if line.width <= width {
            return quote.child(preview).into_any_element();
        }

        let expanded = reader.expanded_quotes.contains(&id);
        let control = format!("boss-quote-{id}");
        let focus = self.transcript_control_focus(control.clone(), cx);
        let arrow = if expanded {
            "icons/chevron-down.svg"
        } else {
            "icons/chevron-right.svg"
        };
        quote
            .id(SharedString::from(control))
            .track_focus(&focus)
            .tab_index(0)
            .flex()
            .gap(px(5.0))
            .cursor_pointer()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                this.toggle_boss_chat_disclosure(TranscriptRowKind::BossChatContext(id), id, true);
                cx.notify();
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .when(!expanded, |body| body.truncate())
                    .child(if expanded { text.into() } else { preview }),
            )
            .child(icon(arrow, 14.0, theme.text_secondary).flex_none())
            .into_any_element()
    }

    #[track_caller]
    fn render_chat_deliverable(
        &self,
        event_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use waku_protocol::boss_chat::EventContent;
        let Some(key) = self.transcript_boss_chat_key() else {
            return div().into_any_element();
        };
        let Some(state) = self.boss_ui.states.get(&key) else {
            return div().into_any_element();
        };
        let Some(event) = self.boss_context_event(event_id) else {
            return div().into_any_element();
        };
        let EventContent::Deliverable { deliverable_id } = event.content else {
            return div().into_any_element();
        };
        let Some(deliverable) = self.boss_deliverable(key, deliverable_id) else {
            return div().into_any_element();
        };
        let icon_path = if deliverable.directory {
            "icons/folder.svg"
        } else {
            "icons/file-clip.svg"
        };
        let plan = deliverable
            .plan_id
            .and_then(|id| state.planning.iter().find(|plan| plan.id == id));
        let plan_session = plan.map(|plan| plan.session_id);
        let title = plan.map_or(&deliverable.name, |plan| &plan.idea).clone();
        let context = plan.map(|plan| {
            if self.boss_ui.chat_reading.latest_plan_events.get(&plan.id) != Some(&event.id) {
                (tr!("boss.chat_superseded"), theme.text_secondary)
            } else if plan.finalized_at.is_some() {
                (tr!("boss.chat_approved"), theme.success)
            } else {
                (tr!("boss.chat_review"), theme.text_secondary)
            }
        });
        let appearance = event.id;
        let id = format!("boss-chat-deliverable-{appearance}");
        let focus = self.transcript_control_focus(id.clone(), cx);
        let card = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .track_focus(&focus)
            .tab_index(0)
            .w_full()
            .min_w_0()
            .min_h(px(36.))
            .px(px(12.) - hairline())
            .py(px(10.) - hairline())
            .raised_card(theme, Card::File)
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .on_activation(cx, move |this, _, cx| {
                if let Some(session) = plan_session
                    && this.sent_by_task_openable(session)
                {
                    this.request_session_activation(
                        session,
                        SessionActivationTransition::Visit,
                        cx,
                    );
                } else {
                    this.open_deliverable_task(key, deliverable_id, cx);
                }
            })
            .child(icon(icon_path, 16.0, theme.text_secondary).flex_none())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .ui_text(TextRole::FileTitle)
                            .text_color(theme.text)
                            .child(title.clone()),
                    )
                    .when_some(context, |row, (label, color)| {
                        row.child(
                            div()
                                .ui_text(TextRole::Detail)
                                .text_color(color)
                                .child(label),
                        )
                    }),
            )
            .into_any_element();
        let reply = self.boss_reply_button_for(event.id, appearance, &title, theme, cx);
        let mut message = Message::new(MessageRole::Assistant, &title);
        message.id = event.id;
        let footer = render_message_footer(
            theme,
            &message,
            event.created_at / 1000,
            title.into(),
            self.copied_message_feedback.contains_key(&event.id),
            false,
            BOSS_EVENT_GROUP.into(),
            false,
            false,
            None,
            None,
            None,
            reply,
            cx.entity().downgrade(),
        );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(BOSS_CHAT_GROUP_GAP))
            .child(card)
            .child(footer)
            .into_any_element()
    }

    fn render_boss_event_card(
        &self,
        message: &Message,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (status_icon, title, detail, metadata, project) = match message.notice.as_ref()? {
            TranscriptNotice::BossNeedsHandoff {
                project, outcome, ..
            } => (
                icon("icons/arrow-right.svg", 16.0, theme.text_secondary),
                tr!("boss.handoff_filter"),
                message.content.clone(),
                outcome.clone().filter(|title| title != &message.content),
                Some(project.clone()),
            ),
            TranscriptNotice::BossDecision { employee, .. } => {
                let employee = *employee;
                let id = format!("boss-event-{}", message.id);
                let focus = self.transcript_control_focus(id.clone(), cx);
                return Some(
                    div()
                        .id(SharedString::from(id))
                        .track_focus(&focus)
                        .tab_index(0)
                        .cursor_pointer()
                        .rounded(px(6.0))
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.surface.blend(theme.overlay)))
                        .on_activation(cx, move |this, _, cx| this.open_sent_by_task(employee, cx))
                        .when(self.boss_context_event(message.id).is_none(), |row| {
                            row.child(div().text_size(sp(13.0)).pb(px(5.0)).child(tr!("boss.decision_card")))
                        })
                        .child(message.content.clone())
                        .into_any_element(),
                );
            }
            _ => return None,
        };
        let handoff_request = self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
            .and_then(|state| {
                let TranscriptNotice::BossNeedsHandoff { employee, outcome: Some(title), .. } =
                    message.notice.as_ref()?
                else {
                    return None;
                };
                state.outcomes.iter()
                    .find(|outcome| outcome.outcome == *title
                        && outcome.assignments.iter().any(|attempt| attempt.session == *employee))
                    .and_then(|outcome| self.boss_ui.chat_reading.outcome_requests.get(&outcome.id).copied())
                    .or_else(|| state.chat_requests.iter()
                        .find(|request| request.employees.contains(employee))
                        .map(|request| request.id))
            });
        let handoff_title_in_detail = matches!(message.notice.as_ref(),
            Some(TranscriptNotice::BossNeedsHandoff { outcome: Some(title), .. }) if title == &detail);
        let project_icon = if self.boss_chat_key().is_some_and(|key| key.is_remote()) {
            "icons/globe.svg"
        } else {
            "icons/folder.svg"
        };
        let notice = message.notice.clone()?;
        let focus = self.transcript_control_focus(format!("boss-event-{}", message.id), cx);
        Some(
            div()
                .id(SharedString::from(format!("boss-event-{}", message.id)))
                .track_focus(&focus)
                .tab_index(0)
                .cursor_pointer()
                .w_full()
                .min_w_0()
                .rounded(px(11.0))
                .border(hairline())
                .border_color(theme.border_subtle)
                .bg(theme.surface.blend(theme.overlay.opacity(0.7)))
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.surface.blend(theme.overlay)))
                .on_activation(cx, move |this, _, cx| match &notice {
                    TranscriptNotice::BossNeedsHandoff { employee, .. } => {
                        if let Some(key) = this.boss_chat_key() {
                            this.clear_boss_event_task_filters(key, cx);
                            let view = this.boss_ui.task_handoffs.entry(key).or_default();
                            view.selected = true;
                            view.reveal = Some(*employee);
                            this.open_right_panel_surface(RightPanelSurface::Goals, cx);
                        }
                    }
                    _ => {}
                })
                .when(self.boss_context_event(message.id).is_none(), |card| card.child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(8.0))
                        .child(status_icon)
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(sp(13.0))
                                .line_height(sp(18.0))
                                .child(title),
                        )
                        .when_some(project, |row, project| {
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .gap(px(4.0))
                                    .text_color(theme.text_secondary)
                                    .child(
                                        icon(project_icon, 12.0, theme.text_secondary).flex_none(),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(sp(12.0))
                                            .line_height(sp(18.0))
                                            .child(project),
                                    ),
                            )
                        })
                        .child(div().ml_auto().flex_none().child(icon(
                            "icons/chevron-right.svg",
                            12.0,
                            theme.text_secondary,
                        ))),
                ))
                .when_some(metadata, |row, metadata| {
                    row.child(
                        div()
                            .pl(px(24.0))
                            .text_size(sp(12.0))
                            .text_color(theme.text_secondary)
                            .line_clamp(2)
                            .child(self.boss_outcome_label(
                                handoff_request, format!("boss-handoff-outcome-{}", message.id),
                                metadata, theme, cx,
                            )),
                    )
                })
                .child(
                    div()
                        .pl(px(24.0))
                        .text_size(sp(12.5))
                        .text_color(theme.text)
                        .line_clamp(2)
                        .child(if handoff_title_in_detail {
                        self.boss_outcome_label(
                            handoff_request, format!("boss-handoff-outcome-{}", message.id),
                            detail, theme, cx,
                        )
                    } else {
                        detail.into_any_element()
                    }),
                )
                .into_any_element(),
        )
    }

    fn clear_boss_event_task_filters(
        &mut self,
        key: waku_client::DaemonKey,
        cx: &mut Context<Self>,
    ) {
        self.boss_ui.goals_project.remove(&key);
        if !self.boss_ui.goals_query.is_empty() {
            self.boss_ui.goals_query.clear();
            self.boss_goals_search
                .update(cx, |input, cx| input.clear(cx));
        }
    }

    /// The live card a `boss_summon` transcript marker becomes: avatar,
    /// name, job title, current status, and the employee's freshest
    /// assistant commentary clamped to two lines. The whole card opens the
    /// employee's chat — the same route the mention chips take.
    ///
    /// Status and commentary read live state; identity reads the roster
    /// while the employee is on it — tracking renames and avatar re-rolls —
    /// and falls back to the marker's frozen summon-time payload once the
    /// record retires or the task archives.
    pub(super) fn render_summon_card(
        &self,
        owner_session: Uuid,
        card: &waku_protocol::model::BossSummonCard,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let employee_id = card.session_id;
        let employee = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == employee_id);
        let identity = self.boss_session_identity(employee_id).or_else(|| {
            (!card.name.is_empty() || !card.avatar_seed.is_empty()).then(|| {
                waku_protocol::boss::BossIdentity {
                    id: employee_id,
                    name: card.name.clone(),
                    avatar_seed: card.avatar_seed.clone(),
                    avatar_style: card.avatar_style,
                }
            })
        });
        let name = identity
            .as_ref()
            .map(|identity| identity.name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| employee.map(|session| session.title.clone()))
            .unwrap_or_else(|| employee_id.to_string());
        let job_title = self
            .boss_ui
            .job_titles
            .get(&employee_id)
            .cloned()
            .unwrap_or_else(|| card.job_title.clone());
        // Freshest assistant message, tail-first: while the employee streams
        // its newest message lands here chunk by chunk.
        let commentary = employee
            .and_then(|session| {
                session
                    .messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message.role == MessageRole::Assistant
                            && !message.hidden
                            && !message.visible_content().trim().is_empty()
                    })
                    .map(|message| first_message_paragraph(message.visible_content()))
            })
            .unwrap_or_default();
        // The clamp measures trimmed text — a reply that opens with blank
        // lines or whitespace-only paragraphs must not spend the card's two
        // preview lines on them.
        let commentary = commentary.trim();
        let checks = self.boss_ui.employee_checks.get(&employee_id);
        let status_label = if self.boss_ui.expired.contains(&employee_id)
            && checks.is_some_and(|(_, blocked)| *blocked)
        {
            tr!("boss.employee_blocked")
        } else if self.boss_ui.dispatching.contains(&employee_id) {
            tr!("boss.employee_checking")
        } else if self.boss_ui.expired.contains(&employee_id) {
            tr!("boss.employee_finished")
        } else if self.boss_ui.queued.contains_key(&employee_id) {
            tr!("boss.goals_status_queued")
        } else {
            match employee.map(|session| session.status) {
                Some(SessionStatus::Working | SessionStatus::Connecting) => {
                    tr!("sidebar.status_working")
                }
                Some(SessionStatus::Waiting) => tr!("sidebar.status_waiting"),
                Some(SessionStatus::Background) => tr!("sidebar.status_background"),
                Some(SessionStatus::Failed) => tr!("sidebar.status_failed"),
                _ => tr!("boss.employee_finished"),
            }
        };
        let status_indicator = self
            .boss_queued_indicator(employee_id, &format!("summon-card-{owner_session}"), theme)
            .or_else(|| employee.and_then(|session| self.session_status_indicator(session, theme)))
            .or_else(|| {
                self.boss_ui.dispatching.contains(&employee_id).then(|| {
                    motion::spin_slow(icon("icons/loader-circle.svg", 12.0, theme.text_secondary))
                })
            });
        let card_id = format!("summon-card-{owner_session}-{employee_id}");
        let focus = self.transcript_control_focus(card_id.clone(), cx);
        transcript_employee_card(theme)
            .gap(px(6.0))
            .id(SharedString::from(card_id))
            .track_focus(&focus)
            .tab_index(0)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_sent_by_task(employee_id, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.open_sent_by_task(employee_id, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        identity
                            .as_ref()
                            .map(|identity| self.boss_avatar_animated(identity, 28.0, cx))
                            .unwrap_or_else(|| div().size(px(28.0)).into_any_element()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(sp(13.0))
                                    .line_height(sp(16.0))
                                    .child(SharedString::from(name)),
                            )
                            .when(!job_title.is_empty(), |row| {
                                let path = self
                                    .boss_ui
                                    .employee_icons
                                    .get(&employee_id)
                                    .copied()
                                    .unwrap_or(card.icon)
                                    .map(crate::custom_commands::icon_path)
                                    .unwrap_or_else(|| boss::job_title_icon(&job_title));
                                row.child(icon(path, 11.0, theme.text_tertiary).flex_none())
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(sp(12.0))
                                            .line_height(sp(15.0))
                                            .text_color(theme.text_tertiary)
                                            .child(SharedString::from(job_title)),
                                    )
                            }),
                    )
                    .children(status_indicator)
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(12.0))
                            .line_height(sp(16.0))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(status_label)),
                    ),
            )
            .child(
                // A fixed two-line slot keeps the row height stable — the
                // commentary text repaints in place as the employee streams.
                // The hard clamp caps shaped lines at two and truncates what
                // doesn't fit; soft overflow let a third line's glyph tops
                // bleed into the slot's spare pixels.
                div()
                    .w_full()
                    .min_w_0()
                    .pl(px(36.0))
                    .h(sp(30.0))
                    .text_size(sp(12.5))
                    .line_height(sp(15.0))
                    .text_color(theme.text_tertiary)
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_overflow(gpui::TextOverflow::Truncate("...".into()))
                    .overflow_hidden()
                    .child(if commentary.is_empty() {
                        SharedString::from("…").into_any_element()
                    } else {
                        compact_markdown_preview(commentary, theme, theme.text_tertiary, cx)
                    }),
            )
            .when_some(checks, |row, (text, _)| {
                row.child(
                    div()
                        .w_full()
                        .pl(px(36.0))
                        .text_size(sp(12.0))
                        .line_height(sp(16.0))
                        .text_color(theme.text_secondary)
                        .child(text.clone()),
                )
            })
            .into_any_element()
    }

    /// A recorded memory uses the same surface in live, historical, and side-chat transcripts.
    pub(super) fn render_memory_card(
        &self,
        owner_session: Uuid,
        block_index: usize,
        card: &waku_protocol::model::MemoryRecordCard,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let daemon = self.daemons.session_owner(owner_session);
        let removed = card.retracted || self.memory_card_removed(daemon, card);
        let card_id = format!(
            "memory-card-{owner_session}-{}-{}",
            card.bucket_id, card.note_id
        );
        let selection = if self.transcript_session_id() == Some(owner_session)
        {
            self.transcript_selection.clone()
        } else {
            self.side_chat_views
                .get(&owner_session)
                .map(|view| view.selection.clone())
                .unwrap_or_default()
        };
        let mut palette = MarkdownPalette::from_theme(theme);
        palette.text = if removed {
            theme.text_tertiary
        } else {
            theme.text_secondary
        };
        let metrics = self.scaled_markdown_metrics(MarkdownMetrics {
            text_size: 12.5,
            line_height: 15.0,
            code_text_size: 12.0,
            code_line_height: 15.0,
            block_gap: 4.0,
        });
        let link_handler = self.markdown_link_handler.clone();
        let ctx = self
            .markdown_ctx(
                card_id.clone(),
                &palette,
                metrics,
                false,
                Some(owner_session),
                None,
                &selection,
                cx,
            )
            .with_link_handler(Rc::new(move |url, window, cx| {
                link_handler(url, window, cx);
                cx.stop_propagation();
            }));
        let (expanded, viewport, body) = {
            let mut cards = self.memory_cards.borrow_mut();
            let state = cards.entry(card_id.clone()).or_default();
            state
                .markdown
                .set_text_with_soft_breaks_as_newlines(&card.text, false, true);
            (
                state.expanded,
                state.viewport.clone(),
                md::render::markdown(&state.markdown, &ctx),
            )
        };
        let toggle_waku = cx.weak_entity();
        let toggle_id = card_id.clone();
        let undo_waku = cx.weak_entity();
        let undo_card = card.clone();
        memory_card::MemoryCard {
            focus: self.transcript_control_focus(card_id.clone(), cx),
            disclosure_focus: self.transcript_control_focus(format!("{card_id}-disclosure"), cx),
            undo_focus: self.transcript_control_focus(format!("{card_id}-undo"), cx),
            id: card_id,
            bucket: card.bucket.clone(),
            removed,
            expanded,
            viewport,
            body,
            selection,
            theme: *theme,
            owner: cx.entity_id(),
            toggle: Rc::new(move |_, cx| {
                let _ = toggle_waku.update(cx, |this, cx| {
                    if this.transcript_session_id() == Some(owner_session)
                    {
                        this.pin_transcript_for_disclosure();
                    }
                    if let Some(state) = this.memory_cards.borrow_mut().get_mut(&toggle_id) {
                        state.expanded = !state.expanded;
                        state
                            .viewport
                            .scroll_handle
                            .set_offset(gpui::Point::default());
                    }
                    this.remeasure_memory_card(owner_session, block_index);
                    cx.notify();
                });
            }),
            undo: Rc::new(move |_, cx| {
                let _ = undo_waku.update(cx, |this, cx| {
                    this.retract_memory_record(owner_session, undo_card.clone(), cx);
                });
            }),
        }
        .into_any_element()
    }

    fn remeasure_memory_card(&self, session_id: Uuid, block_index: usize) {
        if self.transcript_session_id() == Some(session_id) {
            self.remeasure_transcript_block(block_index);
        } else if let Some(view) = self.side_chat_views.get(&session_id)
            && let Some(row) = view
                .kinds
                .1
                .iter()
                .position(|row| *row == TranscriptRowKind::TurnBlock(block_index))
        {
            let top = view.rows.logical_scroll_top();
            view.rows.remeasure_items(row..row + 1);
            view.rows.scroll_to(top);
        }
    }

    /// The diff for an expanded file-change activity.
    ///
    /// Rows bleed to the card's edges so a changed line reads as a band, and
    /// the whole diff sits in the same capped, faded viewport as command
    /// output — a large edit stays one transcript row tall.
    fn render_activity_diff(
        &self,
        id: Uuid,
        diff: &activity_diff::Diff,
        surface: Hsla,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = self
            .activity_diff_viewports
            .borrow_mut()
            .entry(id)
            .or_default()
            .clone();
        let wheel_scroll = viewport.scroll_handle.clone();
        let (diff_mono_size, diff_mono_line) = self.activity_mono_text();
        let mut rows = div()
            .id(SharedString::from(format!("activity-diff-scroll-{id}")))
            .w_full()
            .min_w_0()
            .max_h(px(ACTIVITY_DIFF_MAX_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&viewport.scroll_handle)
            .flex()
            .flex_col()
            .font_family(crate::fonts::current(cx).code)
            .text_size(px(diff_mono_size))
            .line_height(px(diff_mono_line))
            .on_scroll(move |_, _, cx| contain_scroll(&wheel_scroll, cx));
        for (index, line) in diff.snapshot.lines.iter().enumerate() {
            rows = rows.child(self.render_activity_diff_row(
                id,
                index,
                line,
                &diff.snapshot,
                theme,
                cx,
            ));
        }
        if diff.hidden_rows > 0 {
            let note = if diff.hidden_rows == 1 {
                tr!("diff.rows_hidden_one")
            } else {
                tr!("diff.rows_hidden", count = diff.hidden_rows)
            };
            rows = rows.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(12.0))
                    .py(px(4.0))
                    .text_color(theme.text_tertiary)
                    .child(SharedString::from(note)),
            );
        }
        div()
            .w_full()
            .min_w_0()
            .relative()
            .max_h(px(ACTIVITY_DIFF_MAX_HEIGHT))
            .overflow_hidden()
            .border_t(hairline())
            .border_color(theme.separator)
            .child(rows)
            .child(scrollbar::edge_fade(
                viewport.scroll_handle.clone(),
                scrollbar::FadeEdge::Top,
                surface,
            ))
            .child(scrollbar::edge_fade(
                viewport.scroll_handle.clone(),
                scrollbar::FadeEdge::Bottom,
                surface,
            ))
            .child(scrollbar::vertical(
                &viewport.scroll_handle,
                &viewport.scrollbar,
            ))
            .into_any_element()
    }

    fn render_activity_diff_row(
        &self,
        id: Uuid,
        index: usize,
        line: &crate::review_diff::Line,
        snapshot: &crate::review_diff::Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::review_diff::LineKind;

        match &line.kind {
            LineKind::FileHeader => {
                let Some(file) = snapshot.files.get(line.file_index) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .min_w_0()
                    .h(px(24.0))
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .bg(theme.overlay)
                    .border_b(hairline())
                    .border_color(theme.separator)
                    .text_color(theme.text_secondary)
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(SharedString::from(file.path.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.success)
                            .child(SharedString::from(format!("+{}", file.additions))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.danger)
                            .child(SharedString::from(format!("-{}", file.deletions))),
                    )
                    .child(self.render_activity_open_file_button(
                        format!("activity-diff-open-{id}-{}", line.file_index),
                        file.path.clone(),
                        theme,
                        cx,
                    ))
                    .into_any_element()
            }
            // Unchanged lines the provider left out of its patch. Nothing was
            // withheld locally, so this marks the break rather than offering
            // to expand it the way the Review panel does.
            LineKind::Gap(gap) => activity_diff_break_row(
                Some(tr!("diff.unmodified_lines", count = gap.count())),
                crate::fonts::current(cx).code,
                theme,
            ),
            LineKind::HunkHeader | LineKind::Meta => activity_diff_break_row(
                (!line.content.is_empty()).then(|| line.content.clone()),
                crate::fonts::current(cx).code,
                theme,
            ),
            LineKind::Context | LineKind::Addition | LineKind::Deletion => render_diff_code_row(
                line,
                index,
                &format!("activity-diff-{id}"),
                &self.transcript_selection,
                DiffRowStyle::activity(self.state.code_font_size, crate::fonts::current(cx).code),
                theme,
            ),
        }
    }
}

/// Index a snapshot's rendered lines per file, dropping the file-header rows
/// the preview replaces with its own fixed header. Computed once when the
/// fetch lands so a frame only reads stored positions.
pub(super) fn changed_files_diff_file_lines(
    snapshot: &crate::review_diff::Snapshot,
) -> Vec<Vec<usize>> {
    let mut file_lines = vec![Vec::new(); snapshot.files.len()];
    for (index, line) in snapshot.lines.iter().enumerate() {
        if line.kind != crate::review_diff::LineKind::FileHeader
            && let Some(lines) = file_lines.get_mut(line.file_index)
        {
            lines.push(index);
        }
    }
    file_lines
}

/// The tallest scroll body that still lets the preview card fit on one side
/// of its anchor row. `resolve_floating_placement` flips to the roomier side
/// and then shift-clamps into the viewport; when neither side fits the whole
/// card, that clamp drags it back across the row it is anchored to. The two
/// sides share the usable viewport minus the row itself, so capping the card
/// at half of that — plus the overlap the anchor gap buys back — always
/// leaves one side with room, and the body scrolls past the cap exactly like
/// it does past `CHANGED_FILES_DIFF_MAX_HEIGHT`.
pub(super) fn changed_files_diff_body_max_height(window: &Window) -> Pixels {
    let margin =
        CHANGED_FILES_DIFF_FLOATING_MARGIN + f32::from(window.client_inset().unwrap_or(px(0.0)));
    let usable = (f32::from(window.viewport_size().height) - margin * 2.0).max(0.0);
    let card = (usable - CHANGED_FILES_ROW_HEIGHT) / 2.0 + CHANGED_FILES_DIFF_ROW_OVERLAP;
    // The header and the card's own top and bottom borders don't scroll.
    px((card - CHANGED_FILES_DIFF_HEADER_HEIGHT - 2.0).clamp(
        CHANGED_FILES_DIFF_MIN_BODY_HEIGHT,
        CHANGED_FILES_DIFF_MAX_HEIGHT,
    ))
}

/// A centered one-line state inside the changed-files preview card.
pub(super) fn changed_files_diff_message(label: String, theme: &Theme) -> AnyElement {
    div()
        .w_full()
        .h(px(72.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(sp(12.5))
        .text_color(theme.text_tertiary)
        .child(SharedString::from(label))
        .into_any_element()
}

/// The separator between two hunks of the same file.
pub(super) fn render_compaction_activity(activity: &ActivityItem, theme: &Theme) -> AnyElement {
    div()
        .h(px(24.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(sp(12.5))
        .text_color(theme.text_secondary)
        .child(icon("icons/minimize.svg", 14.0, theme.text_tertiary))
        .child(activity_display_title(activity))
        .into_any_element()
}

pub(super) fn activity_diff_break_row(
    label: Option<String>,
    code_family: SharedString,
    theme: &Theme,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .h(px(20.0))
        .flex_none()
        .flex()
        .items_center()
        .font_family(code_family)
        // Fixed like the Review panel's gap and hunk captions: a caption in
        // the code surface follows neither font setting.
        .text_size(px(12.5))
        .bg(theme.overlay)
        .text_color(theme.text_ghost)
        .child(
            div()
                .w(px(ACTIVITY_DIFF_GUTTER_WIDTH))
                .flex_none()
                .self_stretch()
                .flex()
                .items_center()
                .justify_center()
                .border_r(hairline())
                .border_color(theme.separator)
                .child("⋯"),
        )
        .children(label.map(|label| {
            div()
                .min_w_0()
                .pl(px(12.0))
                .truncate()
                .child(SharedString::from(label))
        }))
        .into_any_element()
}

fn activity_scroll_at_bottom(scroll: &ScrollHandle) -> bool {
    let scrolled = -scroll.offset().y;
    scroll.max_offset().y - scrolled <= px(0.5)
}

fn activity_scroll_follow_state(
    following: bool,
    previous_scrolled: Option<Pixels>,
    previous_max_offset: Option<Pixels>,
    scrolled: Pixels,
    max_offset: Pixels,
) -> bool {
    let at_bottom = max_offset - scrolled <= px(0.5);
    let user_moved = previous_scrolled.zip(previous_max_offset).is_some_and(
        |(previous_scrolled, previous_max_offset)| {
            (scrolled - previous_scrolled).abs() > px(0.5)
                && (max_offset - previous_max_offset).abs() <= px(0.5)
        },
    );
    if user_moved || at_bottom {
        at_bottom
    } else {
        following
    }
}

/// Pure window arithmetic behind [`Waku::live_reasoning_window_start`]:
/// given the cached start and the current content, the byte offset the
/// window should render from. Every returned offset is a character boundary
/// of `content`, so callers may slice with it directly.
fn live_reasoning_window_anchor(cached: usize, content: &str) -> usize {
    // A restarted block can leave the cached start past the end of the new
    // content or inside a multibyte character; either way the window is
    // stale (`is_char_boundary` is false past the end too), so restart it.
    let cached = if content.is_char_boundary(cached) {
        cached
    } else {
        0
    };
    if content.len() - cached <= LIVE_REASONING_WINDOW_MAX {
        return cached;
    }
    // Slide: re-anchor near the tail, preferring a block boundary so the
    // window opens on whole markdown. The raw cut is an arbitrary byte
    // offset, so advance it to a character boundary before slicing; the
    // end of the string is always a boundary, so this terminates.
    let mut cut = content.len() - LIVE_REASONING_WINDOW_TARGET;
    while !content.is_char_boundary(cut) {
        cut += 1;
    }
    content[cut..]
        .find("\n\n")
        .map(|found| cut + found + 2)
        .unwrap_or(cut)
}

impl Waku {
    /// Byte offset the live reasoning peek renders from, slid forward as the
    /// thought grows. The peek pins a 400 px viewport to the tail, but
    /// markdown cost is O(rendered source) per pulse tick regardless of block
    /// shape, so the window keeps parse, flatten, elements, and veil all
    /// O(window); the full trace renders once the turn settles. A slide
    /// re-anchors at a block boundary and reseeds the view so already-shown
    /// text never re-dissolves.
    fn live_reasoning_window_start(
        &self,
        id: Uuid,
        content: &str,
        view: &mut MarkdownView,
    ) -> usize {
        let mut starts = self.reasoning_window_starts.borrow_mut();
        let start = starts.entry(id).or_insert(0);
        let next = live_reasoning_window_anchor(*start, content);
        if next != *start {
            *start = next;
            *view = MarkdownView::seeded();
        }
        *start
    }
}

fn activity_scroll_guard(viewport: ActivityScrollViewport, live: bool) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            let scrolled = -viewport.scroll_handle.offset().y;
            let max_offset = viewport.scroll_handle.max_offset().y;
            let following = activity_scroll_follow_state(
                viewport.follow_tail.get(),
                viewport.last_scrolled.get(),
                viewport.last_max_offset.get(),
                scrolled,
                max_offset,
            );
            viewport.follow_tail.set(following);
            viewport.last_scrolled.set(Some(scrolled));
            viewport.last_max_offset.set(Some(max_offset));
            if live && following && max_offset - scrolled > px(0.5) {
                viewport.scroll_handle.scroll_to_bottom();
                // Notify the enclosing island rather than `window.refresh()`:
                // a refresh busts every pane cache, and this fires on each
                // stream commit while a live viewport follows its tail.
                cx.notify(window.current_view());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .w(px(0.0))
    .h(px(0.0))
}

fn render_activity_image(
    image_url: &str,
    image: Option<Arc<gpui::Image>>,
    activity_id: Uuid,
    image_index: usize,
    theme: &Theme,
) -> AnyElement {
    // Daemon blobs arrive only when a visible row requests them and GPUI keeps
    // their decoded form in memory. Only legacy inline data URLs still pay a
    // per-render base64 decode.
    let id = SharedString::from(format!("activity-image-{activity_id}-{image_index}"));
    if let Some(image) = image {
        return img(image)
            .id(id)
            .w(px(ACTIVITY_IMAGE_WIDTH))
            .max_w(gpui::relative(1.0))
            .max_h(px(ACTIVITY_IMAGE_HEIGHT))
            .mt(px(8.0))
            .rounded(px(4.0))
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }
    if waku_protocol::blob::is_reference(image_url)
        || image_url.starts_with(waku_protocol::attachments::ATTACHMENT_SCHEME)
    {
        return div()
            .id(id)
            .w(px(ACTIVITY_IMAGE_WIDTH))
            .max_w(gpui::relative(1.0))
            .h(px(80.0))
            .mt(px(8.0))
            .rounded(px(4.0))
            .bg(theme.inset)
            .flex()
            .items_center()
            .justify_center()
            .child(icon("icons/file-types/image.svg", 18.0, theme.text_ghost))
            .into_any_element();
    };

    match decode_activity_image(image_url) {
        Some(image) => img(image),
        None => img(image_url.to_owned()),
    }
    .id(id)
    .w(px(ACTIVITY_IMAGE_WIDTH))
    .max_w(gpui::relative(1.0))
    .max_h(px(ACTIVITY_IMAGE_HEIGHT))
    .mt(px(8.0))
    .rounded(px(4.0))
    .object_fit(ObjectFit::Contain)
    .into_any_element()
}

/// The original summon-card surface, shared by coordinator links in Boss Chat.
#[track_caller]
fn transcript_employee_card(theme: &Theme) -> Div {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(11.0))
        .border(hairline())
        .border_color(theme.border_subtle)
        .bg(theme.surface.blend(theme.overlay.opacity(0.7)))
        .px(px(10.0))
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .cursor_pointer()
        .focus_visible(|style| style.bg(theme.focus_highlight()))
        .hover(|style| style.bg(theme.surface.blend(theme.overlay)))
}

pub(super) fn boss_event_message_text(event: &waku_protocol::boss_chat::Event) -> Option<&str> {
    use waku_protocol::boss_chat::EventContent;
    match &event.content {
        EventContent::Answer { text, .. }
        | EventContent::Decision { text }
        | EventContent::Outcome { text, .. }
        | EventContent::Planning { text, .. }
        | EventContent::Blocker { text, .. } => Some(text),
        EventContent::Deliverable { .. } => None,
    }
}

/// The opening paragraph of a message flattened to one line — the summon
/// card previews it, and the two-line clamp keeps as many leading words as
/// fit. The content trims first so a reply opening on blank lines or
/// whitespace-only paragraphs measures from its real first line.
fn first_message_paragraph(content: &str) -> String {
    content
        .trim()
        .lines()
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The inline runs a compact preview can render styled — a single
/// paragraph or heading. Hanging markers mend first so a still-streaming
/// `**bold` reads bold; any block element (fence, list, table, quote,
/// image) or multi-block text returns `None` and the card shows the
/// trimmed plain text instead.
fn markdown_preview_runs(commentary: &str) -> Option<Vec<md::parser::InlineRun>> {
    let mended = md::mend::close_hanging(commentary);
    let source = mended.as_deref().unwrap_or(commentary);
    match md::parser::parse(source).blocks.as_slice() {
        [block] => match &block.block {
            md::parser::Block::Paragraph { runs } | md::parser::Block::Heading { runs, .. } => {
                Some(runs.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

/// Style a short inline excerpt while leaving wrapping and truncation to its container.
fn compact_markdown_preview(
    text: &str,
    theme: &Theme,
    color: Hsla,
    cx: &App,
) -> AnyElement {
    let Some(runs) = markdown_preview_runs(text) else {
        return SharedString::from(text).into_any_element();
    };
    let flat = md::render::flatten(
        &runs,
        &MarkdownPalette::from_theme(theme),
        &crate::fonts::current(cx),
        FontWeight::NORMAL,
        color,
        &[],
    );
    gpui::StyledText::new(flat.text)
        .with_runs(flat.runs)
        .into_any_element()
}

/// The summon-time identity a `boss_summon` marker activity carries in
/// `arguments` — `None` for every ordinary activity item.
pub(super) fn boss_summon_card(
    activity: &ActivityItem,
) -> Option<waku_protocol::model::BossSummonCard> {
    if activity.tool_name.as_deref() != Some(waku_protocol::model::BOSS_SUMMON_TOOL_NAME) {
        return None;
    }
    activity
        .arguments
        .as_deref()
        .and_then(waku_protocol::model::BossSummonCard::parse)
}

/// The employee session id a `boss_summon` marker activity carries —
/// `None` for every ordinary activity item.
pub(super) fn boss_summon_session_id(activity: &ActivityItem) -> Option<Uuid> {
    boss_summon_card(activity).map(|card| card.session_id)
}

/// The recorded note a `memory_record` marker activity carries in
/// `arguments` — `None` for every ordinary activity item.
pub(super) fn memory_record_card(
    activity: &ActivityItem,
) -> Option<waku_protocol::model::MemoryRecordCard> {
    if activity.tool_name.as_deref() != Some(waku_protocol::model::MEMORY_RECORD_TOOL_NAME) {
        return None;
    }
    activity
        .arguments
        .as_deref()
        .and_then(waku_protocol::model::MemoryRecordCard::parse)
}

fn decode_activity_image(image_url: &str) -> Option<std::sync::Arc<gpui::Image>> {
    let (header, encoded) = image_url.split_once(",")?;
    let mime_type = header.strip_prefix("data:")?.split(';').next()?;
    let format = gpui::ImageFormat::from_mime_type(mime_type)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    (!bytes.is_empty()).then(|| std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
}

#[cfg(test)]
mod navigation_rail_scroll_tests {
    use gpui::{
        Context, Entity, IntoElement, ListAlignment, ListState, Render, ScrollDelta, ScrollEvent,
        TestAppContext, Window, div, list, point, px,
    };

    use super::*;

    struct NavigationRailScrollHarness {
        rail: Entity<ConversationNavigationRail>,
        transcript: ListState,
    }

    impl Render for NavigationRailScrollHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .relative()
                .child(
                    list(self.transcript.clone(), |_, _, _| {
                        div().h(px(24.0)).w_full().into_any_element()
                    })
                    .size_full(),
                )
                .child(self.rail.clone())
        }
    }

    #[gpui::test]
    fn scrolling_the_navigation_rail_does_not_scroll_the_transcript(cx: &mut TestAppContext) {
        let transcript =
            ListState::new(100, ListAlignment::Top, px(24.0)).with_uniform_item_height(px(24.0));
        transcript.scroll_to(ListOffset {
            item_ix: 20,
            offset_in_item: px(0.0),
        });
        let transcript_for_view = transcript.clone();
        let (harness, cx) = cx.add_window_view(move |_, cx| {
            let turns = (0..100)
                .map(|index| TranscriptNavigationTurn {
                    message_id: Uuid::new_v4(),
                    message_index: index,
                    row_index: Some(index),
                    prompt: format!("Prompt {index}"),
                    response: String::new(),
                })
                .collect::<Vec<_>>();
            let rail = cx.new(|cx| {
                let mut rail = ConversationNavigationRail::new();
                rail.set_snapshot(
                    ConversationNavigationRailSnapshot {
                        visible: true,
                        turns: Rc::new(turns),
                        viewport_height: 600.0,
                        active_turn: None,
                        reset_generation: 0,
                        theme_is_dark: true,
                    },
                    cx,
                );
                rail
            });
            NavigationRailScrollHarness {
                rail,
                transcript: transcript_for_view,
            }
        });
        let rail = cx.read_entity(&harness, |harness, _| harness.rail.clone());
        let transcript_offset = transcript.logical_scroll_top();

        cx.simulate_event(ScrollEvent {
            position: point(px(20.0), px(300.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(60.0))),
            ..Default::default()
        });

        let transcript_offset_after_boundary_scroll = transcript.logical_scroll_top();
        assert!(
            transcript_offset_after_boundary_scroll.item_ix == transcript_offset.item_ix
                && transcript_offset_after_boundary_scroll.offset_in_item
                    == transcript_offset.offset_in_item,
            "a gesture at the rail boundary must not move the transcript",
        );

        cx.simulate_event(ScrollEvent {
            position: point(px(20.0), px(300.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
            ..Default::default()
        });

        let rail_offset =
            cx.read_entity(&rail, |rail, _| rail.turn_list_state.logical_scroll_top());
        assert!(
            rail_offset.item_ix > 0 || rail_offset.offset_in_item > px(0.0),
            "the wheel gesture should still scroll the navigation rail",
        );
        let transcript_offset_after_rail_scroll = transcript.logical_scroll_top();
        assert!(
            transcript_offset_after_rail_scroll.item_ix == transcript_offset.item_ix
                && transcript_offset_after_rail_scroll.offset_in_item
                    == transcript_offset.offset_in_item,
            "the navigation rail must contain the gesture instead of scrolling the transcript",
        );
    }
}

#[cfg(test)]
mod activity_scroll_tests {
    use super::*;

    #[test]
    fn user_scroll_pauses_following_until_the_tail_is_reached_again() {
        assert!(!activity_scroll_follow_state(
            true,
            Some(px(100.0)),
            Some(px(200.0)),
            px(70.0),
            px(200.0),
        ));
        assert!(!activity_scroll_follow_state(
            false,
            Some(px(70.0)),
            Some(px(200.0)),
            px(120.0),
            px(200.0),
        ));
        assert!(activity_scroll_follow_state(
            false,
            Some(px(120.0)),
            Some(px(200.0)),
            px(200.0),
            px(200.0),
        ));
    }

    #[test]
    fn growing_content_does_not_cancel_tail_following() {
        assert!(activity_scroll_follow_state(
            true,
            Some(px(200.0)),
            Some(px(200.0)),
            px(200.0),
            px(240.0),
        ));
        assert!(!activity_scroll_follow_state(
            false,
            Some(px(120.0)),
            Some(px(200.0)),
            px(120.0),
            px(240.0),
        ));
    }
}

#[cfg(test)]
mod live_reasoning_window_tests {
    use super::*;

    #[test]
    fn slide_lands_on_a_character_boundary_in_multibyte_content() {
        // A body of 3-byte chars with two ASCII bytes at the end leaves the
        // naive cut mid-character while both tuning consts are KiB multiples;
        // the guard assert keeps the test honest if they are ever retuned.
        let content = "界".repeat(LIVE_REASONING_WINDOW_MAX / 3 + 1) + "zz";
        assert!(content.len() > LIVE_REASONING_WINDOW_MAX);
        assert!(
            !content.is_char_boundary(content.len() - LIVE_REASONING_WINDOW_TARGET),
            "setup must place the naive cut mid-character to cover the panic",
        );
        let start = live_reasoning_window_anchor(0, &content);
        assert!(content.is_char_boundary(start));
        assert!(content.len() - start <= LIVE_REASONING_WINDOW_TARGET);
        assert!(!content[start..].is_empty());
    }

    #[test]
    fn stale_start_from_a_restarted_block_resets_to_zero() {
        let content = "思".repeat(64);
        assert!(!content.is_char_boundary(4));
        assert_eq!(live_reasoning_window_anchor(4, &content), 0);
        assert_eq!(live_reasoning_window_anchor(content.len() + 1, &content), 0);
    }

    #[test]
    fn stale_start_still_slides_when_the_new_content_is_long() {
        let content = "界".repeat(LIVE_REASONING_WINDOW_MAX);
        assert!(!content.is_char_boundary(5));
        let start = live_reasoning_window_anchor(5, &content);
        assert!(content.is_char_boundary(start));
        assert!(content.len() - start <= LIVE_REASONING_WINDOW_TARGET);
    }

    #[test]
    fn slide_reanchors_after_a_block_boundary_when_one_is_near() {
        let content = format!("{}\n\ntail", "a".repeat(LIVE_REASONING_WINDOW_MAX));
        let start = live_reasoning_window_anchor(0, &content);
        assert_eq!(&content[start..], "tail");
    }

    #[test]
    fn window_below_the_threshold_keeps_the_cached_start() {
        let content = "a".repeat(LIVE_REASONING_WINDOW_MAX);
        assert_eq!(live_reasoning_window_anchor(7, &content), 7);
    }
}

#[cfg(test)]
mod summon_card_paragraph_tests {
    use super::first_message_paragraph;

    #[test]
    fn multi_paragraph_messages_keep_only_the_first() {
        assert_eq!(
            first_message_paragraph("first paragraph\n\nsecond paragraph\n\nthird"),
            "first paragraph"
        );
    }

    #[test]
    fn leading_blank_lines_are_skipped_and_soft_breaks_join() {
        assert_eq!(
            first_message_paragraph("\n  \nfirst line\nsecond line\n\nrest"),
            "first line second line"
        );
    }

    #[test]
    fn empty_and_blank_content_yield_empty() {
        assert_eq!(first_message_paragraph(""), "");
        assert_eq!(first_message_paragraph("  \n\n"), "");
    }
}

#[cfg(test)]
mod summon_card_preview_tests {
    use super::markdown_preview_runs;

    #[test]
    fn paragraphs_and_headings_render_styled() {
        assert!(markdown_preview_runs("plain words").is_some());
        assert!(markdown_preview_runs("**bold** and `code`").is_some());
        assert!(markdown_preview_runs("# a heading").is_some());
    }

    #[test]
    fn block_elements_fall_back_to_plain_text() {
        assert!(markdown_preview_runs("```rust\nfn main() {}\n```").is_none());
        assert!(markdown_preview_runs("- first\n- second").is_none());
        assert!(markdown_preview_runs("> a quote").is_none());
        assert!(markdown_preview_runs("![img](x.png)").is_none());
        assert!(markdown_preview_runs("---").is_none());
    }

    #[test]
    fn inline_styles_survive_in_the_runs() {
        let runs = markdown_preview_runs("a `b` **c**").unwrap();
        assert!(runs.iter().any(|run| run.text == "b" && run.style.code));
        assert!(runs.iter().any(|run| run.text == "c" && run.style.bold));
    }
}

#[cfg(test)]
mod margin_gesture_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        Context, DispatchPhase, HitboxBehavior, IntoElement, ListAlignment, ListState, MouseButton,
        MouseDownEvent, Render, TestAppContext, Window, canvas, div, list, point, px,
    };

    use super::*;

    /// Mirrors the chat column's wiring: one `on_mouse_down` on the column
    /// above a transcript region and the composer lane below it, under the
    /// same full-width list and full-area listener canvas the real surface
    /// paints. A click beside the lane is outside every child's bounds, so
    /// the gesture only reaches it through the column's own listener.
    struct MarginGestureHarness {
        hits: Rc<RefCell<Vec<&'static str>>>,
        rows: ListState,
        focus: FocusHandle,
        sidebar: f32,
    }

    impl Render for MarginGestureHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let focus_hits = self.hits.clone();
            div()
                .flex()
                .size_full()
                .child(div().flex_none().w(px(self.sidebar)).h_full())
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .track_focus(&self.focus)
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            window.refresh();
                            focus_hits.borrow_mut().push("focus");
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, _cx| {
                                let (content_left, content_right) =
                                    super::voice_scratchpad::voicepad_margin_band(
                                        this.sidebar,
                                        f32::from(window.viewport_size().width) - this.sidebar,
                                        CONTENT_MAX_WIDTH,
                                    );
                                if super::voice_scratchpad::voicepad_margin_double_click(
                                    true,
                                    event.click_count,
                                    event.position.x,
                                    content_left,
                                    content_right,
                                ) {
                                    this.hits.borrow_mut().push("margin");
                                }
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .relative()
                                .child(
                                    list(self.rows.clone(), |_, _, _| {
                                        div()
                                            .w_full()
                                            .flex()
                                            .justify_center()
                                            .px(px(20.0))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .max_w(px(CONTENT_MAX_WIDTH))
                                                    .child("row"),
                                            )
                                            .into_any_element()
                                    })
                                    .size_full(),
                                )
                                // The selection listener canvas: a full-area
                                // Normal hitbox plus a bubble-phase window
                                // listener like `install_selection_input`.
                                .child(
                                    canvas(
                                        |bounds, window, _| {
                                            window.insert_hitbox(bounds, HitboxBehavior::Normal).id
                                        },
                                        |_, region, window, _| {
                                            window.on_mouse_event(
                                                move |_: &MouseDownEvent, phase, window, _| {
                                                    if phase == DispatchPhase::Bubble
                                                        && region.is_hovered(window)
                                                    {
                                                        window.refresh();
                                                    }
                                                },
                                            );
                                        },
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w_full()
                                .h(px(160.0))
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(px(super::voice_scratchpad::CARD_MAX_WIDTH))
                                        .h_full()
                                        .bg(gpui::white()),
                                ),
                        ),
                )
        }
    }

    #[gpui::test]
    fn margin_double_click_covers_the_whole_chat_column(cx: &mut TestAppContext) {
        let hits = Rc::new(RefCell::new(Vec::new()));
        let sidebar = 200.0;
        let rows =
            ListState::new(40, ListAlignment::Top, px(24.0)).with_uniform_item_height(px(24.0));
        let (harness, cx) = cx.add_window_view({
            let hits = hits.clone();
            move |_, cx| MarginGestureHarness {
                hits,
                rows,
                focus: cx.focus_handle(),
                sidebar,
            }
        });
        let _ = harness;
        let viewport = cx.update(|window, _| window.viewport_size());
        let content_left =
            px(sidebar) + (viewport.width - px(sidebar) - px(CONTENT_MAX_WIDTH)) / 2.0;
        let margin_x = content_left - px(40.0);
        let lane_strip_y = viewport.height - px(80.0);

        cx.simulate_event(MouseDownEvent {
            position: point(margin_x, lane_strip_y),
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        assert!(
            hits.borrow().contains(&"margin"),
            "double-click beside the composer lane should reach the gesture; got {:?}",
            hits.borrow()
        );

        hits.borrow_mut().clear();
        cx.simulate_event(MouseDownEvent {
            position: point(content_left + px(40.0), lane_strip_y),
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        assert!(
            !hits.borrow().contains(&"margin"),
            "double-click inside the content band must not toggle; got {:?}",
            hits.borrow()
        );
    }
}
