//! Boss Chat pages come from the conversation event stream.
use super::*;
use waku_client::DaemonKey;
use waku_protocol::boss_chat::ReplyTarget;
const REPLY_HIGHLIGHT_HOLD: Duration = Duration::from_millis(1500);
pub(super) const REPLY_HIGHLIGHT_FADE: Duration = Duration::from_millis(300);

pub(super) struct ReplyHighlight {
    pub(super) key: DaemonKey,
    pub(super) appearance: Uuid,
    pub(super) fade_started: Option<Instant>,
    pub(super) hold: Option<gpui::Task<()>>,
}

impl Waku {
    pub(super) fn transcript_session_for_turn(&self, turn_id: Uuid) -> Option<&AgentSession> {
        self.transcript_session()
            .filter(|session| session.turns.iter().any(|turn| turn.id == turn_id))
    }
    pub(super) fn load_boss_history_at_top(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.transcript_boss_chat_key() else {
            return;
        };
        if !self.transcript_is_scrolled.get()
            || self.active_transcript_rows().logical_scroll_top().item_ix >= 10
        {
            self.boss_ui.chat_page_failed.remove(&key);
        } else if !self.transcript_scrollbar.is_grabbed()
            && !self.boss_ui.chat_page_failed.contains(&key)
        {
            // Prepending changes the pixel offsets used by the scrollbar.
            // Let the active drag finish before requesting more history.
            self.load_older_boss_page(key, cx);
        }
    }
    pub(super) fn jump_to_boss_reply_source(
        &mut self,
        key: DaemonKey,
        target: ReplyTarget,
        cx: &mut Context<Self>,
    ) {
        self.jump_to_boss_reply(key, target, false, cx);
    }

    pub(super) fn jump_to_boss_reply(
        &mut self,
        key: DaemonKey,
        target: ReplyTarget,
        highlight: bool,
        cx: &mut Context<Self>,
    ) {
        self.boss_ui.reply_highlight = None;
        cx.notify();
        self.boss_ui.chat_reading.waiting = None;
        self.boss_ui.reply_jump = None;
        if self.transcript_boss_chat_key() != Some(key) {
            return;
        }
        self.sync_transcript_rows();
        let row_index = self.boss_chat_row_positions.borrow()
            .appearances.get(&target.appearance_id).copied();
        if let Some(row_index) = row_index {
            self.expand_settled_boss_event(target.appearance_id, row_index);
            self.boss_ui.chat_reading.opening_landing = None;
            self.transcript_anchor_following.set(false);
            self.transcript_is_scrolled.set(true);
            self.transcript_tail_recheck.set(false);
            self.active_transcript_rows().scroll_to(ListOffset {
                item_ix: row_index,
                offset_in_item: Pixels::ZERO,
            });
            if highlight {
                self.boss_ui.reply_highlight = Some(ReplyHighlight {
                    key,
                    appearance: target.appearance_id,
                    fade_started: None,
                    hold: None,
                });
            }
        } else if !self.boss_ui.chat_reading.appearances.contains_key(&target.appearance_id)
            && self.load_older_boss_page(key, cx)
        {
            self.boss_ui.reply_jump = Some((key, target, highlight));
        } else {
            self.show_toast(tr!("boss.reply_original_unavailable"));
        }
    }

    pub(super) fn start_visible_reply_highlight(
        &mut self,
        key: DaemonKey,
        appearance: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(highlight) = self.boss_ui.reply_highlight.as_ref() else { return };
        if highlight.hold.is_some()
            || highlight.key != key
            || highlight.appearance != appearance
            || self.transcript_boss_chat_key() != Some(key)
        {
            return;
        }
        let hold = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPLY_HIGHLIGHT_HOLD).await;
            let _ = this.update(cx, |this, cx| {
                if cx.reduce_motion() {
                    this.boss_ui.reply_highlight = None;
                } else if let Some(highlight) = &mut this.boss_ui.reply_highlight {
                    highlight.fade_started = Some(Instant::now());
                }
                cx.notify();
            });
            cx.background_executor().timer(REPLY_HIGHLIGHT_FADE).await;
            let _ = this.update(cx, |this, cx| {
                this.boss_ui.reply_highlight = None;
                cx.notify();
            });
        });
        self.boss_ui.reply_highlight.as_mut().unwrap().hold = Some(hold);
        cx.notify();
    }

    pub(super) fn load_older_boss_page(&mut self, key: DaemonKey, cx: &mut Context<Self>) -> bool {
        if !self
            .boss_ui
            .states
            .get(&key)
            .is_some_and(|s| s.chat_timeline.has_older)
        {
            return false;
        }
        let Some(host) = self.daemons.supervisor(key) else {
            return false;
        };
        if !self.boss_ui.chat_page_loading.insert(key) {
            return true;
        }
        let client = host.client();
        let search = self.searching_boss_history(cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut state = client.boss_chat_state(true)?;
                    while search && state.chat_timeline.has_older {
                        state = client.boss_chat_state(true)?;
                    }
                    anyhow::Ok(state)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.boss_ui.chat_page_loading.remove(&key);
                let reply_jump = this.boss_ui.reply_jump
                    .filter(|(host, _, _)| *host == key);
                if reply_jump.is_some() {
                    this.boss_ui.reply_jump = None;
                }
                match result {
                    Ok(state) => {
                        let _ = this.boss_tx.send((key, state));
                        this.drain_boss_events(cx);
                        if this.transcript_boss_chat_key() == Some(key)
                            && this.searching_boss_history(cx)
                        {
                            this.refresh_transcript_search(cx);
                        }
                        if let Some((key, target, highlight)) = reply_jump {
                            this.jump_to_boss_reply(key, target, highlight, cx);
                        }
                    }
                    Err(error) => {
                        // Require a new scroll or search before retrying.
                        this.boss_ui.chat_page_failed.insert(key);
                        this.show_toast(tr!("boss.failed", error = error.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}
