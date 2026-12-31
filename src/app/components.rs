use super::*;
use crate::ui::ActivationExt;
use crate::ui::style::{DesktopStyle, TextRole};

use chrono::{Datelike, Days};
use std::path::Path;
use waku_client::git::CommitEntry;

const USER_MESSAGE_PADDING_Y: f32 = 7.5;
const USER_MESSAGE_MAX_HEIGHT: f32 = 400.0;
const USER_MESSAGE_VIEWPORT_MAX_HEIGHT: f32 = USER_MESSAGE_MAX_HEIGHT - 2. * USER_MESSAGE_PADDING_Y;
/// Room the "Show more" row takes inside a capped bubble; the clipped viewport
/// yields it so the whole bubble stays within the cap.
const USER_MESSAGE_EXPANDER_HEIGHT: f32 = 24.0;

pub(super) fn pulse_dot(size: f32, color: Hsla) -> AnyElement {
    motion::pulse(Duration::from_millis(1600), move |phase| {
        div()
            .w(px(size))
            .h(px(size))
            .flex_none()
            .rounded_full()
            .bg(color)
            .opacity(pulsating_between(0.3, 1.0)(phase))
            .into_any_element()
    })
    // Mounted for whole activities; its pane must not tick at full rate.
    .every(2)
    .into_any_element()
}

pub(super) fn format_message_time(created_at: u64) -> String {
    format_message_time_at(created_at, Local::now())
}

/// Rough output-rate estimate for a settled response: ~4 chars per token
/// over the seconds between the message's first delta and `completed_at`.
fn response_tokens_per_second(message: &Message, completed_at: u64) -> Option<u64> {
    if message.role != MessageRole::Assistant || message.content.is_empty() {
        return None;
    }
    let estimated_tokens = message.content.chars().count().div_ceil(4) as u64;
    let elapsed_seconds = completed_at.saturating_sub(message.created_at).max(1);
    Some(estimated_tokens / elapsed_seconds)
}

fn format_message_time_at(created_at: u64, now: DateTime<Local>) -> String {
    let Ok(seconds) = i64::try_from(created_at) else {
        return String::new();
    };
    DateTime::<Utc>::from_timestamp(seconds, 0)
        .map(|timestamp| {
            let timestamp = timestamp.with_timezone(&Local);
            let message_date = timestamp.date_naive();
            let today = now.date_naive();
            if crate::i18n::uses_east_asian_date_format() {
                let time = timestamp.format("%H:%M").to_string();
                if message_date >= today {
                    return time;
                }
                if today.pred_opt() == Some(message_date) {
                    return tr!("time.yesterday_at", time = time);
                }
                let week_start = today
                    .checked_sub_days(Days::new(today.weekday().num_days_from_monday().into()))
                    .unwrap_or(today);
                if message_date >= week_start {
                    let weekday = match timestamp.weekday() {
                        chrono::Weekday::Mon => tr!("time.monday"),
                        chrono::Weekday::Tue => tr!("time.tuesday"),
                        chrono::Weekday::Wed => tr!("time.wednesday"),
                        chrono::Weekday::Thu => tr!("time.thursday"),
                        chrono::Weekday::Fri => tr!("time.friday"),
                        chrono::Weekday::Sat => tr!("time.saturday"),
                        chrono::Weekday::Sun => tr!("time.sunday"),
                    };
                    return tr!("time.weekday_at", weekday = weekday, time = time);
                }
                if message_date.year() == today.year() {
                    return tr!(
                        "time.date_at",
                        month = timestamp.month(),
                        day = timestamp.day(),
                        time = time
                    );
                }
                return tr!(
                    "time.full_date_at",
                    year = timestamp.year(),
                    month = timestamp.month(),
                    day = timestamp.day(),
                    time = time
                );
            }
            let time = timestamp
                .format("%I:%M %p")
                .to_string()
                .trim_start_matches('0')
                .to_owned();

            if message_date >= today {
                return time;
            }

            if today.pred_opt() == Some(message_date) {
                return tr!("time.yesterday_at", time = time);
            }

            let week_start = today
                .checked_sub_days(Days::new(today.weekday().num_days_from_monday().into()))
                .unwrap_or(today);
            if message_date >= week_start {
                return format!("{} {time}", timestamp.format("%A"));
            }

            let day = timestamp.day();
            let ordinal_suffix = match day % 100 {
                11..=13 => "th",
                _ => match day % 10 {
                    1 => "st",
                    2 => "nd",
                    3 => "rd",
                    _ => "th",
                },
            };
            let date = if message_date.year() == today.year() {
                format!("{} {day}{ordinal_suffix}", timestamp.format("%b"))
            } else {
                format!(
                    "{} {day}{ordinal_suffix} {}",
                    timestamp.format("%b"),
                    timestamp.year()
                )
            };
            format!("{date}, {time}")
        })
        .unwrap_or_default()
}

impl Waku {
    pub(super) fn control_was_copied(&self, control_id: &str) -> bool {
        self.copied_control_feedback.contains_key(control_id)
    }

