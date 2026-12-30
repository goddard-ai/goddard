use super::*;

use crate::ui::ActivationExt;

fn time_sidebar_peek_paint(entered: Instant, render_started: Instant, cx: &App) {
    let painted = Instant::now();
    if !cfg!(debug_assertions) && painted - entered < Duration::from_millis(50) {
        return;
    }
    let at = std::time::SystemTime::now();
    cx.background_executor()
        .spawn(async move {
            crate::diagnostics::record_sidebar_peek_frame(
                at,
                render_started - entered,
                painted - render_started,
            );
        })
        .detach();
}

fn should_render_empty_state(session: Option<&AgentSession>) -> bool {
    // Turns count as content even before any message exists: a
    // provider-initiated turn (Codex goal continuation) reasons for a while
    // before its first text delta, and the transcript's working indicator —
    // not the new-task greeting — is what represents that state.
    session
        .map(|session| {
            session.detail_loaded && session.messages.is_empty() && session.turns.is_empty()
        })
        .unwrap_or(true)
}

/// The main column's owner. Add new screens here and handle both header and
/// body explicitly; a remembered selection never determines another page's chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainScreen {
    Session,
    GitCommitOverview,
    Terminal(Uuid),
    Brain,
    VoiceScratchpad,
    Deliverable,
    Automations,
    Projects,
    Inbox,
}

/// A single outline over the docked or peeking sidebar. Keep its width out
/// of the panel measurement so resizing never shifts the content column.
/// Extend past the window vertically so it clips the horizontal edges.
#[track_caller]
fn sidebar_seam(theme: &Theme) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(-1.))
        .bottom(px(-1.))
        .rounded_tr(px(12.))
        .rounded_br(px(12.))
        .border_r(hairline())
        .border_t(hairline())
        .border_b(hairline())
        .border_color(theme.sidebar_border)
}

impl Waku {
    pub(super) fn main_screen(&self, deliverable_available: bool) -> MainScreen {
        if self.git_commit_overview_visible() {
            MainScreen::GitCommitOverview
        } else if let Some(id) = self
            .selected_terminal
            .filter(|id| self.right_panel_terminals.contains_key(id))
        {
            MainScreen::Terminal(id)
        } else if self.state.boss_experiment_enabled && self.boss_ui.page.is_some() {
            MainScreen::Brain
        } else if self.voice_scratchpad_visible() {
            MainScreen::VoiceScratchpad
        } else if deliverable_available {
            MainScreen::Deliverable
        } else if self.automations_page {
            MainScreen::Automations
        } else if self.projects_page.is_some() {
            MainScreen::Projects
        } else if self.notifications.open {
            MainScreen::Inbox
        } else {
            MainScreen::Session
        }
    }
}

impl MainScreen {
    fn uses_session_header(self) -> bool {
        match self {
            Self::Session | Self::Terminal(_) | Self::VoiceScratchpad | Self::Deliverable => true,
            Self::GitCommitOverview
            | Self::Brain
            | Self::Automations
            | Self::Projects
            | Self::Inbox => false,
        }
    }
}

// Floats normally borrow the transcript's bottom padding. An approval card
// interrupts that adjacency, so reserve their airspace inside the composer lane.
#[track_caller]
fn composer_lane(approval_visible: bool, voice_chrome_visible: bool) -> Div {
    div().flex_none().relative().pt(px(if !approval_visible {
        0.0
    } else if voice_chrome_visible {
        voice_scratchpad::PRESS_TO_TALK_CHROME_HEIGHT
    } else {
        32.0
    }))
}

impl Waku {
    pub(super) fn render_panel_resize_handle(
        &self,
        id: &'static str,
        target: PanelResizeTarget,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let active = self
            .panel_resize_drag
            .is_some_and(|drag| drag.target == target);
        let bar = |element: Div| {
            element
                .bg(if active {
                    theme.resize_handle
                } else {
                    gpui::transparent_black()
                })
                .group_hover("panel-resize-handle", |element| {
                    element.bg(theme.resize_handle)
                })
        };
        let mut strip = div().id(id).absolute().group("panel-resize-handle");
        // The right panel's left edge abuts the browser webview, a native view
        // that composites above every base-scene pixel at or beyond the edge.
        // Its bar and hover strip therefore sit entirely left of the edge,
        // where GPUI still owns rendering and input; the other edges keep the
        // conventional straddle. The Git panel's top divider is horizontal and
        // pinned inside the region's bottom edge.
        strip = match target {
            PanelResizeTarget::RightPanel => strip
                .top_0()
                .left(px(-7.0))
                .w(px(8.0))
                .h_full()
                .cursor_col_resize()
                .child(bar(div()
                    .absolute()
                    .top_0()
                    .left(px(5.0))
                    .w(px(2.0))
                    .h_full())),
            PanelResizeTarget::Sidebar | PanelResizeTarget::FileTree => strip
                .top_0()
                .left(px(-5.0))
                .w(px(10.0))
                .h_full()
                .cursor_col_resize()
                .child(bar(div()
                    .absolute()
                    .top_0()
                    .left(px(5.0))
                    .w(px(2.0))
                    .h_full())),
            PanelResizeTarget::GitPanelTop => strip
                .debug_selector(|| "git-panel-top-resize-handle".into())
                .track_focus(&self.transcript_control_focus("git-panel-top-resize-handle", cx))
                .tab_index(0)
                .aria_label(tr!("git_panel.resize_history"))
                .tooltip(Tooltip::text(tr!("git_panel.resize_history")))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        this.toggle_git_history_size(cx);
                        cx.stop_propagation();
                    }
                }))
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(8.0))
                .cursor_row_resize()
                .child(bar(div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(3.0))
                    .h(px(2.0)))),
        };
        strip.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if target == PanelResizeTarget::GitPanelTop && event.click_count == 2 {
                    this.toggle_git_history_size(cx);
                    cx.stop_propagation();
                    return;
                }
                this.begin_panel_resize(target, event, window, cx);
            }),
        )
    }
}

/// Panel geometry for the frame being built.
#[derive(Clone, Copy)]
struct PanelFrame {
    /// Width each panel lays its content out at, sliding or not.
    sidebar_content: f32,
    right_panel_content: f32,
    /// Width each panel occupies on screen: the eased slide while one runs.
    sidebar: f32,
    right_panel: f32,
    /// Which edge is mid-slide. The clip that keeps a sliding panel inside its
    /// narrowing container also cuts whatever that panel draws outside its own
    /// bounds — the right panel's resize handle sits entirely left of its edge
    /// — so each clip only goes on while its own panel is actually moving.
    sidebar_sliding: bool,
    right_panel_sliding: bool,
    /// An edge is still moving, so the frame loop has to keep going.
    sliding: bool,
    /// The fullscreen surface layer is on screen: the mode is active or an
    /// exit slide is still traveling. While it is, the docked slot stays an
    /// empty spacer so the pane is only ever mounted in one place.
    panel_fullscreen: bool,
    panel_fullscreen_width: f32,
}

/// Advance one panel's slide: the eased width while it runs, the settled
/// target once it is over. Retiring the tween here is what lets a closed
/// panel leave the element tree instead of lingering at zero width, still
/// rebuilding itself on every notify.
fn slide_width(slide: &mut Option<motion::WidthTween>, target: f32) -> f32 {
    match slide.and_then(|slide| slide.width_toward(target)) {
        Some(width) => width,
        None => {
            *slide = None;
            target
        }
    }
}

impl Waku {
    /// An edge is currently animating. While this holds, the pane islands'
    /// root observer stops fanning root notifies out to every island (see
    /// [`WakuPane::bind`]) and lets the cached-view geometry checks decide
    /// which islands a slide tick actually rebuilds.
    pub(super) fn panels_sliding(&self) -> bool {
        self.sidebar_slide.is_some()
            || self.right_panel_slide.is_some()
            || self.panel_fullscreen_slide.is_some()
    }

