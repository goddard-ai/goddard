//! Boss Chat pages come from the conversation event stream.
use super::*;
use waku_client::DaemonKey;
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
        } else if !self.boss_ui.chat_page_failed.contains(&key) {
            self.load_older_boss_page(key, cx);
        }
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
                match result {
                    Ok(state) => {
                        let _ = this.boss_tx.send((key, state));
                        this.drain_boss_events(cx);
                        if this.transcript_boss_chat_key() == Some(key)
                            && this.searching_boss_history(cx)
                        {
                            this.refresh_transcript_search(cx);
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