    pub(super) fn show_control_copied(
        &mut self,
        control_id: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let control_id = control_id.into();
        self.copied_control_generation = self.copied_control_generation.wrapping_add(1);
        let generation = self.copied_control_generation;
        self.copied_control_feedback
            .insert(control_id.clone(), generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_control_feedback.get(&control_id) == Some(&generation) {
                    this.copied_control_feedback.remove(&control_id);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Expansion is one-way within a session visit: there is no "Show less",
    /// and `reset_visible_state` re-caps every prompt on the next activation.
    pub(super) fn expand_user_message(&mut self, message_id: Uuid, cx: &mut Context<Self>) {
        self.expanded_user_messages.insert(message_id);
        cx.notify();
    }

    pub(super) fn pasted_text_attachment_view(
        &self,
        message_id: Uuid,
        index: usize,
    ) -> PastedTextAttachmentView {
        self.expanded_pasted_text
            .borrow()
            .get(&(message_id, index))
            .map(|content| PastedTextAttachmentView {
                expanded: true,
                content: content.clone(),
            })
            .unwrap_or_default()
    }

    fn show_message_copied(&mut self, message_id: Uuid, cx: &mut Context<Self>) {
        self.copied_message_generation = self.copied_message_generation.wrapping_add(1);
        let generation = self.copied_message_generation;
        self.copied_message_feedback.insert(message_id, generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_message_feedback.get(&message_id) == Some(&generation) {
                    this.copied_message_feedback.remove(&message_id);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// The response footer's voice-briefing affordance. `Generate` is the
/// on-demand headphones button that sits beside copy; `Generated` marks a
/// cached briefing available for replay; `Generating` is the
/// spinner + label at the front of the footer that cancels on click.
/// Both follow the footer's normal visibility rule.
#[derive(Clone, Copy)]
pub(super) enum VoiceBriefingFooter {
    Generate,
    Generated,
    Generating,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_message_footer(
    theme: &Theme,
    message: &Message,
    footer_time: u64,
    copy_content: SharedString,
    copied: bool,
    show_token_speed: bool,
    group_name: SharedString,
    force_visible: bool,
    align_right: bool,
    assistant_message_action: Option<AssistantMessageAction>,
    user_message_action: Option<UserMessageAction>,
    voice_briefing: Option<VoiceBriefingFooter>,
    reply_button: Option<AnyElement>,
    waku: gpui::WeakEntity<Waku>,
) -> AnyElement {
    let theme = *theme;
    let message_id = message.id;
    let copy_waku = waku.clone();
    let footer_color = theme.text_ghost;
    let timestamp = div()
        .h(px(27.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .ui_text(TextRole::Compact)
        .text_color(footer_color)
        .child(format_message_time(footer_time))
        .when_some(
            show_token_speed
                .then(|| response_tokens_per_second(message, footer_time))
                .flatten(),
            |element, tps| element.child(" · ").child(format!("{tps} tok/s")),
        );
    let copy_atoms = message.atoms.clone();
    let copy_button = div()
        .id(SharedString::from(format!("copy-message-{message_id}")))
        .w(px(27.0))
        .h(px(27.0))
        .rounded(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_default()
        .hover(|element| element.bg(theme.overlay_strong))
        .child(icon(
            if copied {
                "icons/check.svg"
            } else {
                "icons/copy.svg"
            },
            14.0,
            footer_color,
        ))
        .tooltip(Tooltip::text(if copied {
            tr!("common.copied")
        } else {
            tr!("common.copy_message")
        }))
        .on_click(move |_, _, cx| {
            let item = if copy_atoms.is_empty() {
                ClipboardItem::new_string(copy_content.to_string())
            } else {
                composer::message_clipboard_item(&copy_content, &copy_atoms)
            };
            cx.write_to_clipboard(item);
            let _ = copy_waku.update(cx, |this, cx| {
                this.show_message_copied(message_id, cx);
            });
        });
    let (persistent_reply, reply_button) = if align_right { (None, reply_button) } else { (reply_button, None) };
    let mut strip = div()
        .h(px(27.0))
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(1.0))
        .when(!force_visible, |element| {
            element
                .invisible()
                .group_hover(group_name, |element| element.visible())
        })
        .when(align_right, |element| element.justify_end());

    if let Some(VoiceBriefingFooter::Generating) = voice_briefing {
        let cancel_waku = waku.clone();
        strip = strip.child(
            div()
                .id(SharedString::from(format!(
                    "voice-briefing-pending-{message_id}"
                )))
                .h(px(27.0))
                .px(px(6.0))
                .rounded(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_default()
                .hover(|element| element.bg(theme.overlay_strong))
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    14.0,
                    footer_color,
                )))
                .child(
                    div()
                        .text_size(sp(12.5))
                        .text_color(footer_color)
                        .child(tr!("session.voice_briefing_generating")),
                )
                .tooltip(Tooltip::text(tr_cow!("session.voice_briefing_cancel")))
                .on_click(move |_, _, cx| {
                    let _ = cancel_waku.update(cx, |this, cx| {
                        this.cancel_voice_briefing(message_id, cx);
                    });
                }),
        );
    }

    if align_right {
        strip = strip.child(timestamp).children(reply_button).child(copy_button);
    } else {
        strip = strip.children(reply_button).child(copy_button);
        if let Some(VoiceBriefingFooter::Generate | VoiceBriefingFooter::Generated) = voice_briefing
        {
            let brief_waku = waku.clone();
            strip = strip.child(
                div()
                    .id(SharedString::from(format!(
                        "voice-briefing-generate-{message_id}"
                    )))
                    .tab_index(0)
                    .w(px(27.0))
                    .h(px(27.0))
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.overlay_strong))
                    .child(icon(
                        if matches!(voice_briefing, Some(VoiceBriefingFooter::Generated)) {
                            "icons/headphones-generated.svg"
                        } else {
                            "icons/headphones.svg"
                        },
                        14.0,
                        footer_color,
                    ))
                    .tooltip(Tooltip::text(
                        if matches!(voice_briefing, Some(VoiceBriefingFooter::Generated)) {
                            tr_cow!("session.voice_briefing_generated")
                        } else {
                            tr_cow!("session.voice_briefing_generate")
                        },
                    ))
                    .on_activation_app(move |_, cx| {
                        let _ = brief_waku.update(cx, |this, cx| {
                            this.request_voice_briefing(message_id, cx);
                        });
                    }),
            );
        }
        if let Some(action) = assistant_message_action {
            let fork_waku = waku.clone();
            let fork_icon = if action.preparing {
                motion::spin(icon("icons/loader-circle.svg", 14.0, footer_color))
            } else {
                icon("icons/fork.svg", 14.0, footer_color).into_any_element()
            };
            let fork_button = div()
                .id(SharedString::from(format!("fork-response-{message_id}")))
                .w(px(27.0))
                .h(px(27.0))
                .rounded(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .when(!action.enabled && !action.preparing, |element| {
                    element.opacity(0.45)
                })
                .child(fork_icon)
                .tooltip(Tooltip::text(if action.enabled {
                    tr_cow!("session.fork_task")
                } else {
                    tr_cow!("session.forking_task")
                }));
            strip = strip.child(if action.enabled {
                fork_button
                    .hover(|element| element.bg(theme.overlay_strong))
                    .on_click(move |_, _, cx| {
                        let _ = fork_waku.update(cx, |this, cx| {
                            this.fork_session_from_response(
                                action.session_id,
                                action.turn_count,
                                cx,
                            );
                        });
                    })
            } else {
                fork_button
            });
        }
        strip = strip.child(timestamp);
    }

    if let Some(action) = user_message_action {
        let edit_waku = waku.clone();
        strip = strip.child(
            div()
                .id(SharedString::from(format!(
                    "user-message-action-{message_id}"
                )))
                .w(px(27.0))
                .h(px(27.0))
                .rounded(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .hover(|element| element.bg(theme.overlay_strong))
                .child(icon("icons/rewind.svg", 14.0, footer_color))
                .tooltip(Tooltip::text(tr_cow!("session.revert_to_here")))
                .on_click(move |_, window, cx| {
                    let _ = edit_waku.update(cx, |this, cx| {
                        this.begin_message_edit(action, window, cx);
                    });
                }),
        );
    }

    let footer = div()
        .w_full()
        .h(px(27.0))
        .flex()
        .items_center()
        .gap(px(1.0))
        .when(!align_right, |element| element.ml(-px(7.0)))
        .when(align_right, |element| element.justify_end());
    footer.children(persistent_reply).child(strip).into_any_element()
}

/// Everything one transcript message row needs to render itself. Bundled
/// because these travel together from `transcript_row` and nowhere else.
pub(super) struct MessageRender<'a> {
    pub(super) boss_chat: bool,
    pub(super) theme: &'a Theme,
    pub(super) message: &'a Message,
    /// The owning session's provider, used for model-switch notices.
    pub(super) provider: crate::model::ProviderKind,
    pub(super) assistant_footer_copy_content: Option<SharedString>,
    pub(super) assistant_footer_time: Option<u64>,
    pub(super) copied: bool,
    pub(super) show_response_token_speed: bool,
    pub(super) assistant_message_action: Option<AssistantMessageAction>,
    pub(super) user_message_action: Option<UserMessageAction>,
    /// The footer's briefing affordance for this reply — `None` outside the
    /// main transcript and on user messages.
    pub(super) voice_briefing: Option<VoiceBriefingFooter>,
    pub(super) reply_button: Option<AnyElement>,
    pub(super) reply_reference: Option<AnyElement>,
    pub(super) user_message_viewport: Option<&'a UserMessageScrollViewport>,
    /// Whether the prompt's height cap is lifted, and the focus handle its
    /// "Show more" button tracks. Only meaningful for user messages.
    pub(super) user_message_expanded: bool,
    pub(super) user_message_expand_focus: Option<FocusHandle>,
    pub(super) message_edit_input: Option<Entity<ComposerInput>>,
    pub(super) attachment_menus: Vec<ContextMenuHandle>,
    pub(super) attachment_images: Vec<Option<Arc<gpui::Image>>>,
    pub(super) pasted_text_attachments: Vec<PastedTextAttachmentView>,
    /// Captured from the selected daemon before the virtualized row is built.
    /// A row is laid out while the root `Waku` entity is already updating, so
    /// it must not read that entity again just to decide whether Finder reveal
    /// is available.
    pub(super) attachments_can_reveal: bool,
    /// The parsed human or assistant body. System messages remain verbatim.
    pub(super) markdown: Option<&'a MarkdownView>,
    pub(super) assistant_body_override: Option<AnyElement>,
    /// The row's display-only body, with injected transcript context removed.
    pub(super) display_content: &'a str,
    /// `#N` mentions in a user message resolved against the workspace's
    /// work-item store — the chips under the bubble. Empty when none.
    pub(super) work_item_refs: Vec<ComposerWorkItem>,
    pub(super) ctx: &'a MarkdownCtx<'a>,
    pub(super) menu: ContextMenuHandle,
    /// The "Sent by agent" chip's live link target: `sent_by_task` resolved
    /// against session state before layout — `None` when the source task is
    /// archived or deleted, leaving the chip inert.
    pub(super) sent_by_task_link: Option<Uuid>,
    /// Boss avatar for a user message whose sender session is a Boss.
    pub(super) sent_by_boss: Option<(AnyElement, String)>,
    /// An enabled auto prompt identified from its labeled transcript row.
    pub(super) auto_prompt_rule: Option<(Uuid, String)>,
    pub(super) waku: gpui::WeakEntity<Waku>,
    pub(super) composer: Entity<ComposerInput>,
    /// Disclosure state for a `TranscriptNotice::Landed` row — `None` in the
    /// card renderings (side chat, big picture), where the notice stays a
    /// collapsed summary.
    pub(super) landed_notice: Option<LandedNoticeState>,
    /// Quarantine, disclosure, and focus state for a
    /// `TranscriptNotice::TransferReceived` row — `None` for every other
    /// message, which renders the card's static face only.
    pub(super) transfer_notice: Option<TransferNoticeState>,
}

#[derive(serde::Deserialize)]
struct DiagnosticAlert<'a> {
    kind: &'a str,
    #[serde(borrow)]
    message: std::borrow::Cow<'a, str>,
}

#[derive(Clone, Default)]
pub(super) struct PastedTextAttachmentView {
    pub(super) expanded: bool,
    pub(super) content: Option<String>,
}

/// The live bits a received-transfer card needs that the persisted notice
/// cannot carry: quarantine decides whether Open is armed, `show_all` lifts
/// the folder listing's preview cap, `image` is the lazily-read thumbnail,
/// and the focus handles keep the controls keyboard-reachable across the
/// list's re-renders.
pub(super) struct TransferNoticeState {
    /// `session.quarantined` — or pessimistically true while the session's
    /// detail is still a skeleton, so Open never arms early.
    pub(super) quarantined: bool,
    /// The receipt's own session — the Trust button's target.
    pub(super) session_id: Uuid,
    /// Remote sessions can't open or reveal their host's paths locally.
    pub(super) can_open: bool,
    pub(super) show_all: bool,
    pub(super) image: Option<Arc<gpui::Image>>,
    pub(super) open_focus: FocusHandle,
    pub(super) reveal_focus: FocusHandle,
    pub(super) trust_focus: FocusHandle,
    pub(super) entries_focus: FocusHandle,
    pub(super) entry_focuses: Vec<FocusHandle>,
    pub(super) image_focus: FocusHandle,
}

/// How far a landed notice is opened and the focus handles its controls
/// track. `expanded` reveals the commit list; `show_all` lifts the
/// [`LANDED_NOTICE_SHOWN_COMMITS`] preview cap within it. `push` is the
/// base branch's live push state — the card's push affordance — and
/// `push_focus` its button's focus target. Once pushed, the card offers to
/// archive the session.
pub(super) struct LandedNoticeState {
    pub(super) expanded: bool,
    pub(super) show_all: bool,
    pub(super) header_focus: FocusHandle,
    pub(super) commits_focus: FocusHandle,
    pub(super) push: push_base::LandedPush,
    pub(super) push_focus: FocusHandle,
    pub(super) archive_session_id: Option<Uuid>,
    pub(super) archive_focus: FocusHandle,
}

/// Filename text that opens the file in its OS default app — the user's
/// editor for source, Preview for images, Finder for directories.
///
/// The caller styles and identifies the element; this adds the link
/// affordance (pointer cursor, underline on hover or keyboard focus) and
/// click/Enter/Space activation routed through `open_path_in_default_app`,
/// which resolves workspace-relative paths and toasts on remote hosts. The
/// press is stopped so a containing row's own click action stays silent.
/// Right-click (or Shift+F10) raises the same menu the file browser's rows
/// get; `menu_id` keys that menu, so it must be unique to the link's site —
/// the element's own id string works.
pub(super) fn file_link(
    element: Stateful<Div>,
    focus: &FocusHandle,
    path: String,
    this: &Waku,
    waku: &gpui::WeakEntity<Waku>,
    menu_id: impl Into<SharedString>,
    cx: &mut App,
) -> AnyElement {
    let menu_id = menu_id.into();
    // `waku` is leased while transcript rows render, so the menu handle must be
    // resolved on the already-borrowed entity — `waku.update` here panics.
    let menu = this.menu_handle(menu_id.clone(), cx);
    let click_waku = waku.clone();
    let key_waku = waku.clone();
    let click_path = path.clone();
    let key_path = path.clone();
    let key_menu = menu.clone();
    let element = element
        .track_focus(focus)
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.underline())
        .focus_visible(|style| style.underline())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let _ = click_waku.update(cx, |this, cx| {
                this.open_path_in_default_app(&click_path, cx);
            });
            cx.stop_propagation();
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                let _ = key_waku.update(cx, |this, cx| {
                    this.open_path_in_default_app(&key_path, cx);
                });
                cx.stop_propagation();
            } else if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                key_menu.open_context_menu(window, cx);
                cx.stop_propagation();
            }
        });
    let menu_waku = waku.clone();
    context_menu(element, menu_id, &menu, move |cx| {
        menu_waku
            .read_with(cx, |this, cx| this.file_link_menu(&menu_waku, &path, cx))
            .ok()
            .unwrap_or_default()
    })
}

/// The on-disk path a file-backed activity row's detail names, when the
/// detail text is a filename: reads and lists carry `display_target`, a
/// single-file change carries `change.path`. Anything else — commands,
/// searches, multi-file counts — renders prose, not a filename.
pub(super) fn activity_file_link_path(activity: &ActivityItem) -> Option<String> {
    match activity.kind {
        ActivityKind::FileRead | ActivityKind::FileList => activity
            .display_target
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty())
            .map(str::to_owned),
        ActivityKind::FileChange => match activity.file_changes.as_slice() {
            [change] => Some(change.path.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn render_sent_message_attachments(
    message_id: Uuid,
    attachments: &[MessageAttachment],
    attachment_menus: &[ContextMenuHandle],
    attachment_images: &[Option<Arc<gpui::Image>>],
    pasted_text_attachments: &[PastedTextAttachmentView],
    can_reveal: bool,
    waku: &gpui::WeakEntity<Waku>,
    theme: &Theme,
) -> Option<AnyElement> {
    if attachments.is_empty() {
        return None;
    }
    let mut row = div()
        .max_w(px(540.0))
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(8.0));
    for (index, attachment) in attachments.iter().enumerate() {
        let original_path = attachment
            .blob_reference
            .as_deref()
            .and_then(|reference| {
                waku_base::attachments::archived_path(reference, &attachment.path)
            })
            .unwrap_or_else(|| attachment.path.clone());
        if let Some(session_id) = attachment.session_id {
            let navigate_waku = waku.clone();
            let key_waku = waku.clone();
            let chip = div()
                .id(SharedString::from(format!(
                    "message-{message_id}-attachment-{index}"
                )))
                .max_w_full()
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_default()
                .tab_index(0)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|element| element.text_color(theme.text))
                .tooltip(Tooltip::text(format!("{} — {session_id}", attachment.name)))
                .text_size(sp(12.5))
                .text_color(theme.text_secondary)
                .child(icon("icons/chat.svg", 11.0, theme.text_tertiary))
                .child(div().min_w_0().truncate().child(attachment.name.clone()))
                .on_click(move |_, _, cx| {
                    let _ = navigate_waku.update(cx, |this, cx| {
                        this.select_session(session_id, cx);
                    });
                    cx.stop_propagation();
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        let _ = key_waku.update(cx, |this, cx| {
                            this.select_session(session_id, cx);
                        });
                        cx.stop_propagation();
                    }
                });
            row = row.child(chip);
            continue;
        }
        let Some(menu) = attachment_menus.get(index) else {
            continue;
        };
        if let Some(preview) = attachment.pasted_text_preview.as_ref() {
            let key_menu = menu.clone();
            let click_waku = waku.clone();
            let key_waku = waku.clone();
            let click_attachment = attachment.clone();
            let key_attachment = attachment.clone();
            let pasted_text = pasted_text_attachments
                .get(index)
                .cloned()
                .unwrap_or_default();
            let mut chip = div()
                .id(SharedString::from(format!(
                    "message-{message_id}-attachment-{index}"
                )))
                .h(px(24.0))
                .pl(px(6.0))
                .pr(px(10.0))
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border)
                .bg(theme.inset)
                .flex()
                .items_center()
                .gap(px(5.0))
                .track_focus(menu.trigger_focus_handle())
                .tab_index(0)
                .cursor_pointer()
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .child(icon("icons/file.svg", 11.0, theme.text_tertiary))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .child(tr!("composer.pasted_block")),
                );
            if !preview.is_empty() {
                chip = chip.tooltip(composer::pasted_text_tooltip(SharedString::from(
                    preview.clone(),
                )));
            }
            chip = chip
                .on_click(move |_, _, cx| {
                    let _ = click_waku.update(cx, |this, cx| {
                        this.toggle_pasted_text_attachment(
                            message_id,
                            index,
                            &click_attachment,
                            cx,
                        );
                    });
                    cx.stop_propagation();
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        let _ = key_waku.update(cx, |this, cx| {
                            this.toggle_pasted_text_attachment(
                                message_id,
                                index,
                                &key_attachment,
                                cx,
                            );
                        });
                        cx.stop_propagation();
                    } else if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                        key_menu.open_context_menu(window, cx);
                        cx.stop_propagation();
                    }
                });
            let reveal_path = original_path.clone();
            let mut attachment_column = div().flex().flex_col().items_end().gap(px(6.0));
            attachment_column = attachment_column.child(context_menu(
                chip,
                SharedString::from(format!("message-{message_id}-attachment-{index}-menu")),
                menu,
                move |_| image_preview::attachment_menu_items(reveal_path.clone(), can_reveal),
            ));
            if pasted_text.expanded {
                let text = pasted_text
                    .content
                    .unwrap_or_else(|| "Loading pasted text…".to_owned());
                attachment_column = attachment_column.child(
                    div()
                        .id(SharedString::from(format!(
                            "message-{message_id}-attachment-{index}-text"
                        )))
                        .w_full()
                        .max_w(px(540.0))
                        .min_w_0()
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .border(hairline())
                        .border_color(theme.border_subtle)
                        .bg(theme.inset)
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .child(text),
                );
            }
            row = row.child(attachment_column);
            continue;
        }
        let icon_path = if attachment.is_dir {
            "icons/folder.svg"
        } else {
            right_panel::file_icon_for_path(&attachment.mention)
        };
        // A boss command's context attachment names a published deliverable
        // — a reference, not an uploaded blob — so it reads as flat text
        // and an icon rather than a content tile.
        if attachment.blob_reference.is_none() {
            let click_waku = waku.clone();
            let key_waku = waku.clone();
            let key_menu = menu.clone();
            let click_path = original_path.to_string_lossy().into_owned();
            let key_path = click_path.clone();
            let chip = div()
                .id(SharedString::from(format!(
                    "message-{message_id}-attachment-{index}"
                )))
                .max_w_full()
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .track_focus(menu.trigger_focus_handle())
                .tab_index(0)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|element| element.text_color(theme.text))
                .tooltip(Tooltip::text(attachment.name.clone()))
                .text_size(sp(12.5))
                .text_color(theme.text_secondary)
                .child(icon(icon_path, 11.0, theme.text_tertiary))
                .child(div().min_w_0().truncate().child(attachment.name.clone()))
                .on_click(move |_, _, cx| {
                    let _ = click_waku.update(cx, |this, cx| {
                        this.open_path_in_default_app(&click_path, cx);
                    });
                    cx.stop_propagation();
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if matches!(key, "enter" | "space") {
                        let _ = key_waku.update(cx, |this, cx| {
                            this.open_path_in_default_app(&key_path, cx);
                        });
                        cx.stop_propagation();
                    } else if key == "f10" && event.keystroke.modifiers.shift {
                        key_menu.open_context_menu(window, cx);
                        cx.stop_propagation();
                    }
                });
            let reveal_path = original_path.clone();
            row = row.child(context_menu(
                chip,
                SharedString::from(format!("message-{message_id}-attachment-{index}-menu")),
                menu,
                move |_| image_preview::attachment_menu_items(reveal_path.clone(), can_reveal),
            ));
            continue;
        }
        let attachment_image = attachment_images.get(index).and_then(|image| image.clone());
        let tile_radius = px(11.0);
        let mut tile = div()
            .id(SharedString::from(format!(
                "message-{message_id}-attachment-{index}"
            )))
            .w(px(96.0))
            .h(px(80.0))
            .rounded(tile_radius)
            .overflow_hidden()
            .border(hairline())
            .border_color(theme.border)
            .bg(theme.inset)
            .track_focus(menu.trigger_focus_handle())
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(attachment.name.clone()));
        if attachment.is_image {
            let key_menu = menu.clone();
            if let Some(attachment_image) = attachment_image.as_ref() {
                let preview_waku = waku.clone();
                let key_waku = waku.clone();
                let preview_image = attachment_image.clone();
                let key_image = attachment_image.clone();
                let preview_name = SharedString::from(attachment.name.clone());
                let key_name = preview_name.clone();
                let preview_path = original_path.clone();
                let key_path = original_path.clone();
                tile = tile.child(
                    div()
                        .id(SharedString::from(format!(
                            "message-{message_id}-attachment-{index}-preview"
                        )))
                        .size_full()
                        .cursor_default()
                        .on_click(move |_, window, cx| {
                            let _ = preview_waku.update(cx, |this, cx| {
                                this.open_image_preview(
                                    preview_image.clone(),
                                    preview_name.clone(),
                                    preview_path.clone(),
                                    window,
                                    cx,
                                );
                            });
                            cx.stop_propagation();
                        })
                        .child(
                            img(attachment_image.clone())
                                .size_full()
                                .rounded(tile_radius - hairline())
                                .object_fit(ObjectFit::Cover),
                        ),
                );
                tile = tile.on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if matches!(key, "enter" | "space") {
                        let _ = key_waku.update(cx, |this, cx| {
                            this.open_image_preview(
                                key_image.clone(),
                                key_name.clone(),
                                key_path.clone(),
                                window,
                                cx,
                            );
                        });
                        cx.stop_propagation();
                    } else if key == "f10" && event.keystroke.modifiers.shift {
                        key_menu.open_context_menu(window, cx);
                        cx.stop_propagation();
                    }
                });
            } else {
                tile = tile
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/file-types/image.svg", 18.0, theme.text_ghost)),
                    )
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                            key_menu.open_context_menu(window, cx);
                            cx.stop_propagation();
                        }
                    });
            }
        } else {
            let key_menu = menu.clone();
            let click_waku = waku.clone();
            let key_waku = waku.clone();
            let click_path = original_path.to_string_lossy().into_owned();
            let key_path = click_path.clone();
            tile = tile
                .cursor_pointer()
                .child(
                    div()
                        .size_full()
                        .px(px(7.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(7.0))
                        .child(icon(icon_path, 18.0, theme.text_tertiary))
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_center()
                                .text_size(sp(12.5))
                                .text_color(theme.text_secondary)
                                .child(attachment.name.clone()),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let _ = click_waku.update(cx, |this, cx| {
                        this.open_path_in_default_app(&click_path, cx);
                    });
                    cx.stop_propagation();
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if matches!(key, "enter" | "space") {
                        let _ = key_waku.update(cx, |this, cx| {
                            this.open_path_in_default_app(&key_path, cx);
                        });
                        cx.stop_propagation();
                    } else if key == "f10" && event.keystroke.modifiers.shift {
                        key_menu.open_context_menu(window, cx);
                        cx.stop_propagation();
                    }
                });
        }
        let reveal_path = original_path.clone();
        row = row.child(context_menu(
            tile,
            SharedString::from(format!("message-{message_id}-attachment-{index}-menu")),
            menu,
            move |_| image_preview::attachment_menu_items(reveal_path.clone(), can_reveal),
        ));
    }
    Some(row.into_any_element())
}