    /// Settle both panel slides for this frame and publish the widths the
    /// pane islands — which render later, during layout — have to agree with.
    fn settle_panel_slides(&mut self, window: &Window) -> PanelFrame {
        let was_sliding = self.panels_sliding();
        if self.settings_page.is_some() {
            // Settings covers the workspace, so there is no edge on screen to
            // move. Retire the slide rather than animate a layout nobody can
            // see; reopening the workspace finds the panels where they belong.
            self.sidebar_slide = None;
            self.right_panel_slide = None;
            self.panel_fullscreen_slide = None;
        }
        // Fullscreen belongs to the right-panel tab it was opened on: the
        // tab closing, another surface or file taking its place, or the
        // panel hiding all end it — a session swap instead parks it with
        // the outgoing owner's strip in `sync_right_panel_owner`. Each of
        // those notifies the root, so reconciling once per frame covers
        // them without every caller remembering to clear the flag — and
        // ends without a slide, since the surface it animated to is
        // already gone.
        if let Some((surface, path)) = &self.fullscreen_surface
            && (!self.right_panel_visible
                || self.active_right_panel_surface() != Some(surface)
                || &self.visible_right_panel_file_path() != path)
        {
            self.fullscreen_surface = None;
            self.panel_fullscreen_slide = None;
        }
        let (sidebar_content, right_panel_fitted) = self.effective_panel_widths(window);
        let right_panel_visible = self.right_panel_content_visible();
        let mut right_panel_content = right_panel_fitted;
        let sidebar = slide_width(
            &mut self.sidebar_slide,
            if self.sidebar_visible {
                sidebar_content
            } else {
                0.0
            },
        );
        let mut right_panel = slide_width(
            &mut self.right_panel_slide,
            if right_panel_visible || self.git_panel_visible {
                right_panel_content
            } else {
                0.0
            },
        );
        // While the sidebar travels, the right panel holds its own width —
        // the chat column absorbs the slide — until holding it would squeeze
        // the chat under its minimum; past that edge the panel yields the
        // difference, tracking the rendered sidebar so the slide lands on
        // the settled fit without a snap. The surface keeps laying out at
        // the uncrowded fit meanwhile, so it reflows once at the settle —
        // the container clips the difference, like the slot's own slide.
        if self.sidebar_slide.is_some() {
            if self.right_panel_slide.is_none() {
                (right_panel, right_panel_content) = sidebar_slide_right_panel_widths(
                    f32::from(window.viewport_size().width),
                    sidebar,
                    right_panel_visible || self.git_panel_visible,
                    self.right_panel_slot_width(),
                );
            } else {
                right_panel = right_panel.min(
                    (f32::from(window.viewport_size().width) - sidebar - MAIN_PANEL_MIN_WIDTH)
                        .max(0.0),
                );
            }
        }
        let panel_fullscreen = slide_width(
            &mut self.panel_fullscreen_slide,
            if self.fullscreen_surface.is_some() {
                // The layer grows over the session column only: a visible
                // sidebar keeps its slot, and toggling it while fullscreen
                // widens or narrows the layer to match.
                f32::from(window.viewport_size().width) - sidebar
            } else {
                right_panel_content
            },
        );
        self.sidebar_rendered_width = sidebar;
        self.right_panel_rendered_width = right_panel;
        self.right_panel_content_width = right_panel_content;
        self.panel_fullscreen_rendered_width = panel_fullscreen;
        let sliding = self.panels_sliding();
        if was_sliding && !sliding {
            // The observer gate held root-state fan-out away from any island
            // the slide left geometry-stable. One ungated notify now that
            // the slide is over rebuilds every island once, so whatever
            // root state changed during those 200ms lands the next frame.
            let root = window.current_view();
            window.on_next_frame(move |_, cx| cx.notify(root));
        }
        PanelFrame {
            sidebar_content,
            right_panel_content,
            sidebar,
            right_panel,
            sidebar_sliding: self.sidebar_slide.is_some(),
            right_panel_sliding: self.right_panel_slide.is_some(),
            sliding,
            panel_fullscreen: self.panel_fullscreen_active(),
            panel_fullscreen_width: panel_fullscreen,
        }
    }

    /// Width left for the chat column once the panels take theirs — the
    /// widths they are painted at this frame, so a transcript measured
    /// mid-slide matches the column it is laid out in.
    pub(super) fn chat_viewport_width(&self, window: &Window) -> f32 {
        f32::from(window.viewport_size().width)
            - self.sidebar_rendered_width
            - self.right_panel_rendered_width
    }

    /// The peek overlay mounts only while the docked slot has fully released
    /// the pane — a sidebar that is open or still sliding keeps it.
    fn sidebar_peek_allowed(&self) -> bool {
        !self.sidebar_visible && self.sidebar_slide.is_none()
    }

    /// The peek overlay's width: the configured sidebar width a touch wider,
    /// still fitted to leave the main panel on screen.
    fn sidebar_peek_width(&self, window: &Window) -> f32 {
        let viewport_width = f32::from(window.viewport_size().width);
        (sanitize_panel_width(
            self.sidebar_width,
            DEFAULT_SIDEBAR_WIDTH,
            SIDEBAR_MIN_WIDTH,
            SIDEBAR_MAX_WIDTH,
        ) * SIDEBAR_PEEK_WIDTH_FACTOR)
            .min((viewport_width - MAIN_PANEL_MIN_WIDTH).max(SIDEBAR_PEEK_STRIP))
    }

    /// Entering the edge strip reveals the overlay at once; the nudge plays
    /// out from there. The trigger is pointer motion rather than the
    /// hitbox's hover transition so a drag past the edge — selecting text in
    /// the terminal or transcript, grabbing a scrollbar or resize handle —
    /// doesn't trip it: those moves arrive with `pressed_button` set, and
    /// the hitbox hover they also fire can't tell them apart.
    fn sidebar_peek_strip_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button.is_some()
            || !self.sidebar_peek_allowed()
            || matches!(self.sidebar_peek, SidebarPeek::Shown { .. })
        {
            return;
        }
        let entered = Instant::now();
        if matches!(self.sidebar_peek, SidebarPeek::Hidden) {
            self.sidebar_peek_first_frame = Some(entered);
        }
        self.sidebar_peek = SidebarPeek::Shown { entered };
        self.sidebar_peek_action_hold = false;
        cx.notify();
    }

    /// Whether a menu card is up over the workspace — or an inline rename
    /// editor is holding the sidebar. While one is, the pointer leaving the
    /// peek overlay is it moving *into the menu* — the card is a deferred
    /// layer outside the overlay's element tree — or simply away from the
    /// editor it is typing in, not a real exit, so the overlay must not
    /// dismiss underneath it.
    fn any_menu_open(&self, cx: &App) -> bool {
        self.menus.borrow().values().any(ContextMenuHandle::is_open)
            || self.composer.read(cx).context_menu_open(cx)
            || self.session_rename.is_some()
            || self.terminal_rename.is_some()
    }

    /// The overlay is the hover surface once it is up — it covers the strip —
    /// so leaving it (or the window) starts the nudge-out, and returning to
    /// it mid-exit settles it back.
    fn sidebar_peek_overlay_hover(
        &mut self,
        hovered: &bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *hovered {
            // The pointer is back on the panel — an action's hold is
            // spent, and a mid-exit return settles the overlay back.
            self.sidebar_peek_action_hold = false;
            if matches!(self.sidebar_peek, SidebarPeek::Exiting { .. }) {
                self.sidebar_peek = SidebarPeek::Shown {
                    entered: Instant::now(),
                };
                cx.notify();
            }
            return;
        }
        if self.any_menu_open(cx) || self.sidebar_dock_covers_pointer(window) {
            // An open menu claimed the pointer — or it is on the dock, which
            // mounts above this overlay and so reads as an exit here. Defer
            // to `settle_sidebar_peek`, which re-checks once the claim ends.
            self.sidebar_peek_exit_hold = true;
            return;
        }
        // Archiving can put a confirmation surface over the hover probe.
        // Losing hover there is not a pointer departure from the sidebar.
        if self.sidebar_peek_action_hold
            && window.mouse_position().x <= px(self.sidebar_peek_width(window))
        {
            return;
        }
        self.begin_sidebar_peek_exit(cx);
        cx.notify();
    }

    /// The pointer left the window over the overlay or the dock. A real exit
    /// always means leave: the dock's footprint check reads the last
    /// in-window position, which a departure through the dock's strip leaves
    /// stale inside the footprint — the exit hold would never release and
    /// the overlay would stay up with no pointer on it.
    pub(super) fn sidebar_peek_window_exit(&mut self, cx: &mut Context<Self>) {
        if self.any_menu_open(cx) {
            self.sidebar_peek_exit_hold = true;
            return;
        }
        self.sidebar_peek_exit_hold = false;
        self.begin_sidebar_peek_exit(cx);
        cx.notify();
    }

    /// Keep a peek open across actions that can interrupt hover, such as
    /// archiving a row or toggling the right panel with the keyboard.
    /// The hold releases the next time the pointer enters the panel.
    pub(super) fn hold_sidebar_peek(&mut self) {
        if matches!(
            self.sidebar_peek,
            SidebarPeek::Shown { .. } | SidebarPeek::Exiting { .. }
        ) {
            self.sidebar_peek_action_hold = true;
            // A keyboard action can arrive while the hover exit is already
            // animating. Keep the panel fully shown instead of letting that
            // pending exit finish despite the hold.
            if matches!(self.sidebar_peek, SidebarPeek::Exiting { .. }) {
                self.sidebar_peek = SidebarPeek::Shown {
                    entered: Instant::now() - SIDEBAR_PEEK_SLIDE,
                };
            }
        }
    }

    /// Start the overlay's nudge-out when it is on screen.
    fn begin_sidebar_peek_exit(&mut self, cx: &App) {
        if matches!(self.sidebar_peek, SidebarPeek::Shown { .. }) {
            self.sidebar_peek = if cx.reduce_motion() {
                SidebarPeek::Hidden
            } else {
                SidebarPeek::Exiting {
                    started: Instant::now(),
                }
            };
        }
    }

    /// Advance the peek nudge and retire the overlay when it ends. Returns
    /// the `left` inset and opacity for the frame while the overlay stays
    /// mounted.
    fn settle_sidebar_peek(&mut self, window: &Window, cx: &App) -> Option<(f32, f32)> {
        // A sidebar that opens or starts sliding takes the pane back, and
        // settings covers the workspace outright — either way the overlay
        // retires without its nudge-out.
        if self.settings_page.is_some() || !self.sidebar_peek_allowed() {
            self.sidebar_peek = SidebarPeek::Hidden;
            self.sidebar_peek_exit_hold = false;
            self.sidebar_peek_action_hold = false;
            return None;
        }
        // Settle a hover exit a menu card or the root-mounted dock claimed:
        // once neither holds the pointer, a pointer that ended up outside
        // the panel dismisses it here rather than waiting for the next mouse
        // move to resend the hover. A row action run from that menu keeps
        // the overlay instead — the action hold releases the next time the
        // pointer enters the panel.
        if self.sidebar_peek_exit_hold
            && !self.any_menu_open(cx)
            && !self.sidebar_dock_covers_pointer(window)
        {
            self.sidebar_peek_exit_hold = false;
            let right_edge = px(self.sidebar_peek_width(window));
            if window.mouse_position().x > right_edge && !self.sidebar_peek_action_hold {
                self.begin_sidebar_peek_exit(cx);
            }
        }
        if cx.reduce_motion() {
            return (!matches!(self.sidebar_peek, SidebarPeek::Hidden)).then_some((0.0, 1.0));
        }
        match self.sidebar_peek {
            SidebarPeek::Hidden => None,
            SidebarPeek::Shown { entered } => {
                let progress =
                    (entered.elapsed().as_secs_f32() / SIDEBAR_PEEK_SLIDE.as_secs_f32()).min(1.0);
                if progress < 1.0 {
                    window.request_animation_frame();
                }
                Some((
                    -SIDEBAR_PEEK_NUDGE * (1.0 - ease_out_quint()(progress)),
                    1.0,
                ))
            }
            SidebarPeek::Exiting { started } => {
                let progress = started.elapsed().as_secs_f32() / SIDEBAR_PEEK_SLIDE.as_secs_f32();
                if progress >= 1.0 {
                    self.sidebar_peek = SidebarPeek::Hidden;
                    self.sidebar_peek_action_hold = false;
                    return None;
                }
                window.request_animation_frame();
                // Ease-in (the entry's quint mirrored): the panel accelerates
                // off the edge instead of braking into its disappearance,
                // while a linear fade keeps the exit from reading as a pop.
                Some((
                    -SIDEBAR_PEEK_NUDGE * progress.max(0.0).powi(5),
                    1.0 - progress.max(0.0),
                ))
            }
        }
    }

    /// Shared composer lane for task and QA conversations.
    #[track_caller]
    pub(super) fn render_session_composer_lane(
        &mut self,
        approval_visible: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let lane_height = self.composer_lane_height.clone();
        let measure_main_lane = self.big_picture.rush_session_id().is_none();
        composer_lane(approval_visible, self.main_composer_press_to_talk_claimed())
            .child(
                canvas(
                    move |bounds, _, _| {
                        if measure_main_lane {
                            lane_height.set(f32::from(bounds.size.height));
                        }
                    },
                    |_, _, _, _| (),
                )
                .absolute()
                .inset_0(),
            )
            .children(self.render_queued_messages(cx))
            .child(self.render_composer(window, cx))
            .child(self.render_workspace_footer(cx))
    }

    /// [`WakuPane`] delegate for the sidebar island.
    pub(super) fn sidebar_pane_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Mounted in the peek overlay, the pane lays out at the overlay's
        // width; docked, at the fitted sidebar width.
        let width =
            if self.sidebar_peek_allowed() && !matches!(self.sidebar_peek, SidebarPeek::Hidden) {
                self.sidebar_peek_width(window)
            } else {
                self.effective_panel_widths(window).0
            };
        self.render_sidebar(width, window, cx).into_any_element()
    }

    pub(super) fn render_task_transcript(&self) -> AnyElement {
        self.transcript_pane
            .clone()
            .cached(StyleRefinement::default().flex_1().min_h(px(0.0)).w_full())
            .into_any_element()
    }

    /// [`WakuPane`] delegate for the transcript island.
    pub(super) fn transcript_pane_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat_viewport_width = if self.big_picture.rush_session_id().is_some() {
            self.rush_task_width(window)
        } else {
            self.chat_viewport_width(window)
        };
        // The transcript's own element sizes itself with `flex_1`, which only
        // stretches inside a flex parent. A cached pane lays its content out
        // as a root, so give it that parent here or its height collapses to
        // the zero flex basis.
        div()
            .id("task-transcript")
            .debug_selector(|| "task-transcript".into())
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(self.render_transcript(window, chat_viewport_width, cx))
            .into_any_element()
    }

    /// [`WakuPane`] delegate for the right-panel island.
    pub(super) fn right_panel_pane_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Inside the fullscreen layer the panel lays out at the layer's own
        // (possibly still sliding) width; docked, at the content width
        // `settle_panel_slides` published for this frame.
        let width = if self.panel_fullscreen_active() {
            self.panel_fullscreen_rendered_width
        } else {
            self.right_panel_content_width
        };
        self.render_right_panel(width, window, cx)
            .into_any_element()
    }

    /// Measure live frame rate by counting renders over a sliding one-second
    /// window and keep requesting animation frames so the counter stays current.
    fn tick_fps(&mut self, window: &Window) {
        let now = Instant::now();
        self.fps_frame_count = self.fps_frame_count.saturating_add(1);
        if now.duration_since(self.fps_last_frame) >= Duration::from_secs(1) {
            self.fps_value = self.fps_frame_count as u32;
            self.fps_frame_count = 0;
            self.fps_last_frame = now;
        }
        window.request_animation_frame();
    }
}

