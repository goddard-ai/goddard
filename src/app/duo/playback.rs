use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum ErrorScope {
    Response,
    Notice,
}

pub(super) struct ErrorPlayback {
    pub discard: bool,
    pub speak: bool,
}

/// Response lifetime is separate from audio draining. Finishing or failing
/// a response must not discard speech already queued for that response.
#[derive(Default)]
pub(super) struct DuoPlayback {
    turn: Option<Uuid>,
    muted_turn: Option<Uuid>,
    muted: bool,
    user_muted: bool,
    responding: bool,
    pending: Option<(Uuid, bool)>,
}

impl DuoPlayback {
    pub fn begin(&mut self, turn: Uuid, active: Option<Uuid>) -> bool {
        if active != Some(turn) || self.turn == Some(turn) {
            return false;
        }
        self.turn = Some(turn);
        self.muted = self.muted_turn == Some(turn);
        self.user_muted = self.muted;
        if !self.muted {
            self.muted_turn = None;
        }
        self.responding = true;
        true
    }

    pub fn stop(&mut self, active: Option<Uuid>) {
        self.interrupt(active);
        if let Some((_, muted)) = &mut self.pending {
            *muted = true;
        }
    }

    pub fn interrupt(&mut self, active: Option<Uuid>) {
        self.muted_turn = active;
        self.muted = true;
        self.user_muted = true;
    }

    pub fn submitted(&mut self, message: Uuid) {
        self.pending = Some((message, false));
        self.muted = true;
        self.user_muted = false;
    }

    pub fn pending_message(&self) -> Option<Uuid> {
        self.pending.map(|(message, _)| message)
    }

    pub fn bind_turn(&mut self, message: Uuid, turn: Uuid) {
        if let Some((pending, muted)) = self.pending
            && pending == message
        {
            self.pending = None;
            if muted {
                self.muted_turn = Some(turn);
                self.muted = true;
                self.user_muted = true;
            }
        }
    }

    pub fn abandoned(&mut self, message: Uuid) {
        if self.pending_message() == Some(message) {
            self.pending = None;
        }
    }

    pub fn accepts_text(&self, active: Option<Uuid>) -> bool {
        self.responding && !self.muted && self.turn == active
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }
    pub fn responding(&self) -> bool {
        self.responding
    }

    pub fn finish(&mut self, active: Option<Uuid>) -> bool {
        if !self.responding || active != self.turn {
            return false;
        }
        self.responding = false;
        !self.muted
    }

    /// Response failures settle playback; settings notices leave it intact.
    /// The caller replaces audio only for the former and appends the latter.
    pub fn error(&mut self, scope: ErrorScope) -> ErrorPlayback {
        let discard = matches!(scope, ErrorScope::Response);
        if discard {
            self.responding = false;
            self.muted = true;
        }
        ErrorPlayback {
            discard,
            speak: !self.user_muted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duo_late_events_and_duplicate_submissions_cannot_restart_speech() {
        let mut playback = DuoPlayback::default();
        let old = Uuid::new_v4();
        let new = Uuid::new_v4();
        assert!(!playback.accepts_text(None));
        assert!(!playback.begin(old, None));
        assert!(playback.begin(old, Some(old)));
        assert!(playback.accepts_text(Some(old)));
        playback.stop(Some(old));
        assert!(!playback.begin(old, Some(old)));
        assert!(!playback.accepts_text(Some(old)));
        assert!(playback.begin(new, Some(new)));
        assert!(!playback.begin(old, Some(new)));
        assert!(!playback.accepts_text(Some(old)));
        assert!(!playback.finish(Some(old)));
        assert!(playback.accepts_text(Some(new)));
        assert!(playback.finish(Some(new)));
        assert!(!playback.accepts_text(Some(new)));
        assert!(!playback.begin(new, None));
    }

    #[test]
    fn duo_error_audio_survives_exit_and_respects_explicit_stop() {
        let mut playback = DuoPlayback::default();
        let turn = Uuid::new_v4();
        assert!(playback.begin(turn, Some(turn)));
        assert!(playback.error(ErrorScope::Response).speak);
        assert!(!playback.responding()); // ProcessExited must not stop the error.
        assert!(!playback.finish(Some(turn)));
        assert!(!playback.accepts_text(Some(turn)));
        playback.stop(Some(turn));
        assert!(!playback.error(ErrorScope::Response).speak);
        playback.submitted(Uuid::new_v4());
        assert!(playback.error(ErrorScope::Response).speak); // A new prompt's startup error is audible.
    }

    #[test]
    fn duo_stop_before_delivery_follows_only_the_pending_submission() {
        for active in [None, Some(Uuid::new_v4())] {
            let mut playback = DuoPlayback::default();
            if let Some(turn) = active {
                playback.begin(turn, active);
            }
            let message = Uuid::new_v4();
            let turn = Uuid::new_v4();
            playback.submitted(message);
            playback.stop(active);
            // The automatic cancellation of the previous turn must neither
            // add nor remove the user's pending Stop speaking choice.
            playback.interrupt(active);
            // An unrelated echo must not consume the pending mute.
            playback.bind_turn(Uuid::new_v4(), Uuid::new_v4());
            playback.bind_turn(message, turn);
            assert!(playback.begin(turn, Some(turn)));
            assert!(!playback.accepts_text(Some(turn)));
            assert!(!playback.error(ErrorScope::Notice).speak);

            let next = Uuid::new_v4();
            let next_turn = Uuid::new_v4();
            playback.submitted(next);
            playback.interrupt(Some(turn));
            playback.abandoned(message);
            playback.bind_turn(next, next_turn);
            assert!(playback.begin(next_turn, Some(next_turn)));
            assert!(playback.accepts_text(Some(next_turn)));
        }
        let mut playback = DuoPlayback::default();
        let message = Uuid::new_v4();
        playback.submitted(message);
        playback.stop(None);
        playback.abandoned(message);
        let later = Uuid::new_v4();
        playback.bind_turn(message, later);
        assert!(playback.begin(later, Some(later)));
        assert!(playback.accepts_text(Some(later)));

        let failed_message = Uuid::new_v4();
        let failed_turn = Uuid::new_v4();
        playback.submitted(failed_message);
        playback.stop(None);
        // Preparation can create a local turn and fail without any provider
        // delivery. Recovery binds that turn before forgetting the request.
        playback.bind_turn(failed_message, failed_turn);
        playback.abandoned(failed_message);
        playback.begin(failed_turn, Some(failed_turn));
        assert!(!playback.error(ErrorScope::Response).speak);
    }

    #[test]
    fn duo_settings_notice_preserves_response_and_explicit_mute() {
        let mut playback = DuoPlayback::default();
        let turn = Uuid::new_v4();
        playback.begin(turn, Some(turn));
        let notice = playback.error(ErrorScope::Notice);
        assert!(notice.speak);
        assert!(!notice.discard);
        assert!(playback.responding());
        assert!(playback.accepts_text(Some(turn)));
        playback.stop(Some(turn));
        let notice = playback.error(ErrorScope::Notice);
        assert!(!notice.speak);
        assert!(!notice.discard);
        assert!(playback.responding());
        assert!(!playback.accepts_text(Some(turn)));
    }
}
