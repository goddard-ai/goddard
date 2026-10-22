/// Keep the original text byte-for-byte. Only completed sentences or a
/// bounded phrase leave the buffer before the provider finishes.
#[derive(Default)]
pub(crate) struct SpeakableText {
    pending: String,
    started: bool,
}

impl SpeakableText {
    pub(crate) fn push(&mut self, delta: &str, finished: bool) -> Vec<String> {
        self.pending.push_str(delta);
        let mut parts = Vec::new();
        loop {
            let boundary = self.pending.char_indices().find_map(|(index, character)| {
                let end = index + character.len_utf8();
                let next = self.pending[end..].chars().next();
                ((matches!(character, '.' | '!' | '?' | '\n')
                    && next.is_some_and(char::is_whitespace))
                    || (!self.started
                        && index >= 80
                        && matches!(character, ',' | ';' | ':')
                        && next.is_some_and(char::is_whitespace))
                    || (index >= if self.started { 320 } else { 160 } && character.is_whitespace()))
                .then_some(end)
            });
            let Some(end) = boundary else {
                break;
            };
            parts.push(self.pending.drain(..end).collect());
            self.started = true;
        }
        if finished && !self.pending.is_empty() {
            parts.push(std::mem::take(&mut self.pending));
            self.started = true;
        }
        parts
    }

    pub(crate) fn ends_sentence(&self) -> bool {
        self.pending.ends_with('\n')
            || matches!(
                self.pending.trim_end().chars().last(),
                Some('.' | '!' | '?')
            )
    }

    pub(crate) fn clear(&mut self) {
        self.pending.clear();
        self.started = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_clause_starts_before_a_long_sentence_finishes() {
        let opening = "Here is enough useful opening context to begin speaking before the entire sentence arrives,";
        let mut text = SpeakableText::default();
        assert!(text.push(opening, false).is_empty());
        assert_eq!(
            text.push(" while more text is still arriving", false),
            [opening]
        );
        assert_eq!(
            text.push(".", true).concat(),
            " while more text is still arriving."
        );
        text.clear();
        assert_eq!(
            text.push(&format!("{opening} another reply"), false),
            [opening]
        );
    }

    #[test]
    fn streaming_preserves_unicode_and_does_not_speak_a_partial_tail() {
        let mut text = SpeakableText::default();
        assert!(text.push("Hello, 世界.", false).is_empty());
        assert!(text.ends_sentence());
        let mut spoken = text.push(" Next sentence is still", false);
        assert!(!text.ends_sentence());
        assert_eq!(spoken, ["Hello, 世界."]);
        spoken.extend(text.push(" arriving.", true));
        assert_eq!(
            spoken.concat(),
            "Hello, 世界. Next sentence is still arriving."
        );
        text.push("This was interrupted", false);
        text.clear();
        assert_eq!(text.push("Fresh reply", true).concat(), "Fresh reply");
    }
}