impl Render for Waku {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_peek_first_frame = self
            .sidebar_peek_first_frame
            .take()
            .map(|entered| (entered, Instant::now()));
        // Panel geometry first: the browser sync right below reads whether a
        // panel is mid-slide, and settling here rather than at the point of
        // use keeps the pane islands and the transcript on one set of widths.
        let panels = self.settle_panel_slides(window);
        if panels.sliding {
            // The manual drive for the width tweens — the same scheduling
            // `with_animation` would do, minus its element-id keying.
            window.request_animation_frame();
        }
        if self.qa_window.is_some() {
            return self.render_qa_window(window, cx);
        }
        self.sync_task_read_visits(window, cx);
        let sidebar_peek = self.settle_sidebar_peek(window, cx);
        // Before anything can early-return (the settings page below), settle
        // whether each native browser webview belongs on screen this frame —
        // it floats above everything GPUI paints.
        self.show_pending_rush(window, cx);
        self.sync_browser_webviews(window, cx);
        if self.fps_counter_visible {
            self.tick_fps(window);
        }
        let image_preview = self.render_image_preview(cx);
        let task_switcher = self.render_task_switcher(window, cx);
        let project_switcher = self.render_project_switcher(window, cx);
        let keyboard_options = self.render_keyboard_options(window, cx);
        let big_picture = self.render_big_picture(window, cx);
        if self.settings_page.is_some() {
            self.close_boss_unread_modal(window, cx);
            self.chat_intro_focus = None;
            let speed_reader = self.render_speed_reader_overlay(cx);
            let command_palette = self.render_command_palette(window, cx);
            let qa_setup = self.render_qa_setup(cx);
            let file_finder = self.render_file_finder(window, cx);
            let commit_dialog = self.render_commit_dialog(window, cx);
            let issue_dialog = self.render_issue_dialog(window, cx);
            let archive_dialog = self.render_archive_dialog(window, cx);
            let full_access_dialog = self.render_full_access_dialog(window, cx);
            let incognito_dialog = self.render_incognito_dialog(window, cx);
            let terminal_close_dialog = self.render_terminal_close_dialog(window, cx);
            let close_dialog = self.render_close_dialog(window, cx);
            let daemon_restart_dialog = self.render_daemon_restart_dialog(window, cx);
            let provider_switch_dialog = self.render_provider_switch_dialog(window, cx);
            let push_base_dialog = self.render_push_base_dialog(window, cx);
            let reset_credit_dialog = self.render_reset_credit_dialog(window, cx);
            let weekly_dialog = self.render_weekly(cx);
            let shortcuts_dialog = self.render_shortcuts_dialog(window, cx);
            let goal_dialog = self.render_goal_dialog(window, cx);
            let send_file_dialog = self.render_send_file_dialog(window, cx);
            let ssh_prompt = self.render_ssh_prompt(window, cx);
            let notifications = self.render_notifications(window, cx);
            let content = div()
                .relative()
                .size_full()
                .children(self.sidebar_older_tasks_mouse_activity())
                .on_action(cx.listener(Self::quit_action))
                .on_action(cx.listener(Self::new_session_action))
                .on_action(cx.listener(Self::new_task_in_action))
                .on_action(cx.listener(Self::open_focus_project_action))
                .on_action(cx.listener(Self::unfocus_project_action))
                .on_action(cx.listener(Self::create_draft_action))
                .on_action(cx.listener(Self::view_drafts_action))
                .on_action(cx.listener(Self::unarchive_action))
                .on_action(cx.listener(Self::toggle_command_palette_action))
                .on_action(cx.listener(Self::toggle_file_finder_action))
                .when(
                    matches!(
                        self.right_panel_live_owner,
                        RightPanelOwner::ProjectFiles(_)
                    ) && self.right_panel_visible,
                    |content| {
                        content
                            .on_action(cx.listener(Self::close_window_or_right_panel_tab_action))
                            .on_action(cx.listener(Self::save_right_panel_file_action))
                    },
                )
                .on_action(cx.listener(Self::toggle_big_picture_action))
                .on_action(cx.listener(Self::open_resume_picker_action))
                .on_action(cx.listener(Self::run_project_script_action))
                .on_action(cx.listener(Self::switch_task_forward_action))
                .on_action(cx.listener(Self::switch_task_backward_action))
                .on_action(cx.listener(Self::select_first_task_action))
                .on_action(cx.listener(Self::select_last_task_action))
                .on_action(cx.listener(Self::confirm_task_switch_action))
                .on_action(cx.listener(Self::cancel_task_switch_action))
                .on_action(cx.listener(Self::switch_project_forward_action))
                .on_action(cx.listener(Self::switch_project_backward_action))
                .on_action(cx.listener(Self::select_first_project_action))
                .on_action(cx.listener(Self::select_last_project_action))
                .on_action(cx.listener(Self::confirm_project_switch_action))
                .on_action(cx.listener(Self::cancel_project_switch_action))
                .on_action(cx.listener(Self::select_sidebar_session_action))
                .on_action(cx.listener(Self::adjust_font_size_action))
                .on_action(cx.listener(Self::reset_font_sizes_action))
                .on_action(cx.listener(Self::open_localhost_url_action))
                .on_action(cx.listener(Self::open_localhost_url_in_tab_action))
                .on_action(cx.listener(Self::new_terminal_action))
                .on_action(cx.listener(Self::split_terminal_action))
                .on_action(cx.listener(Self::split_terminal_down_action))
                .on_action(cx.listener(Self::open_created_issue_in_github_action))
                .on_action(cx.listener(Self::open_toast_session_action))
                .on_action(cx.listener(Self::toggle_terminals_action))
                .on_action(cx.listener(Self::toggle_projects_page_action))
                .on_action(cx.listener(Self::toggle_inbox_page_action))
                .on_action(cx.listener(Self::select_projects_tab_action))
                .on_modifiers_changed(cx.listener(Self::task_switcher_modifiers_changed))
                .on_modifiers_changed(cx.listener(Self::project_switcher_modifiers_changed))
                .on_modifiers_changed(cx.listener(Self::sidebar_shortcuts_modifiers_changed))
                .on_modifiers_changed(cx.listener(Self::keyboard_options_modifiers_changed))
                .capture_key_down(cx.listener(Self::sidebar_shortcuts_key_down))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.render_settings(window, cx)),
                        )
                        .when(
                            matches!(
                                self.right_panel_live_owner,
                                RightPanelOwner::ProjectFiles(_)
                            ) && self.right_panel_visible,
                            |row| {
                                row.child(
                                    self.right_panel_pane.clone().cached(
                                        StyleRefinement::default()
                                            .flex_none()
                                            .w(px(panels.right_panel_content))
                                            .h_full(),
                                    ),
                                )
                            },
                        ),
                )
                .children(notifications)
                .children(command_palette)
                .children(qa_setup)
                .children(file_finder)
                .children(commit_dialog)
                .children(issue_dialog)
                .children(archive_dialog)
                .children(full_access_dialog)
                .children(incognito_dialog)
                .children(terminal_close_dialog)
                .children(close_dialog)
                .children(daemon_restart_dialog)
                .children(provider_switch_dialog)
                .children(push_base_dialog)
                .children(reset_credit_dialog)
                .children(shortcuts_dialog)
                .children(weekly_dialog)
                .children(goal_dialog)
                .children(send_file_dialog)
                .children(ssh_prompt)
                .children(image_preview)
                .children(task_switcher)
                .children(project_switcher)
                .children(big_picture)
                .children(keyboard_options)
                .children(speed_reader)
                // The quick-action dock mounts in the root layer, above
                // everything else — this page has no trigger zone, so it
                // renders only while the pointer that raised it stays on it.
                .when_some(self.render_sidebar_dock(window, cx), |content, dock| {
                    content.child(dock)
                })
                .into_any_element();
            return self.render_window_frame(content, window, cx);
        }
        // Re-armed every frame this window shows time labels; parks while
        // settings covers them and while the window isn't drawing at all.
        self.schedule_time_label_wake(cx);

        let theme = Theme::current(cx);
        let empty = should_render_empty_state(self.selected_session())
            && !self.selected_session().is_some_and(|session| {
                self.has_boss_chat_rows(session)
                    || (self.boss_chat_key_for(session).is_some() && self.transcript_prompt_is_sending(session.id))
            });
        let permission = self
            .big_picture
            .rush_session_id()
            .is_none()
            .then(|| self.render_permission(cx))
            .flatten();
        let approval_visible = permission.is_some();
        // Legacy Antigravity tasks show their terminal in the chat area.
        let agy_surface = self
            .selected_session()
            .is_some_and(|session| session.uses_antigravity_terminal());
        let commit_overview_visible = self.git_commit_overview_visible();
        let composer_mounted = self.composer_mounted();
        let (deliverable_header, deliverable_page) = self
            .render_deliverable_preview_page(window, cx)
            .map(|(header, page)| (Some(header), Some(page)))
            .unwrap_or((None, None));
        let screen = self.main_screen(deliverable_page.is_some());
        let chat_intro = self.render_chat_intro(
            screen == MainScreen::Session && !panels.panel_fullscreen,
            window,
            cx,
        );
        let computer_use = self.render_computer_use_overlay(window, cx);
        let speed_reader = self.render_speed_reader_overlay(cx);
        let command_palette = self.render_command_palette(window, cx);
        let qa_setup = self.render_qa_setup(cx);
        let file_finder = self.render_file_finder(window, cx);
        let commit_dialog = self.render_commit_dialog(window, cx);
        let issue_dialog = self.render_issue_dialog(window, cx);
        let archive_dialog = self.render_archive_dialog(window, cx);
        let full_access_dialog = self.render_full_access_dialog(window, cx);
        let incognito_dialog = self.render_incognito_dialog(window, cx);
        let terminal_close_dialog = self.render_terminal_close_dialog(window, cx);
        let close_dialog = self.render_close_dialog(window, cx);
        let scratchpad_discard = self.render_scratchpad_discard(cx);
        let daemon_restart_dialog = self.render_daemon_restart_dialog(window, cx);
        let provider_switch_dialog = self.render_provider_switch_dialog(window, cx);
        let push_base_dialog = self.render_push_base_dialog(window, cx);
        let reset_credit_dialog = self.render_reset_credit_dialog(window, cx);
        let weekly_dialog = self.render_weekly(cx);
        let shortcuts_dialog = self.render_shortcuts_dialog(window, cx);
        let goal_dialog = self.render_goal_dialog(window, cx);
        let send_file_dialog = self.render_send_file_dialog(window, cx);
        let automation_editor = self.render_automation_editor(window, cx);
        let ssh_prompt = self.render_ssh_prompt(window, cx);
        let sync_branch_modal = self.render_sync_branch(window, cx);
        let git_panel_overlays = self.render_git_panel_overlays(window, cx);
        let boss_unread_modal = if approval_visible
            || [
                &image_preview, &task_switcher, &project_switcher, &keyboard_options,
                &big_picture, &computer_use, &command_palette, &qa_setup, &file_finder,
                &commit_dialog, &issue_dialog, &archive_dialog, &full_access_dialog,
                &incognito_dialog, &terminal_close_dialog, &close_dialog,
                &daemon_restart_dialog, &provider_switch_dialog, &push_base_dialog,
                &reset_credit_dialog, &shortcuts_dialog, &weekly_dialog, &goal_dialog,
                &send_file_dialog, &ssh_prompt, &sync_branch_modal,
            ].iter().any(|layer| layer.is_some())
            || !git_panel_overlays.is_empty()
        {
            self.close_boss_unread_modal(window, cx);
            None
        } else {
            self.render_boss_unread_modal(window, cx)
        };
        let notifications = self.render_notifications(window, cx);
        let workspace_context = match (
            composer_mounted,
            self.state.big_picture_enabled,
            self.boss_chat_key().is_some(),
        ) {
            (true, true, true) => "Workspace ComposerExists BigPictureEnabled BossChat",
            (true, true, false) => "Workspace ComposerExists BigPictureEnabled",
            (true, false, true) => "Workspace ComposerExists BossChat",
            (true, false, false) => "Workspace ComposerExists",
            (false, true, true) => "Workspace BigPictureEnabled BossChat",
            (false, true, false) => "Workspace BigPictureEnabled",
            (false, false, true) => "Workspace BossChat",
            (false, false, false) => "Workspace",
        };
        let content = div()
            // BigPictureEnabled arms the ⌘⌥←/⌘⌥→ sweep's context — with the
            // experiment off the bindings match nothing.
            .key_context(workspace_context)
            .on_action(cx.listener(Self::quit_action))
            .on_action(cx.listener(Self::close_window_or_right_panel_tab_action))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(Self::new_session_action))
            .on_action(cx.listener(Self::new_task_in_action))
            .on_action(cx.listener(Self::open_focus_project_action))
            .on_action(cx.listener(Self::unfocus_project_action))
            .on_action(cx.listener(Self::create_draft_action))
            .on_action(cx.listener(Self::view_drafts_action))
            .on_action(cx.listener(Self::unarchive_action))
            .on_action(cx.listener(Self::new_project_action))
            .on_action(cx.listener(Self::open_settings_action))
            .on_action(cx.listener(Self::toggle_sidebar_action))
            .on_action(cx.listener(Self::toggle_right_panel_action))
            .on_action(cx.listener(Self::toggle_git_panel_action))
            .on_action(cx.listener(Self::land_changes_action))
            .on_action(cx.listener(Self::toggle_command_palette_action))
            .on_action(cx.listener(Self::save_prompt_as_template_action))
            .on_action(cx.listener(Self::double_check_action))
            .on_action(cx.listener(Self::toggle_file_finder_action))
            .on_action(cx.listener(Self::toggle_big_picture_action))
            .on_action(cx.listener(Self::suggested_action_shortcut))
            .on_action(cx.listener(Self::session_sweep_backward_action))
            .on_action(cx.listener(Self::session_sweep_forward_action))
            .on_action(cx.listener(Self::open_resume_picker_action))
            .on_action(cx.listener(Self::run_project_script_action))
            .on_action(cx.listener(Self::toggle_fps_counter_action))
            .on_action(cx.listener(Self::navigate_back_action))
            .on_action(cx.listener(Self::navigate_forward_action))
            .on_action(cx.listener(Self::undo_draft_use_action))
            .on_action(cx.listener(Self::go_to_next_unread_completion_action))
            .on_action(cx.listener(Self::mark_session_unread_action))
            .on_action(cx.listener(Self::mark_unread_and_go_to_next_idle_action))
            .on_action(cx.listener(Self::go_to_previous_turn_action))
            .on_action(cx.listener(Self::go_to_next_turn_action))
            .on_action(cx.listener(Self::switch_task_forward_action))
            .on_action(cx.listener(Self::switch_task_backward_action))
            .on_action(cx.listener(Self::select_first_task_action))
            .on_action(cx.listener(Self::select_last_task_action))
            .on_action(cx.listener(Self::confirm_task_switch_action))
            .on_action(cx.listener(Self::cancel_task_switch_action))
            .on_action(cx.listener(Self::switch_project_forward_action))
            .on_action(cx.listener(Self::switch_project_backward_action))
            .on_action(cx.listener(Self::select_first_project_action))
            .on_action(cx.listener(Self::select_last_project_action))
            .on_action(cx.listener(Self::confirm_project_switch_action))
            .on_action(cx.listener(Self::cancel_project_switch_action))
            .on_action(cx.listener(Self::focus_composer_action))
            .on_action(cx.listener(Self::focus_terminal_action))
            .on_action(cx.listener(Self::toggle_model_picker_action))
            .on_action(cx.listener(Self::step_model_picker_backward_action))
            .on_action(cx.listener(Self::select_favorite_model_action))
            .on_action(cx.listener(Self::cycle_reasoning_effort_action))
            .on_action(cx.listener(Self::cycle_favorite_model_action))
            .on_action(cx.listener(Self::toggle_branch_picker_action))
            .on_action(cx.listener(Self::toggle_runtime_mode_picker_action))
            .on_action(cx.listener(Self::toggle_environment_action))
            .on_action(cx.listener(Self::toggle_workspace_action))
            .on_action(cx.listener(Self::toggle_usage_panel_action))
            .on_action(cx.listener(Self::save_right_panel_file_action))
            .on_action(cx.listener(Self::sync_branch_action))
            .on_action(cx.listener(Self::cancel_turn_action))
            .on_action(cx.listener(Self::archive_session_action))
            .on_action(cx.listener(Self::push_base_branch_action))
            .on_action(cx.listener(Self::toggle_session_pin_action))
            .on_action(cx.listener(Self::copy_selection_action))
            .on_action(cx.listener(Self::add_to_chat_action))
            .on_action(cx.listener(Self::copy_working_directory_action))
            .on_action(cx.listener(Self::open_go_to_line_action))
            .on_action(cx.listener(Self::open_find_action))
            .on_action(cx.listener(Self::open_find_replace_action))
            .on_action(cx.listener(Self::close_find_action))
            .on_action(cx.listener(Self::find_next_action))
            .on_action(cx.listener(Self::find_previous_action))
            .on_action(cx.listener(Self::toggle_find_case_action))
            .on_action(cx.listener(Self::toggle_find_whole_word_action))
            .on_action(cx.listener(Self::toggle_find_regex_action))
            .on_action(cx.listener(Self::replace_all_matches_action))
            .on_action(cx.listener(Self::select_sidebar_session_action))
            .on_action(cx.listener(Self::adjust_font_size_action))
            .on_action(cx.listener(Self::reset_font_sizes_action))
            .on_action(cx.listener(Self::open_localhost_url_action))
            .on_action(cx.listener(Self::open_localhost_url_in_tab_action))
            .on_action(cx.listener(Self::new_terminal_action))
            .on_action(cx.listener(Self::split_terminal_action))
            .on_action(cx.listener(Self::split_terminal_down_action))
            .on_action(cx.listener(Self::open_created_issue_in_github_action))
            .on_action(cx.listener(Self::open_toast_session_action))
            .on_action(cx.listener(Self::toggle_terminals_action))
            .on_action(cx.listener(Self::toggle_projects_page_action))
            .on_action(cx.listener(Self::toggle_automations_page_action))
            .on_action(cx.listener(Self::toggle_employee_attention_action))
            .on_action(cx.listener(Self::select_automations_tab_action))
            .on_action(cx.listener(Self::toggle_inbox_page_action))
            .on_action(cx.listener(Self::select_projects_tab_action))
            .on_modifiers_changed(cx.listener(Self::task_switcher_modifiers_changed))
            .on_modifiers_changed(cx.listener(Self::project_switcher_modifiers_changed))
            .on_modifiers_changed(cx.listener(Self::sidebar_shortcuts_modifiers_changed))
            .on_modifiers_changed(cx.listener(Self::keyboard_options_modifiers_changed))
            // Press to Talk reads the chord's release halves off these —
            // a key-up for Space, the modifier stream for ⌥.
            .on_modifiers_changed(cx.listener(Self::press_to_talk_modifiers_changed))
            .on_key_up(cx.listener(Self::press_to_talk_key_up))
            .capture_key_down(cx.listener(Self::sidebar_shortcuts_key_down))
            // Enter-outside-the-composer and type-to-focus are the last
            // listeners on every dispatch path through the workspace: an
            // unclaimed keystroke from a focused descendant — or from
            // nothing, on platforms where this div is the dispatch root —
            // either sends the draft (or fires the stopped-turn Continue) or
            // lands in the composer.
            .on_key_down(cx.listener(Self::enter_outside_composer))
            .on_key_down(cx.listener(Self::type_to_focus_composer))
            .on_key_down(cx.listener(Self::paste_into_composer))
            .capture_any_mouse_down(cx.listener(Self::navigation_mouse_down))
            .capture_any_mouse_down(cx.listener(Self::sidebar_multi_selection_mouse_down))
            .on_mouse_move(cx.listener(Self::resize_panel_mouse_move))
            .capture_any_mouse_up(cx.listener(Self::finish_panel_resize))
            .size_full()
            .relative()
            .flex()
            .text_color(theme.text)
            .font_family(crate::fonts::current(cx).ui)
            .children(self.sidebar_older_tasks_mouse_activity())
            // Both panels slide through a container that narrows while their
            // content keeps its full width and is clipped: the sidebar list
            // and the right panel's surfaces never reflow on the way in or
            // out, and their bounds stay put so only the clip moves.
            .when(panels.sidebar > 0.0, |root| {
                root.child(
                    div()
                        .h_full()
                        .flex_none()
                        .w(px(panels.sidebar))
                        // The opt-in glass setting needs the native backdrop.
                        .when(theme.sidebar.a == 1., |pane| pane.bg(theme.surface))
                        .relative()
                        .when(panels.sidebar_sliding, |element| element.overflow_hidden())
                        .child(
                            self.sidebar_pane.clone().cached(
                                StyleRefinement::default()
                                    .w(px(panels.sidebar_content))
                                    .h_full()
                                    .flex_none(),
                            ),
                        )
                        .child(sidebar_seam(&theme)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .bg(theme.surface)
                    // The VoicePad margin gesture lives on the column, not
                    // the surface inside it: transcript rows end above the
                    // composer lane, and the scratchpad card underlaps it,
                    // so a per-surface listener left the strip beside the
                    // composer — and every empty-state margin — dead.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            if !this.composer_mounted() {
                                return;
                            }
                            let (content_left, content_right) =
                                voice_scratchpad::voicepad_margin_band(
                                    this.sidebar_rendered_width,
                                    this.chat_viewport_width(window),
                                    if this.voice_scratchpad_visible() {
                                        voice_scratchpad::CARD_MAX_WIDTH
                                    } else {
                                        CONTENT_MAX_WIDTH
                                    },
                                );
                            if voice_scratchpad::voicepad_margin_double_click(
                                this.state.voice_scratchpad_margin_double_click_enabled,
                                event.click_count,
                                event.position.x,
                                content_left,
                                content_right,
                            ) {
                                this.toggle_voice_scratchpad_visibility(window, cx);
                            }
                        }),
                    )
                    // Files dropped anywhere in the session column stage as
                    // composer attachments. The group marks the column's
                    // hitbox so the composer card can light itself up as the
                    // landing zone wherever the drag is held.
                    .when(composer_mounted, |element| {
                        element
                            .group(composer::SESSION_DROP_GROUP)
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                                this.stage_dropped_files(paths, window, cx);
                            }))
                            .on_drop(cx.listener(
                                |this, drag: &composer::SidebarSessionDrag, window, cx| {
                                    this.stage_session_reference_for(
                                        &composer::ComposerCard::Main,
                                        drag.session_id,
                                        &drag.title,
                                        window,
                                        cx,
                                    );
                                },
                            ))
                            .on_drop(cx.listener(
                                |this, drag: &composer::SidebarDeliverableDrag, window, cx| {
                                    this.stage_deliverable_reference_for(
                                        &composer::ComposerCard::Main,
                                        drag,
                                        window,
                                        cx,
                                    );
                                },
                            ))
                    })
                    .when(screen.uses_session_header(), |element| {
                        element.child(self.render_header(
                            screen,
                            if matches!(
                                screen,
                                MainScreen::Deliverable | MainScreen::VoiceScratchpad
                            ) {
                                deliverable_header
                            } else {
                                None
                            },
                            window,
                            cx,
                        ))
                    })
                    .children(self.friend_watch_banner(cx))
                    // The docked terminal card sits in flow at the top of
                    // the column — whatever surface is active below it
                    // shifts down to make room.
                    .children(
                        self.docked_terminal
                            .filter(|id| {
                                !commit_overview_visible && self.docked_terminal_visible(*id)
                            })
                            .map(|terminal_id| {
                                self.render_docked_terminal_card(
                                    terminal_id,
                                    self.chat_viewport_width(window),
                                    window,
                                    cx,
                                )
                            }),
                    )
                    // A selected terminal takes the column in place of the
                    // transcript, the Projects page, or the new-task prompt.
                    .child(match screen {
                        MainScreen::GitCommitOverview => {
                            self.render_git_panel_commit_view(window, cx)
                        }
                        MainScreen::Terminal(terminal_id) => self.render_main_terminal(
                            terminal_id,
                            self.chat_viewport_width(window),
                            window,
                            cx,
                        ),
                        MainScreen::Brain => self.render_boss_page(window, cx),
                        MainScreen::VoiceScratchpad => self.render_voice_scratchpad(window, cx),
                        MainScreen::Deliverable => {
                            deliverable_page.unwrap_or_else(|| div().into_any_element())
                        }
                        MainScreen::Automations => self.render_automations_page(window, cx),
                        MainScreen::Projects => self.render_projects_page(window, cx),
                        MainScreen::Inbox => self.render_inbox_page(window, cx),
                        MainScreen::Session => {
                            if self.big_picture.rush_session_id().is_some() && !agy_surface {
                                // The shared transcript pane is mounted inside the modal.
                                div().flex_1().min_h_0().into_any_element()
                            } else if agy_surface {
                                self.render_agy_surface(self.chat_viewport_width(window), cx)
                            } else if empty && self.boss_chat_key().is_some() {
                                self.render_boss_chat_empty_state(cx).into_any_element()
                            // A queued or dispatching employee's shell hydrates
                            // empty — the transcript surface carries its brief
                            // and wait state, not the new-task hero.
                            } else if empty
                                && !self
                                    .selected_session()
                                    .is_some_and(|session| self.session_is_employee(session))
                            {
                                self.render_empty_state(cx).into_any_element()
                            } else {
                                self.render_task_transcript()
                            }
                        }
                    })
                    .children(
                        permission
                            .filter(|_| !commit_overview_visible)
                            .map(|card| div().flex_none().child(card)),
                    )
                    // Big Picture remounts the one composer entity inside its
                    // own layer; mounting it here too would collide. The
                    // pages own no composer at all. While the overlay is
                    // open a spacer holds the lane at its last measured
                    // height so the transcript's frame — and with it the
                    // scroll anchor — does not shift.
                    .when(composer_mounted, |element| {
                        if self.big_picture.is_open() {
                            element.child(div().flex_none().h(px(self.composer_lane_height.get())))
                        } else {
                            element.child(self.render_session_composer_lane(
                                approval_visible,
                                window,
                                cx,
                            ))
                        }
                    })
                    .relative()
                    .children(notifications)
                    .when(self.sidebar_visible, |element| {
                        element.child(self.render_panel_resize_handle(
                            "sidebar-resize-handle",
                            PanelResizeTarget::Sidebar,
                            cx,
                        ))
                    }),
            )
            .when(panels.right_panel > 0.0, |root| {
                root.child(
                    div()
                        .h_full()
                        .flex_none()
                        .w(px(panels.right_panel))
                        .flex()
                        .relative()
                        // The slide clip, plus any frame a sidebar squeeze
                        // or reveal leaves the slot narrower than the
                        // surface laid out inside it.
                        .when(
                            panels.right_panel_sliding
                                || panels.right_panel < panels.right_panel_content,
                            |element| element.overflow_hidden(),
                        )
                        // Pinned to the window's right edge, so the panel is
                        // uncovered from that edge inward rather than dragged
                        // across the screen. While the fullscreen layer owns
                        // the pane this slot is only a spacer: the docked
                        // layout underneath never disturbs, and the pane is
                        // never mounted in two places at once.
                        // The Git panel and the right panel are alternatives
                        // in the same slot — the flag decides which pane is
                        // mounted; the slide is shared, the width each
                        // panel's own.
                        .when(!panels.panel_fullscreen, |element| {
                            let pane = if self.git_panel_visible {
                                self.git_panel_pane.clone()
                            } else {
                                self.right_panel_pane.clone()
                            };
                            element.child(
                                pane.cached(
                                    StyleRefinement::default()
                                        .absolute()
                                        .top_0()
                                        .right_0()
                                        .w(px(panels.right_panel_content))
                                        .h_full(),
                                ),
                            )
                        }),
                )
            })
            // The maximized panel surface: the right panel's own island
            // remounted as a right-pinned layer over the whole window.
            // Escape is bound on the PanelFullscreen context, which sits
            // between FileEditorPane (close-find) and Waku (cancel-turn), so
            // an open find bar still eats the first escape and a turn is
            // never cancelled from here. The binding excludes Terminal, so a
            // focused terminal inside the layer keeps Escape for the pty.
            .when(panels.panel_fullscreen, |root| {
                root.child(
                    div()
                        .key_context("PanelFullscreen")
                        .occlude()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(panels.panel_fullscreen_width))
                        .on_action(cx.listener(Self::exit_panel_fullscreen_action))
                        // The occlusion above drops the workspace root's
                        // hitbox from the hit test, so its Navigate capture
                        // listener no longer counts as hovered here — the
                        // layer has to answer the swipe itself.
                        .capture_any_mouse_down(cx.listener(Self::navigation_mouse_down))
                        // The same occlusion keeps the root's resize-drag
                        // listeners off the dispatch path, so a drag begun
                        // on a handle inside the layer tracks and finishes
                        // here — the file tree stays resizable maximized.
                        .on_mouse_move(cx.listener(Self::resize_panel_mouse_move))
                        .capture_any_mouse_up(cx.listener(Self::finish_panel_resize))
                        .child(
                            self.right_panel_pane
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        ),
                )
            })
            // The closed sidebar's hover zone: a transparent strip along the
            // left edge. Its hitbox is Normal, so the header and transcript
            // beneath keep their clicks and hover — it only reports whether
            // the pointer is on the edge.
            .when(self.sidebar_peek_allowed(), |root| {
                root.child(
                    div()
                        .id("sidebar-peek-strip")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(px(SIDEBAR_PEEK_STRIP))
                        .cursor_default()
                        .on_mouse_move(cx.listener(Self::sidebar_peek_strip_mouse_move)),
                )
            })
            // The peek overlay: the real sidebar pane — scroll position and
            // all — mounted over the content rather than in the layout. Once
            // up it covers the strip, so only leaving the panel dismisses it.
            .when_some(sidebar_peek, |root, (offset, opacity)| {
                root.child(
                    div()
                        .id("sidebar-peek")
                        .occlude()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(offset))
                        .opacity(opacity)
                        .w(px(self.sidebar_peek_width(window)))
                        .bg(theme.surface)
                        // Peeking covers the transcript, outside the native material.
                        .when(theme.sidebar.a < 1., |pane| {
                            pane.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded_tr(px(12.))
                                    .rounded_br(px(12.))
                                    .bg(theme.sidebar_drag_background),
                            )
                        })
                        .child(
                            self.sidebar_pane
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .child(sidebar_seam(&theme))
                        .when_some(
                            sidebar_peek_first_frame,
                            |overlay, (entered, render_started)| {
                                overlay.child(
                                    canvas(
                                        |_, _, _| (),
                                        move |_, _, _, cx| {
                                            time_sidebar_peek_paint(entered, render_started, cx);
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            },
                        )
                        // The hover surface is a probe painted last: a
                        // topmost Normal hitbox spanning the panel stays
                        // hovered over anything the pane paints inside it.
                        // The dock mounts above this probe in the window's
                        // root layer, so `sidebar_peek_overlay_hover` defers
                        // to `sidebar_dock_covers_pointer` for it instead.
                        .child(
                            div()
                                .id("sidebar-peek-hover")
                                .absolute()
                                .inset_0()
                                // Releasing a lone Option key switches GPUI to keyboard
                                // input. Only the pointer leaving should end the peek.
                                .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                                .on_hover(cx.listener(Self::sidebar_peek_overlay_hover))
                                .on_mouse_exit(cx.listener(|this, _, _, cx| {
                                    this.sidebar_peek_window_exit(cx);
                                })),
                        ),
                )
            })
            .children(computer_use)
            .children(command_palette)
            .children(qa_setup)
            .children(file_finder)
            .children(commit_dialog)
            .children(issue_dialog)
            .children(archive_dialog)
            .children(full_access_dialog)
            .children(incognito_dialog)
            .children(terminal_close_dialog)
            .children(close_dialog)
            .children(scratchpad_discard)
            .children(daemon_restart_dialog)
            .children(provider_switch_dialog)
            .children(push_base_dialog)
            .children(reset_credit_dialog)
            .children(shortcuts_dialog)
            .children(weekly_dialog)
            .children(goal_dialog)
            .children(send_file_dialog)
            .children(automation_editor)
            .children(ssh_prompt)
            .children(sync_branch_modal)
            .children(git_panel_overlays)
            .children(boss_unread_modal)
            .children(chat_intro)
            .children(image_preview)
            .children(task_switcher)
            .children(project_switcher)
            .children(big_picture)
            .children(keyboard_options)
            .children(speed_reader)
            // The quick-action dock mounts in the root layer rather than
            // inside the sidebar, so neither the pane's slide clip nor the
            // surfaces beside it can cut it off — it anchors to the
            // window's bottom-left, above every other element.
            .when_some(self.render_sidebar_dock(window, cx), |content, dock| {
                content.child(dock)
            })
            .into_any_element();

        self.render_window_frame(content, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors the workspace's navigation wiring: a root `Navigate` capture
    /// listener plus the maximized panel's occluding layer carrying the same
    /// listener. Occlusion drops the root's hitbox from the hit test, so only
    /// the layer's own handler can answer a swipe over it.
    struct SwipeHarness {
        hits: Rc<RefCell<Vec<(&'static str, NavigationDirection)>>>,
    }

    impl SwipeHarness {
        fn record(
            tag: &'static str,
            hits: &Rc<RefCell<Vec<(&'static str, NavigationDirection)>>>,
        ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
            let hits = hits.clone();
            move |event: &MouseDownEvent, _, cx| {
                if let MouseButton::Navigate(direction) = event.button {
                    cx.stop_propagation();
                    hits.borrow_mut().push((tag, direction));
                }
            }
        }
    }

    impl Render for SwipeHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .capture_any_mouse_down(Self::record("root", &self.hits))
                .child(
                    div()
                        .occlude()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(400.0))
                        .capture_any_mouse_down(Self::record("layer", &self.hits)),
                )
        }
    }

    #[gpui::test]
    fn navigation_swipe_over_an_occluding_layer_navigates(cx: &mut gpui::TestAppContext) {
        let hits = Rc::new(RefCell::new(Vec::new()));
        let (_view, cx) = cx.add_window_view({
            let hits = hits.clone();
            move |_, _| SwipeHarness { hits }
        });
        let viewport = cx.update(|window, _| window.viewport_size());
        let mid_y = px(f32::from(viewport.height) / 2.0);

        cx.simulate_mouse_down(
            point(viewport.width - px(50.0), mid_y),
            MouseButton::Navigate(NavigationDirection::Back),
            Modifiers::none(),
        );
        assert_eq!(
            hits.borrow().as_slice(),
            &[("layer", NavigationDirection::Back)]
        );

        hits.borrow_mut().clear();
        cx.simulate_mouse_down(
            point(px(50.0), mid_y),
            MouseButton::Navigate(NavigationDirection::Forward),
            Modifiers::none(),
        );
        assert_eq!(
            hits.borrow().as_slice(),
            &[("root", NavigationDirection::Forward)]
        );
    }

    #[test]
    fn unloaded_history_never_renders_the_new_task_prompt() {
        let mut stored = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        stored.detail_loaded = false;

        assert!(!should_render_empty_state(Some(&stored)));

        let draft = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        assert!(should_render_empty_state(Some(&draft)));
        assert!(should_render_empty_state(None));
    }

    #[test]
    fn unrelated_pages_own_their_headers() {
        for screen in [
            MainScreen::GitCommitOverview,
            MainScreen::Brain,
            MainScreen::Automations,
            MainScreen::Projects,
            MainScreen::Inbox,
        ] {
            assert!(
                !screen.uses_session_header(),
                "{screen:?} must supply its own header"
            );
        }
        assert!(MainScreen::Deliverable.uses_session_header());
        assert!(MainScreen::Terminal(Uuid::nil()).uses_session_header());
        assert!(MainScreen::Session.uses_session_header());
    }
}

impl Waku {
    /// Stack persistent notices and timed toasts outside the workspace layout.
    pub(super) fn render_notifications(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The QA window does not host the restart confirmation dialog.
        let notice = if self.qa_window.is_none() {
            self.daemon_outage_notice(cx)
        } else {
            None
        };
        self.start_toast_dismiss_timer(cx);
        let toast = self.toast.as_ref().map(|toast| {
            (
                toast.message.clone(),
                toast.detail.clone(),
                toast.tone,
                toast.action.clone(),
                toast.id,
            )
        });
        if notice.is_none() && toast.is_none() {
            return None;
        }
        let toast = toast.map(|(message, detail, tone, action, generation)| {
            self.render_toast(message, detail, tone, action, generation, window, cx)
                .into_any_element()
        });
        Some(
            div()
                .absolute()
                .left_0()
                .top(px(56.0))
                .w_full()
                .px(px(20.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .children(notice)
                .children(toast)
                .into_any_element(),
        )
    }

    fn render_toast(
        &self,
        message: String,
        detail: Option<Vec<String>>,
        tone: ToastTone,
        action: Option<ToastAction>,
        generation: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::current(cx);
        let status_icon = match tone {
            ToastTone::Alert => icon("icons/alert.svg", 14.0, theme.danger).into_any_element(),
            ToastTone::Success => icon("icons/check.svg", 14.0, theme.success).into_any_element(),
            ToastTone::Failure => icon("icons/x-bold.svg", 14.0, theme.danger).into_any_element(),
            ToastTone::Notice => icon("icons/server.svg", 14.0, theme.accent).into_any_element(),
            ToastTone::Progress => {
                motion::spin(icon("icons/loader-circle.svg", 14.0, theme.text_tertiary))
            }
        };
        let palette = MarkdownPalette::from_theme(&theme);
        let text_ctx = MarkdownCtx::new(
            format!("toast-{generation}"),
            &palette,
            self.scaled_markdown_metrics(MarkdownMetrics::COMPACT),
            self.toast_selection.clone(),
        )
        .with_families(crate::fonts::current(cx));
        let message = md::render::plain_text(
            message,
            text_ctx.families().ui.clone(),
            FontWeight::NORMAL,
            theme.text,
            &text_ctx,
        );
        let dismiss = div()
            .id(SharedString::from(format!("dismiss-toast-{generation}")))
            .tab_index(0)
            .size(px(26.0))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|element| element.bg(theme.overlay))
            .active(|element| element.bg(theme.overlay_strong))
            .tooltip(Tooltip::text(tr!("common.dismiss_notification")))
            .child(icon("icons/x.svg", 12.0, theme.text_tertiary))
            .on_click(cx.listener(|this, _, _, cx| {
                this.hide_toast();
                cx.notify();
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space" | "escape") {
                    this.hide_toast();
                    cx.notify();
                    cx.stop_propagation();
                }
            }));

        let has_detail = detail.as_ref().is_some_and(|lines| !lines.is_empty());
        let detail_block = detail.filter(|lines| !lines.is_empty()).map(|lines| {
            div()
                .mt(px(6.0))
                .pt(px(6.0))
                .border_t(hairline())
                .border_color(theme.separator)
                .flex()
                .flex_col()
                .font_family(crate::fonts::current(cx).code)
                .text_size(sp(11.5))
                .line_height(sp(15.0))
                .text_color(theme.text_tertiary)
                .whitespace_normal()
                .child(md::render::plain_text(
                    lines.join("\n"),
                    text_ctx.families().code.clone(),
                    FontWeight::NORMAL,
                    theme.text_tertiary,
                    &text_ctx,
                ))
        });

        let action_button = action.map(|action| {
            let kind = action.kind.clone();
            let mut label = action.label.to_string();
            let mut tooltip = None;
            if matches!(kind, ToastActionKind::SidebarArchive(_)) {
                tooltip = Some(Tooltip::text(tr!("sidebar.archive_undo_detail")));
            }
            if matches!(kind, ToastActionKind::Session(_)) {
                if let Some(open) =
                    crate::ui::shortcut::ShortcutHint::action(&crate::OpenToastSession)
                        .resolve(window, cx)
                {
                    label = format!("{label} {open}");
                }
            }
            if matches!(kind, ToastActionKind::LocalhostUrl) {
                // The unarchive toast's binding wins the shared ⌘⌥O but
                // propagates back here when its session is not the offer.
                if let Some(open) =
                    crate::ui::shortcut::ShortcutHint::action(&crate::OpenLocalhostUrl)
                        .shadowed_by(&crate::OpenToastSession)
                        .resolve(window, cx)
                {
                    label = format!("{label} {open}");
                }
                if let Some(in_tab) =
                    crate::ui::shortcut::ShortcutHint::action(&crate::OpenLocalhostUrlInTab)
                        .resolve(window, cx)
                {
                    tooltip = Some(Tooltip::text(tr!(
                        "terminal.localhost_open_in_tab",
                        keys = in_tab
                    )));
                }
            }
            if matches!(kind, ToastActionKind::GitHubIssue { .. }) {
                if let Some(open) =
                    crate::ui::shortcut::ShortcutHint::action(&crate::OpenCreatedIssueInGitHub)
                        .resolve(window, cx)
                {
                    label = format!("{label} {open}");
                }
            }
            div()
                .id(SharedString::from(format!("toast-action-{generation}")))
                .debug_selector(|| format!("toast-action-{generation}"))
                .tab_index(0)
                .h(px(22.0))
                .px(px(8.0))
                .flex_none()
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .whitespace_nowrap()
                .text_color(theme.accent)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|element| element.bg(theme.overlay))
                .active(|element| element.bg(theme.overlay_strong))
                .when_some(tooltip, |element, tooltip| element.tooltip(tooltip))
                .child(label)
                .on_click(cx.listener({
                    let kind = kind.clone();
                    move |this, event: &ClickEvent, window, cx| {
                        match &kind {
                            ToastActionKind::Session(session_id) => {
                                this.open_toast_session(*session_id, cx)
                            }
                            ToastActionKind::SidebarArchive(batch) => {
                                this.undo_sidebar_archive_batch(*batch, cx);
                            }
                            ToastActionKind::RestoreBossTasks(ids) => {
                                this.restore_boss_tasks(ids, cx)
                            }
                            ToastActionKind::Unarchive(session_ids) => {
                                this.undo_archived_sessions(session_ids, cx)
                            }
                            ToastActionKind::LocalhostUrl => this.open_detected_localhost_url(
                                event.modifiers().shift,
                                window,
                                cx,
                            ),
                            ToastActionKind::RecoverWorkspace(session_id) => {
                                this.recover_workspace_dialog(*session_id, cx);
                            }
                            ToastActionKind::RelocateProject(project_id) => {
                                this.hide_toast();
                                this.relocate_project(*project_id, cx);
                            }
                            ToastActionKind::GitHubIssue {
                                project,
                                number,
                                url,
                            } => {
                                this.open_created_issue(*project, *number, url.as_ref(), window, cx)
                            }
                            ToastActionKind::BossSpeech => this.accept_pending_boss_speech(cx),
                            ToastActionKind::CancelQueuedLanding(id) => {
                                this.cancel_queued_landing(*id, cx)
                            }
                        }
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        match &kind {
                            ToastActionKind::Session(session_id) => {
                                this.open_toast_session(*session_id, cx)
                            }
                            ToastActionKind::SidebarArchive(batch) => {
                                this.undo_sidebar_archive_batch(*batch, cx);
                            }
                            ToastActionKind::RestoreBossTasks(ids) => {
                                this.restore_boss_tasks(ids, cx)
                            }
                            ToastActionKind::Unarchive(session_ids) => {
                                this.undo_archived_sessions(session_ids, cx)
                            }
                            ToastActionKind::LocalhostUrl => this.open_detected_localhost_url(
                                event.keystroke.modifiers.shift,
                                window,
                                cx,
                            ),
                            ToastActionKind::RecoverWorkspace(session_id) => {
                                this.recover_workspace_dialog(*session_id, cx);
                            }
                            ToastActionKind::RelocateProject(project_id) => {
                                this.hide_toast();
                                this.relocate_project(*project_id, cx);
                            }
                            ToastActionKind::GitHubIssue {
                                project,
                                number,
                                url,
                            } => {
                                this.open_created_issue(*project, *number, url.as_ref(), window, cx)
                            }
                            ToastActionKind::BossSpeech => this.accept_pending_boss_speech(cx),
                            ToastActionKind::CancelQueuedLanding(id) => {
                                this.cancel_queued_landing(*id, cx)
                            }
                        }
                        cx.stop_propagation();
                    }
                }))
        });

        div()
            .id(SharedString::from(format!("toast-layer-{generation}")))
            .w_full()
            .flex()
            .justify_center()
            .child(motion::surface_enter(
                SharedString::from(format!("toast-enter-{generation}")),
                div()
                    .id(SharedString::from(format!("toast-{generation}")))
                    .occlude()
                    .focusable()
                    .key_context("Toast")
                    .on_action(cx.listener(|this, _: &crate::input::Copy, _, cx| {
                        if let Some(item) = this.toast_selection.selection.borrow().clipboard_item()
                        {
                            cx.write_to_clipboard(item);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .max_w(px(560.0))
                    .min_w_0()
                    // A command's output tail republishes on a ~125ms
                    // cadence; hold the toast at its max width while detail
                    // is showing so each refresh doesn't resize it.
                    .when(has_detail, |element| element.w_full())
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(12.0))
                    .border(hairline())
                    .border_color(theme.border_subtle)
                    .bg(theme.raised)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .text_color(theme.text)
                    .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                        this.set_toast_hovered(*hovering, cx);
                    }))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(md::render::frame_reset(self.toast_selection.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(status_icon)
                            .child(div().flex_1().min_w_0().whitespace_normal().child(message))
                            .children(action_button)
                            .child(dismiss),
                    )
                    .children(detail_block)
                    .child(self.toast_selection_input()),
            ))
    }

    /// The modal an ssh askpass request becomes. The prompt text is whatever
    /// ssh asked for — `host's password:` or `Enter passphrase for key: …` —
    /// and Enter submits the field straight back to the waiting helper.
    #[cfg(not(unix))]
    pub(super) fn render_ssh_prompt(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        None
    }

    /// The modal an ssh askpass request becomes. The prompt text is whatever
    /// ssh asked for — `host's password:` or `Enter passphrase for key: …` —
    /// and Enter submits the field straight back to the waiting helper.
    #[cfg(unix)]
    pub(super) fn render_ssh_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.pending_ssh_prompts.is_empty() {
            return None;
        }
        if self
            .pending_ssh_prompts
            .front()
            .is_some_and(|prompt| prompt.input.is_none())
        {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .masked()
                    .tab_index(0)
                    .accessibility_label(tr!("daemon.ssh_password_label"))
                    .placeholder(tr!("daemon.ssh_password_label"))
            });
            cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Submit(_)) {
                    this.answer_ssh_prompt(false, cx);
                }
            })
            .detach();
            let focus = input.read(cx).focus();
            self.pending_ssh_prompts.front_mut().unwrap().input = Some(input);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        }
        let prompt = self.pending_ssh_prompts.front().unwrap();
        let input = prompt.input.clone().unwrap();
        let theme = Theme::current(cx);
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .tab_index(0)
                .h(px(28.0))
                .px(px(12.0))
                .rounded(px(9.0))
                .border(hairline())
                .border_color(theme.border_strong)
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_default()
                .text_size(sp(13.0))
                .text_color(theme.text_secondary)
                .hover(|element| element.bg(theme.overlay))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .child(label)
        };
        let card = div()
            .id("ssh-prompt-card")
            .key_context("SshPrompt")
            .tab_group()
            .tab_stop(false)
            .w_full()
            .max_w(px(400.0))
            .overflow_hidden()
            .rounded(px(21.0))
            .bg(theme.composer)
            .shadow_xl()
            .flex()
            .flex_col()
            .on_action(
                cx.listener(|this, _: &crate::ui::menu::DismissMenu, _, cx| {
                    this.answer_ssh_prompt(true, cx);
                }),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(sp(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(icon("icons/server.svg", 15.0, theme.text))
                    .child(tr!("daemon.ssh_password_title")),
            )
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(8.0))
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(prompt.prompt.clone())),
            )
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(10.0))
                    .child(TextField::new("ssh-prompt-input", input).w_full()),
            )
            .child(
                div()
                    .p(px(12.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        button("ssh-prompt-cancel", tr!("common.cancel"))
                            .children(super::modal_shortcut::hint(
                                &crate::ui::menu::DismissMenu,
                                "SshPrompt",
                                &theme,
                                window,
                                cx,
                            ))
                            .on_activation(cx, |this, _, cx| {
                                this.answer_ssh_prompt(true, cx);
                            }),
                    )
                    .child(
                        button("ssh-prompt-submit", tr!("daemon.ssh_password_submit"))
                            .children(super::modal_shortcut::hint(
                                &crate::input::Enter,
                                "TextInput",
                                &theme,
                                window,
                                cx,
                            ))
                            .on_activation(cx, |this, _, cx| {
                                this.answer_ssh_prompt(false, cx);
                            }),
                    ),
            );
        let scrim = if theme.is_dark {
            gpui::hsla(0.0, 0.0, 0.0, 0.34)
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.16)
        };
        let layer = div()
            .id("ssh-prompt-layer")
            .absolute()
            .inset_0()
            .occlude()
            .child(motion::scrim_enter("ssh-prompt-layer-enter", scrim))
            .p(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .child(motion::modal_enter("ssh-prompt-card-enter", card));
        Some(gpui::deferred(layer).with_priority(4).into_any_element())
    }
}