/// The GitHub references under a sent user message: one chip per `#N` the
/// composer resolved — mark, number, and title — each opening the item's URL.
fn render_work_item_ref_chips(
    message_id: Uuid,
    refs: &[ComposerWorkItem],
    theme: &Theme,
) -> AnyElement {
    let mut row = div()
        .max_w(px(540.0))
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(6.0));
    for item in refs {
        let url = item.url.clone();
        let key_url = item.url.clone();
        // The state glyph doubles as the kind marker — GitHub's own
        // issue/PR glyphs encode both.
        let (kind_icon, kind_color) = match item.kind {
            waku_client::WorkItemKind::Issue => {
                let state = match item.state {
                    crate::composer_complete::ComposerWorkItemState::Closed => {
                        sidebar::SidebarIssueState::Closed
                    }
                    crate::composer_complete::ComposerWorkItemState::NotPlanned => {
                        sidebar::SidebarIssueState::NotPlanned
                    }
                    _ => sidebar::SidebarIssueState::Open,
                };
                (
                    sidebar::sidebar_issue_icon(state),
                    sidebar::sidebar_issue_color(theme, state),
                )
            }
            waku_client::WorkItemKind::PullRequest => {
                let state = match item.state {
                    crate::composer_complete::ComposerWorkItemState::Draft => {
                        sidebar::SidebarPullRequestState::Draft
                    }
                    crate::composer_complete::ComposerWorkItemState::Merged => {
                        sidebar::SidebarPullRequestState::Merged
                    }
                    crate::composer_complete::ComposerWorkItemState::Closed => {
                        sidebar::SidebarPullRequestState::Closed
                    }
                    _ => sidebar::SidebarPullRequestState::Open,
                };
                (
                    sidebar::sidebar_pull_request_icon(state),
                    sidebar::sidebar_pull_request_color(theme, state),
                )
            }
        };
        let chip = div()
            .id(SharedString::from(format!(
                "message-{message_id}-ref-{}",
                item.number
            )))
            .h(px(22.0))
            .max_w(px(280.0))
            .pl(px(5.0))
            .pr(px(8.0))
            .rounded(px(7.0))
            .border(hairline())
            .border_color(theme.border)
            .bg(theme.inset)
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_default()
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|element| element.bg(theme.overlay))
            .tooltip(Tooltip::text(format!("#{} — {}", item.number, item.title)))
            .child(icon("icons/github.svg", 11.0, theme.text_tertiary))
            .child(icon(kind_icon, 10.0, kind_color))
            .child(
                div()
                    .flex_none()
                    .text_size(sp(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(format!("#{}", item.number)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.0))
                    .text_color(theme.text_tertiary)
                    .child(item.title.clone()),
            )
            .on_click(move |_, _, cx| {
                cx.open_url(&url);
                cx.stop_propagation();
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.open_url(&key_url);
                    cx.stop_propagation();
                }
            });
        row = row.child(chip);
    }
    row.into_any_element()
}

fn mcp_startup_failure_server(message: &str) -> Option<&str> {
    const PREFIX: &str = "MCP client for `";
    const SUFFIX: &str = "` failed to start: MCP startup failed:";

    let rest = message.get(message.find(PREFIX)? + PREFIX.len()..)?;
    let end = rest.find(SUFFIX)?;
    let server = rest.get(..end)?.trim();
    (!server.is_empty()).then_some(server)
}

fn render_mcp_startup_warning(
    server: &str,
    detail: &str,
    message_id: impl std::fmt::Display,
    theme: &Theme,
) -> AnyElement {
    let warning = tr!(
        "transcript.mcp_server_start_failed",
        name = server.to_owned()
    );
    let copy_label = tr!("transcript.copy_diagnostic_details");
    let copy_detail = detail.to_owned();
    let keyboard_copy_detail = copy_detail.clone();

    div()
        .id(SharedString::from(format!(
            "mcp-startup-warning-{message_id}"
        )))
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .border(hairline())
        .border_color(theme.warning)
        .bg(theme.inset)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(sp(12.5))
                .text_color(theme.text_secondary)
                .child(warning),
        )
        .child(
            div()
                .id(SharedString::from(format!("mcp-startup-copy-{message_id}")))
                .tab_index(0)
                .flex_none()
                .px(px(8.0))
                .h(px(27.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_default()
                .text_size(sp(11.5))
                .text_color(theme.text_secondary)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.overlay))
                .child(icon("icons/copy.svg", 11.0, theme.text_tertiary))
                .child(copy_label.clone())
                .aria_label(copy_label)
                .tooltip(Tooltip::text(tr!("transcript.copy_diagnostic_details")))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_detail.clone()));
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            keyboard_copy_detail.clone(),
                        ));
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                }),
        )
        .into_any_element()
}

fn render_markdown_message_body<'a>(
    content: &str,
    message_id: impl std::fmt::Display,
    markdown: Option<&'a MarkdownView>,
    theme: &Theme,
    ctx: &MarkdownCtx<'a>,
) -> AnyElement {
    // Error journal entries can be copied into a prompt as JSON. Keep this
    // parse small and bounded because message rows are rendered repeatedly.
    if content.len() <= 32 * 1024 && content.trim_start().starts_with('{') {
        if let Ok(alert) = serde_json::from_str::<DiagnosticAlert<'_>>(content) {
            if alert.kind == "alert" {
                if let Some(server) = mcp_startup_failure_server(&alert.message) {
                    return render_mcp_startup_warning(server, &alert.message, message_id, theme);
                }
                return md::render::error_box(&alert.message, ctx);
            }
        }
    }

    markdown
        .and_then(|markdown| md::render::markdown(markdown, ctx))
        // Empty or not-yet-parsed content still needs a selectable fallback.
        .unwrap_or_else(|| {
            md::render::plain_text(
                content.to_owned(),
                ctx.families().ui.clone(),
                FontWeight::NORMAL,
                theme.text,
                ctx,
            )
        })
}

pub(super) fn render_message(params: MessageRender, cx: &mut App) -> AnyElement {
    use super::transcript::{BOSS_CHAT_GROUP_GAP, BOSS_EVENT_GROUP};

    let MessageRender {
        boss_chat,
        theme,
        message,
        provider,
        assistant_footer_copy_content,
        assistant_footer_time,
        copied,
        show_response_token_speed,
        assistant_message_action,
        user_message_action,
        voice_briefing,
        reply_button,
        reply_reference,
        user_message_viewport,
        user_message_expanded,
        user_message_expand_focus,
        message_edit_input,
        attachment_menus,
        attachment_images,
        pasted_text_attachments,
        attachments_can_reveal,
        markdown,
        assistant_body_override,
        work_item_refs,
        ctx,
        menu,
        sent_by_task_link,
        sent_by_boss,
        auto_prompt_rule,
        waku,
        composer,
        landed_notice,
        transfer_notice,
        display_content,
    } = params;

    let content = display_content.to_owned();
    // "Copy Message" must match what the row presents. The terminal part of a
    // settled response stands in for the whole visible answer, so its menu
    // shares the footer's copy content — parts hidden behind "Worked for X"
    // stay out — rather than copying the final part alone.
    let menu_atoms = message.atoms.clone();
    let menu_display_content = content.clone();
    let menu_copy_content = assistant_footer_copy_content
        .clone()
        .unwrap_or_else(|| SharedString::from(waku_protocol::model::atom_visible_text(&content)));
    let message_id = message.id;
    // Assistant event footers can use the enclosing Boss event's hover target.
    let footer_group = |message_group: SharedString| {
        if boss_chat { BOSS_EVENT_GROUP.into() } else { message_group }
    };
    let role = message.role;
    let offer_speed_reader =
        role == MessageRole::Assistant && message.notice.is_none() && !content.trim().is_empty();
    let element = match role {
        MessageRole::User => {
            let group_name = SharedString::from(format!("user-message-{message_id}"));
            let mut column = div()
                .w_full()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(if boss_chat { BOSS_CHAT_GROUP_GAP } else { 3.0 }))
                .group(group_name.clone());
            if let Some((avatar, name)) = sent_by_boss {
                column = column.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(sp(12.5))
                        .text_color(theme.text_tertiary)
                        .child(avatar)
                        .child(tr!("transcript.sent_by_boss", name = name)),
                );
            } else if message.sent_by_task.is_some() {
                // The chip looks the same whether or not its source task can
                // still be opened; a live target only adds activation.
                let chip = div()
                    .id(SharedString::from(format!("sent-by-agent-{message_id}")))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.overlay)
                    .child(icon("icons/bot.svg", 10.0, theme.text_tertiary))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .text_color(theme.text_tertiary)
                            .child(tr!("transcript.sent_by_agent")),
                    )
                    .when_some(sent_by_task_link, |chip, task_id| {
                        let click_waku = waku.clone();
                        let key_waku = waku.clone();
                        chip.cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .on_click(move |_, _, cx| {
                                let _ = click_waku.update(cx, |this, cx| {
                                    this.open_sent_by_task(task_id, cx);
                                });
                                cx.stop_propagation();
                            })
                            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    let _ = key_waku.update(cx, |this, cx| {
                                        this.open_sent_by_task(task_id, cx);
                                    });
                                    cx.stop_propagation();
                                }
                            })
                    });
                column = column.child(chip);
            }
            if let Some((rule_id, name)) = auto_prompt_rule {
                let click_waku = waku.clone();
                let key_waku = waku.clone();
                column = column.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(sp(12.5))
                                .text_color(theme.text_tertiary)
                                .child(tr!("auto_prompts.sent_by", name = name)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "disable-auto-prompt-{message_id}"
                                )))
                                .tab_index(0)
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .hover(|style| style.bg(theme.overlay))
                                .cursor_pointer()
                                .text_size(sp(12.5))
                                .text_color(theme.accent)
                                .child(tr!("auto_prompts.disable"))
                                .on_click(move |_, _, cx| {
                                    let _ = click_waku.update(cx, |this, cx| {
                                        this.set_auto_prompt_enabled(rule_id, false, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        let _ = key_waku.update(cx, |this, cx| {
                                            this.set_auto_prompt_enabled(rule_id, false, cx);
                                        });
                                        cx.stop_propagation();
                                    }
                                }),
                        ),
                );
            }
            if let Some(attachments) = render_sent_message_attachments(
                message_id,
                &message.attachments,
                &attachment_menus,
                &attachment_images,
                &pasted_text_attachments,
                attachments_can_reveal,
                &waku,
                theme,
            ) {
                column = column.child(attachments);
            }
            if let Some(edit_input) = message_edit_input {
                let can_submit = !edit_input.read(cx).content(cx).trim().is_empty()
                    || !message.attachments.is_empty();
                let cancel_waku = waku.clone();
                let submit_waku = waku.clone();
                column = column.child(
                    div()
                        .w_full()
                        .max_w(px(540.0))
                        .rounded(px(15.0))
                        .bg(theme.raised)
                        .pt(px(9.0))
                        .pb(px(8.0))
                        // The transcript canvas takes focus on mouse down;
                        // keep that parent listener from stealing focus back
                        // from this field, as the find bar does.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(edit_input)
                        .child(
                            div()
                                .mt(px(7.0))
                                .px(px(12.0))
                                .flex()
                                .justify_end()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "cancel-message-edit-{message_id}"
                                        )))
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .rounded(px(9.0))
                                        .border(hairline())
                                        .border_color(theme.border)
                                        .bg(theme.overlay)
                                        .flex()
                                        .items_center()
                                        .text_size(sp(12.5))
                                        .text_color(theme.text_secondary)
                                        .cursor_default()
                                        .hover(|element| element.bg(theme.overlay_strong))
                                        .child(tr_cow!("common.cancel"))
                                        .on_click(move |_, window, cx| {
                                            let _ = cancel_waku.update(cx, |this, cx| {
                                                this.cancel_message_edit(window, cx);
                                            });
                                        }),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "submit-message-edit-{message_id}"
                                        )))
                                        .h(px(26.0))
                                        .px(px(11.0))
                                        .rounded(px(9.0))
                                        .bg(if can_submit {
                                            theme.inverse
                                        } else {
                                            theme.overlay_strong
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(sp(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if can_submit {
                                            theme.on_inverse
                                        } else {
                                            theme.text_ghost
                                        })
                                        .when(can_submit, |element| {
                                            element
                                                .cursor_default()
                                                .hover(|element| element.opacity(0.9))
                                        })
                                        .child(tr_cow!("common.send"))
                                        .on_click(move |_, _, cx| {
                                            if can_submit {
                                                let _ = submit_waku.update(cx, |this, cx| {
                                                    this.submit_message_edit(cx);
                                                });
                                            }
                                        }),
                                ),
                        ),
                );
            } else {
                if reply_reference.is_some() || !content.trim().is_empty() {
                    let body =
                        render_markdown_message_body(&content, &message_id, markdown, theme, ctx);
                    // A table claims no intrinsic width — its columns are
                    // fractions of the container — so without the full row a
                    // short message would shrink-wrap the bubble around its
                    // text and squash the table into it.
                    let has_table = markdown.is_some_and(MarkdownView::contains_table);
                    let overflowing = user_message_viewport
                        .map(|viewport| viewport.overflowing.get())
                        .unwrap_or(false);
                    let show_expander = !user_message_expanded && overflowing;
                    let has_reply_reference = reply_reference.is_some();
                    let viewport_max = USER_MESSAGE_VIEWPORT_MAX_HEIGHT
                        - if show_expander {
                            USER_MESSAGE_EXPANDER_HEIGHT
                        } else {
                            0.0
                        };
                    column = column.child(
                        div()
                            .id(SharedString::from(format!(
                                "user-message-bubble-{message_id}"
                            )))
                            .max_w(px(540.0))
                            .when(has_table, |bubble| bubble.w_full())
                            .when(!user_message_expanded && !has_reply_reference, |bubble| {
                                bubble.max_h(px(USER_MESSAGE_MAX_HEIGHT))
                            })
                            .min_w_0()
                            .relative()
                            .overflow_hidden()
                            .rounded(px(15.0))
                            .bg(theme.raised)
                            .px(px(12.0))
                            .py(px(USER_MESSAGE_PADDING_Y))
                            .text_size(sp(14.0))
                            .line_height(sp(21.0))
                            .children(reply_reference)
                            .child(
                                div()
                                    .min_w_0()
                                    .relative()
                                    .when(!user_message_expanded, |body| {
                                        body.max_h(px(viewport_max))
                                    })
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "user-message-scroll-{message_id}"
                                            )))
                                            .min_w_0()
                                            .when(!user_message_expanded, |body| {
                                                body.max_h(px(viewport_max))
                                            })
                                            // Track, don't scroll: the handle
                                            // exposes the body bounds for the
                                            // overflow probe and lets search
                                            // reveal matches inside the clip.
                                            .when_some(user_message_viewport, |body, viewport| {
                                                body.track_scroll(&viewport.scroll_handle)
                                            })
                                            .child(body),
                                    )
                                    // The clipped child records its overflow
                                    // during prepaint, so a later sibling sees
                                    // this frame's measurement. A flip re-renders
                                    // once, which is when the expander appears
                                    // or disappears.
                                    .when_some(user_message_viewport, |body, viewport| {
                                        let scroll = viewport.scroll_handle.clone();
                                        let overflowing = viewport.overflowing.clone();
                                        let owner = waku.entity_id();
                                        body.child(
                                            canvas(
                                                move |_, _, cx| {
                                                    // GPUI's scroll extent can include the gap to
                                                    // y=0 when the body is above the window. Compare
                                                    // heights so scrolling cannot add "Show more".
                                                    let clipped = scroll.bounds_for_item(0).is_some_and(|body| {
                                                        body.size.height > scroll.bounds().size.height + px(0.5)
                                                    });
                                                    if overflowing.replace(clipped) != clipped {
                                                        cx.notify(owner);
                                                    }
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .w(px(1.0))
                                            .h(px(1.0)),
                                        )
                                    })
                                    // Keep the fades inside the bubble's padding so
                                    // square fade quads cannot paint over its rounded corners.
                                    .when_some(user_message_viewport, |body, viewport| {
                                        body.child(scrollbar::edge_fade(
                                            viewport.scroll_handle.clone(),
                                            scrollbar::FadeEdge::Top,
                                            theme.raised,
                                        ))
                                        .child(
                                            scrollbar::edge_fade(
                                                viewport.scroll_handle.clone(),
                                                scrollbar::FadeEdge::Bottom,
                                                theme.raised,
                                            ),
                                        )
                                    }),
                            )
                            .when(show_expander, |bubble| {
                                let click_waku = waku.clone();
                                let key_waku = waku.clone();
                                bubble.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "user-message-expand-{message_id}"
                                        )))
                                        .when_some(
                                            user_message_expand_focus.clone(),
                                            |button, focus| button.track_focus(&focus),
                                        )
                                        .tab_index(0)
                                        .tab_stop(true)
                                        .flex_none()
                                        .self_start()
                                        .mt(px(4.0))
                                        .h(px(20.0))
                                        .px(px(4.0))
                                        .ml(-px(4.0))
                                        .flex()
                                        .items_center()
                                        .cursor_default()
                                        .text_size(sp(12.5))
                                        .text_color(theme.text_tertiary)
                                        .hover(|style| style.text_color(theme.text))
                                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                                        .child(tr!("transcript.show_more"))
                                        .on_click(move |_, _, cx| {
                                            let _ = click_waku.update(cx, |this, cx| {
                                                this.expand_user_message(message_id, cx);
                                            });
                                        })
                                        .on_key_down(move |event: &KeyDownEvent, _, cx| {
                                            if !event.keystroke.modifiers.modified()
                                                && matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                )
                                            {
                                                let _ = key_waku.update(cx, |this, cx| {
                                                    this.expand_user_message(message_id, cx);
                                                });
                                                cx.stop_propagation();
                                            }
                                        }),
                                )
                            })
                            .when_some(user_message_viewport, |bubble, _| {
                                let key_menu = menu.clone();
                                bubble
                                    .track_focus(menu.trigger_focus_handle())
                                    .tab_group()
                                    .tab_index(0)
                                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                                        if event.keystroke.key == "f10"
                                            && event.keystroke.modifiers.shift
                                        {
                                            key_menu.open_context_menu(window, cx);
                                            cx.stop_propagation();
                                        }
                                    })
                            }),
                    );
                }
                let footer = render_message_footer(
                    theme,
                    message,
                    message.created_at,
                    SharedString::from(content.clone()),
                    copied,
                    false,
                    group_name,
                    false,
                    true,
                    None,
                    user_message_action,
                    None,
                    reply_button,
                    waku.clone(),
                );
                column = if boss_chat {
                    column.child(
                        div()
                            .w_full()
                            .mt(px(3.0 - BOSS_CHAT_GROUP_GAP))
                            .child(footer),
                    )
                } else {
                    column.child(footer)
                };
            }
            if !work_item_refs.is_empty() {
                column = column.child(render_work_item_ref_chips(
                    message_id,
                    &work_item_refs,
                    theme,
                ));
            }
            column
        }
        MessageRole::Assistant => {
            // Synthesized fallbacks ("Stopped", "Turn completed") stand in
            // for a reply the turn never produced; the kind's leading icon
            // keeps them from reading as agent prose.
            if let Some(TranscriptNotice::Status { kind }) = &message.notice {
                status_notice_row(*kind, &content, message_id, provider, theme, ctx)
            } else if let Some(notice @ TranscriptNotice::TransferReceived { .. }) = &message.notice
            {
                transfer_notice_row(theme, message_id, notice, transfer_notice.as_ref(), &waku)
            } else {
                let group_name = SharedString::from(format!("assistant-message-{message_id}"));
                let body = assistant_body_override.unwrap_or_else(|| {
                    render_markdown_message_body(&content, &message_id, markdown, theme, ctx)
                });
                let mut column = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when(!boss_chat, |column| column.py(px(4.0)))
                    .gap(px(if boss_chat { BOSS_CHAT_GROUP_GAP } else { 3.0 }))
                    .group(group_name.clone())
                    .child(body);
                // Turn-backed responses render one footer after every ordered row
                // in the turn. Only legacy/unkeyed assistant messages retain an
                // inline footer because they have no turn boundary to target.
                if message.turn_id.is_none()
                    && let Some(copy_content) = assistant_footer_copy_content
                {
                    column = column.child(render_message_footer(
                        theme,
                        message,
                        assistant_footer_time.unwrap_or(message.created_at),
                        copy_content,
                        copied,
                        show_response_token_speed,
                        footer_group(group_name),
                        false,
                        false,
                        assistant_message_action,
                        None,
                        voice_briefing,
                        reply_button,
                        waku.clone(),
                    ));
                }
                column
            }
        }
        MessageRole::System => match &message.notice {
            Some(TranscriptNotice::Landed {
                base,
                commits,
                ahead,
            }) => landed_notice_row(
                theme,
                message_id,
                base,
                commits,
                *ahead,
                landed_notice.as_ref(),
                &waku,
                ctx,
            ),
            _ => {
                let status_kind = match &message.notice {
                    Some(TranscriptNotice::Status { kind }) => Some(*kind),
                    _ => None,
                };
                let model_switched = status_kind == Some(TranscriptNoticeStatus::ModelSwitched);
                div().w_full().flex().justify_center().child(
                    div()
                        .flex()
                        .min_w_0()
                        .max_w_full()
                        .whitespace_normal()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(10.0))
                        .bg(theme.overlay)
                        .text_size(sp(12.5))
                        .line_height(sp(16.0))
                        .when_some(status_kind, |row, kind| {
                            row.child(
                                div()
                                    .flex_none()
                                    .child(status_notice_icon(kind, provider, theme, 11.0)),
                            )
                        })
                        .child(div().min_w_0().child(md::render::notice_text(
                            content.clone(),
                            theme.text_tertiary,
                            ctx,
                        )))
                        .when(model_switched, |row| {
                            row.child(model_switch_cache_info(message_id, theme))
                        }),
                )
            }
        },
    };

    let selection = ctx.selection().clone();
    context_menu(
        element.id(message_id),
        SharedString::from(format!("message-menu-{message_id}")),
        &menu,
        move |cx| {
            let copy_content = if menu_atoms.is_empty() {
                menu_copy_content.to_string()
            } else {
                waku_protocol::model::message_copy_text(&menu_display_content, &menu_atoms)
            };
            message_menu_items(
                &copy_content,
                (!menu_atoms.is_empty())
                    .then(|| composer::message_clipboard_item(&menu_display_content, &menu_atoms)),
                role,
                user_message_action,
                assistant_message_action,
                &selection,
                &composer,
                &waku,
                offer_speed_reader,
                cx,
            )
        },
    )
}

