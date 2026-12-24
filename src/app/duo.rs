//! Duo reuses the ordinary transcript, model picker, and provider runtime.

use super::*;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui::WindowHandle;
use serde::{Deserialize, Serialize};
use waku_client::{
    DaemonKey,
    boss::{BossOperation, BossResult},
};
use waku_protocol::duo::DuoOperation;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct DuoSettings {
    enabled: bool,
    hotkey: String,
    voice: String,
    duration_delta: f32,
}

impl Default for DuoSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: "Control+Alt+Space".into(),
            voice: "default".into(),
            duration_delta: 0.0,
        }
    }
}

fn settings_path() -> PathBuf {
    StateStore::default_path().with_file_name("duo.json")
}

#[derive(Clone)]
struct ProjectContext {
    id: Uuid,
    name: String,
    path: PathBuf,
}

mod draft;
mod playback;
use draft::{DuoDraft, Recovery};

pub(super) struct DuoUi {
    settings: DuoSettings,
    hotkey_input: Entity<TextInput>,
    voice_input: Entity<TextInput>,
    speed_input: Entity<TextInput>,
    manager: Option<GlobalHotKeyManager>,
    registered: Option<HotKey>,
    popup: Option<WindowHandle<DuoPopup>>,
    popup_opening: bool,
    popup_cancelled: bool,
    draft: Rc<RefCell<DuoDraft>>,
    error: Option<String>,
    pending: bool,
    pending_send_cancelled: bool,
    pending_errors: Vec<String>,
    settings_save_revision: Arc<std::sync::atomic::AtomicU64>,
    settings_save_lock: Arc<std::sync::Mutex<()>>,
    session: Option<Uuid>,
    speech: Option<super::duo_speech::SpeechWorker>,
    speech_generation: u64,
    speech_worker_revision: u64,
    speech_ready: bool,
    first_audio: bool,
    first_playback: bool,
    timing_cold: bool,
    playback: playback::DuoPlayback,
    text: super::duo_speech::SpeakableText,
    submitted_at: Option<Instant>,
    first_text: bool,
    flush_revision: u64,
    pending_submit_at: Option<Instant>,
    first_speakable: bool,
}

impl DuoUi {
    pub(super) fn session_id(&self) -> Option<Uuid> {
        self.session
    }
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        let settings = std::fs::read(settings_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<DuoSettings>(&bytes).ok())
            .unwrap_or_default();
        let mut input = |value: String, label: &'static str, cx: &mut App| {
            cx.new(|cx| {
                let mut input = TextInput::new(window, cx).accessibility_label(label);
                input.set_content(value, cx);
                input
            })
        };
        Self {
            hotkey_input: input(settings.hotkey.clone(), "Duo global shortcut", cx),
            voice_input: input(settings.voice.clone(), "Phonon voice", cx),
            speed_input: input(
                settings.duration_delta.to_string(),
                "Phonon duration adjustment",
                cx,
            ),
            settings,
            manager: None,
            registered: None,
            popup: None,
            popup_opening: false,
            popup_cancelled: false,
            draft: Rc::default(),
            error: None,
            pending: false,
            pending_send_cancelled: false,
            pending_errors: Vec::new(),
            settings_save_revision: Arc::default(),
            settings_save_lock: Arc::default(),
            session: None,
            speech: None,
            speech_generation: 0,
            speech_worker_revision: 0,
            speech_ready: false,
            first_audio: false,
            first_playback: false,
            timing_cold: true,
            playback: Default::default(),
            text: Default::default(),
            submitted_at: None,
            first_text: false,
            flush_revision: 0,
            pending_submit_at: None,
            first_speakable: false,
        }
    }
}

gpui::actions!(
    duo_popup,
    [Dismiss, NextProject, PreviousProject, ChooseProject]
);