#[cfg(test)]
mod approval_layout_tests {
    use super::*;

    struct ApprovalLaneHarness {
        width: f32,
        approval: bool,
        voice: bool,
        queue_height: f32,
    }

    impl Render for ApprovalLaneHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .h(px(600.0))
                .flex()
                .flex_col()
                .child(
                    div().flex_1().min_h_0().relative().child(
                        div()
                            .id("sticky-marker")
                            .debug_selector(|| "sticky-marker".into())
                            .absolute()
                            .bottom(px(8.0))
                            .h(px(24.0))
                            .w(px(100.0)),
                    ),
                )
                .when(self.approval, |root| {
                    root.child(
                        div()
                            .id("approval-card")
                            .debug_selector(|| "approval-card".into())
                            .flex_none()
                            .h(px(140.0)),
                    )
                })
                .child(
                    composer_lane(self.approval, self.voice)
                        .child(div().h(px(0.0)).relative().when(!self.voice, |row| {
                            row.child(
                                div()
                                    .id("suggestion-chip")
                                    .debug_selector(|| "suggestion-chip".into())
                                    .absolute()
                                    .bottom(px(8.0))
                                    .h(px(24.0))
                                    .w(px(100.0)),
                            )
                        }))
                        .child(div().h(px(self.queue_height)))
                        .child(
                            div()
                                .id("composer-card")
                                .debug_selector(|| "composer-card".into())
                                .relative()
                                .h(px(60.0))
                                .when(!self.voice, |card| {
                                    card.child(
                                        div()
                                            .id("plan-chip")
                                            .debug_selector(|| "plan-chip".into())
                                            .absolute()
                                            .top(px(-32.0 - self.queue_height))
                                            .h(px(24.0))
                                            .w(px(100.0)),
                                    )
                                })
                                .when(self.voice, |card| {
                                    card.child(
                                        div()
                                            .id("voice-chrome")
                                            .debug_selector(|| "voice-chrome".into())
                                            .absolute()
                                            .top(px(-voice_scratchpad::PRESS_TO_TALK_CHROME_HEIGHT))
                                            .h(px(voice_scratchpad::PRESS_TO_TALK_CHROME_HEIGHT))
                                            .left(px(10.0))
                                            .right(px(10.0)),
                                    )
                                }),
                        ),
                )
        }
    }

    #[gpui::test]
    fn approval_lane_keeps_floats_clear_across_widths_and_lifecycle(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| ApprovalLaneHarness {
            width: 800.0,
            approval: true,
            voice: false,
            queue_height: 0.0,
        });
        for width in [800.0, 280.0] {
            for queue_height in [0.0, 72.0] {
                for voice in [false, true, false] {
                    view.update(cx, |view, cx| {
                        view.width = width;
                        view.queue_height = queue_height;
                        view.voice = voice;
                        view.approval = true;
                        cx.notify();
                    });
                    cx.run_until_parked();
                    let approval = cx.debug_bounds("approval-card").unwrap();
                    let marker = cx.debug_bounds("sticky-marker").unwrap();
                    let chrome = cx
                        .debug_bounds(if voice {
                            "voice-chrome"
                        } else {
                            "suggestion-chip"
                        })
                        .unwrap();
                    assert!(marker.bottom() <= approval.top());
                    assert!(
                        approval.bottom() <= chrome.top(),
                        "width={width}, queue={queue_height}, voice={voice}"
                    );
                    assert!(chrome.bottom() <= cx.debug_bounds("composer-card").unwrap().top());
                    if !voice {
                        assert!(approval.bottom() <= cx.debug_bounds("plan-chip").unwrap().top());
                    }
                }
            }
        }
        view.update(cx, |view, cx| {
            view.approval = false;
            view.voice = false;
            view.queue_height = 0.0;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("composer-card").unwrap().top(), px(540.0));
    }
}