/// Which mark a [`TranscriptNotice::Status`] leads with. Model switches use
/// the session's provider mark; other notices keep their status glyphs.
#[track_caller]
fn status_notice_icon(
    status: TranscriptNoticeStatus,
    provider: crate::model::ProviderKind,
    theme: &Theme,
    size: f32,
) -> AnyElement {
    let color = theme.text_tertiary;
    let path = match status {
        TranscriptNoticeStatus::Stopped => "icons/hand.svg",
        TranscriptNoticeStatus::Completed => "icons/circle-check.svg",
        TranscriptNoticeStatus::StoppedBeforeResponse => "icons/octagon-x.svg",
        TranscriptNoticeStatus::OutOfContext => "icons/battery-low.svg",
        TranscriptNoticeStatus::Declined => "icons/ban.svg",
        TranscriptNoticeStatus::StoppedWithReason => "icons/octagon-alert.svg",
        TranscriptNoticeStatus::Exited => "icons/unplug.svg",
        TranscriptNoticeStatus::Interrupted => "icons/octagon-alert.svg",
        TranscriptNoticeStatus::StartFailed => "icons/circle-alert.svg",
        TranscriptNoticeStatus::Error => "icons/alert.svg",
        TranscriptNoticeStatus::Goal => "icons/goal.svg",
        TranscriptNoticeStatus::ProjectSwitched => "icons/folder.svg",
        TranscriptNoticeStatus::ModelSwitched => {
            return crate::ui::provider_mark(provider, size, color).into_any_element();
        }
    };
    icon(path, size, color).into_any_element()
}

#[track_caller]
fn model_switch_cache_info(message_id: Uuid, theme: &Theme) -> impl gpui::IntoElement {
    div()
        .id(SharedString::from(format!(
            "model-switch-cache-info-{message_id}"
        )))
        .tab_index(0)
        .flex_none()
        .h(px(20.0))
        .min_w(px(20.0))
        .px(px(3.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .focus_visible(|style| style.bg(theme.focus_highlight()))
        .child(icon("icons/info.svg", 12.0, theme.text_secondary))
        .tooltip(crate::ui::tooltip::Tooltip::text(tr!(
            "transcript.model_switched_cache_tooltip"
        )))
}

/// A [`TranscriptNotice::Status`] rendered in the assistant column: the
/// kind's icon leading the notice text at pill weight so it reads as
/// chrome, not a reply.
#[track_caller]
fn status_notice_row(
    status: TranscriptNoticeStatus,
    content: &str,
    message_id: Uuid,
    provider: crate::model::ProviderKind,
    theme: &Theme,
    ctx: &MarkdownCtx,
) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .whitespace_normal()
        .gap(px(6.0))
        .py(px(4.0))
        .text_size(sp(12.5))
        .line_height(sp(16.0))
        .child(
            div()
                .flex_none()
                .child(status_notice_icon(status, provider, theme, 12.0)),
        )
        .child(div().min_w_0().child(md::render::notice_text(
            content.to_owned(),
            theme.text_tertiary,
            ctx,
        )))
        .when(status == TranscriptNoticeStatus::ModelSwitched, |row| {
            row.child(model_switch_cache_info(message_id, theme))
        })
}

/// How many commits an expanded landed notice lists before folding the rest
/// behind a "Show N more commits" row.
const LANDED_NOTICE_SHOWN_COMMITS: usize = 5;

/// The landed card's push affordance: a button while the base is ahead of
/// its upstream, a spinner while a push runs, a check once the upstream
/// holds every commit. `None` hides it — no upstream, or the read has not
/// landed yet.
fn landed_push_control(
    message_id: Uuid,
    state: &LandedNoticeState,
    theme: &Theme,
    waku: &gpui::WeakEntity<Waku>,
) -> Option<AnyElement> {
    match &state.push {
        push_base::LandedPush::Pushable {
            workspace,
            base,
            upstream,
        } => {
            let click_waku = waku.clone();
            let key_waku = waku.clone();
            let click_workspace = workspace.clone();
            let click_base = base.clone();
            let key_workspace = workspace.clone();
            let key_base = base.clone();
            Some(
                div()
                    .id(SharedString::from(format!("landed-push-{message_id}")))
                    .track_focus(&state.push_focus)
                    .tab_index(0)
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_default()
                    .text_size(sp(11.5))
                    .text_color(theme.text_secondary)
                    .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(icon("icons/cloud-upload.svg", 11.0, theme.text_secondary))
                    .child(tr!("push_base.button"))
                    .tooltip(Tooltip::text_with_action(
                        tr!(
                            "push_base.tooltip",
                            base = base.clone(),
                            upstream = upstream.clone()
                        ),
                        &PushBaseBranch,
                    ))
                    // The press stays inside the control: the header's own
                    // click toggles the disclosure.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = click_waku.update(cx, |waku, cx| {
                            waku.start_push_base(click_workspace.clone(), click_base.clone(), cx);
                        });
                    })
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            let _ = key_waku.update(cx, |waku, cx| {
                                waku.start_push_base(key_workspace.clone(), key_base.clone(), cx);
                            });
                        }
                    })
                    .into_any_element(),
            )
        }
        push_base::LandedPush::Pushing => Some(
            div()
                .h(px(22.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(sp(11.5))
                .text_color(theme.text_secondary)
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    11.0,
                    theme.text_secondary,
                )))
                .child(tr!("commit.pushing"))
                .into_any_element(),
        ),
        push_base::LandedPush::Pushed => Some(
            div()
                .h(px(22.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(sp(11.5))
                .text_color(theme.text_ghost)
                .child(icon("icons/circle-check.svg", 11.0, theme.success))
                .child(tr!("push_base.pushed_chip"))
                .into_any_element(),
        ),
        push_base::LandedPush::Hidden => None,
    }
}

fn landed_archive_control(
    message_id: Uuid,
    state: &LandedNoticeState,
    theme: &Theme,
    waku: &gpui::WeakEntity<Waku>,
) -> Option<AnyElement> {
    let session_id = state.archive_session_id?;
    if !matches!(state.push, push_base::LandedPush::Pushed) {
        return None;
    }
    let click_waku = waku.clone();
    let key_waku = waku.clone();
    Some(
        div()
            .id(SharedString::from(format!("landed-archive-{message_id}")))
            .track_focus(&state.archive_focus)
            .tab_index(0)
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_default()
            .text_size(sp(11.5))
            .text_color(theme.text_secondary)
            .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(icon("icons/archive.svg", 11.0, theme.text_secondary))
            .child(tr!("session.archive"))
            .tooltip(Tooltip::text_with_action(
                tr!("session.archive"),
                &ArchiveSession,
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = click_waku.update(cx, |waku, cx| {
                    waku.archive_session(session_id, window, cx);
                });
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    let _ = key_waku.update(cx, |waku, cx| {
                        waku.archive_session(session_id, window, cx);
                    });
                }
            })
            .into_any_element(),
    )
}