struct DuoPopup {
    waku: WeakEntity<Waku>,
    input: Entity<TextInput>,
    previous: PreviousApplication,
    submitted: bool,
    projects: Vec<ProjectContext>,
    matches: Vec<usize>,
    cursor: usize,
    draft: Rc<RefCell<DuoDraft>>,
    status: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DuoPopup {
    fn refresh_mentions(&mut self, cx: &mut Context<Self>) {
        let content = self.input.read(cx).content();
        self.matches = content
            .rsplit_once('@')
            .filter(|(before, query)| {
                (before.is_empty() || before.chars().last().is_some_and(char::is_whitespace))
                    && !query.contains('\n')
            })
            .map(|(_, query)| {
                let query = query.to_lowercase();
                self.projects
                    .iter()
                    .enumerate()
                    .filter(|(_, project)| project.name.to_lowercase().contains(&query))
                    .map(|(index, _)| index)
                    .take(8)
                    .collect()
            })
            .unwrap_or_default();
        self.cursor = 0;
        cx.notify();
    }

    fn choose_project(&mut self, _: &ChooseProject, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.matches.get(self.cursor).copied() else {
            return;
        };
        self.draft
            .borrow_mut()
            .select_project(Some(self.projects[index].clone()));
        let content = self.input.read(cx).content();
        if let Some((before, _)) = content.rsplit_once('@') {
            let before = before.to_owned();
            self.input
                .update(cx, |input, cx| input.set_content(before, cx));
        }
        self.matches.clear();
        cx.notify();
    }

    fn dismiss(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.waku.update(cx, |waku, _| {
            waku.duo.popup = None;
            waku.duo.popup_cancelled = true;
            if let Some(speech) = &waku.duo.speech {
                speech.send(serde_json::json!({"type":"resume"}));
            }
        });
        window.remove_window();
        if restore {
            self.previous.restore();
        }
    }
}

impl Render for DuoPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        let project = self.draft.borrow().project.clone();
        div()
            .key_context(if self.matches.is_empty() {
                "DuoPopup"
            } else {
                "DuoPopup DuoPopupMentions"
            })
            .p(px(16.0))
            .bg(theme.raised)
            .rounded(px(16.0))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.dismiss(true, window, cx)))
            .on_action(cx.listener(Self::choose_project))
            .on_action(cx.listener(|this, _: &NextProject, _, cx| {
                if !this.matches.is_empty() {
                    this.cursor = (this.cursor + 1) % this.matches.len();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &PreviousProject, _, cx| {
                if !this.matches.is_empty() {
                    this.cursor = (this.cursor + this.matches.len() - 1) % this.matches.len();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .text_color(theme.text_secondary)
                    .text_size(sp(12.0))
                    .mb(px(8.0))
                    .child(tr!("duo.popup_hint")),
            )
            .child(self.input.clone())
            .children(project.map(|project| {
                super::settings::settings_button(
                    "duo-clear-project",
                    tr!("duo.clear_project", project = project.name),
                    true,
                    false,
                    true,
                    theme,
                    cx,
                    |this, _, cx| {
                        this.draft.borrow_mut().select_project(None);
                        cx.notify();
                    },
                )
            }))
            .children(self.matches.iter().enumerate().map(|(row, index)| {
                div()
                    .id(("duo-project", row))
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(if row == self.cursor {
                        theme.focus_highlight()
                    } else {
                        theme.raised
                    })
                    .text_color(theme.text)
                    .child(format!(
                        "{}{}",
                        if row == self.cursor { "› " } else { "  " },
                        self.projects[*index].name
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cursor = row;
                        this.choose_project(&ChooseProject, window, cx);
                    }))
            }))
            .children(
                self.status
                    .clone()
                    .map(|status| div().text_color(theme.danger).child(status)),
            )
    }
}

#[derive(Default)]
struct PreviousApplication {
    #[cfg(target_os = "macos")]
    pid: Option<i32>,
    #[cfg(target_os = "windows")]
    hwnd: isize,
}

impl PreviousApplication {
    fn display(&self, cx: &App) -> Option<Rc<dyn gpui::PlatformDisplay>> {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
            // SAFETY: this is a non-owning HWND captured from the OS; an
            // invalidated window falls back to the nearest/default display.
            let monitor = unsafe { MonitorFromWindow(self.hwnd as _, MONITOR_DEFAULTTONEAREST) };
            if let Some(display) = cx.find_display(gpui::DisplayId::new(monitor as u64)) {
                return Some(display);
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(center) = self.window_center() {
            let mut display_id = 0;
            let mut count = 0;
            // SAFETY: both output pointers name live scalar slots and the
            // API receives a capacity of exactly one display id.
            unsafe {
                objc2_core_graphics::CGGetDisplaysWithPoint(
                    objc2_foundation::NSPoint::new(
                        f32::from(center.x) as f64,
                        f32::from(center.y) as f64,
                    ),
                    1,
                    &mut display_id,
                    &mut count,
                );
            }
            if count > 0 {
                if let Some(display) = cx.find_display(gpui::DisplayId::new(display_id as u64)) {
                    return Some(display);
                }
            }
        }
        cx.primary_display()
    }

    #[cfg(target_os = "macos")]
    fn window_center(&self) -> Option<gpui::Point<Pixels>> {
        use objc2::{msg_send, runtime::AnyObject};
        use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
        use objc2_foundation::ns_string;
        let pid = self.pid?;
        let windows = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        )?;
        // SAFETY: CoreGraphics returns an immutable CFArray of dictionaries.
        // Its dictionaries, nested bounds dictionary, and numeric values are
        // toll-free bridged Foundation objects, retained by `windows` for this
        // whole loop. We read bounds/PIDs only, never window image contents.
        unsafe {
            for index in 0..windows.count() {
                let entry = windows.value_at_index(index).cast::<AnyObject>();
                let owner: *const AnyObject =
                    msg_send![entry, objectForKey: ns_string!("kCGWindowOwnerPID")];
                let layer: *const AnyObject =
                    msg_send![entry, objectForKey: ns_string!("kCGWindowLayer")];
                if owner.is_null() || layer.is_null() {
                    continue;
                }
                let owner_pid: i32 = msg_send![owner, intValue];
                let layer_value: i32 = msg_send![layer, intValue];
                if owner_pid != pid || layer_value != 0 {
                    continue;
                }
                let bounds: *const AnyObject =
                    msg_send![entry, objectForKey: ns_string!("kCGWindowBounds")];
                if bounds.is_null() {
                    continue;
                }
                let number = |key: &objc2_foundation::NSString| -> Option<f64> {
                    let value: *const AnyObject = msg_send![bounds, objectForKey: key];
                    if value.is_null() {
                        None
                    } else {
                        Some(msg_send![value, doubleValue])
                    }
                };
                let x = number(ns_string!("X"))?;
                let y = number(ns_string!("Y"))?;
                let width = number(ns_string!("Width"))?;
                let height = number(ns_string!("Height"))?;
                return Some(point(
                    px((x + width / 2.0) as f32),
                    px((y + height / 2.0) as f32),
                ));
            }
        }
        None
    }

    fn capture() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                pid: objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .map(|app| app.processIdentifier()),
            }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                hwnd: unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                    as isize,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::default()
        }
    }

    fn restore(&self) {
        #[cfg(target_os = "macos")]
        if let Some(pid) = self.pid {
            if let Some(app) =
                objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            {
                #[allow(deprecated)]
                let _ = app.activateWithOptions(
                    objc2_app_kit::NSApplicationActivationOptions::ActivateIgnoringOtherApps,
                );
            }
        }
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            // SAFETY: the OS validates this saved, non-owning HWND. It may
            // have closed since capture; failure simply leaves focus alone.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd as _);
            }
        }
    }
}