/// The "Landed on `base`" card a [`TranscriptNotice::Landed`] renders as: a
/// collapsed disclosure header over the commit list, wearing the changed-files
/// card's chrome. The SHAs ride the ctx's commit-ref detection — enabled for
/// notice messages — so each one underlines and opens the commit diff on
/// click. `ahead` is the true landed count; `commits` may be capped shorter,
/// and what the daemon never sent can only surface as a count.
#[allow(clippy::too_many_arguments)]
fn landed_notice_row(
    theme: &Theme,
    message_id: Uuid,
    base: &str,
    commits: &[CommitEntry],
    ahead: u64,
    state: Option<&LandedNoticeState>,
    waku: &gpui::WeakEntity<Waku>,
    ctx: &MarkdownCtx,
) -> Div {
    let expanded = state.is_some_and(|state| state.expanded);
    let show_all = state.is_some_and(|state| state.show_all);
    let shown = if show_all {
        commits.len()
    } else {
        commits.len().min(LANDED_NOTICE_SHOWN_COMMITS)
    };
    let can_show_more = commits.len() > LANDED_NOTICE_SHOWN_COMMITS;
    let unloaded = ahead.saturating_sub(commits.len() as u64);

    let header_waku = waku.clone();
    let header_key_waku = waku.clone();
    let mut header = div()
        .id(SharedString::from(format!("landed-notice-{message_id}")))
        .h(px(34.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(icon("icons/git-merge.svg", 12.0, theme.text_tertiary))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .font_family(ctx.families().ui.clone())
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(tr!("transcript.landed", base = base)),
        );
    if let Some(state) = state {
        header = header
            .track_focus(&state.header_focus)
            .tab_index(0)
            .cursor_default()
            // `overflow_hidden` clips to a rectangle, not the card's corner
            // curve, so the header's hover fill carries its own radius —
            // all four corners when the collapsed card ends with it.
            .rounded_t(px(13.0))
            .when(!expanded, |header| header.rounded_b(px(13.0)))
            .hover(|style| style.bg(theme.overlay_strong))
            .focus_visible(|style| style.bg(theme.overlay_strong))
            .when_some(
                landed_push_control(message_id, state, theme, waku),
                |header, control| header.child(control),
            )
            .when_some(
                landed_archive_control(message_id, state, theme, waku),
                |header, control| header.child(control),
            )
            .child(icon(
                if expanded {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                11.0,
                theme.affordance_icon(),
            ))
            .on_click(move |_, _, cx| {
                let _ = header_waku.update(cx, |this, cx| {
                    this.toggle_landed_notice(message_id, cx);
                });
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let _ = header_key_waku.update(cx, |this, cx| {
                        this.toggle_landed_notice(message_id, cx);
                    });
                    cx.stop_propagation();
                }
            });
    }

    let mut card = div()
        .w_full()
        .min_w_0()
        .rounded(px(15.0))
        .border(hairline())
        .border_color(theme.border_subtle)
        .bg(theme.overlay)
        .text_size(sp(12.5))
        .line_height(sp(16.0))
        .overflow_hidden()
        .child(header);

    if expanded {
        let mut rows = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_t(hairline())
            .border_color(theme.separator);
        for commit in commits.iter().take(shown) {
            rows = rows.child(
                div()
                    .h(px(31.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_none().child(md::render::plain_text(
                        commit.short_sha.clone(),
                        ctx.families().code.clone(),
                        FontWeight::NORMAL,
                        theme.text_tertiary,
                        ctx,
                    )))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(md::render::plain_text(
                                commit.subject.clone(),
                                ctx.families().ui.clone(),
                                FontWeight::NORMAL,
                                theme.text_secondary,
                                ctx,
                            )),
                    ),
            );
        }
        // When every loaded commit is listed and `ahead` is still larger, the
        // daemon's cap — not this card — is what hides the rest.
        if !can_show_more && unloaded > 0 {
            rows = rows.child(div().h(px(31.0)).px(px(12.0)).flex().items_center().child(
                md::render::plain_text(
                    tr!("transcript.landed_more", count = unloaded),
                    ctx.families().ui.clone(),
                    FontWeight::NORMAL,
                    theme.text_ghost,
                    ctx,
                ),
            ));
        }
        card = card.child(rows);
    }

    if expanded && can_show_more {
        let commits_focus = state.map(|state| state.commits_focus.clone());
        let toggle_waku = waku.clone();
        let toggle_key_waku = waku.clone();
        let label = if show_all {
            tr!("transcript.show_fewer_commits")
        } else {
            tr!(
                "transcript.show_more_commits",
                count = commits.len() - LANDED_NOTICE_SHOWN_COMMITS
            )
        };
        card = card.child(
            div()
                .id(SharedString::from(format!("landed-commits-{message_id}")))
                .when_some(commits_focus, |row, focus| row.track_focus(&focus))
                .tab_index(0)
                .h(px(34.0))
                .px(px(12.0))
                .border_t(hairline())
                .border_color(theme.separator)
                .rounded_b(px(13.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_default()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .focus_visible(|style| style.bg(theme.overlay_strong))
                .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
                .active(|style| style.bg(theme.overlay))
                .child(SharedString::from(label))
                .when(show_all && unloaded > 0, |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_ghost)
                            .child(tr!(
                                "transcript.showing_first_commits",
                                count = commits.len(),
                                total = ahead
                            )),
                    )
                })
                .child(div().flex_1())
                .child(icon(
                    if show_all {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    11.0,
                    theme.affordance_icon(),
                ))
                .on_click(move |_, _, cx| {
                    let _ = toggle_waku.update(cx, |this, cx| {
                        this.toggle_landed_notice_commits(message_id, cx);
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        let _ = toggle_key_waku.update(cx, |this, cx| {
                            this.toggle_landed_notice_commits(message_id, cx);
                        });
                        cx.stop_propagation();
                    }
                }),
        );
    }

    card
}

/// How many folder entries a transfer receipt lists before the rest fold
/// behind a "Show N more" row.
const TRANSFER_NOTICE_SHOWN_ENTRIES: usize = 8;

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// A [`TranscriptNotice::TransferReceived`] rendered as a payload card:
/// sender and title up top, then a folder's children or a trusted image
/// thumbnail — a plain file needs no body, its meta line already carries
/// kind and size. File access stays disabled until Trust clears quarantine.
fn transfer_notice_row(
    theme: &Theme,
    message_id: Uuid,
    notice: &TranscriptNotice,
    state: Option<&TransferNoticeState>,
    waku: &gpui::WeakEntity<Waku>,
) -> Div {
    let TranscriptNotice::TransferReceived {
        peer_name,
        title,
        path,
        is_dir,
        is_image,
        size_bytes,
        entries,
        entry_count,
    } = notice
    else {
        return div();
    };
    // `state` is missing only where the card renders without the
    // transcript's live session — fail closed rather than enabling file
    // actions without an answered quarantine flag.
    let quarantined = state.is_none_or(|state| state.quarantined);
    let can_open = state.is_some_and(|state| state.can_open);
    let can_browse = !quarantined && can_open;
    let show_all = state.is_some_and(|state| state.show_all);

    let from = tr!("friends.transfer_from", name = peer_name.clone()).to_string();
    let detail = if *is_dir {
        if *entry_count == 0 {
            tr!("friends.transfer_empty_folder").to_string()
        } else {
            tr!("friends.transfer_items", count = *entry_count).to_string()
        }
    } else {
        Path::new(title.as_str())
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_uppercase())
            .unwrap_or_else(|| tr!("friends.transfer_file").to_string())
    };
    let meta = format!("{from} · {detail} · {}", format_bytes(*size_bytes));

    let mut controls = div().flex_none().flex().items_center().gap(px(6.0));
    if let Some(state) = state {
        if quarantined {
            let session_id = state.session_id;
            let click_waku = waku.clone();
            let key_waku = waku.clone();
            controls = controls.child(
                div()
                    .id(SharedString::from(format!("transfer-trust-{message_id}")))
                    .track_focus(&state.trust_focus)
                    .tab_index(0)
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_default()
                    .bg(theme.inverse)
                    .text_size(sp(11.5))
                    .text_color(theme.on_inverse)
                    .hover(|style| style.bg(theme.inverse.opacity(0.85)))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(icon("icons/lock-open.svg", 11.0, theme.on_inverse))
                    .child(tr!("friends.trust"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = click_waku.update(cx, |this, cx| {
                            this.trust_transfer_session(session_id, cx);
                        });
                    })
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            let _ = key_waku.update(cx, |this, cx| {
                                this.trust_transfer_session(session_id, cx);
                            });
                        }
                    }),
            );
        }

        // Revealing the payload in the file manager also waits for Trust.
        let reveal_waku = waku.clone();
        let reveal_key_waku = waku.clone();
        let reveal_path = path.clone();
        let reveal_key_path = path.clone();
        let reveal_reason = if quarantined {
            Some(tr!("friends.transfer_open_quarantined"))
        } else if !can_open {
            Some(tr!("errors.remote_host_path"))
        } else {
            None
        };
        let mut reveal = div()
            .id(SharedString::from(format!("transfer-reveal-{message_id}")))
            .track_focus(&state.reveal_focus)
            .tab_index(0)
            .h(px(22.0))
            .w(px(24.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default();
        if let Some(reason) = reveal_reason {
            let toast_reason = reason.clone();
            let key_reason = reason.clone();
            reveal = reveal
                .opacity(0.45)
                .tooltip(Tooltip::text(reason))
                .child(icon("icons/folder-open.svg", 12.0, theme.text_ghost))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let reason = toast_reason.clone();
                    let _ = reveal_waku.update(cx, |this, cx| {
                        this.show_toast(reason.clone());
                        cx.notify();
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        let reason = key_reason.clone();
                        let _ = reveal_key_waku.update(cx, |this, cx| {
                            this.show_toast(reason.clone());
                            cx.notify();
                        });
                    }
                });
        } else {
            reveal = reveal
                .tooltip(Tooltip::text(tr!("common.reveal_in_finder")))
                .hover(|style| style.bg(theme.overlay_strong))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .child(icon("icons/folder-open.svg", 12.0, theme.text_secondary))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = reveal_waku.update(cx, |_, cx| {
                        crate::platform::reveal_in_file_manager(&reveal_path, cx);
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        let _ = reveal_key_waku.update(cx, |_, cx| {
                            crate::platform::reveal_in_file_manager(&reveal_key_path, cx);
                        });
                    }
                });
        }
        controls = controls.child(reveal);

        let open_reason = if quarantined {
            Some(tr!("friends.transfer_open_quarantined"))
        } else if !can_open {
            Some(tr!("errors.remote_host_path"))
        } else {
            None
        };
        let open_waku = waku.clone();
        let open_key_waku = waku.clone();
        let open_session_id = state.session_id;
        let open_key_session_id = open_session_id;
        let open_path = path.clone();
        let open_key_path = open_path.clone();
        let open_is_dir = *is_dir;
        let mut open = div()
            .id(SharedString::from(format!("transfer-open-{message_id}")))
            .track_focus(&state.open_focus)
            .tab_index(0)
            .h(px(22.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_default()
            .text_size(sp(11.5));
        if let Some(reason) = open_reason {
            // The reason rides the button's tooltip; keyboard activation
            // toasts it so the cause isn't hover-only.
            let toast_reason = reason.clone();
            let key_reason = reason.clone();
            open = open
                .opacity(0.45)
                .text_color(theme.text_secondary)
                .tooltip(Tooltip::text(reason))
                .child(icon("icons/lock.svg", 11.0, theme.text_secondary))
                .child(tr!("friends.transfer_open"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let reason = toast_reason.clone();
                    let _ = open_waku.update(cx, |this, cx| {
                        this.show_toast(reason.clone());
                        cx.notify();
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        let reason = key_reason.clone();
                        let _ = open_key_waku.update(cx, |this, cx| {
                            this.show_toast(reason.clone());
                            cx.notify();
                        });
                    }
                });
        } else {
            open = open
                .text_color(theme.text_secondary)
                .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .child(icon("icons/external-link.svg", 11.0, theme.text_secondary))
                .child(tr!("friends.transfer_open"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = open_waku.update(cx, |this, cx| {
                        this.open_transfer_path(
                            open_session_id,
                            message_id,
                            open_path.clone(),
                            open_is_dir,
                            cx,
                        );
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        let _ = open_key_waku.update(cx, |this, cx| {
                            this.open_transfer_path(
                                open_key_session_id,
                                message_id,
                                open_key_path.clone(),
                                open_is_dir,
                                cx,
                            );
                        });
                    }
                });
        }
        controls = controls.child(open);
    }

    let header_icon = if *is_dir {
        "icons/folder.svg"
    } else {
        right_panel::file_icon_for_path(title)
    };
    let mut card = div()
        .w_full()
        .min_w_0()
        .rounded(px(15.0))
        .border(hairline())
        .border_color(theme.border_subtle)
        .bg(theme.overlay)
        .text_size(sp(12.5))
        .line_height(sp(16.0))
        .overflow_hidden()
        .child(
            div()
                .py(px(9.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(icon(header_icon, 16.0, theme.text_tertiary))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(sp(11.5))
                                .text_color(theme.text_tertiary)
                                .child(meta),
                        ),
                )
                .child(controls),
        );

    if *is_dir && !entries.is_empty() {
        let shown = if show_all {
            entries.len()
        } else {
            entries.len().min(TRANSFER_NOTICE_SHOWN_ENTRIES)
        };
        let mut rows = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_t(hairline())
            .border_color(theme.separator);
        for (entry_index, entry) in entries.iter().take(shown).enumerate() {
            let mut row = div()
                .id(SharedString::from(format!(
                    "transfer-entry-{message_id}-{entry_index}"
                )))
                .h(px(26.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(icon(
                    if entry.is_dir {
                        "icons/folder.svg"
                    } else {
                        right_panel::file_icon_for_path(&entry.name)
                    },
                    11.0,
                    theme.text_tertiary,
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme.text_secondary)
                        .child(entry.name.clone()),
                );
            if !entry.is_dir {
                row = row.child(
                    div()
                        .flex_none()
                        .text_size(sp(11.0))
                        .text_color(theme.text_ghost)
                        .child(format_bytes(entry.size_bytes)),
                );
            }
            if can_browse && let Some(state) = state {
                if let Some(focus) = state.entry_focuses.get(entry_index) {
                    let click_waku = waku.clone();
                    let key_waku = waku.clone();
                    let entry_session_id = state.session_id;
                    let key_session_id = entry_session_id;
                    let entry_path = path.join(&entry.name);
                    let key_path = entry_path.clone();
                    let entry_is_dir = entry.is_dir;
                    let key_is_dir = entry_is_dir;
                    row = row
                        .track_focus(focus)
                        .tab_index(0)
                        .hover(|style| style.bg(theme.overlay_strong))
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = click_waku.update(cx, |this, cx| {
                                this.open_transfer_path(
                                    entry_session_id,
                                    message_id,
                                    entry_path.clone(),
                                    entry_is_dir,
                                    cx,
                                );
                            });
                        })
                        .on_key_down(move |event: &KeyDownEvent, _, cx| {
                            if !event.keystroke.modifiers.modified()
                                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            {
                                cx.stop_propagation();
                                let _ = key_waku.update(cx, |this, cx| {
                                    this.open_transfer_path(
                                        key_session_id,
                                        message_id,
                                        key_path.clone(),
                                        key_is_dir,
                                        cx,
                                    );
                                });
                            }
                        });
                }
            }
            rows = rows.child(row);
        }
        card = card.child(rows);

        let hidden_stored = entries.len().saturating_sub(shown);
        let unlisted = entry_count.saturating_sub(entries.len() as u64);
        if let Some(state) = state {
            if hidden_stored > 0 || show_all {
                let toggle_waku = waku.clone();
                let toggle_key_waku = waku.clone();
                let label = if show_all {
                    tr!("friends.transfer_show_fewer").to_string()
                } else {
                    tr!("friends.transfer_show_more", count = hidden_stored).to_string()
                };
                card = card.child(
                    div()
                        .id(SharedString::from(format!("transfer-entries-{message_id}")))
                        .track_focus(&state.entries_focus)
                        .tab_index(0)
                        .h(px(30.0))
                        .px(px(12.0))
                        .border_t(hairline())
                        .border_color(theme.separator)
                        .rounded_b(px(13.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_default()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .focus_visible(|style| style.bg(theme.overlay_strong))
                        .hover(|style| style.bg(theme.overlay_strong).text_color(theme.text))
                        .active(|style| style.bg(theme.overlay))
                        .child(SharedString::from(label))
                        .when(show_all && unlisted > 0, |row| {
                            row.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(theme.text_ghost)
                                    .child(tr!(
                                        "friends.transfer_showing_first",
                                        count = entries.len(),
                                        total = *entry_count
                                    )),
                            )
                        })
                        .child(div().flex_1())
                        .child(icon(
                            if show_all {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            },
                            11.0,
                            theme.affordance_icon(),
                        ))
                        .on_click(move |_, _, cx| {
                            let _ = toggle_waku.update(cx, |this, cx| {
                                this.toggle_transfer_notice_entries(message_id, cx);
                            });
                        })
                        .on_key_down(move |event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                let _ = toggle_key_waku.update(cx, |this, cx| {
                                    this.toggle_transfer_notice_entries(message_id, cx);
                                });
                                cx.stop_propagation();
                            }
                        }),
                );
            }
        } else if *entry_count > shown as u64 {
            // No live state (side surfaces) — the listing stays capped and
            // a ghost line reports the remainder.
            card = card.child(
                div()
                    .h(px(30.0))
                    .px(px(12.0))
                    .border_t(hairline())
                    .border_color(theme.separator)
                    .flex()
                    .items_center()
                    .text_color(theme.text_ghost)
                    .child(tr!(
                        "friends.transfer_more",
                        count = *entry_count - shown as u64
                    )),
            );
        }
    }

    if *is_image && let Some(state) = state.filter(|state| !state.quarantined && state.can_open) {
        let frame = match state.image.clone() {
            Some(image) => {
                let preview_waku = waku.clone();
                let key_waku = waku.clone();
                let preview_path = path.clone();
                let key_path = path.clone();
                let session_id = state.session_id;
                let key_session_id = session_id;
                let mut frame = div()
                    .id(SharedString::from(format!("transfer-image-{message_id}")))
                    .max_w(px(ACTIVITY_IMAGE_WIDTH))
                    .h(px(160.0))
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .cursor_default()
                    .tooltip(Tooltip::text(tr!("friends.transfer_preview")))
                    .child(img(image).size_full().object_fit(ObjectFit::Cover));
                frame = frame
                    .track_focus(&state.image_focus)
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = preview_waku.update(cx, |this, cx| {
                            this.open_transfer_path(
                                session_id,
                                message_id,
                                preview_path.clone(),
                                false,
                                cx,
                            );
                        });
                    })
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            let _ = key_waku.update(cx, |this, cx| {
                                this.open_transfer_path(
                                    key_session_id,
                                    message_id,
                                    key_path.clone(),
                                    false,
                                    cx,
                                );
                            });
                        }
                    });
                frame
            }
            None => div()
                .id(SharedString::from(format!(
                    "transfer-image-empty-{message_id}"
                )))
                .max_w(px(ACTIVITY_IMAGE_WIDTH))
                .h(px(160.0))
                .rounded(px(10.0))
                .bg(theme.inset)
                .flex()
                .items_center()
                .justify_center()
                .child(icon("icons/file-types/image.svg", 18.0, theme.text_ghost)),
        };
        card = card.child(div().px(px(12.0)).pt(px(2.0)).pb(px(10.0)).child(frame));
    }

    card
}