impl Waku {
    pub(super) fn init_duo(&mut self, cx: &mut Context<Self>) {
        self.duo.session = self
            .state
            .sessions
            .iter()
            .find(|session| {
                self.daemons.session_owner(session.id) == DaemonKey::Local
                    && self.state.projects.iter().any(|project| {
                        project.id == session.project_id
                            && project.kind == Some(waku_protocol::model::ProjectKind::Duo)
                    })
            })
            .map(|session| session.id);
        cx.bind_keys([
            gpui::KeyBinding::new("escape", Dismiss, Some("DuoPopup")),
            gpui::KeyBinding::new("down", NextProject, Some("DuoPopupMentions > TextInput")),
            gpui::KeyBinding::new("up", PreviousProject, Some("DuoPopupMentions > TextInput")),
            gpui::KeyBinding::new("enter", ChooseProject, Some("DuoPopupMentions > TextInput")),
        ]);
        let (tx, rx) = smol::channel::bounded(4);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = tx.try_send(event.id);
            }
        }));
        cx.spawn(async move |this, cx| {
            while let Ok(id) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if this.state.boss_experiment_enabled
                            && this.duo.settings.enabled
                            && this.duo.registered.is_some_and(|hotkey| hotkey.id() == id)
                        {
                            this.toggle_duo_popup(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        self.sync_duo_speech(cx);
        self.register_duo_shortcut(cx);
        if self.duo.settings.enabled && self.state.boss_experiment_enabled {
            self.ensure_duo_chat(None, false, cx);
        }
    }

    pub(super) fn sync_duo_enabled(&mut self, cx: &mut Context<Self>) {
        self.sync_duo_speech(cx);
        self.register_duo_shortcut(cx);
        if !self.state.boss_experiment_enabled || !self.duo.settings.enabled {
            self.duo.popup_cancelled = true;
            if let Some(popup) = self.duo.popup.take() {
                let _ = popup.update(cx, |popup, window, _| {
                    window.remove_window();
                    popup.previous.restore();
                });
            }
        }
    }

    fn sync_duo_speech(&mut self, cx: &mut Context<Self>) {
        if !self.duo.settings.enabled || !self.state.boss_experiment_enabled {
            self.duo.speech_worker_revision = self.duo.speech_worker_revision.wrapping_add(1);
            self.duo.speech_ready = false;
            self.duo.speech = None;
            return;
        }
        if self.duo.speech.is_some() {
            return;
        }
        let (events, receiver) = smol::channel::unbounded();
        self.duo.speech_worker_revision = self.duo.speech_worker_revision.wrapping_add(1);
        let worker_revision = self.duo.speech_worker_revision;
        self.duo.speech_ready = false;
        self.duo.speech = Some(super::duo_speech::SpeechWorker::start(
            events,
            self.duo.settings.voice.clone(),
        ));
        if let Some(speech) = &self.duo.speech {
            speech
                .send(serde_json::json!({"type":"stop", "generation":self.duo.speech_generation}));
        }
        if self.duo.popup.is_some() {
            if let Some(speech) = &self.duo.speech {
                speech.send(serde_json::json!({"type":"pause"}));
            }
        }
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if !this.duo.settings.enabled
                            || !this.state.boss_experiment_enabled
                            || this.duo.speech_worker_revision != worker_revision
                        {
                            return;
                        }
                        if !super::duo_speech::current_event(&event, this.duo.speech_generation) {
                            return;
                        }
                        match event.get("type").and_then(|value| value.as_str()) {
                            Some("restarting") => {
                                this.duo.speech_ready = false;
                                this.duo.timing_cold = true;
                                cx.notify();
                            }
                            Some("ready") => {
                                this.duo.speech_ready = true;
                                cx.notify();
                            }
                            Some("error") => {
                                let message = event
                                    .get("message")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or("Local speech failed");
                                this.stop_duo_speaking();
                                this.duo.speech = None;
                                this.duo.speech_ready = false;
                                this.duo.speech_worker_revision =
                                    this.duo.speech_worker_revision.wrapping_add(1);
                                this.record_duo_error(format!("Phonon: {message}"), cx);
                            }
                            Some("playbackUnderrun") => {
                                this.journal_session_error(
                                    "duo-audio",
                                    &format!(
                                        "Audio device underruns in phrase: {}",
                                        event["count"]
                                    ),
                                    this.duo.session.unwrap_or_default(),
                                );
                            }
                            Some(kind @ ("firstAudio" | "playbackSubmitted")) => {
                                if event["notice"].as_bool() == Some(true) {
                                    return;
                                }
                                let seen = if kind == "firstAudio" {
                                    &mut this.duo.first_audio
                                } else {
                                    &mut this.duo.first_playback
                                };
                                if *seen {
                                    return;
                                }
                                *seen = true;
                                if let Some(start) = this.duo.submitted_at {
                                    this.journal_session_error(
                                        "duo-latency",
                                        &format!(
                                            "{}: {} ms from submit (cold={}, workerTimestamp={})",
                                            event["type"],
                                            start.elapsed().as_millis(),
                                            this.duo.timing_cold,
                                            event["at"]
                                        ),
                                        this.duo.session.unwrap_or_default(),
                                    );
                                }
                            }
                            _ => {}
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn record_duo_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.report_duo_error(message, playback::ErrorScope::Response, cx);
    }

    fn record_duo_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.report_duo_error(message, playback::ErrorScope::Notice, cx);
    }

    fn report_duo_error(
        &mut self,
        message: String,
        scope: playback::ErrorScope,
        cx: &mut Context<Self>,
    ) {
        self.duo.error = Some(message.clone());
        if matches!(scope, playback::ErrorScope::Response)
            && let Some(active) = self
                .duo
                .session
                .and_then(|id| self.state.session_mut(id))
                .and_then(|session| session.active_turn_id())
        {
            self.bind_duo_playback_turn(active, None);
            self.duo.playback.begin(active, Some(active));
        }
        let audio = self.duo.playback.error(scope);
        if audio.discard {
            self.discard_duo_speech();
        }
        self.persist_duo_error(message.clone(), cx);
        // A failed response gets fresh error audio; a settings/shortcut
        // notice joins the queue without altering response text or playback.
        // Neither participates in the reply's first-audio latency metrics.
        if self.duo.settings.enabled
            && self.state.boss_experiment_enabled
            && audio.speak
            && let Some(speech) = &self.duo.speech
        {
            let mut text = super::duo_speech::SpeakableText::default();
            for part in text.push(&message, true) {
                if !speech.send(serde_json::json!({"type":"speak", "generation":self.duo.speech_generation,
                    "text":part, "voice":self.duo.settings.voice, "durationDelta":self.duo.settings.duration_delta,
                    "notice":true})) {
                    break;
                }
            }
        }
    }

    fn persist_duo_error(&mut self, message: String, cx: &mut Context<Self>) {
        let session = self
            .duo
            .session
            .and_then(|id| self.state.session_mut(id))
            .filter(|session| session.detail_loaded);
        if let Some(session) = session {
            let id = session.id;
            session.push_message(MessageRole::System, message);
            self.state.mark_session_dirty(id);
            self.save();
            self.remeasure_transcript_tail();
        } else {
            self.duo.pending_errors.push(message);
        }
        cx.notify();
    }

    pub(super) fn cancel_duo_opening(&mut self) {
        if self.duo.pending {
            self.duo.pending_send_cancelled = true;
        }
    }

    pub(super) fn stop_duo_speaking(&mut self) {
        self.mute_duo_speech(true);
    }

    pub(super) fn interrupt_duo_speaking(&mut self) {
        self.mute_duo_speech(false);
    }

    fn mute_duo_speech(&mut self, include_pending: bool) {
        let active = self
            .duo
            .session
            .and_then(|id| self.state.session_mut(id))
            .and_then(|session| session.active_turn_id());
        if include_pending {
            self.duo.playback.stop(active);
        } else {
            self.duo.playback.interrupt(active);
        }
        self.discard_duo_speech();
    }

    fn discard_duo_speech(&mut self) {
        self.duo.speech_generation = self.duo.speech_generation.wrapping_add(1);
        self.duo.text.clear();
        self.duo.flush_revision = self.duo.flush_revision.wrapping_add(1);
        if let Some(speech) = &self.duo.speech {
            speech
                .send(serde_json::json!({"type":"stop", "generation":self.duo.speech_generation}));
        }
    }

    fn bind_duo_playback_turn(&mut self, turn_id: Uuid, message_id: Option<Uuid>) {
        // Accepted text or startup failure can precede the submission echo.
        // Resolve the pending message from its local turn before either can
        // start speech, retaining an explicit Stop speaking from opening.
        let pending_message = self.duo.playback.pending_message();
        let message_id = message_id.or_else(|| {
            let pending_message = pending_message?;
            self.state
                .session_mut(self.duo.session?)?
                .messages
                .iter()
                .rev()
                .find(|message| message.id == pending_message && message.turn_id == Some(turn_id))
                .map(|message| message.id)
        });
        if let Some(message) = message_id {
            self.duo.playback.bind_turn(message, turn_id);
        }
    }

    pub(super) fn begin_duo_turn(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        message_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.duo.session != Some(session_id) {
            return;
        }
        if let Some(message_id) = message_id {
            self.duo.draft.borrow_mut().delivered(message_id);
        }
        // Mirrored submissions are idempotent; stale echoes cannot reopen
        // a settled turn or reset a user's Stop speaking choice.
        let active = self
            .state
            .session_mut(session_id)
            .and_then(|session| session.active_turn_id());
        if active == Some(turn_id) {
            self.bind_duo_playback_turn(turn_id, message_id);
        }
        if !self.duo.playback.begin(turn_id, active) {
            return;
        }
        self.sync_duo_speech(cx);
        self.duo.timing_cold = !self.duo.speech_ready;
        self.duo.first_audio = false;
        self.duo.first_playback = false;
        self.discard_duo_speech();
        self.duo.submitted_at = Some(
            self.duo
                .pending_submit_at
                .take()
                .unwrap_or_else(Instant::now),
        );
        self.duo.first_text = false;
        self.duo.first_speakable = false;
    }

    pub(super) fn observe_duo_text(
        &mut self,
        session_id: Uuid,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if self.duo.session != Some(session_id)
            || !self.duo.settings.enabled
            || !self.state.boss_experiment_enabled
        {
            return;
        }
        // Called only after the transcript's accepts_turn_output gate.
        if let Some(turn_id) = self
            .state
            .session_mut(session_id)
            .and_then(|session| session.active_turn_id())
        {
            self.begin_duo_turn(session_id, turn_id, None, cx);
        }
        if !self.duo.playback.responding() {
            return;
        }
        if !self.duo.first_text {
            self.duo.first_text = true;
            if let Some(start) = self.duo.submitted_at {
                self.journal_session_error(
                    "duo-latency",
                    &format!("first LLM text: {} ms", start.elapsed().as_millis()),
                    session_id,
                );
            }
        }
        let active = self
            .state
            .session_mut(session_id)
            .and_then(|session| session.active_turn_id());
        if self.duo.playback.accepts_text(active) {
            self.speak_duo_text(text, false, cx);
            self.duo.flush_revision = self.duo.flush_revision.wrapping_add(1);
            let revision = self.duo.flush_revision;
            let generation = self.duo.speech_generation;
            if self.duo.text.ends_sentence() {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if !this.duo.playback.is_muted()
                            && this.duo.speech_generation == generation
                            && this.duo.flush_revision == revision
                        {
                            this.speak_duo_text("", true, cx);
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub(super) fn observe_duo_event(
        &mut self,
        session_id: Uuid,
        event: &DriverEvent,
        cx: &mut Context<Self>,
    ) {
        if self.duo.session != Some(session_id) || !self.duo.settings.enabled {
            return;
        }
        match event {
            DriverEvent::TurnFinished { .. } => {
                if self.submission_preparations.contains(&session_id) {
                    return;
                }
                let active = self
                    .state
                    .session_mut(session_id)
                    .and_then(|session| session.active_turn_id());
                if self.duo.playback.finish(active) {
                    self.speak_duo_text("", true, cx);
                }
            }
            DriverEvent::Error(error) => {
                if !self.submission_preparations.contains(&session_id)
                    && self
                        .state
                        .session_mut(session_id)
                        .is_some_and(|session| session.active_turn_id().is_some())
                {
                    self.record_duo_error(compact_driver_error(error), cx);
                }
            }
            DriverEvent::ProcessExited | DriverEvent::RuntimeLost
                if !self.submission_preparations.contains(&session_id) =>
            {
                let active = self
                    .state
                    .session_mut(session_id)
                    .and_then(|session| session.active_turn_id());
                if let Some(active) = active {
                    self.bind_duo_playback_turn(active, None);
                    self.duo.playback.begin(active, Some(active));
                    let unsent = self
                        .state
                        .session_mut(session_id)
                        .and_then(|session| composer::undelivered_turn_resend(session))
                        .filter(|(_, id, _)| self.duo.draft.borrow().is_pending(*id));
                    if let Some((_, id, mut submission)) = unsent {
                        submission.queued_id = Some(id);
                        self.restore_duo_submission(&submission, cx);
                    }
                    if self.duo.playback.responding() {
                        self.record_duo_error(
                            "Duo's provider stopped before completing the response".into(),
                            cx,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn speak_duo_text(&mut self, text: &str, finished: bool, cx: &mut Context<Self>) {
        for part in self.duo.text.push(text, finished) {
            if part.trim().is_empty() {
                continue;
            }
            if !self.duo.first_speakable {
                self.duo.first_speakable = true;
                if let Some(start) = self.duo.submitted_at {
                    self.journal_session_error(
                        "duo-latency",
                        &format!("first speakable text: {} ms", start.elapsed().as_millis()),
                        self.duo.session.unwrap_or_default(),
                    );
                }
            }
            if let Some(speech) = &self.duo.speech {
                if !speech.send(serde_json::json!({"type":"speak", "generation":self.duo.speech_generation,
                    "text":part, "voice":self.duo.settings.voice, "durationDelta":self.duo.settings.duration_delta})) {
                    self.stop_duo_speaking();
                    self.record_duo_error("The local speech queue is unavailable; remaining audio was discarded".into(), cx);
                    break;
                }
            }
        }
    }

    pub(super) fn render_duo_transport(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let responding = self.duo.pending
            || self
                .duo
                .session
                .and_then(|id| self.state.sessions.iter().find(|session| session.id == id))
                .is_some_and(|session| {
                    session.status.is_busy() || self.submission_preparations.contains(&session.id)
                });
        div()
            .flex()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(6.0))
            .child(super::settings::settings_button(
                "duo-stop-speaking",
                tr!("duo.stop_speaking"),
                self.duo.settings.enabled && self.duo.speech.is_some(),
                false,
                true,
                theme,
                cx,
                |this, _, cx| {
                    this.stop_duo_speaking();
                    cx.notify();
                },
            ))
            .child(super::settings::settings_button(
                "duo-stop-response",
                tr!("duo.stop_response"),
                responding,
                false,
                true,
                theme,
                cx,
                |this, _, cx| {
                    this.cancel_duo_opening();
                    this.stop_duo_speaking();
                    if let Some(id) = this.duo.session {
                        this.cancel_session_turn(id, cx);
                    }
                    cx.notify();
                },
            ))
    }

    fn register_duo_shortcut(&mut self, cx: &mut Context<Self>) {
        if let (Some(manager), Some(hotkey)) = (&self.duo.manager, self.duo.registered.take()) {
            if let Err(error) = manager.unregister(hotkey) {
                self.record_duo_notice(format!("Could not release Duo shortcut: {error}"), cx);
                self.duo.manager = None;
                return;
            }
        }
        if !self.duo.settings.enabled || !self.state.boss_experiment_enabled {
            return;
        }
        let result = (|| -> anyhow::Result<HotKey> {
            let hotkey: HotKey = self.duo.settings.hotkey.parse()?;
            if self.duo.manager.is_none() {
                self.duo.manager = Some(GlobalHotKeyManager::new()?);
            }
            if let Some(manager) = &self.duo.manager {
                manager.register(hotkey)?;
            }
            Ok(hotkey)
        })();
        match result {
            Ok(hotkey) => {
                self.duo.registered = Some(hotkey);
                self.duo.error = None;
            }
            Err(error) => self.record_duo_notice(format!("Duo shortcut unavailable: {error}"), cx),
        }
    }

    pub(super) fn render_duo_settings(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.duo.settings.enabled;
        let field = |label: String, input: Entity<TextInput>| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(90.0))
                        .text_color(theme.text_secondary)
                        .text_size(sp(12.0))
                        .child(label),
                )
                .child(div().w(px(200.0)).child(input))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(sp(11.0))
                    .text_color(theme.text_secondary)
                    .child(if !enabled {
                        tr!("duo.speech_disabled")
                    } else if self.duo.speech_ready {
                        tr!("duo.speech_ready")
                    } else {
                        tr!("duo.speech_loading")
                    }),
            )
            .child(field(tr!("duo.shortcut"), self.duo.hotkey_input.clone()))
            .child(field(tr!("duo.voice"), self.duo.voice_input.clone()))
            .child(field(tr!("duo.speed"), self.duo.speed_input.clone()))
            .child(
                div()
                    .text_size(sp(11.0))
                    .text_color(theme.text_secondary)
                    .child(tr!("duo.speed_hint")),
            )
            .children(
                self.duo
                    .error
                    .clone()
                    .map(|error| div().text_color(theme.danger).child(error)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(super::settings::settings_button(
                        "duo-enable",
                        if enabled {
                            tr!("duo.disable")
                        } else {
                            tr!("duo.enable")
                        },
                        true,
                        false,
                        false,
                        theme,
                        cx,
                        move |this, _, cx| {
                            if enabled {
                                this.disable_duo(cx);
                            } else {
                                this.save_duo_settings(true, cx);
                            }
                        },
                    ))
                    .child(super::settings::settings_button(
                        "duo-save",
                        tr!("duo.apply"),
                        true,
                        false,
                        false,
                        theme,
                        cx,
                        move |this, _, cx| this.save_duo_settings(enabled, cx),
                    ))
                    .child(super::settings::settings_button(
                        "duo-chat",
                        tr!("duo.open_chat"),
                        true,
                        false,
                        false,
                        theme,
                        cx,
                        |this, _, cx| this.open_duo_chat(cx),
                    )),
            )
            .into_any_element()
    }

    fn disable_duo(&mut self, cx: &mut Context<Self>) {
        // Disable never reads uncommitted input fields: even an invalid edit
        // must leave a working way to release the shortcut and audio device.
        self.duo.settings.enabled = false;
        self.cancel_duo_opening();
        self.stop_duo_speaking();
        self.sync_duo_enabled(cx);
        self.persist_duo_settings(cx);
    }

    fn save_duo_settings(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let hotkey = self.duo.hotkey_input.read(cx).content().to_owned();
        let voice = self.duo.voice_input.read(cx).content().to_owned();
        let speed = self.duo.speed_input.read(cx).content().parse::<f32>();
        let Ok(duration_delta) = speed else {
            self.record_duo_notice("Speed must be a number between −0.5 and 0.5".into(), cx);
            return;
        };
        if !duration_delta.is_finite()
            || !(-0.5..=0.5).contains(&duration_delta)
            || hotkey.parse::<HotKey>().is_err()
        {
            self.record_duo_notice(
                "Use a valid shortcut and a speed between −0.5 and 0.5".into(),
                cx,
            );
            return;
        }
        if voice != self.duo.settings.voice {
            self.stop_duo_speaking();
            self.duo.speech = None;
        }
        self.duo.settings = DuoSettings {
            enabled,
            hotkey,
            voice,
            duration_delta,
        };
        self.sync_duo_enabled(cx);
        self.persist_duo_settings(cx);
    }

    fn persist_duo_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.duo.settings.clone();
        let save_revision = self.duo.settings_save_revision.clone();
        let revision = save_revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        let save_lock = self.duo.settings_save_lock.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let _save = save_lock
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Duo settings writer is unavailable"))?;
                    if save_revision.load(std::sync::atomic::Ordering::Relaxed) != revision {
                        return anyhow::Ok(());
                    }
                    let path = settings_path();
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let bytes = serde_json::to_vec_pretty(&settings)?;
                    let staging = path.with_extension("json.partial");
                    std::fs::write(&staging, bytes)?;
                    std::fs::rename(staging, path)?;
                    anyhow::Ok(())
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.record_duo_notice(format!("Could not save Duo settings: {error}"), cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle_duo_popup(&mut self, cx: &mut Context<Self>) {
        if self.duo.popup_opening {
            return;
        }
        if let Some(popup) = self.duo.popup.take() {
            let _ = popup.update(cx, |popup, window, cx| {
                window.remove_window();
                popup.previous.restore();
                cx.notify();
            });
            if let Some(speech) = &self.duo.speech {
                speech.send(serde_json::json!({"type":"resume"}));
            }
            return;
        }
        let previous = PreviousApplication::capture();
        let Some(display) = previous.display(cx) else {
            return;
        };
        if let Some(speech) = &self.duo.speech {
            speech.send(serde_json::json!({"type":"pause"}));
        }
        let display_bounds = display.bounds();
        let bounds = gpui::Bounds::new(
            gpui::point(
                display_bounds.origin.x + (display_bounds.size.width - px(620.0)) / 2.0,
                display_bounds.origin.y + display_bounds.size.height / 3.0,
            ),
            gpui::size(px(620.0), px(360.0)),
        );
        let waku = cx.weak_entity();
        let draft = self.duo.draft.clone();

        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| {
                !project.is_projectless()
                    && !self.boss_ui.projects.contains_key(&project.id)
                    && self.daemons.project_owner(project.id) == DaemonKey::Local
            })
            .map(|project| ProjectContext {
                id: project.id,
                name: project.name.clone(),
                path: project.path.clone(),
            })
            .collect();
        self.duo.popup_opening = true;
        self.duo.popup_cancelled = false;
        let opening = cx.open_window(
            gpui::WindowOptions {
                kind: gpui::WindowKind::PopUp,
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                display_id: Some(display.id()),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let input = cx.new(|cx| {
                        let mut input = TextInput::new(window, cx)
                            .multi_line()
                            .submit_on_enter()
                            .auto_height()
                            .max_lines(3)
                            .accessibility_label(tr!("duo.message"))
                            .placeholder(tr!("duo.placeholder"));
                        input.set_content(draft.borrow().text.clone(), cx);
                        input
                    });
                    window.focus(&input.read(cx).focus(), cx);
                    let subscriptions = vec![
                        cx.subscribe_in(
                            &input,
                            window,
                            move |this: &mut DuoPopup, _, event, window, cx| match event {
                                InputEvent::Edited => {
                                    this.draft
                                        .borrow_mut()
                                        .edit(this.input.read(cx).content().to_owned());
                                    this.refresh_mentions(cx);
                                }
                                InputEvent::Submit(prompt)
                                    if !this.submitted && !prompt.trim().is_empty() =>
                                {
                                    let context = this.draft.borrow().project.clone();
                                    let prompt = prompt.clone();
                                    let accepted = this
                                        .waku
                                        .update(cx, |waku, cx| {
                                            if waku.duo.pending {
                                                return false;
                                            }
                                            waku.send_duo_popup(prompt, context, cx)
                                        })
                                        .unwrap_or(false);
                                    if !accepted {
                                        this.status = Some(
                                            this.waku
                                                .upgrade()
                                                .and_then(|waku| waku.read(cx).duo.error.clone())
                                                .unwrap_or_else(|| tr!("duo.opening")),
                                        );
                                        cx.notify();
                                        return;
                                    }
                                    this.submitted = true;
                                    this.dismiss(true, window, cx);
                                }
                                _ => {}
                            },
                        ),
                        cx.observe_window_activation(window, |this, window, cx| {
                            if !window.is_window_active() {
                                this.dismiss(false, window, cx);
                            }
                        }),
                    ];
                    let mut popup = DuoPopup {
                        waku,
                        input,
                        previous,
                        submitted: false,
                        projects,
                        matches: Vec::new(),
                        cursor: 0,
                        draft,
                        status: None,
                        _subscriptions: subscriptions,
                    };
                    popup.refresh_mentions(cx);
                    popup
                })
            },
        );
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |this, cx| {
                this.duo.popup_opening = false;
                let wanted = !this.duo.popup_cancelled
                    && this.duo.settings.enabled
                    && this.state.boss_experiment_enabled;
                match result {
                    Ok(popup) if wanted => this.duo.popup = Some(popup),
                    Ok(popup) => {
                        let _ = popup.update(cx, |popup, window, _| {
                            window.remove_window();
                            popup.previous.restore();
                        });
                    }
                    Err(error) if wanted => {
                        if let Some(speech) = &this.duo.speech {
                            speech.send(serde_json::json!({"type":"resume"}));
                        }
                        this.record_duo_notice(format!("Could not open Duo input: {error}"), cx);
                    }
                    Err(_) => {}
                }
                if !wanted {
                    if let Some(speech) = &this.duo.speech {
                        speech.send(serde_json::json!({"type":"resume"}));
                    }
                }
            });
        })
        .detach();
    }

    fn send_duo_popup(
        &mut self,
        prompt: String,
        project: Option<ProjectContext>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.daemons.supervisor(DaemonKey::Local).is_none() {
            self.record_duo_notice(
                "The local daemon is unavailable; your draft was retained".into(),
                cx,
            );
            return false;
        }
        self.duo.pending_submit_at = Some(Instant::now());
        self.stop_duo_speaking();
        let message_id = Uuid::new_v4();
        self.duo.playback.submitted(message_id);
        self.duo
            .draft
            .borrow_mut()
            .submit(message_id, prompt.clone(), project.clone());
        let mut submission = ComposerSubmission::plain(prompt.clone());
        submission.queued_id = Some(message_id);
        submission.human_content = Some(prompt.clone());
        if let Some(project) = project {
            submission.display_content = Some(format!("@{} {prompt}", project.name));
            submission.prompt = format!(
                "Project context for this message only: {} (id {}, path {}). Subsequent messages have no selected project.\n\n{prompt}",
                project.name,
                project.id,
                project.path.display()
            );
        }
        self.ensure_duo_chat(Some(submission), false, cx);
        true
    }

    /// Only popup-owned submissions restore here. A response arriving after
    /// the user edits a newer draft must never replace that work.
    pub(super) fn restore_duo_submission(
        &mut self,
        submission: &ComposerSubmission,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(message) = submission.queued_id {
            if self.duo.playback.pending_message() == Some(message)
                && let Some(active) = self
                    .duo
                    .session
                    .and_then(|id| self.state.session_mut(id))
                    .and_then(|session| session.active_turn_id())
            {
                self.bind_duo_playback_turn(active, None);
            }
            self.duo.playback.abandoned(message);
        }
        let recovery = submission
            .queued_id
            .and_then(|id| self.duo.draft.borrow_mut().recover(id));
        match recovery {
            None if self.state.selected_session == self.duo.session => return false,
            None => {
                self.persist_duo_error(format!("Unsent Duo message:\n\n{}", submission.prompt), cx);
            }
            Some(Recovery::Restored) => {
                let text = self.duo.draft.borrow().text.clone();
                if let Some(popup) = self.duo.popup {
                    let _ = popup.update(cx, |popup, _, cx| {
                        popup
                            .input
                            .update(cx, |input, cx| input.set_content(text, cx));
                        popup.refresh_mentions(cx);
                        cx.notify();
                    });
                }
            }
            Some(Recovery::RetainInChat) => {
                self.persist_duo_error(
                    format!(
                        "Unsent Duo message (your newer draft was retained):\n\n{}",
                        submission.prompt
                    ),
                    cx,
                );
            }
        }
        true
    }

    pub(super) fn open_duo_chat(&mut self, cx: &mut Context<Self>) {
        self.ensure_duo_chat(None, true, cx);
    }

    fn ensure_duo_chat(
        &mut self,
        prompt: Option<ComposerSubmission>,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        if self.duo.pending {
            self.show_toast("Duo is still opening; please retry");
            return;
        }
        let Some(daemon) = self.daemons.supervisor(DaemonKey::Local) else {
            self.record_duo_error("The local daemon is unavailable".to_owned(), cx);
            return;
        };
        let provider = self.state.last_provider;
        let model = self.state.last_model.clone();
        let client = daemon.client();
        self.duo.pending = true;
        self.duo.pending_send_cancelled = false;
        let request = cx.background_executor().spawn(async move {
            client.request(
                Uuid::nil(),
                Uuid::nil(),
                waku_client::Command::Boss {
                    operation: BossOperation::Duo {
                        action: DuoOperation::Open {
                            provider,
                            model,
                            mode: Default::default(),
                        },
                    },
                },
            )
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.duo.pending = false;
                match result {
                    Ok(waku_client::ResponsePayload::Boss {
                        result: BossResult::Session { session, project },
                    }) => {
                        this.daemons.claim_project(project.id, DaemonKey::Local);
                        if let Some(existing) = this
                            .state
                            .projects
                            .iter_mut()
                            .find(|entry| entry.id == project.id)
                        {
                            *existing = *project;
                        } else {
                            this.state.projects.push(*project);
                        }
                        let id = session.id;
                        this.duo.session = Some(id);
                        if let Some(existing) =
                            this.state.sessions.iter_mut().find(|entry| entry.id == id)
                        {
                            if !existing.detail_loaded {
                                *existing = *session;
                            } else {
                                existing.archived_at = None;
                                existing.project_id = session.project_id;
                            }
                        } else {
                            this.state.sessions.push(*session);
                        }
                        for error in std::mem::take(&mut this.duo.pending_errors) {
                            this.persist_duo_error(error, cx);
                        }
                        if activate {
                            this.select_session(id, cx);
                        }
                        if prompt.is_none() && !this.runtimes.contains_key(&id) {
                            this.start_runtime_attachment(id, cx);
                        }
                        if let Some(prompt) = prompt {
                            if this.duo.pending_send_cancelled {
                                this.duo.pending_submit_at = None;
                                this.restore_duo_submission(&prompt, cx);
                                cx.notify();
                                return;
                            }
                            if this
                                .state
                                .sessions
                                .iter()
                                .any(|session| session.id == id && session.status.is_busy())
                            {
                                this.cancel_session_turn(id, cx);
                            }
                            this.submit_composer_submission_to(id, prompt, cx);
                        }
                    }
                    result => {
                        this.duo.pending_submit_at = None;
                        if let Some(prompt) = prompt.as_ref() {
                            this.restore_duo_submission(prompt, cx);
                        }
                        let error = match result {
                            Err(error) => format!("Could not open Duo: {error}"),
                            _ => "Could not open Duo: unexpected daemon reply".into(),
                        };
                        this.record_duo_error(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

pub(super) fn unspoken_text<'a>(
    session: &AgentSession,
    item: &'a waku_protocol::model::TextItem,
) -> &'a str {
    let turn = session.active_turn_id();
    let previous = session
        .messages
        .iter()
        .rev()
        .take_while(|message| message.turn_id.is_none() || message.turn_id == turn)
        .find(|message| {
            message.turn_id == turn
                && message.role == MessageRole::Assistant
                && !message.hidden
                && message.notice.is_none()
                && message.provider_item_id.as_deref() == Some(item.id.as_str())
        });
    match previous {
        Some(message) => item.text.strip_prefix(&message.content).unwrap_or_default(),
        None => &item.text,
    }
}

#[test]
fn duo_final_item_speaks_only_text_missing_from_the_stream() {
    use waku_protocol::model::TextItem;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn_with_presentation("prompt", None, Vec::new(), Vec::new());
    let mut item = TextItem {
        id: "reply".into(),
        text: "First.".into(),
        complete: false,
    };
    waku_protocol::streaming::apply_assistant_text(
        &mut session,
        &DriverEvent::TextItem(item.clone()),
        false,
    );
    item.complete = true;
    assert_eq!(unspoken_text(&session, &item), "");
    item.text.push_str(" Second.");
    assert_eq!(unspoken_text(&session, &item), " Second.");
    item.id = "other".into();
    assert_eq!(unspoken_text(&session, &item), "First. Second.");
}