/// The message row's context menu. Rebuilt on each open, so availability checks
/// here always reflect the current session state.
#[allow(clippy::too_many_arguments)]
pub(super) fn message_menu_items(
    content: &str,
    chip_copy: Option<ClipboardItem>,
    role: MessageRole,
    user_message_action: Option<UserMessageAction>,
    assistant_message_action: Option<AssistantMessageAction>,
    selection: &TranscriptSelection,
    composer: &Entity<ComposerInput>,
    waku: &gpui::WeakEntity<Waku>,
    offer_speed_reader: bool,
    _cx: &mut App,
) -> Vec<MenuItem> {
    let mut items = Vec::new();

    let selected_text = selection.selection.borrow().selected_text();
    if let Some(selected) = selected_text.as_ref() {
        let copy = selection
            .selection
            .borrow()
            .clipboard_item()
            .unwrap_or_else(|| ClipboardItem::new_string(selected.clone()));
        items.push(
            MenuItem::new(tr!("common.copy_selection"), move |_, cx| {
                cx.write_to_clipboard(copy.clone());
            })
            .shortcut_action(&CopySelection),
        );
        let selected = selected.clone();
        items.push(MenuItem::new(
            tr!("common.search_with_google"),
            move |_, cx| {
                cx.open_url(&crate::browser::search_url(&selected));
            },
        ));
    }

    let copy_content: Rc<str> = Rc::from(content);
    let copied_content = chip_copy
        .clone()
        .unwrap_or_else(|| ClipboardItem::new_string(copy_content.to_string()));
    items.push(MenuItem::new(
        tr!("common.copy_message_title"),
        move |_, cx| {
            cx.write_to_clipboard(copied_content.clone());
        },
    ));

    if role == MessageRole::User && user_message_action.is_none() {
        let composer = composer.clone();
        let edit_content = content.to_owned();
        items.push(MenuItem::new(
            tr!("common.copy_to_composer"),
            move |window, cx| {
                composer.update(cx, |composer, cx| {
                    if let Some(item) = &chip_copy {
                        composer.set_content("", cx);
                        composer.paste_clipboard_item(item, cx);
                    } else {
                        composer.set_content(edit_content.clone(), cx);
                    }
                });
                let focus_handle = composer.read(cx).focus();
                window.focus(&focus_handle, cx);
            },
        ));
    }

    if let Some(code) = fenced_code(content) {
        items.push(MenuItem::new(tr!("common.copy_code"), move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
        }));
    }

    // The experiment opt-in reads through the weak entity; a dead handle —
    // only possible in tests — falls back to enabled since the item's own
    // update call would no-op anyway.
    let speed_reader_enabled = waku
        .upgrade()
        .is_none_or(|waku| waku.read(_cx).state.speed_reader_enabled);
    if offer_speed_reader && speed_reader_enabled {
        let reader_content = copy_content;
        let waku = waku.clone();
        items.push(MenuItem::Separator);
        items.push(MenuItem::new(
            tr!("speed_reader.go_fast"),
            move |window, cx| {
                let source = selected_text
                    .clone()
                    .unwrap_or_else(|| reader_content.to_string());
                let _ = waku.update(cx, |this, cx| {
                    this.open_speed_reader(
                        tr!("speed_reader.agent_response"),
                        source.clone(),
                        window,
                        cx,
                    );
                });
            },
        ));
    }

    // A bot reply can ride the friends channel like a sent file — pick the
    // friend, confirm, and the daemon lands it as a chat on their side.
    if role == MessageRole::Assistant {
        let friends = waku
            .upgrade()
            .map(|waku| {
                let this = waku.read(_cx);
                this.state
                    .friends_enabled
                    .then(|| {
                        this.friends_state
                            .friends
                            .iter()
                            .map(|friend| {
                                (
                                    friend.node_id.clone(),
                                    friends::friend_display_name(friend).to_owned(),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        if !friends.is_empty() {
            items.push(MenuItem::Separator);
            let text = content.to_owned();
            let waku = waku.clone();
            items.push(MenuItem::Submenu {
                label: tr!("friends.send_to_friend").into(),
                value: None,
                items: Rc::new(move |_cx| {
                    friends
                        .iter()
                        .map(|(node_id, name)| {
                            let waku = waku.clone();
                            let node_id = node_id.clone();
                            let name = name.clone();
                            let text = text.clone();
                            MenuItem::new(name.clone(), move |_, cx| {
                                let _ = waku.update(cx, |this, cx| {
                                    this.confirm_send_chat_to_friend(
                                        node_id.clone(),
                                        name.clone(),
                                        text.clone(),
                                        cx,
                                    );
                                });
                            })
                        })
                        .collect()
                }),
            });
        }
    }

    if let Some(action) = user_message_action {
        let waku = waku.clone();
        items.push(MenuItem::Separator);
        items.push(
            MenuItem::new(tr!("session.revert_to_here_title"), move |window, cx| {
                let _ = waku.update(cx, |this, cx| {
                    this.begin_message_edit(action, window, cx);
                });
            })
            .icon("icons/rewind.svg"),
        );
    }

    if let Some(action) = assistant_message_action {
        let waku = waku.clone();
        items.push(MenuItem::Separator);
        items.push(
            MenuItem::new(
                if action.enabled {
                    tr!("session.fork_task_title")
                } else {
                    tr!("session.forking_task_title")
                },
                move |_, cx| {
                    let _ = waku.update(cx, |this, cx| {
                        this.fork_session_from_response(action.session_id, action.turn_count, cx);
                    });
                },
            )
            .icon("icons/fork.svg")
            .disabled(!action.enabled),
        );
    }

    items
}

/// A deliverable page's context menu is the message row's: the published
/// document stands in for the assistant's answer, so selection copy, Search
/// with Google, speed reader, and Send to Friend all act on its text. The
/// row-bound actions — edit, revert, fork — have no message to act on.
pub(super) fn deliverable_menu_items(
    content: &str,
    selection: &TranscriptSelection,
    composer: &Entity<ComposerInput>,
    waku: &gpui::WeakEntity<Waku>,
    cx: &mut App,
) -> Vec<MenuItem> {
    message_menu_items(
        content,
        None,
        MessageRole::Assistant,
        None,
        None,
        selection,
        composer,
        waku,
        !content.trim().is_empty(),
        cx,
    )
}

pub(super) fn fenced_code(content: &str) -> Option<String> {
    let mut code_blocks = Vec::new();
    let mut segments = content.split("```");
    let _ = segments.next();
    while let Some(fenced) = segments.next() {
        let (language, code) = fenced
            .split_once('\n')
            .map(|(language, code)| (language.trim(), code))
            .unwrap_or(("", fenced));
        let code = if language.is_empty() && !fenced.contains('\n') {
            fenced
        } else {
            code
        };
        if !code.trim().is_empty() {
            code_blocks.push(code.trim_end().to_owned());
        }
        let _ = segments.next();
    }
    (!code_blocks.is_empty()).then(|| code_blocks.join("\n\n"))
}

pub(super) fn activity_summary<'a>(
    activities: impl IntoIterator<Item = &'a ActivityItem>,
) -> String {
    let mut running = false;
    let mut counts: Vec<(ActivityKind, usize)> = Vec::new();
    for activity in activities {
        running |= !activity.complete && !activity.failed;
        if let Some(entry) = counts.iter_mut().find(|(kind, _)| *kind == activity.kind) {
            entry.1 += 1;
        } else {
            counts.push((activity.kind, 1));
        }
    }
    let parts = counts
        .into_iter()
        .map(|(kind, count)| {
            let (singular, plural) = activity_noun(kind);
            let noun = if count == 1 { singular } else { plural };
            let amount = tr!("activity.count", count = count, activity = noun);
            if running {
                return amount;
            }
            match kind {
                ActivityKind::FileRead if count == 1 => tr!("activity.group_read_one"),
                ActivityKind::FileRead => tr!("activity.group_read", count = count),
                ActivityKind::FileChange if count == 1 => tr!("activity.group_edited_one"),
                ActivityKind::FileChange => tr!("activity.group_edited", count = count),
                ActivityKind::Command
                | ActivityKind::Tool
                | ActivityKind::FileSearch
                | ActivityKind::Search => {
                    tr!("activity.ran", activities = amount)
                }
                _ => amount,
            }
        })
        .collect::<Vec<_>>();
    if running {
        tr!("activity.running", activities = parts.join(" · "))
    } else {
        parts.join(" · ")
    }
}

pub(super) fn activity_group_is_live(
    live_turn: bool,
    latest_block: bool,
    after_message: usize,
    message_count: usize,
) -> bool {
    live_turn && latest_block && after_message == message_count
}

pub(super) fn live_activity_item<'a>(
    activities: impl DoubleEndedIterator<Item = &'a ActivityItem> + Clone,
    live_reasoning_id: Option<Uuid>,
) -> Option<&'a ActivityItem> {
    activities
        .clone()
        .rev()
        .find(|item| item.reasoning.is_none() && !item.complete && !item.failed)
        .or_else(|| {
            activities
                .clone()
                .rev()
                .find(|item| Some(item.id) == live_reasoning_id)
        })
        .or_else(|| activities.rev().next())
}

#[cfg(test)]
pub(super) fn activity_header_title(
    activities: &[ActivityItem],
    live_group: bool,
    live_reasoning_id: Option<Uuid>,
) -> String {
    if live_group && let Some(activity) = live_activity_item(activities.iter(), live_reasoning_id) {
        return compact_live_activity_title(activity);
    }
    activity_summary(activities)
}

/// A deliberately conservative program preview. Quoted commands, shell
/// wrappers and compound expressions use the generic label and keep their
/// exact command in the detail row.
pub(super) fn live_command_program(command: &str) -> Option<&str> {
    let command = command.trim();
    if let Some(argument) = shell_command_argument(command) {
        let script = argument.strip_prefix('\'')?.strip_suffix('\'')?;
        if script.contains('\'') {
            return None;
        }
        return simple_command_program(script);
    }
    simple_command_program(command)
}

fn shell_command_argument(command: &str) -> Option<&str> {
    let blanks = [' ', '\t'];
    let (executable, arguments) = command.trim().split_once(blanks)?;
    let shell = executable.rsplit('/').next()?;
    let (flags, argument) = arguments.trim_start_matches(blanks).split_once(blanks)?;
    (matches!(shell, "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh")
        && matches!(flags, "-c" | "-lc" | "-ic" | "-ilc"))
    .then(|| argument.trim_start_matches(blanks))
}

fn command_script_preview(command: &str) -> Option<String> {
    let argument = shell_command_argument(command)?;
    if argument.contains(['\n', '\r']) {
        return None;
    }
    // Only unwrap one literal shell argument. Keep the original when the
    // wrapper has extra arguments or the outer shell could expand the text.
    if let Some(script) = argument
        .strip_prefix('\'')
        .and_then(|script| script.strip_suffix('\''))
        && script.split("'\\''").all(|part| !part.contains('\''))
        && !script.trim().is_empty()
    {
        return Some(crate::model::truncate_chars(
            &script.replace("'\\''", "'"),
            240,
        ));
    }
    let script = argument.strip_prefix('"')?.strip_suffix('"')?;
    (!script.contains(['"', '\\', '$', '`', '!']) && !script.trim().is_empty())
        .then(|| crate::model::truncate_chars(script, 240))
}

fn simple_command_program(command: &str) -> Option<&str> {
    if command.contains(['|', '&', ';', '<', '>', '\n', '\r', '`']) {
        return None;
    }
    let executable = command.split_whitespace().next()?;
    let program = executable.rsplit('/').next()?;
    if !executable
        .bytes()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'/' | b'.' | b'_' | b'-' | b'+'))
        || program.is_empty()
        || matches!(
            program,
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "dash"
                | "ksh"
                | "env"
                | "sudo"
                | "command"
                | "exec"
                | "time"
                | "nohup"
        )
    {
        return None;
    }
    Some(program)
}

pub(super) fn compact_live_activity_title(activity: &ActivityItem) -> String {
    if let Some(reasoning) = activity.reasoning.as_ref() {
        let preview: String = reasoning
            .content
            .trim_start()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect();
        if !preview.trim().is_empty() {
            return preview;
        }
        return reasoning_activity_title(reasoning, !activity.complete && !activity.failed);
    }
    if activity.kind != ActivityKind::Command || activity.failed {
        return activity_display_title(activity);
    }
    if let Some(description) = activity
        .display_description
        .as_deref()
        .filter(|label| !label.trim().is_empty())
    {
        return if activity.complete {
            description.to_owned()
        } else {
            tr!(
                "activity.running_command_description",
                description = description
            )
        };
    }
    let Some(command) = activity.display_target.as_deref() else {
        return activity_display_title(activity);
    };
    match (activity.complete, live_command_program(command)) {
        (false, Some(program)) => tr!("activity.running_named_command", command = program),
        (true, Some(program)) => tr!("activity.ran_named_command", command = program),
        (false, None) => tr!("activity.running_command"),
        (true, None) => tr!("activity.ran_command"),
    }
}

fn tool_name_leaf(name: &str) -> &str {
    let name = name.trim();
    let leaf = name.rsplit("__").next().unwrap_or(name);
    leaf.rsplit([':', '.', '/']).next().unwrap_or(leaf)
}

pub(super) fn is_ask_user_question(activity: &ActivityItem) -> bool {
    activity.kind == ActivityKind::Tool
        && [activity.tool_name.as_deref(), Some(activity.title.as_str())]
            .into_iter()
            .flatten()
            .map(tool_name_leaf)
            .any(|name| {
                [
                    "AskUserQuestion",
                    "ask_user_question",
                    "ask-user-question",
                    "ask user question",
                    "request_user_input",
                    "request_user_input_async",
                ]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
            })
}

fn humanize_tool_name(name: &str) -> String {
    let name = name.trim();
    if name.chars().any(char::is_whitespace) {
        return name.to_owned();
    }

    let leaf = tool_name_leaf(name);
    let characters = leaf.chars().collect::<Vec<_>>();
    let mut display = String::with_capacity(leaf.len() + 4);
    for (index, character) in characters.iter().copied().enumerate() {
        if matches!(character, '_' | '-') {
            if !display.ends_with(' ') {
                display.push(' ');
            }
            continue;
        }
        let previous = index.checked_sub(1).and_then(|index| characters.get(index));
        let next = characters.get(index + 1);
        let starts_word = character.is_ascii_uppercase()
            && previous.is_some_and(|previous| {
                previous.is_ascii_lowercase()
                    || previous.is_ascii_digit()
                    || (previous.is_ascii_uppercase()
                        && next.is_some_and(|next| next.is_ascii_lowercase()))
            });
        if starts_word && !display.ends_with(' ') {
            display.push(' ');
        }
        display.push(character);
    }

    let display = display.trim();
    let mut characters = display.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
        .unwrap_or_else(|| tr!("activity.tool"))
}

fn activity_tool_display_name(activity: &ActivityItem) -> String {
    if is_ask_user_question(activity) {
        return tr!("activity.ask_questions");
    }
    if let Some(target) = activity
        .display_target
        .as_deref()
        .map(str::trim)
        .filter(|target| !target.is_empty())
    {
        return target.to_owned();
    }
    if !crate::model::is_generic_activity_title(activity.kind, &activity.title) {
        return humanize_tool_name(&activity.title);
    }
    tr!("activity.tool")
}

pub(super) fn activity_display_title(activity: &ActivityItem) -> String {
    use crate::model::ActivityKind;

    // A daemon-composed keyed label (e.g. "Searching for %{query}") renders in
    // this client's locale before any kind-label heuristic runs.
    if let Some(i18n) = &activity.title_i18n {
        return i18n.render();
    }
    match activity.kind {
        ActivityKind::FileChange => {
            let subject = match activity.file_changes.as_slice() {
                [change] => Some(change.display_name().to_owned()),
                changes if !changes.is_empty() => {
                    Some(tr!("activity.file_count", count = changes.len()))
                }
                _ => None,
            };
            if subject.is_none()
                && !crate::model::is_generic_activity_title(activity.kind, &activity.title)
            {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed, subject) {
                (false, _, Some(file)) => tr!("activity.editing_named_file", file = file),
                (true, false, Some(file)) => tr!("activity.edited_named_file", file = file),
                (true, true, Some(file)) => tr!("activity.edit_failed_named_file", file = file),
                (false, _, None) => tr!("activity.editing_files"),
                (true, false, None) => tr!("activity.edited_files"),
                (true, true, None) => tr!("activity.edit_failed"),
            }
        }
        ActivityKind::FileRead => {
            let file = activity.display_target.as_deref().map(activity_path_name);
            if file.is_none()
                && !crate::model::is_generic_activity_title(activity.kind, &activity.title)
            {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed, file) {
                (false, _, Some(file)) => tr!("activity.reading_named_file", file = file),
                (true, false, Some(file)) => tr!("activity.read_named_file", file = file),
                (true, true, Some(file)) => tr!("activity.read_named_file_failed", file = file),
                (false, _, None) => tr!("activity.reading_file"),
                (true, false, None) => tr!("activity.read_file_completed"),
                (true, true, None) => tr!("activity.read_file_failed"),
            }
        }
        ActivityKind::FileSearch => {
            let query = activity.display_target.as_deref();
            if query.is_none()
                && !crate::model::is_generic_activity_title(activity.kind, &activity.title)
            {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed, query) {
                (false, _, Some(query)) => tr!("activity.searching_files_for", query = query),
                (true, false, Some(query)) => tr!("activity.searched_files_for", query = query),
                (true, true, Some(query)) => tr!("activity.file_search_failed_for", query = query),
                (false, _, None) => tr!("activity.searching_files"),
                (true, false, None) => tr!("activity.searched_files"),
                (true, true, None) => tr!("activity.file_search_failed"),
            }
        }
        ActivityKind::FileList => {
            let directory = activity.display_target.as_deref().map(activity_path_name);
            if directory.is_none()
                && !crate::model::is_generic_activity_title(activity.kind, &activity.title)
            {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed, directory) {
                (false, _, Some(directory)) => {
                    tr!("activity.listing_files_in", directory = directory)
                }
                (true, false, Some(directory)) => {
                    tr!("activity.listed_files_in", directory = directory)
                }
                (true, true, Some(directory)) => {
                    tr!("activity.file_list_failed_in", directory = directory)
                }
                (false, _, None) => tr!("activity.listing_files"),
                (true, false, None) => tr!("activity.listed_files"),
                (true, true, None) => tr!("activity.file_list_failed"),
            }
        }
        ActivityKind::Command => {
            if let Some(description) = activity.display_description.as_deref() {
                return match (activity.complete, activity.failed) {
                    (false, _) => {
                        tr!(
                            "activity.running_described_command",
                            description = description
                        )
                    }
                    (true, false) => {
                        tr!("activity.ran_described_command", description = description)
                    }
                    (true, true) => {
                        tr!(
                            "activity.described_command_failed",
                            description = description
                        )
                    }
                };
            }
            if let Some(command) = activity.display_target.as_deref() {
                return match (activity.complete, activity.failed) {
                    (false, _) => tr!("activity.running_named_command", command = command),
                    (true, false) => tr!("activity.ran_named_command", command = command),
                    (true, true) => tr!("activity.named_command_failed", command = command),
                };
            }
            if !crate::model::is_generic_activity_title(activity.kind, &activity.title) {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed) {
                (false, _) => tr!("activity.running_command"),
                (true, false) => tr!("activity.ran_command"),
                (true, true) => tr!("activity.command_failed"),
            }
        }
        ActivityKind::Search => {
            if let Some(query) = activity.display_target.as_deref() {
                return match (activity.complete, activity.failed) {
                    (false, _) => tr!("activity.searching_web_for", query = query),
                    (true, false) => tr!("activity.searched_web_for", query = query),
                    (true, true) => tr!("activity.web_search_failed_for", query = query),
                };
            }
            if ActivityKind::from_tool_name(&activity.title) == ActivityKind::Search {
                return match (activity.complete, activity.failed) {
                    (false, _) => tr!("activity.searching_web"),
                    (true, false) => tr!("activity.searched_the_web"),
                    (true, true) => tr!("activity.web_search_failed"),
                };
            }
            activity.title.clone()
        }
        ActivityKind::Plan => {
            if !crate::model::is_generic_activity_title(activity.kind, &activity.title) {
                return activity.title.clone();
            }
            match (activity.complete, activity.failed) {
                (false, _) => tr!("activity.updating_plan"),
                (true, false) => tr!("activity.updated_plan"),
                (true, true) => tr!("activity.plan_update_failed"),
            }
        }
        ActivityKind::Tool => activity_tool_display_name(activity),
        ActivityKind::ProjectMap | ActivityKind::Reasoning => activity.title.clone(),
    }
}

pub(super) fn activity_action_label(activity: &ActivityItem) -> String {
    use crate::model::ActivityKind;

    match activity.kind {
        ActivityKind::Reasoning => tr!("activity.action_think"),
        ActivityKind::Command => tr!("activity.action_run"),
        ActivityKind::FileChange => tr!("activity.action_edit"),
        ActivityKind::FileRead => tr!("activity.action_read"),
        ActivityKind::FileSearch | ActivityKind::Search => tr!("activity.action_search"),
        ActivityKind::FileList => tr!("activity.action_list"),
        ActivityKind::Plan => tr!("activity.action_plan"),
        ActivityKind::Tool if is_ask_user_question(activity) => tr!("activity.ask_questions"),
        ActivityKind::Tool => tr!("activity.tool"),
        ActivityKind::ProjectMap => tr!("project_map.action_label"),
    }
}

pub(super) fn activity_row_detail(activity: &ActivityItem, reasoning_live: bool) -> String {
    use crate::model::ActivityKind;

    let custom_title = || {
        (!crate::model::is_generic_activity_title(activity.kind, &activity.title))
            .then(|| activity.title.clone())
    };
    match activity.kind {
        ActivityKind::Reasoning => activity.reasoning.as_ref().map_or_else(
            || activity.title.clone(),
            |reasoning| reasoning_activity_title(reasoning, reasoning_live),
        ),
        ActivityKind::Command => activity
            .display_description
            .clone()
            .or_else(|| {
                activity
                    .arguments
                    .as_deref()
                    .or(activity.display_target.as_deref())
                    .and_then(command_script_preview)
            })
            .or_else(|| activity.display_target.clone())
            .or_else(custom_title)
            .unwrap_or_default(),
        ActivityKind::FileChange => match activity.file_changes.as_slice() {
            [change] => change.display_name().to_owned(),
            changes if !changes.is_empty() => {
                tr!("activity.file_count", count = changes.len())
            }
            _ => custom_title().unwrap_or_default(),
        },
        ActivityKind::FileRead | ActivityKind::FileList => activity
            .display_target
            .as_deref()
            .map(activity_path_name)
            .or_else(custom_title)
            .unwrap_or_default(),
        ActivityKind::FileSearch => activity_display_title(activity),
        ActivityKind::Search => activity.display_target.as_deref().map_or_else(
            || custom_title().unwrap_or_default(),
            |query| tr!("activity.search_for", query = query),
        ),
        ActivityKind::Plan => custom_title().unwrap_or_default(),
        ActivityKind::Tool if is_ask_user_question(activity) => String::new(),
        ActivityKind::Tool => {
            let has_name = activity
                .display_target
                .as_deref()
                .is_some_and(|target| !target.trim().is_empty())
                || !crate::model::is_generic_activity_title(activity.kind, &activity.title);
            has_name
                .then(|| activity_tool_display_name(activity))
                .unwrap_or_default()
        }
        // The title already says files and tokens; the map itself lives in
        // the disclosure's detail section.
        ActivityKind::ProjectMap => String::new(),
    }
}

pub(super) fn reasoning_activity_title(reasoning: &ReasoningBlock, live: bool) -> String {
    if live {
        tr!("transcript.thinking")
    } else {
        tr!(
            "transcript.thought_for",
            duration = format_worked_duration(
                reasoning
                    .finished_at_ms
                    .saturating_sub(reasoning.started_at_ms)
                    .div_ceil(1000)
                    .max(1)
            )
        )
    }
}

fn activity_path_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// Whether this activity's expanded view shows a diff instead of the tool
/// arguments that produced it.
pub(super) fn activity_shows_diff(activity: &ActivityItem) -> bool {
    activity.kind == ActivityKind::FileChange
        && activity
            .file_changes
            .iter()
            .any(|change| change.diff.is_some())
}

pub(super) fn activity_file_change_stats(activity: &ActivityItem) -> Option<(u64, u64)> {
    if activity.kind != crate::model::ActivityKind::FileChange
        || !activity.complete
        || activity.failed
        || activity.file_changes.is_empty()
    {
        return None;
    }
    let additions = activity
        .file_changes
        .iter()
        .map(|change| change.additions)
        .sum::<Option<u64>>()?;
    let deletions = activity
        .file_changes
        .iter()
        .map(|change| change.deletions)
        .sum::<Option<u64>>()?;
    Some((additions, deletions))
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum ActivityDisclosureSectionKind {
    McpServer,
    ToolName,
    Command,
    Arguments,
    Output,
    Detail,
}

impl ActivityDisclosureSectionKind {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::McpServer => "mcp-server",
            Self::ToolName => "tool-name",
            Self::Command => "command",
            Self::Arguments => "arguments",
            Self::Output => "output",
            Self::Detail => "detail",
        }
    }

    pub(super) fn label(self) -> Option<String> {
        match self {
            Self::McpServer => Some(tr!("activity.mcp_server")),
            Self::ToolName => Some(tr!("activity.tool_name")),
            Self::Command => Some(tr!("activity.command_detail")),
            Self::Arguments => Some(tr!("activity.arguments")),
            Self::Output => Some(tr!("activity.output")),
            Self::Detail => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ActivityDisclosureSection {
    pub(super) kind: ActivityDisclosureSectionKind,
    pub(super) content: String,
}

pub(super) fn activity_disclosure_sections(
    activity: &ActivityItem,
) -> Vec<ActivityDisclosureSection> {
    let mut sections = Vec::new();
    for (kind, content) in [
        (
            ActivityDisclosureSectionKind::McpServer,
            activity.mcp_server.as_deref(),
        ),
        (
            ActivityDisclosureSectionKind::ToolName,
            activity.tool_name.as_deref(),
        ),
    ] {
        if let Some(content) = content.map(str::trim).filter(|content| !content.is_empty()) {
            sections.push(ActivityDisclosureSection {
                kind,
                content: content.to_owned(),
            });
        }
    }
    let metadata_count = sections.len();
    if activity.kind == ActivityKind::Command {
        if let Some(command) = activity
            .arguments
            .as_deref()
            .or(activity.display_target.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            sections.push(ActivityDisclosureSection {
                kind: ActivityDisclosureSectionKind::Command,
                content: command.to_owned(),
            });
        }
        if let Some(output) = activity
            .output
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let truncated = if activity.output_truncated {
                tr!("activity.output_truncated")
            } else {
                String::new()
            };
            sections.push(ActivityDisclosureSection {
                kind: ActivityDisclosureSectionKind::Output,
                content: format!("{output}{truncated}"),
            });
        } else if !activity.image_urls.is_empty() {
            sections.push(ActivityDisclosureSection {
                kind: ActivityDisclosureSectionKind::Output,
                content: String::new(),
            });
        }
        return sections;
    }
    // An edit renders as a diff, which says everything the raw arguments would
    // and reads. What the tool replied is only worth the room when it failed.
    let shows_diff = activity_shows_diff(activity);
    if let Some(arguments) = activity
        .arguments
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .filter(|_| !shows_diff)
    {
        sections.push(ActivityDisclosureSection {
            kind: ActivityDisclosureSectionKind::Arguments,
            content: arguments.to_owned(),
        });
    }
    if let Some(output) = activity
        .output
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .filter(|_| !shows_diff || activity.failed)
    {
        let truncated = if activity.output_truncated {
            tr!("activity.output_truncated")
        } else {
            String::new()
        };
        sections.push(ActivityDisclosureSection {
            kind: ActivityDisclosureSectionKind::Output,
            content: format!("{output}{truncated}"),
        });
    } else if !activity.image_urls.is_empty() {
        sections.push(ActivityDisclosureSection {
            kind: ActivityDisclosureSectionKind::Output,
            content: String::new(),
        });
    }
    if sections.len() == metadata_count
        && let Some(detail) = activity
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        sections.push(ActivityDisclosureSection {
            kind: ActivityDisclosureSectionKind::Detail,
            content: detail.to_owned(),
        });
    }
    sections
}

pub(super) fn activity_preview(activity: &ActivityItem) -> String {
    let detail = activity.detail.as_deref().unwrap_or_default().trim();
    if detail.eq_ignore_ascii_case("failed")
        && let Some(output) = activity.output.as_deref()
        && let Some(first_line) = output.lines().find(|line| !line.trim().is_empty())
    {
        return first_line.trim().to_owned();
    }
    if (detail.is_empty() || detail.eq_ignore_ascii_case("failed"))
        && !activity.image_urls.is_empty()
    {
        return tr!("activity.image_output");
    }
    detail.to_owned()
}

#[cfg(test)]
mod message_time_tests {
    use super::*;
    use chrono::TimeZone;

    /// Test-only rendering of disclosure sections into plain text; production
    /// renders them interactively via [`activity_disclosure_sections`].
    fn activity_disclosure_text(activity: &ActivityItem) -> Option<String> {
        let sections = activity_disclosure_sections(activity);
        (!sections.is_empty()).then(|| {
            sections
                .into_iter()
                .map(
                    |section| match (section.kind.label(), section.content.is_empty()) {
                        (Some(label), false) => format!("{label}\n{}", section.content),
                        (Some(label), true) => label.to_owned(),
                        (None, _) => section.content,
                    },
                )
                .collect::<Vec<_>>()
                .join("\n\n")
        })
    }

    fn local_datetime(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .single()
            .expect("test date should be valid in the local timezone")
    }

    fn unix_seconds(timestamp: DateTime<Local>) -> u64 {
        timestamp
            .timestamp()
            .try_into()
            .expect("test date should have a positive Unix timestamp")
    }

    #[test]
    fn response_footer_shows_estimated_tokens_per_second() {
        let mut message = Message::new(MessageRole::Assistant, "a".repeat(40));
        message.created_at = 10;
        assert_eq!(response_tokens_per_second(&message, 12), Some(5));
        assert_eq!(response_tokens_per_second(&message, 10), Some(10));
        assert_eq!(
            response_tokens_per_second(&Message::new(MessageRole::User, "a".repeat(40)), 12),
            None
        );
    }

    #[test]
    fn message_time_includes_calendar_context_for_older_messages() {
        let now = local_datetime(2026, 8, 9, 16, 0); // Sunday

        assert_eq!(
            format_message_time_at(unix_seconds(local_datetime(2026, 8, 9, 9, 5)), now),
            "9:05 AM"
        );
        assert_eq!(
            format_message_time_at(unix_seconds(local_datetime(2026, 8, 8, 17, 0)), now),
            "Yesterday 5:00 PM"
        );
        assert_eq!(
            format_message_time_at(unix_seconds(local_datetime(2026, 8, 7, 13, 12)), now),
            "Friday 1:12 PM"
        );
        assert_eq!(
            format_message_time_at(unix_seconds(local_datetime(2026, 5, 12, 23, 0)), now),
            "May 12th, 11:00 PM"
        );
        assert_eq!(
            format_message_time_at(unix_seconds(local_datetime(2024, 8, 4, 11, 0)), now),
            "Aug 4th 2024, 11:00 AM"
        );
    }

    #[test]
    fn message_time_uses_correct_ordinal_suffixes() {
        let now = local_datetime(2026, 8, 9, 16, 0);

        for (day, suffix) in [
            (1, "st"),
            (2, "nd"),
            (3, "rd"),
            (11, "th"),
            (12, "th"),
            (13, "th"),
            (21, "st"),
        ] {
            let formatted =
                format_message_time_at(unix_seconds(local_datetime(2026, 5, day, 9, 0)), now);
            assert!(formatted.starts_with(&format!("May {day}{suffix},")));
        }
    }

    #[test]
    fn activity_disclosure_distinguishes_mcp_identity_from_the_title() {
        let activity = ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "List running apps via CUA",
            None,
            true,
        )
        .with_tool_name(Some("js"))
        .with_mcp_server(Some("goddard_js_repl"))
        .with_arguments(Some("{}".into()));
        assert_eq!(
            activity_display_title(&activity),
            "List running apps via CUA"
        );
        assert_eq!(
            activity_disclosure_sections(&activity),
            vec![
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::McpServer,
                    content: "goddard_js_repl".into()
                },
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::ToolName,
                    content: "js".into()
                },
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Arguments,
                    content: "{}".into()
                },
            ]
        );

        let regular = ActivityItem::new(
            None,
            crate::model::ActivityKind::Tool,
            "Read notes",
            Some("Could not read notes".into()),
            true,
        )
        .with_tool_name(Some("read_file"));
        assert_eq!(
            activity_disclosure_sections(&regular),
            vec![
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::ToolName,
                    content: "read_file".into()
                },
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Detail,
                    content: "Could not read notes".into()
                },
            ]
        );
    }

    #[test]
    fn activity_disclosure_keeps_arguments_and_output() {
        let activity = ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "Use Helium",
            Some("failed".into()),
            true,
        )
        .with_arguments(Some("{\n  \"actions\": []\n}".into()))
        .with_output(Some("Computer Use helper closed its session".into()))
        .with_failed(true);

        assert_eq!(
            activity_disclosure_sections(&activity),
            vec![
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Arguments,
                    content: "{\n  \"actions\": []\n}".into(),
                },
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Output,
                    content: "Computer Use helper closed its session".into(),
                },
            ]
        );
        assert_eq!(
            activity_disclosure_text(&activity).as_deref(),
            Some(
                "Arguments\n{\n  \"actions\": []\n}\n\nOutput\nComputer Use helper closed its session"
            )
        );
        assert_eq!(
            activity_preview(&activity),
            "Computer Use helper closed its session"
        );

        let image_only = ActivityItem::new(
            Some("tool-2".into()),
            crate::model::ActivityKind::Tool,
            "Screenshot",
            None,
            true,
        )
        .with_image_urls(vec!["data:image/png;base64,aGVsbG8=".into()]);
        assert_eq!(
            activity_disclosure_text(&image_only).as_deref(),
            Some("Output")
        );
        assert_eq!(activity_preview(&image_only), "Image output");
    }

    #[test]
    fn command_disclosure_shows_only_the_command_and_output() {
        let activity = ActivityItem::new(
            Some("command-1".into()),
            crate::model::ActivityKind::Command,
            "bash",
            Some("Completed".into()),
            true,
        )
        .with_arguments(Some(
            r#"{"command":"git status --short","description":"Check status"}"#.into(),
        ))
        .with_output(Some("clean".into()));

        assert_eq!(
            activity_disclosure_sections(&activity),
            vec![
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Command,
                    content: "git status --short".into(),
                },
                ActivityDisclosureSection {
                    kind: ActivityDisclosureSectionKind::Output,
                    content: "clean".into(),
                },
            ]
        );
        assert_eq!(
            activity_disclosure_text(&activity).as_deref(),
            Some("Command\ngit status --short\n\nOutput\nclean")
        );
    }

    #[test]
    fn activity_display_title_prefers_the_human_facing_tool_argument() {
        let titled = ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "Js",
            None,
            true,
        )
        .with_arguments(Some(
            r#"{"title":"Inspect Helium browser","code":"sky.get_app_state()"}"#.into(),
        ));
        let untitled = ActivityItem::new(
            Some("tool-2".into()),
            crate::model::ActivityKind::Tool,
            "Js",
            None,
            true,
        )
        .with_arguments(Some(r#"{"code":"sky.list_apps()"}"#.into()));

        assert_eq!(activity_display_title(&titled), "Inspect Helium browser");
        assert_eq!(activity_display_title(&untitled), "Js");
    }

    #[test]
    fn generic_tool_rows_keep_a_humanized_provider_name() {
        let named = ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "mcp__threads__create_thread",
            None,
            true,
        );
        let unnamed = ActivityItem::new(
            Some("tool-2".into()),
            crate::model::ActivityKind::Tool,
            "Tool",
            None,
            true,
        );

        assert_eq!(activity_action_label(&named), "Tool");
        assert_eq!(activity_row_detail(&named, false), "Create thread");
        assert_eq!(activity_display_title(&named), "Create thread");
        assert_eq!(activity_action_label(&unnamed), "Tool");
        assert_eq!(activity_row_detail(&unnamed, false), "");
    }

    #[test]
    fn ask_user_question_has_a_purpose_specific_label() {
        let activity = ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "AskUserQuestion",
            None,
            true,
        )
        .with_arguments(Some(r#"{"questions":[]}"#.into()));

        assert_eq!(activity_action_label(&activity), "Ask questions");
        assert_eq!(activity_row_detail(&activity, false), "");
        assert_eq!(activity_display_title(&activity), "Ask questions");
    }

    #[test]
    fn live_command_program_uses_a_plain_program_and_leaves_shell_expressions_for_details() {
        assert_eq!(
            live_command_program("/usr/bin/git status --short"),
            Some("git")
        );
        assert_eq!(live_command_program("rg 'two words' src"), Some("rg"));
        assert_eq!(
            live_command_program("/bin/zsh -lc 'git status'"),
            Some("git")
        );
        for command in [
            "bash -lc 'git status | head'",
            "cd repo && git status",
            "GIT_DIR=.git git status",
            "'/path with spaces/git' status",
            "git status | head",
            "",
        ] {
            assert_eq!(live_command_program(command), None, "{command}");
        }
    }

    #[test]
    fn command_row_previews_the_script_and_keeps_the_full_invocation_in_details() {
        for (command, preview) in [
            ("/bin/zsh -lc 'git status --short'", "git status --short"),
            (
                r#"/bin/bash -c 'printf '\''a  b'\'' | tee out > log'"#,
                "printf 'a  b' | tee out > log",
            ),
            (r#"/bin/zsh -lc "git status | head""#, "git status | head"),
            (
                r#"/bin/bash -c 'echo "$1"' sh value"#,
                r#"/bin/bash -c 'echo "$1"' sh value"#,
            ),
            (
                r#"/bin/zsh -lc "echo $HOME""#,
                r#"/bin/zsh -lc "echo $HOME""#,
            ),
        ] {
            let activity = ActivityItem::new(None, ActivityKind::Command, "Run", None, false)
                .with_arguments(Some(command.to_owned()));
            assert_eq!(activity_row_detail(&activity, false), preview);
            assert!(
                activity_disclosure_sections(&activity)
                    .iter()
                    .any(|section| {
                        section.kind == ActivityDisclosureSectionKind::Command
                            && section.content == command
                    })
            );
        }
    }

    #[test]
    fn activity_header_summarizes_only_after_the_group_leaves_the_live_tail() {
        let reasoning = ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Inspecting history".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        );
        let command = ActivityItem::new(
            Some("command-1".into()),
            crate::model::ActivityKind::Command,
            "bash",
            None,
            false,
        )
        .with_arguments(Some(
            serde_json::json!({"command": "git log --oneline -15"}).to_string(),
        ));
        let mut activities = vec![reasoning, command];

        assert_eq!(
            activity_header_title(&activities, true, None),
            "Running git"
        );
        assert!(activity_group_is_live(true, true, 1, 1));
        let mut later = activities[1].clone();
        later.complete = true;
        later.display_target = Some("cargo check".into());
        activities.push(later);
        assert_eq!(
            activity_header_title(&activities, true, None),
            "Running git"
        );
        activities.pop();
        activities[1].complete = true;
        assert_eq!(activity_header_title(&activities, true, None), "Ran git");
        assert!(!activity_group_is_live(true, true, 1, 2));
        assert_eq!(
            activity_header_title(&activities, false, None),
            "1 thought · Ran 1 command"
        );
        assert!(!activity_group_is_live(true, false, 1, 1));
        assert!(!activity_group_is_live(false, true, 1, 1));
        assert_eq!(activity_action_label(&activities[1]), "Run");
        assert_eq!(
            activity_row_detail(&activities[1], false),
            "git log --oneline -15"
        );
    }

    #[test]
    fn file_edit_title_and_stats_follow_the_activity_state() {
        let mut activity = ActivityItem::new(
            Some("edit-1".into()),
            crate::model::ActivityKind::FileChange,
            "apply_patch",
            None,
            false,
        )
        .with_arguments(Some(
            serde_json::json!({
                "patch": "*** Begin Patch\n*** Update File: /tmp/waku/src/app.rs\n@@\n-old\n+new\n+more\n*** End Patch"
            })
            .to_string(),
        ));

        assert_eq!(activity_display_title(&activity), "Editing app.rs");
        assert_eq!(activity_file_change_stats(&activity), None);

        activity.complete = true;
        assert_eq!(activity_display_title(&activity), "Edited app.rs");
        assert_eq!(activity_file_change_stats(&activity), Some((2, 1)));

        activity.failed = true;
        assert_eq!(activity_display_title(&activity), "Failed to edit app.rs");
        assert_eq!(activity_file_change_stats(&activity), None);
    }

    #[test]
    fn multi_file_edits_use_a_compact_count() {
        let activity = ActivityItem::new(
            Some("edit-2".into()),
            crate::model::ActivityKind::FileChange,
            "apply_patch",
            None,
            true,
        )
        .with_arguments(Some(
            serde_json::json!({
                "patch": "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n*** Update File: src/b.rs\n@@\n-c\n+d\n*** End Patch"
            })
            .to_string(),
        ));

        assert_eq!(activity_display_title(&activity), "Edited 2 files");
        assert_eq!(activity_file_change_stats(&activity), Some((2, 2)));
    }

    #[test]
    fn file_tool_titles_include_the_target_and_state() {
        let mut read = ActivityItem::new(
            Some("read-1".into()),
            crate::model::ActivityKind::FileRead,
            "read",
            None,
            false,
        )
        .with_arguments(Some(
            serde_json::json!({"filePath": "/tmp/waku/src/model.rs"}).to_string(),
        ));
        assert_eq!(activity_display_title(&read), "Reading model.rs");
        read.complete = true;
        assert_eq!(activity_display_title(&read), "Read model.rs");
        read.failed = true;
        assert_eq!(activity_display_title(&read), "Failed to read model.rs");

        let search = ActivityItem::new(
            Some("grep-1".into()),
            crate::model::ActivityKind::FileSearch,
            "grep",
            None,
            true,
        )
        .with_arguments(Some(
            serde_json::json!({"pattern": "ActivityKind"}).to_string(),
        ));
        assert_eq!(
            activity_display_title(&search),
            "Searched files for ActivityKind"
        );

        let list = ActivityItem::new(
            Some("list-1".into()),
            crate::model::ActivityKind::FileList,
            "ls",
            None,
            false,
        )
        .with_arguments(Some(
            serde_json::json!({"path": "/tmp/waku/src"}).to_string(),
        ));
        assert_eq!(activity_display_title(&list), "Listing files in src");

        let custom = ActivityItem::new(
            Some("read-2".into()),
            crate::model::ActivityKind::FileRead,
            "Inspect generated manifest",
            None,
            true,
        );
        assert_eq!(
            activity_display_title(&custom),
            "Inspect generated manifest"
        );
    }

    #[test]
    fn command_web_search_and_plan_titles_include_their_state() {
        let mut command = ActivityItem::new(
            Some("command-1".into()),
            crate::model::ActivityKind::Command,
            "bash",
            None,
            true,
        )
        .with_arguments(Some(
            serde_json::json!({
                "description": "Run focused tests",
                "command": "cargo test activity"
            })
            .to_string(),
        ));
        assert_eq!(
            activity_display_title(&command),
            "Ran command: Run focused tests"
        );
        command.complete = false;
        assert_eq!(
            activity_display_title(&command),
            "Running command: Run focused tests"
        );

        let web_search = ActivityItem::new(
            Some("search-1".into()),
            crate::model::ActivityKind::Search,
            "web_search",
            None,
            true,
        )
        .with_arguments(Some(serde_json::json!({"query": "Waku GPUI"}).to_string()));
        assert_eq!(
            activity_display_title(&web_search),
            "Searched the web for Waku GPUI"
        );

        let plan = ActivityItem::new(
            Some("plan-1".into()),
            crate::model::ActivityKind::Plan,
            "update_plan",
            None,
            false,
        );
        assert_eq!(activity_display_title(&plan), "Updating plan");
    }

    /// A deliverable page borrows the assistant message's menu: document copy
    /// and speed reader ride on its content; the message-bound edit, revert,
    /// and fork actions have no row to act on and stay out.
    #[gpui::test]
    fn deliverable_menu_items_mirror_the_assistant_message_menu(cx: &mut gpui::TestAppContext) {
        struct ComposerHarness {
            composer: Entity<ComposerInput>,
        }
        impl gpui::Render for ComposerHarness {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                div()
            }
        }
        let (harness, cx) = cx.add_window_view(|window, cx| ComposerHarness {
            composer: cx.new(|cx| ComposerInput::new(window, cx)),
        });
        let composer = cx.read_entity(&harness, |harness, _| harness.composer.clone());
        let selection = TranscriptSelection::default();
        let waku: gpui::WeakEntity<Waku> = WeakEntity::new_invalid();
        let menu_labels = |content: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| deliverable_menu_items(content, &selection, &composer, &waku, cx))
                .iter()
                .filter_map(|item| match item {
                    MenuItem::Entry { label, .. } | MenuItem::Submenu { label, .. } => {
                        Some(label.to_string())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let labels = menu_labels("# Report\n\n```rust\nfn main() {}\n```", cx);
        for expected in [
            tr!("common.copy_message_title"),
            tr!("common.copy_code"),
            tr!("speed_reader.go_fast"),
        ] {
            assert!(
                labels.contains(&expected),
                "missing {expected} in {labels:?}"
            );
        }
        for unexpected in [
            tr!("common.copy_to_composer"),
            tr!("session.revert_to_here_title"),
            tr!("session.fork_task_title"),
            tr!("friends.send_to_friend"),
        ] {
            assert!(
                !labels.contains(&unexpected),
                "unexpected {unexpected} in {labels:?}"
            );
        }

        // An empty document offers nothing to read aloud.
        let labels = menu_labels("", cx);
        assert!(!labels.contains(&tr!("speed_reader.go_fast")));
    }
}
