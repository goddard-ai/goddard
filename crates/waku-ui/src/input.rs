use crate::clipboard::{ChipContent, ClipboardAtom};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::md::highlight::{self, Lang, TokenClass};
use crate::ui::menu::{ContextMenuHandle, MenuItem, context_menu};
use crate::ui::scrollbar::{self, ScrollbarState};
use gpui::{
    AnyView, App, Bounds, ClipboardEntry, ClipboardItem, Context, Corners, CursorStyle,
    DispatchPhase, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, Font, FontWeight, Global, GlobalElementId, Hitbox, Hsla,
    InspectorElementId, InteractiveText, IntoElement, KeyBinding, LayoutId, Length, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ScrollHandle,
    SharedString, StyledText, Subscription, Task, TextLayout, TextRun, UTF16Selection,
    UnderlineStyle, Window, accesskit, actions, div, fill, font, point, prelude::*, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::{Theme, sp};

actions!(
    composer,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        LineStart,
        LineEnd,
        ParagraphStart,
        ParagraphEnd,
        ParagraphBackward,
        ParagraphForward,
        MoveToPreviousWord,
        MoveToNextWord,
        SelectToStart,
        SelectToEnd,
        SelectToLineStart,
        SelectToLineEnd,
        SelectToParagraphStart,
        SelectToParagraphEnd,
        SelectParagraphBackward,
        SelectParagraphForward,
        SelectToPreviousWord,
        SelectToNextWord,
        DeleteToLineStart,
        DeleteToLineEnd,
        DeleteToParagraphStart,
        DeleteToParagraphEnd,
        DeleteToPreviousWord,
        DeleteToNextWord,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Enter,
        Newline,
        IndentBullet,
        OutdentBullet,
        SubmitSteer,
        Clear,
    ]
);

const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(500);
const CURSOR_BLINK_PAUSE: Duration = Duration::from_millis(300);

/// The full table, with the AppKit selector each chord answers to, is in
/// `.agents/docs/text-field-keys.md`.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        // Bindings match modifiers exactly, so an unbound shift chord would
        // swallow the keystroke; native fields treat it as a plain delete.
        KeyBinding::new("shift-backspace", Backspace, Some("TextInput")),
        KeyBinding::new("shift-delete", Delete, Some("TextInput")),
        KeyBinding::new("alt-backspace", DeleteToPreviousWord, Some("TextInput")),
        KeyBinding::new("alt-delete", DeleteToNextWord, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("up", Up, Some("TextInput")),
        KeyBinding::new("down", Down, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        // Home and End are platform-split below: macOS points them at the
        // document, Windows and the Linux desktops at the line.
        //
        // Shift extends by one rendered row, and past the first or last row it
        // reaches the field's own start or end the way a native field does.
        KeyBinding::new("shift-up", SelectUp, Some("TextInput")),
        KeyBinding::new("shift-down", SelectDown, Some("TextInput")),
        KeyBinding::new("alt-left", MoveToPreviousWord, Some("TextInput")),
        KeyBinding::new("alt-right", MoveToNextWord, Some("TextInput")),
        KeyBinding::new("alt-shift-left", SelectToPreviousWord, Some("TextInput")),
        KeyBinding::new("alt-shift-right", SelectToNextWord, Some("TextInput")),
        KeyBinding::new("secondary-a", SelectAll, Some("TextInput")),
        KeyBinding::new("secondary-v", Paste, Some("TextInput")),
        KeyBinding::new("secondary-c", Copy, Some("TextInput")),
        KeyBinding::new("secondary-x", Cut, Some("TextInput")),
        KeyBinding::new("secondary-z", Undo, Some("TextInput")),
        KeyBinding::new("secondary-shift-z", Redo, Some("TextInput")),
        KeyBinding::new("enter", Enter, Some("TextInput")),
        KeyBinding::new("shift-enter", Newline, Some("TextInput")),
        KeyBinding::new("tab", IndentBullet, Some(COMPOSER_ENTER_CONTEXT)),
        KeyBinding::new("shift-tab", OutdentBullet, Some(COMPOSER_ENTER_CONTEXT)),
        // Native field editors take ctrl-enter and alt-enter as a literal line
        // break where Enter itself would submit.
        KeyBinding::new("ctrl-enter", Newline, Some("TextInput")),
        KeyBinding::new("alt-enter", Newline, Some("TextInput")),
        // While a turn is running, Enter queues a follow-up; the platform's
        // primary modifier + Enter injects it when the provider supports it.
        KeyBinding::new("secondary-enter", SubmitSteer, Some("TextInput")),
        // Two-stage escape for fields that opt in via `clear_on_escape`:
        // the handler propagates when the field is empty (or not opted in),
        // and the keystroke falls through to the surface's own escape —
        // dismiss a popover, close the palette, cancel the turn.
        KeyBinding::new("escape", Clear, Some("TextInput")),
    ]);

    #[cfg(target_os = "macos")]
    cx.bind_keys([
        // Home and End reach the document ends on macOS; the line ends live on
        // the cmd and emacs chords below.
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("shift-home", SelectToStart, Some("TextInput")),
        KeyBinding::new("shift-end", SelectToEnd, Some("TextInput")),
        // cmd-backspace clears the line, not the whole field: a stray chord in
        // a long draft should cost one line, not the draft.
        KeyBinding::new("cmd-backspace", DeleteToLineStart, Some("TextInput")),
        KeyBinding::new("cmd-delete", DeleteToLineEnd, Some("TextInput")),
        KeyBinding::new("ctrl-h", Backspace, Some("TextInput")),
        KeyBinding::new("ctrl-d", Delete, Some("TextInput")),
        // Native macOS maps ctrl-backspace to a (decomposing) backspace and
        // ctrl-forward-delete to a plain forward delete; with shift held as
        // well the chord still deletes.
        KeyBinding::new("ctrl-backspace", Backspace, Some("TextInput")),
        KeyBinding::new("ctrl-delete", Delete, Some("TextInput")),
        KeyBinding::new("ctrl-shift-backspace", Backspace, Some("TextInput")),
        KeyBinding::new("ctrl-shift-delete", Delete, Some("TextInput")),
        // The emacs kills work on the logical line — `deleteToEndOfParagraph:`
        // in AppKit, the whole input line in readline — so a soft wrap does
        // not stop them; only cmd-backspace/cmd-delete are row-scoped.
        KeyBinding::new("ctrl-u", DeleteToParagraphStart, Some("TextInput")),
        KeyBinding::new("ctrl-k", DeleteToParagraphEnd, Some("TextInput")),
        // Emacs word motion and the ctrl-alt spelling of the word backspace.
        KeyBinding::new(
            "ctrl-alt-backspace",
            DeleteToPreviousWord,
            Some("TextInput"),
        ),
        KeyBinding::new("ctrl-alt-b", MoveToPreviousWord, Some("TextInput")),
        KeyBinding::new("ctrl-alt-f", MoveToNextWord, Some("TextInput")),
        KeyBinding::new("ctrl-alt-shift-b", SelectToPreviousWord, Some("TextInput")),
        KeyBinding::new("ctrl-alt-shift-f", SelectToNextWord, Some("TextInput")),
        KeyBinding::new("ctrl-b", Left, Some("TextInput")),
        KeyBinding::new("ctrl-f", Right, Some("TextInput")),
        // The vertical half of the emacs motion set, bound system-wide on
        // macOS and previously the only part of it missing here.
        KeyBinding::new("ctrl-p", Up, Some("TextInput")),
        KeyBinding::new("ctrl-n", Down, Some("TextInput")),
        KeyBinding::new("cmd-left", LineStart, Some("TextInput")),
        KeyBinding::new("cmd-right", LineEnd, Some("TextInput")),
        KeyBinding::new("cmd-up", Home, Some("TextInput")),
        KeyBinding::new("cmd-down", End, Some("TextInput")),
        // Like the kills, ctrl-a/ctrl-e are paragraph motion in AppKit
        // (`moveToBeginningOfParagraph:`, which stays put at a start); the row
        // ends belong to cmd-left/right. alt-up/alt-down are the stepping
        // pair (`moveParagraphBackward:`) that keeps going from a start.
        KeyBinding::new("ctrl-a", ParagraphStart, Some("TextInput")),
        KeyBinding::new("ctrl-e", ParagraphEnd, Some("TextInput")),
        KeyBinding::new("alt-up", ParagraphBackward, Some("TextInput")),
        KeyBinding::new("alt-down", ParagraphForward, Some("TextInput")),
        KeyBinding::new("shift-cmd-left", SelectToLineStart, Some("TextInput")),
        KeyBinding::new("shift-cmd-right", SelectToLineEnd, Some("TextInput")),
        KeyBinding::new("cmd-shift-up", SelectToStart, Some("TextInput")),
        KeyBinding::new("cmd-shift-down", SelectToEnd, Some("TextInput")),
        KeyBinding::new("ctrl-shift-a", SelectToParagraphStart, Some("TextInput")),
        KeyBinding::new("ctrl-shift-e", SelectToParagraphEnd, Some("TextInput")),
        KeyBinding::new("ctrl-shift-b", SelectLeft, Some("TextInput")),
        KeyBinding::new("ctrl-shift-f", SelectRight, Some("TextInput")),
        KeyBinding::new("ctrl-shift-p", SelectUp, Some("TextInput")),
        KeyBinding::new("ctrl-shift-n", SelectDown, Some("TextInput")),
        KeyBinding::new("alt-shift-up", SelectParagraphBackward, Some("TextInput")),
        KeyBinding::new("alt-shift-down", SelectParagraphForward, Some("TextInput")),
        // AppKit's ctrl-shift-left/right select to the row ends
        // (`moveToLeftEndOfLineAndModifySelection:`); word-wise selection on
        // ctrl-shift is the Windows and Linux convention, bound below.
        KeyBinding::new("ctrl-shift-left", SelectToLineStart, Some("TextInput")),
        KeyBinding::new("ctrl-shift-right", SelectToLineEnd, Some("TextInput")),
    ]);

    // The chords Windows and the Linux desktops share: word motion on ctrl,
    // the line ends on Home/End, and the document ends one modifier up.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("home", LineStart, Some("TextInput")),
        KeyBinding::new("end", LineEnd, Some("TextInput")),
        KeyBinding::new("shift-home", SelectToLineStart, Some("TextInput")),
        KeyBinding::new("shift-end", SelectToLineEnd, Some("TextInput")),
        KeyBinding::new("ctrl-home", Home, Some("TextInput")),
        KeyBinding::new("ctrl-end", End, Some("TextInput")),
        KeyBinding::new("ctrl-shift-home", SelectToStart, Some("TextInput")),
        KeyBinding::new("ctrl-shift-end", SelectToEnd, Some("TextInput")),
        KeyBinding::new("ctrl-backspace", DeleteToPreviousWord, Some("TextInput")),
        KeyBinding::new("ctrl-delete", DeleteToNextWord, Some("TextInput")),
        KeyBinding::new("ctrl-left", MoveToPreviousWord, Some("TextInput")),
        KeyBinding::new("ctrl-right", MoveToNextWord, Some("TextInput")),
        KeyBinding::new("ctrl-shift-left", SelectToPreviousWord, Some("TextInput")),
        KeyBinding::new("ctrl-shift-right", SelectToNextWord, Some("TextInput")),
        // The redo chord those platforms carry alongside ctrl-shift-z.
        KeyBinding::new("ctrl-y", Redo, Some("TextInput")),
    ]);
}

/// The composer Enter-mode preference, published by the app when settings
/// load or change so a wholesale keymap rebuild can re-assert it. Off keeps
/// Enter submitting and the platform modifier + Enter steering; on swaps
/// them.
struct ActiveComposerEnterSwap(bool);
impl Global for ActiveComposerEnterSwap {}

/// The context the swap binds under: only inside a [`ComposerInput`] (whose
/// wrapper carries `Composer`), and never while the autocomplete menu owns
/// Enter for its row confirmation. Other multi-line fields keep Enter's
/// usual meaning — a bare `TextInput`-scope rebind would eat their
/// newlines.
///
/// The descendant is parenthesized: `>` binds looser than `&&`, so the
/// unparenthesized spelling nests `!ComposerAutocomplete` inside the child
/// operand, where it only inspects contexts *below* `Composer` — the menu's
/// context sits above it, the negation never sees it, and this binding
/// shadows the popup's `enter` → `ConfirmEntry`.
const COMPOSER_ENTER_CONTEXT: &str =
    "(Composer > TextInput) && !ComposerAutocomplete && !DraftPicker";

/// Publish the composer Enter mode and rebind the pair. Later registrations
/// outrank earlier ones in the keymap, so each call appends whichever pair
/// reflects `steer_on_enter` and shadows the last.
pub fn install_composer_enter_swap(steer_on_enter: bool, cx: &mut App) {
    cx.set_global(ActiveComposerEnterSwap(steer_on_enter));
    cx.bind_keys(if steer_on_enter {
        [
            KeyBinding::new("enter", SubmitSteer, Some(COMPOSER_ENTER_CONTEXT)),
            KeyBinding::new("secondary-enter", Enter, Some(COMPOSER_ENTER_CONTEXT)),
        ]
    } else {
        [
            KeyBinding::new("enter", Enter, Some(COMPOSER_ENTER_CONTEXT)),
            KeyBinding::new("secondary-enter", SubmitSteer, Some(COMPOSER_ENTER_CONTEXT)),
        ]
    });
}

/// Re-assert the swap after a wholesale keymap rebuild — the keybinding
/// editor's `clear_key_bindings` drops these with everything else, and
/// nothing in its catalog snapshot brings them back.
pub fn reapply_composer_enter_swap(cx: &mut App) {
    if cx
        .try_global::<ActiveComposerEnterSwap>()
        .is_some_and(|mode| mode.0)
    {
        install_composer_enter_swap(true, cx);
    }
}

struct BlinkCursor {
    visible: bool,
    paused: bool,
    epoch: usize,
    _task: Task<()>,
}

impl BlinkCursor {
    fn new() -> Self {
        Self {
            visible: false,
            paused: false,
            epoch: 0,
            _task: Task::ready(()),
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.blink(self.epoch, cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.epoch = 0;
        cx.notify();
    }

    fn visible(&self) -> bool {
        self.paused || self.visible
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        self.paused = true;
        self.visible = true;
        cx.notify();

        let epoch = self.next_epoch();
        self._task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CURSOR_BLINK_PAUSE).await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| {
                    this.paused = false;
                    this.blink(epoch, cx);
                });
            }
        });
    }

    fn next_epoch(&mut self) -> usize {
        self.epoch += 1;
        self.epoch
    }

    fn blink(&mut self, epoch: usize, cx: &mut Context<Self>) {
        if self.paused || epoch != self.epoch {
            self.visible = true;
            return;
        }

        self.visible = !self.visible;
        cx.notify();

        let epoch = self.next_epoch();
        self._task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CURSOR_BLINK_INTERVAL).await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| this.blink(epoch, cx));
            }
        });
    }
}

/// How long after the previous edit a new one may still coalesce into the
/// same undo step — Zed's transaction group interval.
const UNDO_GROUP_INTERVAL: Duration = Duration::from_millis(300);

/// Undo steps kept before the oldest fall off. Steps are whole coalesced
/// gestures, so this is far more editing than anyone steps back through.
const UNDO_HISTORY_CAP: usize = 1000;

/// One undo step: the text at `start` was `old` and is now `new`. Undoing
/// splices `old` back over `new`; redoing reverses that. A step grows in
/// place while a run of typing or deleting coalesces into it, so the stack
/// stays proportional to gestures, not keystrokes.
struct EditRecord {
    start: usize,
    old: String,
    new: String,
    /// Selection to restore when the step is undone.
    selection_before: Range<usize>,
    selection_reversed_before: bool,
    /// When the newest coalesced edit landed, bounding the group interval.
    edited_at: Instant,
    /// A sealed step never coalesces with later edits. Set at gesture
    /// boundaries: cut, paste, a completion insert, a finished composition.
    sealed: bool,
    /// An IME composition still underway, amended in place as the marked
    /// text changes so the whole entry undoes as one step.
    composing: bool,
    atoms_before: Option<Arc<Vec<(usize, ClipboardAtom)>>>,
    atoms_after: Option<Arc<Vec<(usize, ClipboardAtom)>>>,
}

#[derive(Default)]
struct EditHistory {
    undo: Vec<EditRecord>,
    redo: Vec<EditRecord>,
}

impl EditHistory {
    /// Record a splice of `new_text` over `range`, called with the content
    /// the splice has not yet been applied to. Coalesces with the newest
    /// step where the pair reads as one gesture: an insertion continuing at
    /// the end of an insertion, or a deletion extending a deletion run in
    /// either direction.
    fn record(
        &mut self,
        content: &str,
        range: &Range<usize>,
        new_text: &str,
        selection: Range<usize>,
        selection_reversed: bool,
        now: Instant,
    ) {
        // A whole-content replace (Replace All) arrives as one huge splice;
        // trimming the shared affixes stores only the span that changed.
        let (start, old, new) = trimmed_splice(content, range, new_text);
        if old.is_empty() && new.is_empty() {
            return;
        }
        self.redo.clear();
        if let Some(last) = self.undo.last_mut()
            && !last.sealed
            && !last.composing
            && now.duration_since(last.edited_at) < UNDO_GROUP_INTERVAL
        {
            // Typing run: this insertion continues where the last edit's text
            // ended, which also lets typing extend a replaced selection.
            if old.is_empty() && !last.new.is_empty() && start == last.start + last.new.len() {
                last.new.push_str(&new);
                last.edited_at = now;
                return;
            }
            if new.is_empty() && last.new.is_empty() && !last.old.is_empty() {
                // Backspace run: this deletion ends where the last one started.
                if start + old.len() == last.start {
                    last.start = start;
                    last.old.insert_str(0, &old);
                    last.edited_at = now;
                    return;
                }
                // Forward-delete run: this deletion starts where the last did.
                if start == last.start {
                    last.old.push_str(&old);
                    last.edited_at = now;
                    return;
                }
            }
        }
        self.push(EditRecord {
            start,
            old,
            new,
            selection_before: selection,
            selection_reversed_before: selection_reversed,
            edited_at: now,
            sealed: false,
            composing: false,
            atoms_before: None,
            atoms_after: None,
        });
    }

    /// Record an IME splice. The whole composition — every marked-text
    /// revision and the final commit — stays one step, amended in place.
    fn record_composition(
        &mut self,
        content: &str,
        range: &Range<usize>,
        new_text: &str,
        selection: Range<usize>,
        selection_reversed: bool,
        now: Instant,
    ) {
        self.redo.clear();
        if let Some(last) = self.undo.last_mut()
            && last.composing
        {
            let span = last.start..last.start + last.new.len();
            if range.start >= span.start && range.end <= span.end {
                last.new
                    .replace_range(range.start - last.start..range.end - last.start, new_text);
                last.edited_at = now;
                return;
            }
            // A splice outside the open composition should not happen; close
            // the step rather than corrupt it.
            last.composing = false;
            last.sealed = true;
        }
        self.push(EditRecord {
            start: range.start,
            old: content[range.clone()].to_owned(),
            new: new_text.to_owned(),
            selection_before: selection,
            selection_reversed_before: selection_reversed,
            edited_at: now,
            sealed: false,
            composing: true,
            atoms_before: None,
            atoms_after: None,
        });
    }

    /// Close the open composition step, if any. A canceled composition that
    /// nets no change records nothing.
    fn finalize_composition(&mut self) {
        if let Some(last) = self.undo.last_mut()
            && last.composing
        {
            last.composing = false;
            last.sealed = true;
            if last.old == last.new {
                self.undo.pop();
            }
        }
    }

    /// Stop later edits from coalescing into the newest step — a gesture
    /// boundary such as cut, paste, or a completion insert.
    fn seal(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.sealed = true;
        }
    }

    fn push(&mut self, record: EditRecord) {
        self.undo.push(record);
        if self.undo.len() > UNDO_HISTORY_CAP {
            let excess = self.undo.len() - UNDO_HISTORY_CAP;
            self.undo.drain(..excess);
        }
    }

    /// Apply the newest undo step to `content`, returning the restored
    /// content and the selection to show. The step must still verifiably
    /// describe `content`; on any mismatch the history is corrupt and is
    /// dropped whole rather than applied wrong.
    fn undo(&mut self, content: &str) -> Option<(String, Range<usize>, bool)> {
        let record = self.undo.pop()?;
        let span = record.start..record.start + record.new.len();
        if content.get(span.clone()) != Some(record.new.as_str()) {
            self.undo.clear();
            self.redo.clear();
            return None;
        }
        let restored = [&content[..span.start], &record.old, &content[span.end..]].concat();
        let selection = record.selection_before.start.min(restored.len())
            ..record.selection_before.end.min(restored.len());
        let selection_reversed = record.selection_reversed_before;
        self.redo.push(record);
        Some((restored, selection, selection_reversed))
    }

    /// Reapply the newest undone step, with the caret after the re-applied
    /// text — where the original edit left it.
    fn redo(&mut self, content: &str) -> Option<(String, Range<usize>, bool)> {
        let record = self.redo.pop()?;
        let span = record.start..record.start + record.old.len();
        if content.get(span.clone()) != Some(record.old.as_str()) {
            self.undo.clear();
            self.redo.clear();
            return None;
        }
        let applied = [&content[..span.start], &record.new, &content[span.end..]].concat();
        let caret = record.start + record.new.len();
        self.undo.push(record);
        Some((applied, caret..caret, false))
    }
}

/// The splice with its common affixes removed: where `range` in `content` is
/// replaced by `new_text`, the returned offset and (old, new) pair cover only
/// the bytes that actually differ. Keeps a whole-content replace from storing
/// two copies of the file when only a few spans changed.
fn trimmed_splice(content: &str, range: &Range<usize>, new_text: &str) -> (usize, String, String) {
    let old = &content[range.clone()];
    let prefix = common_prefix_len(old, new_text);
    let (old, new_text) = (&old[prefix..], &new_text[prefix..]);
    let suffix = common_suffix_len(old, new_text);
    (
        range.start + prefix,
        old[..old.len() - suffix].to_owned(),
        new_text[..new_text.len() - suffix].to_owned(),
    )
}

/// Bytes shared at the start of both strings, backed off to a character
/// boundary so a partially shared code point is not split.
fn common_prefix_len(a: &str, b: &str) -> usize {
    let mut len = a
        .as_bytes()
        .iter()
        .zip(b.as_bytes())
        .take_while(|(x, y)| x == y)
        .count();
    while !a.is_char_boundary(len) {
        len -= 1;
    }
    len
}

/// Bytes shared at the end of both strings. The shared bytes are identical,
/// so a boundary found in one is a boundary in the other.
fn common_suffix_len(a: &str, b: &str) -> usize {
    let mut len = a
        .as_bytes()
        .iter()
        .rev()
        .zip(b.as_bytes().iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    while !a.is_char_boundary(a.len() - len) {
        len -= 1;
    }
    len
}

#[derive(Clone)]
pub enum InputEvent {
    /// Enter — or, in a one-line field, the primary-modifier chord too. The
    /// content is delivered as-is and survives the submission; an owner that
    /// consumes what it submits (the composer) trims and clears itself.
    Submit(String),
    /// The field took focus. A file editor uses this to re-read its file, so
    /// clicking back into it picks up changes made on disk meanwhile.
    Focus,
    /// The text content actually changed. Parents that derive UI from the
    /// content — filter lists, draft state, dirty markers — react to this,
    /// never to raw notifies: the field also notifies for caret blinks and
    /// selection changes, and re-rendering an owner twice a second for a
    /// blinking caret is exactly the per-frame waste the field exists to
    /// contain.
    Edited,
    /// Backspace with nothing left to delete. Owners with something staged
    /// behind the field — the composer's attachments — listen for this;
    /// everyone else ignores it.
    BackspaceOnEmpty,
    /// A single click landed on an [`INLINE_ATOM_MARKER`]'s painted label —
    /// the byte offset of the marker, so the owner can open the atom's
    /// popover. The caret still snaps to the marker's edge.
    InlineAtomClicked(usize),
    /// A double-click landed on an [`INLINE_ATOM_MARKER`]'s painted label —
    /// the byte offset of the marker, so the owner can expand or activate
    /// the atom it stands for.
    InlineAtomActivated(usize),
}

/// Clipboard payloads whose primary representation is an image or file list,
/// emitted instead of a text splice by fields that opted in via
/// [`TextInput::media_paste`]. The composer persists them and presents
/// them as attachment chips.
#[derive(Clone)]
pub struct MediaPaste(pub Vec<ClipboardEntry>);

/// A text paste too large to splice into the field, emitted by fields that
/// opted in via [`TextInput::set_collapsed_paste`]. The owner holds the text
/// beside the composer — a collapsible block — instead of as field content.
#[derive(Clone)]
pub struct CollapsedPaste(pub String);

/// The field inserted a paste that its owner marked for submission.
struct PasteSubmit;

type PasteSubmitParser = Box<dyn for<'a> Fn(&'a str) -> Option<&'a str>>;

/// Byte-level splice report emitted whenever `content` changes, ahead of
/// [`InputEvent::Edited`], so an owner anchoring state to text offsets — the
/// composer's inline atoms — can remap it without diffing the whole
/// string. `removed` is the byte range replaced in the old content,
/// `inserted` the byte length that took its place.
#[derive(Clone)]
pub struct ContentSplice {
    pub removed: Range<usize>,
    pub inserted: usize,
    /// Typed atoms replacing this splice, relative to the inserted text.
    /// `Some`, including an empty list, also restores atom identity on undo.
    pub pasted_atoms: Option<Vec<(usize, ClipboardAtom)>>,
}

/// The sentinel an inline atom leaves in the field — the interlinear
/// annotation anchor. The owner pushes one [`InlineAtom`] per marker through
/// [`TextInput::set_inline_atoms`] and the painted text substitutes the
/// marker for its label, styled as a mention. Content indices still hold
/// the raw three bytes, so the atom deletes atomically — one backspace
/// takes the whole chip — and every layout query translates through
/// [`TextInput::display_index`]/[`TextInput::content_index`].
pub const INLINE_ATOM_MARKER: char = '\u{FFF9}';

/// Chip spacing lives inside the shaped range, so an edge chip needs no
/// background overhang. Six-per-em edges and a quarter-em glyph-to-label
/// gap share the UI face; icon slots reserve 3/4 em, avatar slots one em.
pub(crate) const ATOM_CHIP_EDGE: &str = "\u{2006}";
pub(crate) const ATOM_ICON_SLOT: &str = "\u{2006}\u{2002}\u{2005}\u{2005}";
pub(crate) const ATOM_AVATAR_SLOT: &str = "\u{2006}\u{2002}\u{2002}\u{2005}";
pub(crate) const ATOM_CHIP_PADDING_EM: f32 = 1.0 / 6.0;
pub(crate) const ATOM_CHIP_GAP_EM: f32 = 1.0 / 4.0;

pub(crate) fn atom_slot(avatar: bool) -> &'static str {
    if avatar {
        ATOM_AVATAR_SLOT
    } else {
        ATOM_ICON_SLOT
    }
}

/// A session reference's chip icon — the same chat glyph the sidebar and
/// the session attachment chip carry.
pub const ATOM_SESSION_ICON: &str = "icons/chat.svg";

/// The chip glyph a planning-session atom paints — the compass the
/// sidebar's planning rows and the `@` popup's planning rows carry.
pub const ATOM_PLANNING_ICON: &str = "icons/compass.svg";

/// A collapsed paste's chip icon — the same file glyph the pasted-block
/// attachment chip carries.
pub const ATOM_PASTED_ICON: &str = "icons/file.svg";

/// The chip glyph a reference atom paints — the same icon the reference's
/// own surfaces carry (the sidebar's Projects row, the boss page's
/// Personas and Deliverables tabs, the memory brain's database glyph).
pub fn atom_ref_icon(kind: waku_protocol::model::AtomRefKind) -> &'static str {
    use waku_protocol::model::AtomRefKind;
    match kind {
        AtomRefKind::Project => "icons/folder.svg",
        AtomRefKind::Persona => "icons/user-round.svg",
        AtomRefKind::Deliverable => "icons/file-text.svg",
        AtomRefKind::MemoryBucket => "icons/database.svg",
        AtomRefKind::Automation => "icons/automations.svg",
        AtomRefKind::MemoryFile => "icons/brain.svg",
        AtomRefKind::Skill => "icons/sparkle.svg",
    }
}

/// What a chip's reserved slot paints — a stroked icon or a session
/// mention's rendered avatar.
#[derive(Clone)]
pub(crate) enum AtomGlyph {
    Icon(&'static str),
    Avatar(Arc<gpui::RenderImage>),
}

/// An atom the owner staged against an [`INLINE_ATOM_MARKER`]: the label
/// the marker substitutes to in the painted text, and the icon the chip
/// opens with. An `icon` of `None` paints a plain text chip. `avatar`
/// swaps the stroked icon for a mention's seeded face — the chip still
/// reserves the slot, so set `icon` alongside it as the raster's
/// placeholder and fallback.
#[derive(Clone)]
pub struct InlineAtom {
    /// Optional preview, prepared by the owner and shown over the painted label.
    pub tooltip: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyView>>,
    pub label: SharedString,
    /// Clipboard replacement for chips whose display label hides their content.
    pub copy_text: Option<SharedString>,
    /// Typed payload restored when pasted into another composer.
    pub clipboard_atom: Option<ClipboardAtom>,
    pub icon: Option<&'static str>,
    pub avatar: Option<Arc<gpui::RenderImage>>,
}

impl InlineAtom {
    /// The glyph the chip's leading slot paints, when the atom carries one.
    fn glyph(&self) -> Option<AtomGlyph> {
        self.avatar
            .clone()
            .map(AtomGlyph::Avatar)
            .or_else(|| self.icon.map(AtomGlyph::Icon))
    }

    fn has_avatar_slot(&self) -> bool {
        self.avatar.is_some() || matches!(self.icon, Some(ATOM_SESSION_ICON | ATOM_PLANNING_ICON))
    }

    fn slot(&self) -> &'static str {
        if self.icon.is_some() || self.avatar.is_some() {
            atom_slot(self.has_avatar_slot())
        } else {
            ATOM_CHIP_EDGE
        }
    }

    /// Only display text carries spacing; copying and editing keep the atom.
    fn display_label(&self) -> String {
        format!(
            "{}{}{}",
            nonbreaking_chip_text(self.slot()),
            nonbreaking_chip_text(&self.label),
            ATOM_CHIP_EDGE
        )
    }

    fn display_len(&self) -> usize {
        self.display_label().len()
    }
}

/// Preserve painted widths while suppressing every Unicode line break inside
/// a chip segment. Source labels remain unchanged.
pub(crate) fn nonbreaking_chip_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for (index, opportunity) in unicode_linebreak::linebreaks(text) {
        if opportunity == unicode_linebreak::BreakOpportunity::Allowed && index < text.len() {
            output.push_str(&text[copied..index]);
            output.push('\u{2060}');
            copied = index;
        }
    }
    output.push_str(&text[copied..]);
    // The boundary between the slot/label/edge is also inside the chip.
    output.push('\u{2060}');
    output
}

pub(crate) fn copy_chip_text(text: &str) -> String {
    text.replace('\u{2060}', "")
}

/// Respect the representation priority chosen by the source application.
/// Finder puts paths first (and a text fallback second), while screenshots put
/// an image first. Text-first clipboard content remains ordinary text paste.
fn media_paste_entries(clipboard: &ClipboardItem) -> Option<Vec<ClipboardEntry>> {
    if !matches!(
        clipboard.entries().first(),
        Some(ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_))
    ) {
        return None;
    }
    let entries = clipboard
        .entries()
        .iter()
        .filter(|entry| {
            matches!(
                entry,
                ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_)
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    (!entries.is_empty()).then_some(entries)
}

/// The web's input/textarea split, because it is the load-bearing one: a
/// single-line field never wraps — overlong text slides horizontally under a
/// clipped viewport, pasted breaks collapse to spaces, and Enter always
/// submits, keeping the content the way a find bar keeps its query — while a
/// multi-line field wraps, keeps pasted breaks, and gives vertical arrows to
/// the caret. Everything else a specialised field wants layers on through
/// explicit options ([`multi_line`](TextInput::multi_line),
/// [`submit_on_enter`](TextInput::submit_on_enter),
/// [`auto_height`](TextInput::auto_height),
/// [`media_paste`](TextInput::media_paste)) or a wrapper component.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FieldMode {
    #[default]
    SingleLine,
    MultiLine,
}

/// Normalise clipboard text for the field it lands in: a single-line field
/// collapses breaks to spaces, a multi-line field keeps them, with CRLF and
/// lone CR folded to the `\n` the layout shapes its lines on.
fn pasted_text_for_mode(mode: FieldMode, text: &str) -> String {
    match mode {
        FieldMode::SingleLine => text.replace(['\n', '\r'], " "),
        FieldMode::MultiLine => text.replace("\r\n", "\n").replace('\r', "\n"),
    }
}

/// Pasted text at either bound leaves the field: enough breaks to swamp the
/// composer, or enough bytes to bury a one-line thought — minified JSON,
/// logs, a stack trace. Smaller pastes stay inline where the user can edit
/// them; the owner presents a collapsed one as a [`CollapsedPaste`] block.
const COLLAPSED_PASTE_MIN_NEWLINES: usize = 20;
const COLLAPSED_PASTE_MIN_BYTES: usize = 4 * 1024;

/// Whether a paste surfaces as [`CollapsedPaste`] instead of splicing. Only a
/// multi-line field collapses — a single-line field already flattens breaks,
/// and nothing behind one renders blocks.
fn collapsible_paste(mode: FieldMode, text: &str) -> bool {
    mode == FieldMode::MultiLine
        && (text.len() > COLLAPSED_PASTE_MIN_BYTES
            || text.matches('\n').count() >= COLLAPSED_PASTE_MIN_NEWLINES)
}

/// The `(open, close)` pair a delimiter keystroke wraps a selection in.
/// Symmetric for quotes, and a bracket's closer wraps as readily as its
/// opener — the pair a `)` types is still `()`.
fn surround_pair(text: &str) -> Option<(&'static str, &'static str)> {
    Some(match text {
        "\"" => ("\"", "\""),
        "'" => ("'", "'"),
        "`" => ("`", "`"),
        "(" | ")" => ("(", ")"),
        "[" | "]" => ("[", "]"),
        "{" | "}" => ("{", "}"),
        _ => return None,
    })
}

/// Tallest an [`auto_height`](TextInput::auto_height) field grows before
/// its text scrolls under an overlay scrollbar instead of growing the card.
const AUTO_HEIGHT_MAX: Pixels = px(300.);

/// Glyph painted per character in a masked field.
const MASK_BULLET: &str = "•";

/// The shared text engine under every box that takes typing — search inputs,
/// the address bar, file editors, and the composer wrapper: native macOS
/// editing and IME composition, grouped undo history, mouse selection, and
/// paint-only syntax colouring, specialised through config rather than forks.
pub struct TextInput {
    focus_handle: FocusHandle,
    mode: FieldMode,
    read_only: bool,
    /// Paint `content` as one bullet per character — a password field. The
    /// painted string has a different byte length than `content`, so every
    /// layout index query must translate through
    /// [`Self::display_index`]/[`Self::content_index`]. Masked fields stay
    /// single-line; IME marking, search, and annotation paint are off.
    masked: bool,
    /// Enter submits this multi-line field instead of inserting a newline;
    /// Shift+Enter still breaks the line. (One-line fields always submit.)
    submit_on_enter: bool,
    /// A newline inside a Markdown list item continues the list rather than
    /// breaking the line plainly, and a paste inside a blockquote keeps its
    /// pasted lines quoted — see [`TextInput::list_continuation`].
    list_continuation: bool,
    /// A typed quote, backtick, or bracket over a non-empty selection wraps
    /// the text in the matching pair instead of replacing it — an editor
    /// affordance fields opt into; plain inputs like find bars keep the
    /// replace behavior.
    wrap_selection: bool,
    /// The field owns its height and text metrics, growing with its content
    /// up to [`AUTO_HEIGHT_MAX`] before it scrolls; otherwise a
    /// multi-line field inherits the embedding view's metrics.
    auto_height: bool,
    /// Row count an auto-height field grows to before its text scrolls, in
    /// place of [`AUTO_HEIGHT_MAX`].
    max_lines: Option<usize>,
    /// Surface color for edge fades on overflowing content. The fades are
    /// hidden while this field has visual focus so they never wash over the
    /// caret or the text being edited.
    overflow_fade_surface: Option<Hsla>,
    /// Shortest an auto-height field renders, however little content it
    /// holds.
    min_height: Pixels,
    /// Glyph size an auto-height field sets, in `sp` units; other fields
    /// inherit the embedding view's metrics.
    font_size: f32,
    /// Row height an auto-height field lays text out on, in `sp` units;
    /// `max_lines` counts in it.
    line_height: f32,
    /// Image and file pastes surface as [`MediaPaste`] instead of being
    /// swallowed by the text path.
    accepts_media_paste: bool,
    /// Large text pastes surface as [`CollapsedPaste`] instead of splicing
    /// into the field.
    accepts_collapsed_paste: bool,
    paste_submit_text: Option<PasteSubmitParser>,
    /// One atom per [`INLINE_ATOM_MARKER`] in content order — what each
    /// marker substitutes to in the painted text. The owner keeps it in step
    /// with its atom list; a marker beyond the list paints as nothing.
    inline_atoms: Vec<InlineAtom>,
    history_atoms: Arc<Vec<(usize, ClipboardAtom)>>,
    /// Escape clears the field when it has content; an empty field lets the
    /// keystroke fall through to the surface's own escape.
    clear_on_escape: bool,
    /// The focusing click selects the whole content on release, the way a
    /// browser address bar arms its URL for retyping.
    select_all_on_focus_click: bool,
    /// A plain click landed while the field was unfocused; unless it grows
    /// into a drag-selection first, the release selects everything.
    focus_click_select_all: bool,
    /// The current focus visit arrived via keyboard (Tab or a shortcut), so
    /// chrome may paint the accent focus ring; a focusing click keeps it off.
    focused_via_keyboard: bool,
    /// Language for paint-only syntax colouring, in code mode.
    language: Option<Lang>,
    /// Cached token spans over `content`, as absolute byte ranges. Recomputed
    /// only when the content changes, so painting a large file is free.
    highlight: Vec<(Range<usize>, TokenClass)>,
    /// Find-in-file match ranges painted as washes under the text, sorted and
    /// non-overlapping. Owned by the find bar, which recomputes them whenever
    /// the content or the query changes; the field only paints them.
    search_matches: Vec<Range<usize>>,
    /// Index into `search_matches` of the match navigation is on, painted
    /// stronger than its siblings.
    active_search_match: Option<usize>,
    /// Pinned file-annotation ranges painted as washes under the text, paired
    /// with an emphasis flag for the hovered or being-edited one. Owned by the
    /// annotation layer like `search_matches` is by the find bar — the field
    /// only paints them.
    annotation_ranges: Vec<(Range<usize>, bool)>,
    content: SharedString,
    placeholder: SharedString,
    composer_hint: bool,
    accessibility_label: Option<SharedString>,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    /// How far a single-line field's text is slid left of its
    /// clipped viewport, in pixels. Reconciled every prepaint to keep the
    /// caret in view; pinned to zero while the field is unfocused so the
    /// address bar's page echo shows the start of the URL.
    scroll_offset: Pixels,
    /// Vertical scroll state for an auto-height field, whose height is
    /// capped at [`AUTO_HEIGHT_MAX`].
    scroll_handle: ScrollHandle,
    scrollbar_state: Rc<ScrollbarState>,
    /// Horizontal inset an auto-height embedder moves inside the field, so
    /// the scroll viewport — and the overlay scrollbar pinned to its edge —
    /// runs to the card's edge while the text keeps the inset.
    padding_x: Pixels,
    /// The `(caret, content length, wrap width)` the capped viewport last
    /// followed. Prepaint scrolls the caret back into view only when this
    /// changes, so a manual wheel scroll away from the caret holds until the
    /// caret itself next moves.
    caret_reconciled: Option<(usize, usize, Pixels)>,
    last_layout: Option<TextLayout>,
    /// Horizontal goal and soft-wrap affinity for consecutive Up/Down
    /// presses. A byte offset at a wrap boundary can mean either the end of
    /// one visual row or the start of the next, so the offset alone is not
    /// enough to reproduce native textarea movement or paint its caret.
    vertical_navigation: Option<VerticalNavigation>,
    is_selecting: bool,
    selected_word_range: Option<Range<usize>>,
    history: EditHistory,
    external_context_menu_focus_holds: usize,
    context_menu: ContextMenuHandle,
    blink_cursor: Entity<BlinkCursor>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy)]
struct VerticalNavigation {
    /// Desired horizontal position within a visual row. This survives a
    /// shorter intermediate row so moving again can return to the old column.
    goal_x: Pixels,
    /// The visual row carrying the caret, including soft-wrapped rows.
    visual_row: usize,
    /// Actual caret x within `visual_row`, which can be less than `goal_x`
    /// when that row is shorter.
    cursor_x: Pixels,
    cursor_offset: usize,
    layout_width: Pixels,
}

impl TextInput {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let blink_cursor = cx.new(|_| BlinkCursor::new());
        let _subscriptions = vec![
            cx.observe(&blink_cursor, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |input, window, cx| {
                if window.is_window_active()
                    && (input.focus_handle.is_focused(window)
                        || input.context_menu_preserves_visual_focus())
                {
                    input.blink_cursor.update(cx, |cursor, cx| cursor.start(cx));
                } else if !window.is_window_active() {
                    input.blink_cursor.update(cx, |cursor, cx| cursor.stop(cx));
                }
            }),
            cx.on_focus(&focus_handle, window, Self::on_focus),
            cx.on_blur(&focus_handle, window, Self::on_blur),
        ];
        Self {
            focus_handle,
            mode: FieldMode::SingleLine,
            read_only: false,
            masked: false,
            submit_on_enter: false,
            list_continuation: false,
            wrap_selection: false,
            auto_height: false,
            max_lines: None,
            overflow_fade_surface: None,
            min_height: px(24.),
            font_size: 13.5,
            line_height: 22.0,
            accepts_media_paste: false,
            accepts_collapsed_paste: false,
            paste_submit_text: None,
            inline_atoms: Vec::new(),
            history_atoms: Arc::default(),
            clear_on_escape: false,
            select_all_on_focus_click: false,
            focus_click_select_all: false,
            focused_via_keyboard: false,
            language: None,
            highlight: Vec::new(),
            search_matches: Vec::new(),
            active_search_match: None,
            annotation_ranges: Vec::new(),
            content: "".into(),
            placeholder: "".into(),
            composer_hint: false,
            accessibility_label: None,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            scroll_offset: px(0.),
            scroll_handle: ScrollHandle::new(),
            scrollbar_state: ScrollbarState::new(),
            padding_x: px(0.),
            caret_reconciled: None,
            last_layout: None,
            vertical_navigation: None,
            is_selecting: false,
            selected_word_range: None,
            history: EditHistory::default(),
            external_context_menu_focus_holds: 0,
            context_menu: {
                // The menu takes real focus while open, so the composer holds
                // its caret visible for the duration — otherwise right-clicking
                // the input looks like it defocused.
                let composer = cx.entity().downgrade();
                ContextMenuHandle::new(cx).on_toggle(move |open, window, cx| {
                    let _ = composer.update(cx, |composer: &mut Self, cx| {
                        if open {
                            composer.preserve_visual_focus_for_context_menu(window, cx);
                        } else {
                            composer.release_visual_focus_for_context_menu(window, cx);
                        }
                    });
                })
            },
            blink_cursor,
            _subscriptions,
        }
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub fn is_visually_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window) || self.context_menu_preserves_visual_focus()
    }

    /// Chrome's accent ring: only when this focus visit began from the
    /// keyboard, so a mouse-clicked field stays quiet while it is typed in.
    pub fn show_focus_ring(&self, window: &Window) -> bool {
        self.is_visually_focused(window) && self.focused_via_keyboard
    }

    pub fn preserve_visual_focus_for_context_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_visually_focused(window) {
            return false;
        }
        self.external_context_menu_focus_holds += 1;
        cx.notify();
        true
    }

    pub fn release_visual_focus_for_context_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.external_context_menu_focus_holds =
            self.external_context_menu_focus_holds.saturating_sub(1);
        if !self.is_visually_focused(window) {
            self.blink_cursor.update(cx, |cursor, cx| cursor.stop(cx));
        }
        cx.notify();
    }

    /// Whether this field's right-click menu is open. The browser surface
    /// treats that as an overlay above its native webview.
    pub fn context_menu_open(&self) -> bool {
        self.context_menu.is_open()
    }

    fn context_menu_preserves_visual_focus(&self) -> bool {
        self.external_context_menu_focus_holds > 0
    }

    /// Placeholder shown while the field is empty.
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Name exposed to macOS accessibility clients such as dictation tools.
    /// The placeholder remains a separate accessibility property so it can be
    /// announced as a hint rather than being used as the control's identity.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Update the accessibility name after construction, alongside
    /// [`set_placeholder`](Self::set_placeholder) on a language switch.
    pub fn set_accessibility_label(
        &mut self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let label = label.into();
        if self.accessibility_label.as_ref() != Some(&label) {
            self.accessibility_label = Some(label);
            cx.notify();
        }
    }

    /// Put the field in the surrounding surface's tab order.
    pub fn tab_index(mut self, index: isize) -> Self {
        self.focus_handle = self.focus_handle.clone().tab_index(index).tab_stop(true);
        self
    }

    /// Replace the placeholder after construction. Picker fields use this to
    /// name the workspace they are searching without recreating the focused
    /// input entity whenever the selected project changes.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    /// Let the text wrap onto multiple lines: Enter inserts a newline unless
    /// [`submit_on_enter`](Self::submit_on_enter) rebinds it, and pasted
    /// breaks survive. The field inherits the caller's text metrics, so a
    /// gutter beside an editor can rely on the same line height.
    pub fn multi_line(mut self) -> Self {
        self.mode = FieldMode::MultiLine;
        self
    }

    /// Paint-only syntax colouring for `language`, when recognised.
    pub fn syntax(mut self, language: Option<&str>) -> Self {
        self.language = language.and_then(highlight::lang_for_tag);
        self
    }

    /// Switch the syntax language after construction — a file's
    /// `.gitattributes` declaration can land after its editor exists.
    /// Re-tokenizes only when the language actually moved.
    pub fn set_syntax(&mut self, language: Option<&str>, cx: &mut Context<Self>) {
        let language = language.and_then(highlight::lang_for_tag);
        if self.language == language {
            return;
        }
        self.language = language;
        self.refresh_highlight();
        cx.notify();
    }

    /// Paint the content as one bullet per character — for password and
    /// token fields. Editing, selection, and copy all work as usual; only
    /// the glyphs differ.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Flip the masked paint after construction — a visibility toggle
    /// next to a secret field. Unmasking restores normal layout indices.
    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    /// Make Enter submit this multi-line field instead of inserting a
    /// newline; Shift+Enter still breaks the line.
    pub fn submit_on_enter(mut self) -> Self {
        self.submit_on_enter = true;
        self
    }

    /// A newline inside a Markdown list item — `- `, `* `, `+ `, `1. `,
    /// `1) `, optionally a `[ ]`/`[x]` task checkbox — opens the next item:
    /// the marker repeats, an ordered number increments, a task comes back
    /// unchecked, and text after the caret moves into the new item. On a
    /// line that is only its marker the marker is stripped instead, leaving
    /// the caret on the blank line that steps out of the list. A multi-line
    /// paste whose caret sits inside a blockquote carries the same idea:
    /// every pasted line after the first opens with the caret line's `>`
    /// run, so the paste stays inside the quote instead of spilling out.
    pub fn list_continuation(mut self) -> Self {
        self.list_continuation = true;
        self
    }

    /// Opt into selection wrapping: typing a quote, backtick, or bracket —
    /// either half of a pair — over a non-empty selection surrounds the
    /// text and keeps it selected, the way editors do.
    pub fn wrap_selection(mut self) -> Self {
        self.wrap_selection = true;
        self
    }

    /// Let the field own its height and text metrics: it grows with its
    /// content up to [`AUTO_HEIGHT_MAX`], then scrolls under an overlay
    /// scrollbar that follows the caret.
    pub fn auto_height(mut self) -> Self {
        self.auto_height = true;
        self
    }

    /// Cap an [`auto_height`](Self::auto_height) field at `lines` rows of
    /// text before it scrolls, rather than [`AUTO_HEIGHT_MAX`].
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = Some(lines);
        self
    }

    /// Fade overflowing rows into `surface` while this field is unfocused.
    /// Intended for fields whose parent supplies the matching opaque surface.
    pub fn fade_overflow(mut self, surface: Hsla) -> Self {
        self.overflow_fade_surface = Some(surface);
        self
    }

    /// Floor an [`auto_height`](Self::auto_height) field's height, so an
    /// empty or one-line field still holds a taller target.
    pub fn min_height(mut self, height: Pixels) -> Self {
        self.min_height = height;
        self
    }

    /// Text metrics an [`auto_height`](Self::auto_height) field owns, in
    /// `sp` units: glyph size and the row height `max_lines` counts in.
    pub fn text_metrics(mut self, size: f32, line_height: f32) -> Self {
        self.font_size = size;
        self.line_height = line_height;
        self
    }

    /// Surface image and file pastes as a [`MediaPaste`] event instead of
    /// swallowing them; text-first clipboards still paste as text.
    pub fn media_paste(mut self) -> Self {
        self.accepts_media_paste = true;
        self
    }

    /// Opt the field into [`CollapsedPaste`]: large text pastes surface as an
    /// event for the owner to stage instead of splicing inline. Off by
    /// default — an unheard event would drop the paste entirely.
    pub fn set_collapsed_paste(&mut self, accepts: bool) {
        self.accepts_collapsed_paste = accepts;
    }

    /// Push the owner's inline atoms — one per [`INLINE_ATOM_MARKER`] in
    /// content order. Each marker paints as its atom's label in the text
    /// flow, styled as a mention; a marker past the end of the list paints
    /// as nothing. Sentinel characters and breaks inside a label are
    /// stripped so a label can never nest or corrupt another atom.
    pub fn set_inline_atoms(&mut self, atoms: Vec<InlineAtom>, cx: &mut Context<Self>) {
        self.inline_atoms = atoms
            .into_iter()
            .map(|mut atom| {
                atom.label = atom
                    .label
                    .replace([INLINE_ATOM_MARKER, '\n', '\r'], " ")
                    .into();
                atom
            })
            .collect();
        self.history_atoms = Arc::new(
            self.content
                .match_indices(INLINE_ATOM_MARKER)
                .zip(&self.inline_atoms)
                .filter_map(|((offset, _), atom)| {
                    atom.clipboard_atom.clone().map(|atom| (offset, atom))
                })
                .collect(),
        );
        if let Some(record) = self.history.undo.last_mut() {
            record.atoms_after = Some(self.history_atoms.clone());
        }
        cx.notify();
    }

    fn clipboard_atoms(&self) -> Arc<Vec<(usize, ClipboardAtom)>> {
        self.history_atoms.clone()
    }

    /// Each [`INLINE_ATOM_MARKER`]'s content position paired with its atom
    /// (`None` when the owner has none for it), in content order.
    fn marker_atoms(&self) -> impl Iterator<Item = (usize, Option<&InlineAtom>)> {
        self.content
            .match_indices(INLINE_ATOM_MARKER)
            .enumerate()
            .map(|(index, (position, _))| (position, self.inline_atoms.get(index)))
    }

    /// The painted string's byte length — `content`'s plus every inline
    /// atom's substitution delta. Layout staleness guards compare against
    /// this, not `content.len()`.
    fn display_len(&self) -> usize {
        self.display_index(self.content.len())
    }

    /// The painted text with every [`INLINE_ATOM_MARKER`] swapped for its
    /// label, and each label's range in display coordinates — the spans the
    /// mention wash paints over.
    fn display_text_and_atom_ranges(&self) -> (SharedString, Vec<Range<usize>>) {
        if !self.content.contains(INLINE_ATOM_MARKER) {
            return (self.content.clone(), Vec::new());
        }
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let mut display = String::with_capacity(self.content.len());
        let mut ranges = Vec::new();
        let mut rest = self.content.as_str();
        let mut atoms = self.inline_atoms.iter();
        while let Some(index) = rest.find(INLINE_ATOM_MARKER) {
            display.push_str(&rest[..index]);
            let start = display.len();
            if let Some(atom) = atoms.next() {
                display.push_str(&atom.display_label());
            }
            ranges.push(start..display.len());
            rest = &rest[index + marker_len..];
        }
        display.push_str(rest);
        (display.into(), ranges)
    }

    /// Each atom label's painted range in display coordinates, in marker
    /// order — the span list without the substituted string
    /// [`Self::display_text_and_atom_ranges`] also builds.
    fn atom_display_ranges(&self) -> Vec<Range<usize>> {
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let mut ranges = Vec::with_capacity(self.inline_atoms.len());
        let mut delta = 0usize;
        for (position, atom) in self.marker_atoms() {
            let label_len = atom.map_or(0, InlineAtom::display_len);
            let start = position + delta;
            ranges.push(start..start + label_len);
            delta += label_len.saturating_sub(marker_len);
        }
        ranges
    }

    /// The painted chip bounds of the label standing in for `marker` — a
    /// content offset — in window coordinates: the anchor a floating editor
    /// positions against. `None` before the first paint or once the marker
    /// is gone.
    pub fn inline_atom_label_bounds(&self, marker: usize) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let index = self
            .marker_atoms()
            .position(|(position, _)| position == marker)?;
        let range = self.atom_display_ranges().get(index)?.clone();
        atom_chip_bounds(layout, &range)
            .into_iter()
            .reduce(|bounds, chip| bounds.union(&chip))
    }

    /// The marker offset of the atom whose painted chip is under
    /// `position`, in window coordinates — the label's padding counts.
    fn atom_at_position(&self, position: Point<Pixels>) -> Option<usize> {
        if self.inline_atoms.is_empty() {
            return None;
        }
        let layout = self.last_layout.as_ref()?;
        let ranges = self.atom_display_ranges();
        self.marker_atoms()
            .zip(ranges.iter())
            .find(|(_, range)| {
                atom_chip_bounds(layout, range)
                    .iter()
                    .any(|bounds| bounds.contains(&position))
            })
            .map(|(atom, _)| atom.0)
    }

    /// Make Escape clear the field first, the filter-field convention: only
    /// a second press on the emptied field reaches the surface's own escape
    /// (dismissing the popover or palette around it).
    pub fn clear_on_escape(mut self) -> Self {
        self.clear_on_escape = true;
        self
    }

    /// Horizontal inset kept inside the field's scroll viewport rather than
    /// on the embedding card, so the overlay scrollbar sits at the card's
    /// edge instead of floating next to the text.
    pub fn set_padding_x(&mut self, padding: Pixels) {
        self.padding_x = padding;
    }

    /// Make the focusing click select the whole content on release, the way a
    /// browser address bar arms its URL for retyping. A drag from unfocused
    /// still selects the dragged range, and the next click places the caret.
    pub fn select_all_on_focus_click(mut self) -> Self {
        self.select_all_on_focus_click = true;
        self
    }

    /// Reject edits while still allowing selection and copy.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Flip read-only after construction. A file editor starts locked because
    /// its contents are still being read off the UI thread, and unlocks once
    /// the read lands and says the file is writable.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Re-tokenize after a content change. Cheap for a composer (no language),
    /// one linear pass for a code editor.
    fn refresh_highlight(&mut self) {
        self.highlight.clear();
        let Some(language) = self.language else {
            return;
        };
        let mut line_start = 0;
        for (line, tokens) in self
            .content
            .split('\n')
            .zip(highlight::tokenize(language, &self.content))
        {
            self.highlight.extend(tokens.into_iter().map(|token| {
                (
                    line_start + token.range.start..line_start + token.range.end,
                    token.class,
                )
            }));
            line_start += line.len() + 1;
        }
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    /// The caret's byte offset into `content`.
    pub fn cursor(&self) -> usize {
        self.cursor_offset()
    }

    /// Splice `text` over `range` and put the caret after it. This is the
    /// autocompletion insert: unlike [`EntityInputHandler::replace_text_in_range`]
    /// it takes byte offsets and no window, so an action handler can call it.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.replace_range_with_atoms(range, text, Vec::new(), cx);
    }

    fn replace_range_with_atoms(
        &mut self,
        range: Range<usize>,
        text: &str,
        pasted_atoms: Vec<(usize, ClipboardAtom)>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range.start.min(self.content.len())..range.end.min(self.content.len());
        if !self.content.is_char_boundary(range.start)
            || !self.content.is_char_boundary(range.end)
            || range.start > range.end
        {
            return;
        }
        // A discrete undo step: picking a completion or replacing a match
        // must not coalesce with the typing around it.
        self.history.seal();
        if !pasted_atoms.is_empty() && self.content[range.clone()] == *text {
            self.history.redo.clear();
            self.history.push(EditRecord {
                start: range.start,
                old: text.to_owned(),
                new: text.to_owned(),
                selection_before: self.selected_range.clone(),
                selection_reversed_before: self.selection_reversed,
                edited_at: Instant::now(),
                sealed: true,
                composing: false,
                atoms_before: Some(self.clipboard_atoms()),
                atoms_after: None,
            });
        } else {
            self.record_edit_history(&range, text, false);
        }
        let content: SharedString =
            (self.content[..range.start].to_owned() + text + &self.content[range.end..]).into();
        let changed = self.content != content;
        self.content = content;
        if changed {
            self.clear_content_overlays();
        }
        let offset = range.start + text.len();
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.marked_range = None;
        self.vertical_navigation = None;
        self.history.seal();
        self.refresh_highlight();
        self.pause_blink_cursor(cx);
        cx.emit(ContentSplice {
            removed: range,
            inserted: text.len(),
            pasted_atoms: Some(pasted_atoms).filter(|atoms| !atoms.is_empty()),
        });
        cx.emit(InputEvent::Edited);
        cx.notify();
    }

    /// Splice `text` over the current selection, leaving the caret after it —
    /// the manual equivalent of a committed `insertText` for a caller that
    /// delivers text without going through the platform input handler.
    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.selected_range();
        self.replace_range(range, text, cx);
    }

    /// Replace the painted find-match washes. Ranges must be sorted and
    /// non-overlapping; `active` indexes into `matches`. Purely visual — the
    /// content is untouched, so no [`InputEvent::Edited`] is emitted.
    pub fn set_search_matches(
        &mut self,
        matches: Vec<Range<usize>>,
        active: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.search_matches == matches && self.active_search_match == active {
            return;
        }
        self.search_matches = matches;
        self.active_search_match = active;
        cx.notify();
    }

    fn clear_content_overlays(&mut self) {
        self.search_matches.clear();
        self.active_search_match = None;
        self.annotation_ranges.clear();
    }

    /// Replace the painted annotation washes — `(byte range, emphasised)`
    /// pairs. Purely visual like [`Self::set_search_matches`]: the content is
    /// untouched, so no [`InputEvent::Edited`] is emitted.
    pub fn set_annotation_ranges(
        &mut self,
        ranges: Vec<(Range<usize>, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.annotation_ranges == ranges {
            return;
        }
        self.annotation_ranges = ranges;
        cx.notify();
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// A mouse drag is currently extending the selection. Callers offering a
    /// selection affordance gate on this so it only shows once the drag
    /// settles.
    pub fn is_selecting(&self) -> bool {
        self.is_selecting
    }

    /// Collapse the selection to a caret at its end, keeping the text —
    /// accepting a selection offer pins the range elsewhere and drops the
    /// wash.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let offset = self.selected_range.end;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.vertical_navigation = None;
        self.pause_blink_cursor(cx);
        cx.notify();
    }

    /// Move the selection to `range`, as find-next does when it lands on a
    /// match. Ignored unless the range sits on character boundaries, so a
    /// selection computed against stale content cannot split a code point.
    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if range.start > range.end
            || range.end > self.content.len()
            || !self.content.is_char_boundary(range.start)
            || !self.content.is_char_boundary(range.end)
        {
            return;
        }
        self.selected_range = range;
        self.selection_reversed = false;
        self.vertical_navigation = None;
        self.pause_blink_cursor(cx);
        cx.notify();
    }

    /// Select the whole content, the way reopening a find bar re-arms its
    /// query for retyping. Unlike the `SelectAll` action this needs no window.
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.vertical_navigation = None;
        self.pause_blink_cursor(cx);
        cx.notify();
    }

    /// The painted string's byte index for a content byte index. Masked
    /// fields render one [`MASK_BULLET`] per char and inline atoms paint
    /// their label where the marker sits, so every layout query translates;
    /// plain fields pass through.
    fn display_index(&self, content_index: usize) -> usize {
        let content_index = content_index.min(self.content.len());
        if self.masked {
            return self.content[..content_index].chars().count() * MASK_BULLET.len();
        }
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let mut display = content_index;
        for (position, atom) in self.marker_atoms() {
            if position >= content_index {
                break;
            }
            if position + marker_len <= content_index {
                display += atom
                    .map_or(0, InlineAtom::display_len)
                    .saturating_sub(marker_len);
            } else {
                // Inside the marker's bytes: snap to the label's leading
                // edge rather than mapping into its middle.
                display -= content_index - position;
            }
        }
        display
    }

    /// The content byte index for a painted byte index — the inverse of
    /// [`Self::display_index`]. A painted index inside an atom's label snaps
    /// to the marker's nearer edge, so a click never lands inside an atom.
    fn content_index(&self, display_index: usize) -> usize {
        if self.masked {
            let chars = display_index / MASK_BULLET.len();
            return self
                .content
                .char_indices()
                .nth(chars)
                .map(|(index, _)| index)
                .unwrap_or(self.content.len());
        }
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let mut delta = 0usize;
        for (position, atom) in self.marker_atoms() {
            let label_len = atom.map_or(0, InlineAtom::display_len);
            let label_start = position + delta;
            let label_end = label_start + label_len;
            if display_index < label_start {
                break;
            }
            if display_index < label_end {
                return if display_index - label_start < label_len / 2 {
                    position
                } else {
                    position + marker_len
                };
            }
            delta += label_len.saturating_sub(marker_len);
        }
        (display_index - delta).min(self.content.len())
    }

    /// Where `offset` sits in the window as of the last paint, with the line
    /// height, so a find bar can scroll a match into view. `None` until the
    /// field has painted once.
    pub fn position_for_offset(&self, offset: usize) -> Option<(Point<Pixels>, Pixels)> {
        let layout = self.last_layout.as_ref()?;
        let position =
            layout.position_for_index(self.display_index(offset.min(self.content.len())))?;
        Some((position, layout.line_height()))
    }

    /// The byte offset under `position` in window coordinates — `None` when
    /// the point lands outside the text proper: past a line's end, in the
    /// margins, or before the field has painted once. Hit-testing painted
    /// highlights uses this so clicks off a glyph never reach them.
    pub fn offset_for_position(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        layout
            .index_for_position(position)
            .ok()
            .map(|index| self.content_index(index))
    }

    /// Painted glyph boxes for a byte range of the current content, in window
    /// coordinates — one box per visual row the range covers. Floating
    /// surfaces anchored to the text (a selection's "Add to chat" pill, an
    /// annotation's comment card) read this. Empty until the field has
    /// painted once.
    pub fn range_bounds(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let Some(layout) = self.last_layout.as_ref() else {
            return Vec::new();
        };
        let range = self.display_index(range.start)..self.display_index(range.end);
        crate::md::render::range_rects(layout, &range, 0.0, 0.0)
    }

    /// Height of each logical line as laid out, so a gutter can put one number
    /// per line even when soft wrap gives a line several visual rows.
    ///
    /// Read from the previous frame's layout — a gutter is therefore one frame
    /// behind a reflow, which is invisible next to the reflow itself.
    pub fn wrapped_line_heights(&self) -> Vec<Pixels> {
        let Some(layout) = self.last_layout.as_ref() else {
            return Vec::new();
        };
        let line_height = layout.line_height();
        layout
            .line_layouts()
            .iter()
            .map(|line| line_height * (line.wrap_boundaries().len() + 1) as f32)
            .collect()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let changed = !self.content.is_empty();
        let removed = 0..self.content.len();
        self.content = "".into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.vertical_navigation = None;
        self.highlight.clear();
        // A programmatic clear is a new baseline, not an edit to step back
        // over — a submitted prompt should not resurface via the undo shortcut.
        if changed {
            self.clear_content_overlays();
            self.history = EditHistory::default();
            self.history_atoms = Arc::default();
        }
        self.pause_blink_cursor(cx);
        if changed {
            cx.emit(ContentSplice {
                removed,
                inserted: 0,
                pasted_atoms: None,
            });
            cx.emit(InputEvent::Edited);
        }
        cx.notify();
    }

    pub fn set_content(&mut self, content: impl Into<SharedString>, cx: &mut Context<Self>) {
        let content = content.into();
        let changed = self.content != content;
        let removed = 0..self.content.len();
        self.content = content;
        let offset = self.content.len();
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.marked_range = None;
        self.vertical_navigation = None;
        // A load or reload from disk is a new baseline: undoing into text
        // from before an external change would silently revert that change.
        // An unchanged reload keeps the history alive.
        if changed {
            self.clear_content_overlays();
            self.history = EditHistory::default();
            self.history_atoms = Arc::default();
        }
        self.refresh_highlight();
        self.pause_blink_cursor(cx);
        if changed {
            cx.emit(ContentSplice {
                removed,
                inserted: self.content.len(),
                pasted_atoms: None,
            });
            cx.emit(InputEvent::Edited);
        }
        cx.notify();
    }

    fn on_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Regaining focus is a gesture boundary — Zed finalizes its last
        // transaction here too — so edits from separate visits never merge
        // into one undo step.
        self.history.seal();
        // Sample the modality once, when focus lands: typing afterward keeps
        // `last_input_was_keyboard` true, but the ring must not appear for a
        // visit that began with a click.
        self.focused_via_keyboard = window.last_input_was_keyboard();
        self.blink_cursor.update(cx, |cursor, cx| cursor.start(cx));
        cx.emit(InputEvent::Focus);
    }

    fn on_blur(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // An armed focusing click dies with the focus it was tied to.
        self.focus_click_select_all = false;
        if self.context_menu_preserves_visual_focus() {
            cx.notify();
            return;
        }
        self.focused_via_keyboard = false;
        self.blink_cursor.update(cx, |cursor, cx| cursor.stop(cx));
    }

    fn pause_blink_cursor(&mut self, cx: &mut Context<Self>) {
        self.blink_cursor.update(cx, |cursor, cx| cursor.pause(cx));
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, true, cx);
    }

    /// Move or extend by one rendered row, not merely one newline-delimited
    /// line. This is the textarea convention: soft wraps count, and the
    /// original x goal survives a shorter row between two longer ones.
    fn move_vertically(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.mode == FieldMode::SingleLine {
            self.vertical_navigation = None;
            if extend {
                // The field is one row, so there is no row to step to, but a
                // native one-line field still extends to its own end here.
                let edge = if down { self.content.len() } else { 0 };
                if self.cursor_offset() == edge {
                    cx.propagate();
                } else {
                    self.select_to(edge, cx);
                }
                return;
            }
            cx.propagate();
            return;
        }

        // Extending grows from the moving end of the selection; a plain move
        // collapses to the near edge of whatever is selected.
        let anchor = if extend {
            self.cursor_offset()
        } else if down {
            self.selected_range.end
        } else {
            self.selected_range.start
        };
        let Some(layout) = self
            .last_layout
            .as_ref()
            .filter(|layout| layout.len() == self.display_len())
        else {
            // The field normally has a current layout whenever it can receive
            // a key. If an edit and this action race the next paint, let an
            // enclosing surface handle the arrow rather than navigating with
            // stale geometry.
            self.vertical_navigation = None;
            cx.propagate();
            return;
        };
        let row_count = visual_row_count(layout);
        if row_count == 0 {
            cx.propagate();
            return;
        }

        let bounds = layout.bounds();
        let layout_width = bounds.size.width;
        let continuing = if extend || self.selected_range.is_empty() {
            self.vertical_navigation.filter(|navigation| {
                navigation.cursor_offset == anchor
                    && navigation.layout_width == layout_width
                    && navigation.visual_row < row_count
            })
        } else {
            None
        };
        let (current_row, goal_x) = if let Some(navigation) = continuing {
            (navigation.visual_row, navigation.goal_x)
        } else {
            let Some(position) = layout.position_for_index(self.display_index(anchor)) else {
                self.vertical_navigation = None;
                cx.propagate();
                return;
            };
            let row = ((position.y - bounds.top()) / layout.line_height()) as usize;
            (row.min(row_count - 1), position.x - bounds.left())
        };
        let target_row = if down {
            (current_row + 1).min(row_count - 1)
        } else {
            current_row.saturating_sub(1)
        };

        // Past the first or last row the caret has nowhere to step, but a
        // selection keeps going to the field's own edge, as native does.
        if extend && target_row == current_row {
            let edge = if down { self.content.len() } else { 0 };
            if self.cursor_offset() == edge {
                cx.propagate();
            } else {
                self.select_to(edge, cx);
            }
            return;
        }

        let Some((display_offset, cursor_x)) = visual_row_offset_for_x(layout, target_row, goal_x)
        else {
            self.vertical_navigation = None;
            cx.propagate();
            return;
        };
        let offset = self.content_index(display_offset);

        let previous_range = self.selected_range.clone();
        let previous_row = continuing.map(|navigation| navigation.visual_row);
        if extend {
            self.extend_selection_to(offset);
        } else {
            self.selected_range = offset..offset;
            self.selection_reversed = false;
        }
        self.vertical_navigation = Some(VerticalNavigation {
            goal_x,
            visual_row: target_row,
            cursor_x,
            cursor_offset: self.cursor_offset(),
            layout_width,
        });
        self.pause_blink_cursor(cx);
        cx.notify();

        // Match Zed/native controls at the boundary: if neither the text
        // selection nor its soft-wrap affinity moved, an enclosing surface
        // gets a chance to use the arrow.
        if previous_range == self.selected_range && previous_row == Some(target_row) {
            cx.propagate();
        }
    }

    fn line_start(&mut self, _: &LineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to_row_edge(false, false, cx);
    }

    fn line_end(&mut self, _: &LineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to_row_edge(true, false, cx);
    }

    fn select_to_line_start(
        &mut self,
        _: &SelectToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_row_edge(false, true, cx);
    }

    fn select_to_line_end(&mut self, _: &SelectToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to_row_edge(true, true, cx);
    }

    /// Move or extend to the near end of the rendered row holding the caret,
    /// counting a soft wrap as a row the way the vertical motion above does.
    fn move_to_row_edge(&mut self, to_end: bool, extend: bool, cx: &mut Context<Self>) {
        let Some((offset, affinity)) = self.row_edge(to_end) else {
            // One row, or no layout to consult: fall back to the hard line
            // breaks, which need no geometry and are never wider than a row.
            let offset = if to_end {
                self.hard_line_end()
            } else {
                self.hard_line_start()
            };
            if extend {
                self.select_to(offset, cx);
            } else {
                self.move_to(offset, cx);
            }
            return;
        };
        if extend {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
        // Both calls above drop the soft-wrap affinity, and a caret landing on
        // a wrap boundary belongs to the row it was sent to rather than the
        // one that boundary is shared with. Restore it for the paint.
        if self.cursor_offset() == offset {
            self.vertical_navigation = Some(affinity);
        }
    }

    /// Byte offset of one end of the caret's rendered row, with the affinity
    /// that pins it to that row. `None` when the row is the whole field.
    fn row_edge(&self, to_end: bool) -> Option<(usize, VerticalNavigation)> {
        if self.mode == FieldMode::SingleLine {
            return None;
        }
        let layout = self
            .last_layout
            .as_ref()
            .filter(|layout| layout.len() == self.display_len())?;
        let row_count = visual_row_count(layout);
        if row_count == 0 {
            return None;
        }
        let bounds = layout.bounds();
        let layout_width = bounds.size.width;
        let cursor = self.cursor_offset();
        // An earlier vertical motion already knows which row the caret is on,
        // which is the one answer a wrap boundary cannot be read back from.
        let row = self
            .vertical_navigation
            .filter(|navigation| {
                navigation.cursor_offset == cursor
                    && navigation.layout_width == layout_width
                    && navigation.visual_row < row_count
            })
            .map(|navigation| navigation.visual_row)
            .or_else(|| {
                let position = layout.position_for_index(self.display_index(cursor))?;
                let row = ((position.y - bounds.top()) / layout.line_height()) as usize;
                Some(row.min(row_count - 1))
            })?;
        let goal_x = if to_end { layout_width } else { px(0.) };
        let (display_offset, cursor_x) = visual_row_offset_for_x(layout, row, goal_x)?;
        let offset = self.content_index(display_offset);
        Some((
            offset,
            VerticalNavigation {
                goal_x: cursor_x,
                visual_row: row,
                cursor_x,
                cursor_offset: offset,
                layout_width,
            },
        ))
    }

    /// ctrl-a: AppKit's `moveToBeginningOfParagraph:`. It stops at the start
    /// of the caret's own paragraph and stays there on a repeat.
    fn paragraph_start(&mut self, _: &ParagraphStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.hard_line_start(), cx);
    }

    fn paragraph_end(&mut self, _: &ParagraphEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.hard_line_end(), cx);
    }

    fn select_to_paragraph_start(
        &mut self,
        _: &SelectToParagraphStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.hard_line_start(), cx);
    }

    fn select_to_paragraph_end(
        &mut self,
        _: &SelectToParagraphEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.hard_line_end(), cx);
    }

    /// alt-up: AppKit's `moveParagraphBackward:`, which steps to the previous
    /// paragraph when the caret already sits at a start.
    fn paragraph_backward(
        &mut self,
        _: &ParagraphBackward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.paragraph_start_offset(), cx);
    }

    fn paragraph_forward(&mut self, _: &ParagraphForward, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.paragraph_end_offset(), cx);
    }

    fn select_paragraph_backward(
        &mut self,
        _: &SelectParagraphBackward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.paragraph_start_offset(), cx);
    }

    fn select_paragraph_forward(
        &mut self,
        _: &SelectParagraphForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.paragraph_end_offset(), cx);
    }

    /// Start of the newline-delimited paragraph holding the caret, or of the
    /// one before it when the caret already sits at a start — repeating the
    /// chord has to keep moving.
    fn paragraph_start_offset(&self) -> usize {
        let cursor = self.cursor_offset();
        let before = &self.content[..cursor];
        match before.rfind('\n') {
            Some(index) if index + 1 < cursor => index + 1,
            Some(index) => before[..index].rfind('\n').map_or(0, |index| index + 1),
            None => 0,
        }
    }

    /// Start of the newline-delimited line holding the caret, with no
    /// stepping to the previous one: the kill and fallback bound.
    fn hard_line_start(&self) -> usize {
        self.content[..self.cursor_offset()]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    /// End of the newline-delimited line holding the caret, the offset of its
    /// `\n` or the end of the field.
    fn hard_line_end(&self) -> usize {
        let cursor = self.cursor_offset();
        self.content[cursor..]
            .find('\n')
            .map_or(self.content.len(), |index| cursor + index)
    }

    /// End of the paragraph holding the caret, or of the next one when the
    /// caret already sits at an end.
    fn paragraph_end_offset(&self) -> usize {
        let cursor = self.cursor_offset();
        match self.content[cursor..].find('\n') {
            Some(0) => {
                let next = cursor + 1;
                self.content[next..]
                    .find('\n')
                    .map_or(self.content.len(), |index| next + index)
            }
            Some(index) => cursor + index,
            None => self.content.len(),
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn move_to_previous_word(
        &mut self,
        _: &MoveToPreviousWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = if self.selected_range.is_empty() {
            previous_word_boundary(&self.content, self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(offset, cx);
    }

    fn move_to_next_word(&mut self, _: &MoveToNextWord, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selected_range.is_empty() {
            next_word_boundary(&self.content, self.cursor_offset())
        } else {
            self.selected_range.end
        };
        self.move_to(offset, cx);
    }

    fn select_to_start(&mut self, _: &SelectToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx);
    }

    fn select_to_end(&mut self, _: &SelectToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), cx);
    }

    fn select_to_previous_word(
        &mut self,
        _: &SelectToPreviousWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(
            previous_word_boundary(&self.content, self.cursor_offset()),
            cx,
        );
    }

    fn select_to_next_word(
        &mut self,
        _: &SelectToNextWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(next_word_boundary(&self.content, self.cursor_offset()), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.content.is_empty() {
            // Nothing to delete; owners with something staged behind the
            // field (the composer's attachments) listen for this instead.
            cx.emit(InputEvent::BackspaceOnEmpty);
            return;
        }
        if self.selected_range.is_empty() {
            if self.list_continuation && self.delete_empty_list_item(window, cx) {
                return;
            }
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// With [`list_continuation`](Self::list_continuation), backspace on a
    /// line that is only its Markdown list marker deletes the item outright
    /// — the line and a break beside it — and leaves the caret at the end
    /// of the previous line, undoing the continuation
    /// [`insert_newline`](Self::insert_newline) opened. The rest of an
    /// ordered run shifts down a number, the mirror of the newline path's
    /// shift up. Returns whether the keystroke was consumed.
    fn delete_empty_list_item(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let line_start = self.hard_line_start();
        let line_end = self.hard_line_end();
        let line = &self.content[line_start..line_end];
        let Some(item) = highlight::list_item(line) else {
            return false;
        };
        if !line[item.body_start..].trim().is_empty() {
            return false;
        }
        // Take the break before the line so the caret lands at the previous
        // line's end; the first line has none, so it takes the one after.
        let caret = line_start.saturating_sub(1);
        let mut start = caret;
        let mut end = if line_start > 0 {
            line_end
        } else {
            (line_end + 1).min(self.content.len())
        };
        let mut text = String::new();
        if let Some(number) = item.number {
            // The rest of the ordered run shifts down a number. A deeper
            // indent belongs to a nested list and passes through; anything
            // else ends the run.
            let mut expected = number;
            let mut lines = Vec::new();
            let mut run_end = line_end;
            let mut pos = line_end + 1;
            while pos <= self.content.len() {
                let next_end = self.content[pos..]
                    .find('\n')
                    .map_or(self.content.len(), |i| pos + i);
                let next_line = &self.content[pos..next_end];
                match highlight::list_item(next_line) {
                    Some(next) if next.number.is_some() && next.indent == item.indent => {
                        lines.push(format!(
                            "{}{}{}",
                            &next_line[..next.indent],
                            expected,
                            &next_line[next.marker_end - 1..]
                        ));
                        expected += 1;
                    }
                    Some(next) if next.indent > item.indent => {
                        lines.push(next_line.to_owned());
                    }
                    _ => break,
                }
                run_end = next_end;
                pos = next_end + 1;
            }
            if !lines.is_empty() {
                // Rewriting the run keeps the break ahead of the line: the
                // splice starts at the line and the joined lines take the
                // place of the old run.
                start = line_start;
                end = run_end;
                text = lines.join("\n");
            }
        }
        self.select_range(start..end, cx);
        self.replace_text_in_range(None, &text, window, cx);
        // The splice leaves the caret behind the rewritten run; it belongs
        // at the previous line's end.
        self.select_range(caret..caret, cx);
        true
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            // Without a trustworthy layout the hard line break is the bound:
            // a stale row must never cost more than the line.
            let offset = self
                .row_edge(false)
                .map_or_else(|| self.hard_line_start(), |(offset, _)| offset);
            self.select_to(offset, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let offset = self
                .row_edge(true)
                .map_or_else(|| self.hard_line_end(), |(offset, _)| offset);
            self.select_to(self.kill_end_taking_the_break(offset), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// ctrl-u: kill to the start of the logical line, readline's
    /// `unix-line-discard`. At the line start there is nothing to take.
    fn delete_to_paragraph_start(
        &mut self,
        _: &DeleteToParagraphStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(self.hard_line_start(), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// ctrl-k: AppKit's `deleteToEndOfParagraph:`, which ignores soft wraps.
    fn delete_to_paragraph_end(
        &mut self,
        _: &DeleteToParagraphEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let offset = self.kill_end_taking_the_break(self.hard_line_end());
            self.select_to(offset, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// Standing on the break itself, a forward kill takes it and joins the
    /// next line up, the way readline and NSTextView do.
    fn kill_end_taking_the_break(&self, offset: usize) -> usize {
        let cursor = self.cursor_offset();
        if offset == cursor && self.content[cursor..].starts_with('\n') {
            cursor + 1
        } else {
            offset
        }
    }

    fn delete_to_previous_word(
        &mut self,
        _: &DeleteToPreviousWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(
                previous_word_boundary(&self.content, self.cursor_offset()),
                cx,
            );
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_next_word(
        &mut self,
        _: &DeleteToNextWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            self.select_to(next_word_boundary(&self.content, self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        // Selecting a whole chip with Shift+Arrow makes Enter its keyboard
        // equivalent of a click; an ordinary caret still submits/inserts.
        if self.content.get(self.selected_range.clone()) == Some("\u{FFF9}")
            && self.marker_atoms().any(|(marker, atom)| {
                marker == self.selected_range.start
                    && atom.is_some_and(|atom| atom.tooltip.is_some())
            })
        {
            cx.emit(InputEvent::InlineAtomClicked(self.selected_range.start));
            return;
        }
        if self.mode == FieldMode::MultiLine && !self.submit_on_enter {
            self.insert_newline(window, cx);
            return;
        }
        // The content survives its own submission — a find bar's Enter means
        // "find next", not "send" — and goes out untrimmed because leading or
        // trailing spaces are part of what is searched for. An owner that
        // consumes what it submits (the composer wrapper) trims and clears.
        cx.emit(InputEvent::Submit(self.content.to_string()));
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == FieldMode::SingleLine {
            // Find bars and picker fields assign Shift+Enter their own meaning.
            cx.propagate();
            return;
        }
        self.insert_newline(window, cx);
    }

    fn indent_bullet(&mut self, _: &IndentBullet, _: &mut Window, cx: &mut Context<Self>) {
        self.change_bullet_indent(false, cx);
    }

    fn outdent_bullet(&mut self, _: &OutdentBullet, _: &mut Window, cx: &mut Context<Self>) {
        self.change_bullet_indent(true, cx);
    }

    fn change_bullet_indent(&mut self, outdent: bool, cx: &mut Context<Self>) {
        if self.read_only || !self.list_continuation || !self.selected_range.is_empty() {
            cx.propagate();
            return;
        }
        let start = self.hard_line_start();
        let line = &self.content[start..self.hard_line_end()];
        let Some(item) = highlight::list_item(line).filter(|item| item.number.is_none()) else {
            cx.propagate();
            return;
        };
        // A preceding bullet supplies the parent when nesting. Stop at the
        // start of this list, allowing indented continuation text in between.
        let has_previous = self.content[..start]
            .lines()
            .rev()
            .find(|line| {
                line.trim().is_empty()
                    || highlight::list_item(line).is_some()
                    || !line.starts_with(' ')
            })
            .and_then(highlight::list_item)
            .is_some_and(|previous| previous.number.is_none());
        if !has_previous {
            // Consume the key: propagating would insert a literal tab in
            // the field, changing the first bullet's text or indentation.
            return;
        }

        let caret = self.cursor_offset();
        if outdent {
            let removed = item.indent.min(2);
            if removed == 0 {
                return;
            }
            self.replace_range(start..start + removed, "", cx);
            let caret = caret.saturating_sub(removed).max(start);
            self.select_range(caret..caret, cx);
        } else {
            self.replace_range(start..start, "  ", cx);
            self.select_range(caret + 2..caret + 2, cx);
        }
    }

    /// A `\n` at the caret — or, with
    /// [`list_continuation`](Self::list_continuation), the next Markdown list
    /// item when the caret's line is one. What counts as a marker is the
    /// highlighter's own rule, [`highlight::list_item`].
    fn insert_newline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_continuation && self.selected_range.is_empty() {
            let line_start = self.hard_line_start();
            let line_end = self.hard_line_end();
            let line = &self.content[line_start..line_end];
            if let Some(item) = highlight::list_item(line) {
                if line[item.body_start..].trim().is_empty() {
                    // A marker-only line sheds the marker, leaving the blank
                    // line the caret lands on — the way out of the list.
                    self.select_range(line_start..line_end, cx);
                    self.replace_text_in_range(None, "", window, cx);
                } else if self.cursor_offset() - line_start >= item.body_start {
                    // The text after the caret flows into the new item.
                    let cursor = self.cursor_offset();
                    let mut text = format!("\n{}{}", &line[..item.indent], item.next_marker);
                    if let Some(number) = item.number {
                        // The rest of the ordered run shifts down a number.
                        // A deeper indent belongs to a nested list and
                        // passes through; anything else ends the run.
                        let mut expected = number + 2;
                        let mut lines = Vec::new();
                        let mut end = cursor;
                        let mut pos = line_end + 1;
                        while pos <= self.content.len() {
                            let next_end = self.content[pos..]
                                .find('\n')
                                .map_or(self.content.len(), |i| pos + i);
                            let next_line = &self.content[pos..next_end];
                            match highlight::list_item(next_line) {
                                Some(next)
                                    if next.number.is_some() && next.indent == item.indent =>
                                {
                                    lines.push(format!(
                                        "{}{}{}",
                                        &next_line[..next.indent],
                                        expected,
                                        &next_line[next.marker_end - 1..]
                                    ));
                                    expected += 1;
                                }
                                Some(next) if next.indent > item.indent => {
                                    lines.push(next_line.to_owned());
                                }
                                _ => break,
                            }
                            end = next_end;
                            pos = next_end + 1;
                        }
                        if !lines.is_empty() {
                            text = format!(
                                "{}{}\n{}",
                                text,
                                &self.content[cursor..line_end],
                                lines.join("\n")
                            );
                            self.select_range(cursor..end, cx);
                            self.replace_text_in_range(None, &text, window, cx);
                            // The splice ran past the renumbered lines; the
                            // caret belongs behind the new item's marker.
                            let caret = cursor + 1 + item.indent + item.next_marker.len();
                            self.select_range(caret..caret, cx);
                            return;
                        }
                    }
                    self.replace_text_in_range(None, &text, window, cx);
                } else {
                    // A caret inside the marker itself breaks plainly.
                    self.replace_text_in_range(None, "\n", window, cx);
                }
                return;
            }
        }
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn clear_field(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        if !self.clear_on_escape || self.content.is_empty() {
            cx.propagate();
            return;
        }
        self.clear(cx);
    }

    fn submit_steer(&mut self, _: &SubmitSteer, _: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            // For a one-line field the forceful chord is just Enter.
            FieldMode::SingleLine => {
                cx.emit(InputEvent::Submit(self.content.to_string()));
            }
            // Steering is prompt vocabulary. The field only propagates the
            // action; the composer wrapper claims it from an outer handler.
            FieldMode::MultiLine => cx.propagate(),
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        self.paste_clipboard_item(&clipboard, cx);
    }

    pub fn paste_clipboard_item(&mut self, clipboard: &ClipboardItem, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.accepts_media_paste
            && let Some(entries) = media_paste_entries(clipboard)
        {
            cx.emit(MediaPaste(entries));
            return;
        }
        if self.accepts_collapsed_paste
            && let Some(content) = ChipContent::from_clipboard(clipboard)
        {
            let submit_text = self
                .paste_submit_text
                .as_ref()
                .and_then(|parse| parse(&content.text));
            let text = submit_text.unwrap_or(&content.text);
            if submit_text != Some("") {
                self.replace_range_with_atoms(self.selected_range(), text, content.atoms, cx);
            }
            if submit_text.is_some() {
                cx.emit(PasteSubmit);
            }
            return;
        }
        let Some(text) = clipboard.text() else {
            return;
        };
        let submit_text = self
            .paste_submit_text
            .as_ref()
            .and_then(|parse| parse(&text));
        if submit_text == Some("") {
            cx.emit(PasteSubmit);
            return;
        }
        let submit = submit_text.is_some();
        let text = submit_text.unwrap_or(&text);
        let text = pasted_text_for_mode(self.mode, text);
        // A paste is its own undo step, never part of the typing around it —
        // the native NSTextView boundary, stricter than Zed's time grouping.
        self.history.seal();
        // Inside a Markdown blockquote the paste continues the quote — each
        // pasted line after the first opens with the caret line's `>` run.
        let text = self.quote_continued(&text).unwrap_or(text);
        // A marked paste must be part of the draft before the submit event,
        // including when normal paste would stage a text attachment.
        if !submit && self.accepts_collapsed_paste && collapsible_paste(self.mode, &text) {
            cx.emit(CollapsedPaste(text));
            return;
        }
        self.replace_committed(None, &text, false, cx);
        self.history.seal();
        if submit {
            cx.emit(PasteSubmit);
        }
    }

    /// A multi-line paste landing inside a Markdown blockquote continues the
    /// quote: each pasted line after the first opens with the caret line's
    /// `>` run — `> ` under a `> ` line, `>> ` under a `>> ` one — and a
    /// blank pasted line keeps a bare `>` so the quote never breaks. The
    /// first pasted line stays inline; it lands behind the marker already
    /// on the caret's line. Part of
    /// [`list_continuation`](Self::list_continuation)'s Markdown awareness,
    /// reading the quote the highlighter's own way,
    /// [`highlight::blockquote`].
    fn quote_continued(&self, text: &str) -> Option<String> {
        if !self.list_continuation || !text.contains('\n') {
            return None;
        }
        let line_start = self.hard_line_start();
        let line = &self.content[line_start..self.hard_line_end()];
        let quote = highlight::blockquote(line)?;
        // A caret inside the marker run itself is outside the quote's text
        // — the same rule a list marker holds a newline to.
        if self.cursor_offset() - line_start < quote.marker_end {
            return None;
        }
        let prefix = &line[..quote.body_start];
        let bare = prefix.trim_end();
        let mut out = String::with_capacity(text.len() + text.matches('\n').count() * prefix.len());
        for (index, segment) in text.split('\n').enumerate() {
            if index > 0 {
                out.push('\n');
                out.push_str(if segment.is_empty() { bare } else { prefix });
            }
            out.push_str(segment);
        }
        Some(out)
    }

    /// `content[range]` with each [`INLINE_ATOM_MARKER`] swapped for its
    /// clipboard representation, falling back to the painted label.
    fn export_text(&self, range: &Range<usize>) -> String {
        let slice = &self.content[range.clone()];
        if !slice.contains(INLINE_ATOM_MARKER) {
            return slice.to_owned();
        }
        // Labels pair with markers in content order, so the markers ahead of
        // the slice claim the leading labels first.
        let offset = self.content[..range.start]
            .matches(INLINE_ATOM_MARKER)
            .count();
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let mut out = String::with_capacity(slice.len());
        let mut rest = slice;
        // Copy hidden content when supplied, without the painted icon slot.
        let mut atoms = self.inline_atoms.iter().skip(offset);
        while let Some(index) = rest.find(INLINE_ATOM_MARKER) {
            out.push_str(&rest[..index]);
            if let Some(atom) = atoms.next() {
                out.push_str(atom.copy_text.as_ref().unwrap_or(&atom.label));
            }
            rest = &rest[index + marker_len..];
        }
        out.push_str(rest);
        out
    }

    fn clipboard_item(&self, range: &Range<usize>) -> ClipboardItem {
        let mut content = ChipContent::default();
        let mut position = range.start;
        for (offset, atom) in self
            .content
            .match_indices(INLINE_ATOM_MARKER)
            .zip(&self.inline_atoms)
            .filter_map(|((offset, _), atom)| (range.contains(&offset)).then_some((offset, atom)))
        {
            content.text.push_str(&self.content[position..offset]);
            if let Some(atom) = &atom.clipboard_atom {
                content.atoms.push((content.text.len(), atom.clone()));
                content.text.push(INLINE_ATOM_MARKER);
            } else {
                content
                    .text
                    .push_str(atom.copy_text.as_ref().unwrap_or(&atom.label));
            }
            position = offset + INLINE_ATOM_MARKER.len_utf8();
        }
        content.text.push_str(&self.content[position..range.end]);
        content.clipboard_item(self.export_text(range))
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // A masked field never puts its content on the clipboard.
        if self.masked {
            cx.propagate();
            return;
        }
        if self.selected_range.is_empty() {
            // Nothing here to copy. The composer holds focus almost all the
            // time, so propagating lets an outer handler — the transcript's
            // text selection — answer the keystroke instead of swallowing it.
            cx.propagate();
            return;
        }
        cx.write_to_clipboard(self.clipboard_item(&self.selected_range));
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            if !self.masked {
                cx.write_to_clipboard(self.clipboard_item(&self.selected_range));
            }
            // Like paste, a cut never coalesces with surrounding deletions.
            self.history.seal();
            self.replace_text_in_range(None, "", window, cx);
            self.history.seal();
        }
    }

    /// Apply committed text over `range_utf16` — the selection when `None`,
    /// as it is for typing, paste, and the editing actions. `surround`
    /// marks the plain typing path: a delimiter keystroke over a non-empty
    /// selection wraps it when the field opted in via
    /// [`Self::wrap_selection`]. Paste passes `false` so the clipboard's
    /// text always replaces.
    fn replace_committed(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        surround: bool,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        // While text is marked, macOS reports replacement ranges relative to
        // the marked text, so the marked span itself is the commit target —
        // Zed's reading of the protocol. Absolute ranges only arrive outside
        // composition (e.g. the Accessibility Keyboard's completions).
        let composing = self.marked_range.is_some();
        let range = self.marked_range.clone().unwrap_or_else(|| {
            range_utf16
                .as_ref()
                .map(|range| self.range_from_utf16(range))
                .unwrap_or(self.selected_range.clone())
        });
        // Wrapping splices the pair around the selection's own text and
        // keeps that text selected, so a second delimiter re-wraps it.
        let pair = (surround
            && self.wrap_selection
            && !composing
            && !range.is_empty()
            && range == self.selected_range)
            .then(|| surround_pair(new_text))
            .flatten();
        let (new_text, selection) = match pair {
            Some((open, close)) => {
                let start = range.start + open.len();
                (
                    format!("{open}{}{close}", &self.content[range.clone()]),
                    start..start + (range.end - range.start),
                )
            }
            None => {
                let offset = range.start + new_text.len();
                (new_text.to_owned(), offset..offset)
            }
        };
        self.record_edit_history(&range, &new_text, composing);
        let previous = self.content.clone();
        self.content =
            (self.content[..range.start].to_owned() + &new_text + &self.content[range.end..])
                .into();
        self.selected_range = selection;
        self.marked_range = None;
        self.vertical_navigation = None;
        if composing {
            self.history.finalize_composition();
        }
        self.refresh_highlight();
        self.pause_blink_cursor(cx);
        if previous != self.content {
            self.clear_content_overlays();
            cx.emit(ContentSplice {
                removed: range,
                inserted: new_text.len(),
                pasted_atoms: None,
            });
            cx.emit(InputEvent::Edited);
        }
        cx.notify();
    }

    /// Route a splice into the history before it is applied: composition
    /// splices amend the open composition step, everything else records —
    /// and possibly coalesces — normally.
    fn record_edit_history(&mut self, range: &Range<usize>, new_text: &str, composing: bool) {
        let atoms = self.clipboard_atoms();
        if composing {
            self.history.record_composition(
                &self.content,
                range,
                new_text,
                self.selected_range.clone(),
                self.selection_reversed,
                Instant::now(),
            );
        } else {
            self.history.record(
                &self.content,
                range,
                new_text,
                self.selected_range.clone(),
                self.selection_reversed,
                Instant::now(),
            );
        }
        if let Some(record) = self.history.undo.last_mut() {
            record.atoms_before.get_or_insert(atoms);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        // While text is marked the IME owns the field; undoing under an
        // active composition would desync it.
        if self.read_only || self.marked_range.is_some() {
            return;
        }
        let Some((content, selection, selection_reversed)) = self.history.undo(&self.content)
        else {
            // Nothing left to undo here — let a surrounding handler take it
            // (the workspace restores a used draft on ⌘Z).
            cx.propagate();
            return;
        };
        let atoms = self
            .history
            .redo
            .last()
            .and_then(|record| record.atoms_before.clone());
        self.apply_history_step(content, selection, selection_reversed, atoms, cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.marked_range.is_some() {
            return;
        }
        let Some((content, selection, selection_reversed)) = self.history.redo(&self.content)
        else {
            return;
        };
        let atoms = self
            .history
            .undo
            .last()
            .and_then(|record| record.atoms_after.clone());
        self.apply_history_step(content, selection, selection_reversed, atoms, cx);
    }

    fn apply_history_step(
        &mut self,
        content: String,
        selection: Range<usize>,
        selection_reversed: bool,
        atoms: Option<Arc<Vec<(usize, ClipboardAtom)>>>,
        cx: &mut Context<Self>,
    ) {
        let removed = 0..self.content.len();
        let content: SharedString = content.into();
        if self.content != content {
            self.clear_content_overlays();
        }
        self.content = content;
        self.selected_range = selection;
        self.selection_reversed = selection_reversed;
        self.marked_range = None;
        self.vertical_navigation = None;
        self.refresh_highlight();
        self.pause_blink_cursor(cx);
        cx.emit(ContentSplice {
            removed,
            inserted: self.content.len(),
            pasted_atoms: atoms.map(|atoms| (*atoms).clone()),
        });
        cx.emit(InputEvent::Edited);
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vertical_navigation = None;
        self.is_selecting = true;
        self.selected_word_range = None;
        // A plain click that is also the focusing click arms select-all for
        // its release. This handler runs before gpui's focus-on-mouse-down
        // transfer (user listeners dispatch first in the bubble phase), so
        // the pre-click focus is still observable here.
        self.focus_click_select_all = self.select_all_on_focus_click
            && event.click_count == 1
            && !event.modifiers.shift
            && !self.is_visually_focused(window);
        let offset = self.index_for_mouse_position(event.position);

        if event.click_count >= 3 {
            self.selected_range = 0..self.content.len();
            self.selection_reversed = false;
            self.selected_word_range = Some(self.selected_range.clone());
            self.pause_blink_cursor(cx);
            cx.notify();
            return;
        }

        if event.click_count == 2 {
            // A double-click on an atom's painted label snaps to the marker's
            // edge — treat either edge as the marker, select it, and let the
            // owner decide what activating the atom means.
            let marker_len = INLINE_ATOM_MARKER.len_utf8();
            let marker_range = self.content[offset.min(self.content.len())..]
                .starts_with(INLINE_ATOM_MARKER)
                .then(|| {
                    offset.min(self.content.len())..offset.min(self.content.len()) + marker_len
                })
                .or_else(|| {
                    (offset >= marker_len
                        && self.content[offset - marker_len..offset].ends_with(INLINE_ATOM_MARKER))
                    .then(|| offset - marker_len..offset)
                });
            if let Some(range) = marker_range {
                self.selected_range = range.clone();
                self.selection_reversed = false;
                self.selected_word_range = Some(range.clone());
                self.pause_blink_cursor(cx);
                cx.emit(InputEvent::InlineAtomActivated(range.start));
                cx.notify();
                return;
            }
            let range = word_range_at(&self.content, offset);
            self.selected_range = range.clone();
            self.selection_reversed = false;
            self.selected_word_range = (!range.is_empty()).then_some(range);
            self.pause_blink_cursor(cx);
            cx.notify();
            return;
        }

        // A click on an atom's painted chip is button-like: the caret snaps
        // to the marker's edge, no selection may grow off the label, and
        // the owner decides what the click means.
        if !event.modifiers.shift
            && let Some(marker) = self.atom_at_position(event.position)
        {
            self.is_selecting = false;
            self.focus_click_select_all = false;
            self.move_to(offset, cx);
            cx.emit(InputEvent::InlineAtomClicked(marker));
            return;
        }

        if event.modifiers.shift {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
    }

    fn on_context_mouse_down(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = false;
        self.selected_word_range = None;
        if self.focus_click_select_all {
            self.focus_click_select_all = false;
            self.select_all_text(cx);
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
            // Growing a real drag-selection turns the focusing click into a
            // range selection; releasing must keep it.
            if !self.selected_range.is_empty() {
                self.focus_click_select_all = false;
            }
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.vertical_navigation = None;
        self.pause_blink_cursor(cx);
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(layout) = self.last_layout.as_ref() else {
            return 0;
        };
        let display = layout
            .index_for_position(position)
            .unwrap_or_else(|index| index);
        self.content_index(display).min(self.content.len())
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.vertical_navigation = None;
        self.extend_selection_to(offset);
        self.pause_blink_cursor(cx);
        cx.notify();
    }

    /// Move the selection's live end to `offset`, keeping the soft-wrap
    /// affinity for callers that track a row themselves.
    fn extend_selection_to(&mut self, offset: usize) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        if let Some(word_range) = self.selected_word_range.as_ref() {
            self.selected_range.start = self.selected_range.start.min(word_range.start);
            self.selected_range.end = self.selected_range.end.max(word_range.end);
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for character in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += character.len_utf16();
            utf8_offset += character.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for character in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += character.len_utf8();
            utf16_offset += character.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    /// Resolves a range whose endpoints count UTF-16 units from `base`, the
    /// form macOS uses for everything relative to the marked text. The offsets
    /// have to be added in UTF-16 before the conversion; converting first and
    /// adding to `base` overshoots once anything multi-byte precedes it.
    fn range_from_relative_utf16(&self, base: usize, range: &Range<usize>) -> Range<usize> {
        let base_utf16 = self.offset_to_utf16(base);
        self.range_from_utf16(&(base_utf16 + range.start..base_utf16 + range.end))
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.content.len())
    }
}

fn previous_word_boundary(content: &str, offset: usize) -> usize {
    content[..offset]
        .split_word_bound_indices()
        .rev()
        .find(|(_, segment)| !segment.chars().all(char::is_whitespace))
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_word_boundary(content: &str, offset: usize) -> usize {
    content[offset..]
        .split_word_bound_indices()
        .find(|(_, segment)| !segment.chars().all(char::is_whitespace))
        .map(|(index, segment)| offset + index + segment.len())
        .unwrap_or(content.len())
}

fn word_range_at(content: &str, offset: usize) -> Range<usize> {
    content
        .split_word_bound_indices()
        .find_map(|(index, segment)| {
            let range = index..index + segment.len();
            range.contains(&offset).then_some(range)
        })
        .unwrap_or(offset..offset)
}

impl EventEmitter<InputEvent> for TextInput {}
impl EventEmitter<MediaPaste> for TextInput {}
impl EventEmitter<CollapsedPaste> for TextInput {}
impl EventEmitter<PasteSubmit> for TextInput {}
impl EventEmitter<ContentSplice> for TextInput {}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
        self.history.finalize_composition();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_committed(range_utf16, new_text, true, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        // A range arriving while text is marked is relative to the marked
        // text, and clipped to it the way Zed clips; only without marked
        // text is it absolute.
        let range = match (range_utf16.as_ref(), self.marked_range.as_ref()) {
            (Some(range_utf16), Some(marked)) => {
                let absolute = self.range_from_relative_utf16(marked.start, range_utf16);
                absolute.start.clamp(marked.start, marked.end)
                    ..absolute.end.clamp(marked.start, marked.end)
            }
            (Some(range_utf16), None) => self.range_from_utf16(range_utf16),
            (None, Some(marked)) => marked.clone(),
            (None, None) => self.selected_range.clone(),
        };
        self.record_edit_history(&range, new_text, true);
        let previous = self.content.clone();
        self.content =
            (self.content[..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.marked_range =
            (!new_text.is_empty()).then_some(range.start..range.start + new_text.len());
        // Empty composition text is a cancel; close its undo step so a
        // netted-out composition leaves no trace.
        if self.marked_range.is_none() {
            self.history.finalize_composition();
        }
        // The composition's selection is also relative to the marked text,
        // which now starts at `range.start`.
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|new_range| self.range_from_relative_utf16(range.start, new_range))
            .unwrap_or_else(|| {
                let offset = range.start + new_text.len();
                offset..offset
            });
        self.vertical_navigation = None;
        self.pause_blink_cursor(cx);
        if previous != self.content {
            self.clear_content_overlays();
            cx.emit(ContentSplice {
                removed: range,
                inserted: new_text.len(),
                pasted_atoms: None,
            });
            cx.emit(InputEvent::Edited);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = match self.last_layout.as_ref() {
            Some(l) => l,
            None => {
                return Some(Bounds::new(
                    bounds.origin,
                    size(px(2.0), sp(self.line_height).to_pixels(window.rem_size())),
                ));
            }
        };

        let line_height = layout.line_height();
        let range = self.range_from_utf16(&range_utf16);
        let layout_len = layout.len();

        let start_idx = self.display_index(range.start).min(layout_len);
        let end_idx = self.display_index(range.end).min(layout_len);

        let start = layout
            .position_for_index(start_idx)
            .unwrap_or(bounds.origin);
        let end = if start_idx == end_idx {
            start
        } else {
            layout.position_for_index(end_idx).unwrap_or(start)
        };

        let res = if start.y == end.y {
            let width = (end.x - start.x).max(px(2.0));
            Bounds::new(start, size(width, line_height))
        } else {
            Bounds::from_corners(start, point(bounds.right(), start.y + line_height))
        };

        Some(res)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        let display_index = layout
            .index_for_position(point)
            .unwrap_or_else(|index| index);
        let utf8_index = self.content_index(display_index).min(self.content.len());
        Some(self.offset_to_utf16(utf8_index))
    }
}

fn visual_row_count(layout: &TextLayout) -> usize {
    layout
        .line_layouts()
        .iter()
        .map(|line| line.wrap_boundaries().len() + 1)
        .sum()
}

/// Composer and transcript share inset, rounded chip chrome. Horizontal
/// padding is reserved in the shaped text rather than added to the wash.
pub(crate) const ATOM_CHIP_INSET_Y: Pixels = px(2.0);
pub(crate) const ATOM_CHIP_RADIUS: Pixels = px(4.0);

/// The face [`ATOM_ICON_SLOT`] shapes in: the platform's UI font, whose
/// em/en spaces carry their nominal advances on every supported system.
/// The label's own family can't be trusted — a face without those glyphs
/// substitutes a fallback whose advances are a fraction of an em, and the
/// slot collapses under the icon it reserves.
pub(crate) fn atom_slot_font(weight: FontWeight) -> Font {
    let mut slot = font(crate::fonts::DEFAULT_UI_FAMILY);
    slot.weight = weight;
    slot
}

/// Paint a glyph in its reserved slot, leaving the same edge padding and
/// label gap for both widths. Measure the trailing edge space in the same
/// UI face as the slot, so font advance rounding cannot unbalance the edges.
pub(crate) fn atom_glyph_bounds(
    chip: Bounds<Pixels>,
    slot: Bounds<Pixels>,
    padding: Pixels,
) -> Bounds<Pixels> {
    let gap = padding * (ATOM_CHIP_GAP_EM / ATOM_CHIP_PADDING_EM);
    let glyph = (slot.size.width - padding - gap).max(Pixels::ZERO);
    Bounds::new(
        point(slot.left() + padding, chip.center().y - glyph / 2.0),
        size(glyph, glyph),
    )
}

/// A mention avatar is approximately 90% of a body-text chip's height.
pub const ATOM_AVATAR_SCALE: f32 = 0.9;

/// The chip rect a display-coordinate `range` paints behind an atom's
/// label — one per visual row the label spans — in the window coordinates
/// `layout` was laid out into.
fn atom_chip_bounds(layout: &TextLayout, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let line_height = layout.line_height();
    let mut chips = Vec::new();
    let mut line_origin = layout.bounds().origin;
    let mut line_start = 0usize;
    for line in layout.line_layouts() {
        let line_len = line.len();
        if range.end > line_start && range.start < line_start + line_len {
            // A wrap boundary's glyph index is the following row's first
            // byte — the current row's exclusive end.
            let mut row_start = 0usize;
            let row_ends = line
                .wrap_boundaries()
                .iter()
                .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
                .chain([line_len]);
            for (row_index, row_end) in row_ends.enumerate() {
                let start = range.start.saturating_sub(line_start).max(row_start);
                let end = (range.end - line_start).min(row_end);
                if start < end {
                    // `position_for_index` resolves a wrap boundary to the
                    // row it ends, so a fragment starting the row is x=0 by
                    // construction — asking for its position would return
                    // the previous row's trailing edge.
                    let x_start = if start == row_start {
                        Pixels::ZERO
                    } else {
                        line.position_for_index(start, line_height)
                            .map_or(Pixels::ZERO, |p| p.x)
                    };
                    let x_end = line
                        .position_for_index(end, line_height)
                        .map_or(x_start, |p| p.x);
                    chips.push(Bounds::new(
                        point(
                            line_origin.x + x_start,
                            line_origin.y + line_height * row_index as f32 + ATOM_CHIP_INSET_Y,
                        ),
                        size(
                            (x_end - x_start).max(Pixels::ZERO),
                            line_height - ATOM_CHIP_INSET_Y * 2.0,
                        ),
                    ));
                }
                row_start = row_end;
            }
        }
        line_origin.y += line.size(line_height).height;
        line_start += line_len + 1;
    }
    chips
}

/// Resolve the closest caret offset on one rendered row for a desired x.
/// GPUI's whole-text `position_for_index` intentionally gives a soft-wrap
/// boundary to the preceding row, so this works against the concrete wrapped
/// row and returns its unambiguous caret x as well as the byte offset.
fn visual_row_offset_for_x(
    layout: &TextLayout,
    visual_row: usize,
    goal_x: Pixels,
) -> Option<(usize, Pixels)> {
    let line_height = layout.line_height();
    let mut first_visual_row = 0;
    let mut first_byte = 0;

    for line in layout.line_layouts() {
        let line_row_count = line.wrap_boundaries().len() + 1;
        if visual_row < first_visual_row + line_row_count {
            let row_in_line = visual_row - first_visual_row;
            let local_offset = line
                .closest_index_for_position(
                    point(goal_x, line_height * (row_in_line as f32 + 0.5)),
                    line_height,
                )
                .unwrap_or_else(|offset| offset);
            let row_start = row_in_line
                .checked_sub(1)
                .and_then(|boundary_index| line.wrap_boundaries().get(boundary_index))
                .map(|boundary| {
                    line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
                })
                .unwrap_or(0);
            let cursor_x = line.unwrapped_layout.x_for_index(local_offset)
                - line.unwrapped_layout.x_for_index(row_start);
            return Some((first_byte + local_offset, cursor_x));
        }
        first_visual_row += line_row_count;
        // TextLayout separates its newline-delimited shaped lines by the one
        // source byte occupied by `\n`.
        first_byte += line.len() + 1;
    }
    None
}

fn cursor_should_be_visible(
    window_active: bool,
    input_focused: bool,
    context_menu_preserves_focus: bool,
    blink_visible: bool,
) -> bool {
    window_active && (context_menu_preserves_focus || (input_focused && blink_visible))
}

/// Horizontal scroll for a focused single-line field, reconciled every frame
/// against the selection the way Zed's `autoscroll_horizontally` resolves an
/// autoscroll request. `start_x`/`head_x`/`end_x` are text-relative pixel
/// positions of the selection edges (all equal for a caret), `em` is one
/// character advance of lookahead kept past the caret, and `previous` is last
/// frame's scroll, moved as little as possible:
/// - a caret, or a selection that fits, is revealed whole plus the lookahead;
/// - a partial selection too wide to fit follows its head, the way a native
///   field tracks shift+End;
/// - a whole-content selection holds still — native `selectAll` never moves
///   the view, which keeps the focus shortcut on the address bar showing the host.
fn single_line_scroll(
    previous: Pixels,
    viewport: Pixels,
    em: Pixels,
    text_width: Pixels,
    (start_x, head_x, end_x): (Pixels, Pixels, Pixels),
    whole_content_selected: bool,
) -> Pixels {
    let max_scroll = (text_width + em - viewport).max(px(0.));
    let scroll = previous.min(max_scroll).max(px(0.));
    let (target_left, target_right) = if end_x - start_x + em <= viewport {
        (start_x, end_x + em)
    } else if whole_content_selected {
        return scroll;
    } else {
        (head_x, head_x + em)
    };
    if target_left < scroll {
        target_left
    } else if target_right > scroll + viewport {
        target_right - viewport
    } else {
        scroll
    }
}

/// Vertical analogue of [`single_line_scroll`] for a composer-mode field
/// capped at [`AUTO_HEIGHT_MAX`]: scroll the viewport the minimum needed
/// to keep the caret inside it. `caret_top` is the caret's window position in
/// this frame's already-scrolled layout, and the container consumed this
/// frame's offset before prepainting children, so a correction lands on the
/// next frame — which this requests.
fn follow_caret(
    caret_top: Point<Pixels>,
    line_height: Pixels,
    scroll_handle: &ScrollHandle,
    window: &mut Window,
) {
    let viewport = scroll_handle.bounds();
    if viewport.size.height <= px(0.) {
        return;
    }
    let offset = scroll_handle.offset();
    let mut y = offset.y;
    let caret_bottom = caret_top.y + line_height;
    if caret_bottom > viewport.bottom() {
        y -= caret_bottom - viewport.bottom();
    } else if caret_top.y < viewport.top() {
        y += viewport.top() - caret_top.y;
    }
    let y = y.clamp(-scroll_handle.max_offset().y, px(0.));
    if (y - offset.y).abs() > px(0.5) {
        scroll_handle.set_offset(point(offset.x, y));
        window.request_animation_frame();
    }
}

struct InputElement {
    input: Entity<TextInput>,
}

impl InputElement {
    /// For a single-line field, the bounds the text is actually laid out
    /// at: the unwrapped line anchored `scroll_offset` left of the
    /// clipped viewport so the caret stays in view. `None` for wrapping
    /// fields, which lay out at their element bounds. Also reconciles the
    /// scroll for this frame, so the caller must prepaint at the returned
    /// bounds for index↔position math to agree with what is painted.
    fn single_line_text_bounds(
        &self,
        bounds: Bounds<Pixels>,
        layout_state: &mut InputLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let (focused, selection, whole_content_selected, previous_scroll) = {
            let input = self.input.read(cx);
            if input.mode != FieldMode::SingleLine {
                return None;
            }
            (
                input.is_visually_focused(window),
                (
                    input.selected_range.start,
                    input.cursor_offset(),
                    input.selected_range.end,
                ),
                !input.content.is_empty() && input.selected_range == (0..input.content.len()),
                input.scroll_offset,
            )
        };
        // Anchor the line at the natural origin first so index → position
        // can measure it; the definitive prepaint happens at the scrolled
        // origin returned from here.
        layout_state.text.prepaint(
            None,
            None,
            bounds,
            &mut layout_state.text_layout_state,
            window,
            cx,
        );
        let layout = layout_state.layout.clone();
        let x_for_index = |index: usize| {
            layout
                .position_for_index(index)
                .map_or(px(0.), |position| position.x - bounds.origin.x)
        };
        let text_width = x_for_index(layout.len());
        let scroll = if focused {
            let style = window.text_style();
            let font_id = window.text_system().resolve_font(&style.font());
            let font_size = style.font_size.to_pixels(window.rem_size());
            let em = window
                .text_system()
                .em_advance(font_id, font_size)
                .unwrap_or(px(8.));
            single_line_scroll(
                previous_scroll,
                bounds.size.width,
                em,
                text_width,
                (
                    x_for_index(selection.0),
                    x_for_index(selection.1),
                    x_for_index(selection.2),
                ),
                whole_content_selected,
            )
        } else {
            px(0.)
        };
        self.input
            .update(cx, |input, _| input.scroll_offset = scroll);
        Some(Bounds::new(
            point(bounds.origin.x - scroll, bounds.origin.y),
            size(bounds.size.width.max(text_width), bounds.size.height),
        ))
    }
}

struct InputLayoutState {
    text: InteractiveText,
    layout: TextLayout,
    text_layout_state: (),
    /// Atom label ranges in display coordinates — prepaint turns them into
    /// the chip quads the wash paints as.
    atom_ranges: Vec<Range<usize>>,
    /// Each atom's glyph, parallel to `atom_ranges` — `None` for a marker
    /// without an atom or a chip that paints no leading glyph.
    atom_icons: Vec<Option<AtomGlyph>>,
}

struct PrepaintState {
    text_hitbox: Hitbox,
    cursor: Option<PaintQuad>,
    /// The chip quads under each atom's label, painted beneath the text.
    atom_chips: Vec<PaintQuad>,
    /// Each glyph and its painted bounds, inside its chip's leading edge.
    atom_icons: Vec<(AtomGlyph, Bounds<Pixels>)>,
}

/// Find-match washes layered into [`input_text_runs`]: every match gets
/// `match_color`, and the one navigation is on gets `active_color`, which also
/// wins over the selection wash so the current match keeps its identity while
/// selected — the way a find widget conventionally paints it.
struct SearchPaint<'a> {
    matches: &'a [Range<usize>],
    active: Option<&'a Range<usize>>,
    match_color: Hsla,
    active_color: Hsla,
}

impl SearchPaint<'static> {
    fn none() -> Self {
        Self {
            matches: &[],
            active: None,
            match_color: gpui::transparent_black(),
            active_color: gpui::transparent_black(),
        }
    }
}

/// Inline-atom labels layered into [`input_text_runs`]: the marker's
/// substituted text paints accent-colored over a rounded chip the element
/// paints as quads — a `TextRun` background cannot pad or round. Ranges
/// arrive already in display coordinates from
/// [`TextInput::display_text_and_atom_ranges`].
struct AtomPaint<'a> {
    ranges: &'a [Range<usize>],
    /// The icon-reserving whitespace at the head of each `ranges` entry
    /// that leads with an icon — shaped in `slot_font` so its advance
    /// doesn't depend on the label font's glyph coverage.
    slots: &'a [Range<usize>],
    slot_font: Font,
    color: Hsla,
}

impl AtomPaint<'static> {
    fn none() -> Self {
        Self {
            ranges: &[],
            slots: &[],
            slot_font: Font::default(),
            color: gpui::transparent_black(),
        }
    }
}

/// Pinned file-annotation washes layered into [`input_text_runs`], the same
/// layering the transcript paints: below the selection, so selecting across
/// an annotation still looks like a selection, and below find matches, which
/// are the more transient signal. The bool marks the emphasised (hovered or
/// being-edited) range, painted stronger.
struct AnnotationPaint<'a> {
    ranges: &'a [(Range<usize>, bool)],
    color: Hsla,
    emphasized_color: Hsla,
}

impl AnnotationPaint<'static> {
    fn none() -> Self {
        Self {
            ranges: &[],
            color: gpui::transparent_black(),
            emphasized_color: gpui::transparent_black(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn input_text_runs(
    display_text: &str,
    base_run: TextRun,
    selected_range: Option<&Range<usize>>,
    marked_range: Option<&Range<usize>>,
    selection_color: Hsla,
    highlight: &[(Range<usize>, TokenClass)],
    token_color: impl Fn(TokenClass) -> Hsla,
    search: SearchPaint,
    annotations: AnnotationPaint,
    atoms: AtomPaint,
) -> Vec<TextRun> {
    let display_len = display_text.len();
    let mut boundaries = vec![0, display_len];
    for range in [selected_range, marked_range].into_iter().flatten() {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    for (range, _) in highlight {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    for range in search.matches {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    for (range, _) in annotations.ranges {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    for range in atoms.ranges {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    for range in atoms.slots {
        push_text_run_boundary(display_text, &mut boundaries, range.start);
        push_text_run_boundary(display_text, &mut boundaries, range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    // Token and match lists are sorted and non-overlapping, and every one of
    // their edges is a boundary, so each window has exactly one candidate —
    // found by binary search, keeping this linear-ish in the token count
    // rather than quadratic.
    let covering_match = |start: usize, end: usize| -> bool {
        let index = search.matches.partition_point(|range| range.end <= start);
        search
            .matches
            .get(index)
            .is_some_and(|range| range.start <= start && range.end >= end)
    };
    // Annotation ranges are few and may overlap, so a linear probe is right.
    let covering_annotation = |start: usize, end: usize| -> Option<bool> {
        annotations
            .ranges
            .iter()
            .find(|(range, _)| range.start <= start && range.end >= end)
            .map(|(_, emphasized)| *emphasized)
    };

    boundaries
        .windows(2)
        .filter_map(|boundary| {
            let start = boundary[0];
            let end = boundary[1];
            let token_index = highlight.partition_point(|(range, _)| range.end <= start);
            let atom = atoms
                .ranges
                .iter()
                .any(|range| range.start <= start && range.end >= end);
            let color = if atom {
                atoms.color
            } else {
                highlight
                    .get(token_index)
                    .filter(|(range, _)| range.start <= start && range.end >= end)
                    .map_or(base_run.color, |(_, class)| token_color(*class))
            };
            let background_color = if search
                .active
                .is_some_and(|range| range.start <= start && range.end >= end)
            {
                Some(search.active_color)
            } else if selected_range.is_some_and(|range| range.start < end && range.end > start) {
                Some(selection_color)
            } else if covering_match(start, end) {
                Some(search.match_color)
            } else {
                covering_annotation(start, end).map(|emphasized| {
                    if emphasized {
                        annotations.emphasized_color
                    } else {
                        annotations.color
                    }
                })
            };
            (start < end).then(|| {
                let mut run = base_run.clone();
                if atoms
                    .slots
                    .iter()
                    .any(|range| range.start <= start && range.end >= end)
                {
                    run.font = atoms.slot_font.clone();
                }
                TextRun {
                    len: end - start,
                    color,
                    background_color,
                    underline: marked_range
                        .filter(|range| range.start < end && range.end > start)
                        .map(|_| UnderlineStyle {
                            color: Some(base_run.color),
                            thickness: px(1.0),
                            wavy: false,
                        }),
                    ..run
                }
            })
        })
        .collect()
}

fn push_text_run_boundary(text: &str, boundaries: &mut Vec<usize>, offset: usize) {
    let offset = offset.min(text.len());
    if text.is_char_boundary(offset) {
        boundaries.push(offset);
    }
}

impl Element for InputElement {
    type RequestLayoutState = InputLayoutState;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(("input-text", self.input.entity_id()).into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let masked = input.masked;
        let style = window.text_style();
        let theme = Theme::current(cx);
        let content_is_empty = content.is_empty();
        // Inline atoms swap their marker for the owner's label in the painted
        // text; the ranges come back in display coordinates for the wash.
        let (substituted, atom_ranges) = if content_is_empty || masked {
            (SharedString::default(), Vec::new())
        } else {
            input.display_text_and_atom_ranges()
        };
        let has_atoms = !atom_ranges.is_empty();
        let translate =
            |range: &Range<usize>| input.display_index(range.start)..input.display_index(range.end);
        let (display_text, text_color, selected_range, marked_range) = if content_is_empty {
            let hint = if input.composer_hint {
                theme.text_tertiary
            } else {
                theme.text_ghost
            };
            (input.placeholder.clone(), hint, None, None)
        } else if masked {
            (
                SharedString::from(MASK_BULLET.repeat(content.chars().count())),
                style.color,
                // Selection paints over bullets, so its range translates to
                // display indices; IME marking stays off — nothing composed
                // should ever show.
                Some(translate(&input.selected_range)),
                None,
            )
        } else {
            (
                substituted,
                style.color,
                Some(translate(&input.selected_range)),
                input.marked_range.as_ref().map(|range| translate(range)),
            )
        };
        let base_run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let palette = crate::md::render::Palette::from_theme(&theme);
        // Content-indexed paints (tokens, matches, annotations) translate to
        // display indices once atom labels shift them.
        let translated_highlight;
        let translated_matches;
        let translated_annotations;
        let (highlight, search_matches, annotation_ranges) = if has_atoms {
            translated_highlight = input
                .highlight
                .iter()
                .map(|(range, class)| (translate(range), *class))
                .collect::<Vec<_>>();
            translated_matches = input
                .search_matches
                .iter()
                .map(|range| translate(range))
                .collect::<Vec<_>>();
            translated_annotations = input
                .annotation_ranges
                .iter()
                .map(|(range, emphasized)| (translate(range), *emphasized))
                .collect::<Vec<_>>();
            (
                &translated_highlight[..],
                &translated_matches[..],
                &translated_annotations[..],
            )
        } else {
            (
                &input.highlight[..],
                &input.search_matches[..],
                &input.annotation_ranges[..],
            )
        };
        let search = if content_is_empty || masked {
            SearchPaint::none()
        } else {
            SearchPaint {
                matches: search_matches,
                active: input
                    .active_search_match
                    .and_then(|index| search_matches.get(index)),
                match_color: theme.warning.opacity(0.22),
                active_color: theme.warning.opacity(0.5),
            }
        };
        let annotation_wash = palette.annotation;
        let annotations = if content_is_empty || masked {
            AnnotationPaint::none()
        } else {
            AnnotationPaint {
                ranges: annotation_ranges,
                color: annotation_wash,
                emphasized_color: annotation_wash.opacity((annotation_wash.a * 1.75).min(1.0)),
            }
        };
        let atom_icons: Vec<Option<AtomGlyph>> = atom_ranges
            .iter()
            .enumerate()
            .map(|(index, _)| input.inline_atoms.get(index).and_then(|atom| atom.glyph()))
            .collect();
        let atom_slots: Vec<Range<usize>> = atom_ranges
            .iter()
            .zip(&input.inline_atoms)
            .flat_map(|(range, atom)| {
                [
                    range.start..range.start + atom.slot().len(),
                    range.end - ATOM_CHIP_EDGE.len()..range.end,
                ]
            })
            .collect();
        let atoms = if has_atoms {
            AtomPaint {
                ranges: &atom_ranges,
                slots: &atom_slots,
                slot_font: atom_slot_font(style.font().weight),
                color: theme.accent,
            }
        } else {
            AtomPaint::none()
        };
        let runs = input_text_runs(
            &display_text,
            base_run,
            selected_range.as_ref(),
            marked_range.as_ref(),
            theme.inverse.opacity(0.18),
            if content_is_empty || masked {
                &[]
            } else {
                highlight
            },
            |class| palette.token(class),
            search,
            annotations,
            atoms,
        );
        let previews: Vec<_> = atom_ranges
            .iter()
            .cloned()
            .zip(input.inline_atoms.iter().map(|atom| atom.tooltip.clone()))
            .filter_map(|(range, tooltip)| Some((range, tooltip?)))
            .collect();
        let styled = StyledText::new(display_text).with_runs(runs);
        let layout = styled.layout().clone();
        let mut text = InteractiveText::new("input-text", styled);
        if !previews.is_empty() {
            text = text.tooltip(move |index, window, cx| {
                previews
                    .iter()
                    .find(|(range, _)| range.contains(&index))
                    .map(|(_, tooltip)| tooltip(window, cx))
            });
        }
        let (layout_id, text_layout_state) = text.request_layout(id, inspector_id, window, cx);
        (
            layout_id,
            InputLayoutState {
                text,
                layout,
                text_layout_state,
                atom_ranges,
                atom_icons,
            },
        )
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let text_bounds = self
            .single_line_text_bounds(bounds, layout_state, window, cx)
            .unwrap_or(bounds);
        let text_hitbox = layout_state.text.prepaint(
            id,
            inspector_id,
            text_bounds,
            &mut layout_state.text_layout_state,
            window,
            cx,
        );
        let theme = Theme::current(cx);
        let layout = layout_state.layout.clone();
        let mut atom_chips = Vec::new();
        let mut atom_icons = Vec::new();
        for (index, range) in layout_state.atom_ranges.iter().enumerate() {
            let bounds = atom_chip_bounds(&layout, range);
            if let Some(glyph) = layout_state.atom_icons.get(index).cloned().flatten()
                && let Some(chip) = bounds.first()
            {
                let avatar = matches!(
                    glyph,
                    AtomGlyph::Avatar(_) | AtomGlyph::Icon(ATOM_SESSION_ICON | ATOM_PLANNING_ICON)
                );
                let slot = range.start..range.start + atom_slot(avatar).len();
                let slot_bounds = atom_chip_bounds(&layout, &slot);
                let Some(slot) = slot_bounds.first() else {
                    continue;
                };
                let edge_range = range.end - ATOM_CHIP_EDGE.len()..range.end;
                let edges = atom_chip_bounds(&layout, &edge_range);
                let Some(edge) = edges.last() else { continue };
                let glyph_bounds = atom_glyph_bounds(*chip, *slot, edge.size.width);
                atom_icons.push((glyph, glyph_bounds));
            }
            atom_chips.extend(bounds.into_iter().map(|bounds| {
                fill(bounds, theme.accent.opacity(0.12))
                    .corner_radii(Corners::all(ATOM_CHIP_RADIUS))
            }));
        }
        let (cursor_position, cursor, follow) = {
            let input = self.input.read(cx);
            let cursor = input.cursor_offset();
            let cursor_visible = cursor_should_be_visible(
                window.is_window_active(),
                input.focus_handle.is_focused(window),
                input.context_menu_preserves_visual_focus(),
                input.blink_cursor.read(cx).visible(),
            );
            // The caret's position feeds both its painted quad and the capped
            // viewport's follow below, so resolve it regardless of blink
            // phase or selection.
            let cursor_position = input
                .vertical_navigation
                .filter(|navigation| {
                    navigation.cursor_offset == cursor
                        && navigation.layout_width == layout.bounds().size.width
                })
                .map(|navigation| {
                    point(
                        layout.bounds().left() + navigation.cursor_x,
                        layout.bounds().top() + layout.line_height() * navigation.visual_row as f32,
                    )
                })
                .or_else(|| layout.position_for_index(input.display_index(cursor)));
            let quad = (input.selected_range.is_empty() && cursor_visible)
                .then_some(cursor_position)
                .flatten()
                .map(|cursor_position| {
                    fill(
                        Bounds::new(cursor_position, size(px(1.5), layout.line_height())),
                        theme.accent,
                    )
                });
            let follow = input.auto_height.then(|| {
                (
                    (cursor, input.content.len(), layout.bounds().size.width),
                    input.caret_reconciled,
                    input.scroll_handle.clone(),
                )
            });
            (cursor_position, quad, follow)
        };
        if let Some((follow_state, reconciled, scroll_handle)) = follow
            && reconciled != Some(follow_state)
        {
            if let Some(position) = cursor_position {
                follow_caret(position, layout.line_height(), &scroll_handle, window);
            }
            self.input
                .update(cx, |input, _| input.caret_reconciled = Some(follow_state));
        }
        PrepaintState {
            text_hitbox,
            cursor,
            atom_chips,
            atom_icons,
        }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let visually_focused = input.is_visually_focused(window);
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        // Element-level mouse listeners are hitbox-gated, so a drag that
        // leaves the field would freeze the selection at the border. Track
        // the drag window-level instead — like a native text view, the
        // selection keeps extending outside the bounds because
        // index_for_mouse_position clamps an outside point to the nearest
        // line edge (above maps to the start, below to the end).
        window.on_mouse_event({
            let input = self.input.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && input.read(cx).is_selecting {
                    input.update(cx, |input, cx| input.on_mouse_move(event, window, cx));
                }
            }
        });
        for chip in prepaint.atom_chips.drain(..) {
            window.paint_quad(chip);
        }
        layout_state.text.paint(
            id,
            inspector_id,
            bounds,
            &mut layout_state.text_layout_state,
            &mut prepaint.text_hitbox,
            window,
            cx,
        );
        // The glyphs land inside their chip's icon slot — whitespace the
        // label's own substitution reserved — so they paint over the text.
        let icon_color = Theme::current(cx).accent;
        for (glyph, glyph_bounds) in prepaint.atom_icons.drain(..) {
            match glyph {
                AtomGlyph::Icon(path) => {
                    let _ = window.paint_svg(
                        glyph_bounds,
                        path.into(),
                        None,
                        gpui::TransformationMatrix::default(),
                        icon_color,
                        cx,
                    );
                }
                AtomGlyph::Avatar(image) => {
                    let _ = window.paint_image(
                        glyph_bounds,
                        glyph_bounds,
                        gpui::Corners::all(px(3.0)),
                        image,
                        0,
                        false,
                    );
                }
            }
        }
        if visually_focused && let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }
        let text_layout = layout_state.layout.clone();
        self.input.update(cx, |input, _| {
            input.last_layout = Some(text_layout);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        let input = cx.entity();
        let context_menu_input = input.clone();
        let accessibility_replace_input = input.clone();
        let accessibility_set_input = input.clone();
        let scroll_handle = self.scroll_handle.clone();
        let padding_x = self.padding_x;
        let scrollbar = self
            .auto_height
            .then(|| scrollbar::vertical(&self.scroll_handle, &self.scrollbar_state));
        let fades = self
            .overflow_fade_surface
            .filter(|_| !self.is_visually_focused(window))
            .map(|surface| {
                [
                    scrollbar::edge_fade(
                        self.scroll_handle.clone(),
                        scrollbar::FadeEdge::Top,
                        surface,
                    ),
                    scrollbar::edge_fade(
                        self.scroll_handle.clone(),
                        scrollbar::FadeEdge::Bottom,
                        surface,
                    ),
                ]
            });
        let field = div()
            .key_context("TextInput")
            // Every TextInput needs its own stable node. A shared id
            // collapses multiple fields into one accessibility element.
            .id(("text-input", input.entity_id()))
            .role(accesskit::Role::TextInput)
            .when_some(self.accessibility_label.clone(), |field, label| {
                field.aria_label(label)
            })
            .aria_value(self.content.clone())
            .aria_placeholder(self.placeholder.clone())
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::paragraph_start))
            .on_action(cx.listener(Self::paragraph_end))
            .on_action(cx.listener(Self::paragraph_backward))
            .on_action(cx.listener(Self::paragraph_forward))
            .on_action(cx.listener(Self::move_to_previous_word))
            .on_action(cx.listener(Self::move_to_next_word))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_to_line_start))
            .on_action(cx.listener(Self::select_to_line_end))
            .on_action(cx.listener(Self::select_to_paragraph_start))
            .on_action(cx.listener(Self::select_to_paragraph_end))
            .on_action(cx.listener(Self::select_paragraph_backward))
            .on_action(cx.listener(Self::select_paragraph_forward))
            .on_action(cx.listener(Self::select_to_previous_word))
            .on_action(cx.listener(Self::select_to_next_word))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::delete_to_line_end))
            .on_action(cx.listener(Self::delete_to_paragraph_start))
            .on_action(cx.listener(Self::delete_to_paragraph_end))
            .on_action(cx.listener(Self::delete_to_previous_word))
            .on_action(cx.listener(Self::delete_to_next_word))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent_bullet))
            .on_action(cx.listener(Self::outdent_bullet))
            .on_action(cx.listener(Self::submit_steer))
            .on_action(cx.listener(Self::clear_field))
            .when(!self.read_only, |field| {
                field
                    .on_a11y_action(
                        accesskit::Action::ReplaceSelectedText,
                        move |data, _, cx| {
                            let Some(accesskit::ActionData::Value(value)) = data else {
                                return;
                            };
                            let value = value.to_string();
                            accessibility_replace_input.update(cx, |input, cx| {
                                let selected_range = input.selected_range();
                                input.replace_range(selected_range, &value, cx);
                            });
                        },
                    )
                    .on_a11y_action(accesskit::Action::SetValue, move |data, _, cx| {
                        let Some(accesskit::ActionData::Value(value)) = data else {
                            return;
                        };
                        accessibility_set_input.update(cx, |input, cx| {
                            input.set_content(value.to_string(), cx);
                        });
                    })
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_context_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .w_full()
            .text_color(theme.text)
            // An auto-height field owns its metrics; any other multi-line
            // field inherits the caller's, so a gutter beside an editor can
            // rely on the same line height.
            .when(self.auto_height, |field| {
                let line_height = sp(self.line_height);
                field
                    .min_h(self.min_height)
                    .max_h(
                        self.max_lines
                            .map_or(Length::from(AUTO_HEIGHT_MAX), |lines| {
                                (line_height * lines as f32).into()
                            }),
                    )
                    .overflow_y_scroll()
                    .track_scroll(&scroll_handle)
                    .px(padding_x)
                    .line_height(line_height)
                    .text_size(sp(self.font_size))
            })
            // A single-line field never wraps: the overlong remainder slides
            // horizontally under this clipped viewport to follow the caret —
            // no scrollbar.
            .when(self.mode == FieldMode::SingleLine, |field| {
                field.whitespace_nowrap().overflow_hidden()
            })
            .child(InputElement { input });

        context_menu(
            div()
                .w_full()
                .relative()
                .child(field)
                .children(scrollbar)
                .children(fades.into_iter().flatten()),
            "composer-context-menu",
            &self.context_menu,
            move |cx| {
                let (has_selection, has_content, all_selected) = {
                    let input = context_menu_input.read(cx);
                    let has_selection = !input.selected_range.is_empty();
                    let has_content = !input.content.is_empty();
                    let all_selected = has_content
                        && input.selected_range.start == 0
                        && input.selected_range.end == input.content.len();
                    (has_selection, has_content, all_selected)
                };
                let can_paste = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_some();

                // Call the editing methods directly rather than dispatching the
                // actions: by the time an item runs, focus is still unwinding
                // from the menu card, so a dispatch would have nowhere to land.
                let run = |input: &Entity<TextInput>,
                           action: fn(
                    &mut TextInput,
                    &mut Window,
                    &mut Context<TextInput>,
                )| {
                    let input = input.clone();
                    move |window: &mut Window, cx: &mut App| {
                        let focus = input.read(cx).focus_handle.clone();
                        window.focus(&focus, cx);
                        input.update(cx, |input, cx| action(input, window, cx));
                    }
                };

                // The card owns focus while the menu is open, so the field's
                // own shortcuts resolve against its focus handle instead.
                let input_focus = context_menu_input.read(cx).focus();
                vec![
                    MenuItem::new(
                        tr!("menu.cut"),
                        run(&context_menu_input, |input, window, cx| {
                            input.cut(&Cut, window, cx)
                        }),
                    )
                    .shortcut_action_in(&Cut, &input_focus)
                    .disabled(!has_selection),
                    MenuItem::new(
                        tr!("menu.copy"),
                        run(&context_menu_input, |input, window, cx| {
                            input.copy(&Copy, window, cx)
                        }),
                    )
                    .shortcut_action_in(&Copy, &input_focus)
                    .disabled(!has_selection),
                    MenuItem::new(
                        tr!("menu.paste"),
                        run(&context_menu_input, |input, window, cx| {
                            input.paste(&Paste, window, cx)
                        }),
                    )
                    .shortcut_action_in(&Paste, &input_focus)
                    .disabled(!can_paste),
                    MenuItem::Separator,
                    MenuItem::new(
                        tr!("menu.select_all"),
                        run(&context_menu_input, |input, window, cx| {
                            input.select_all(&SelectAll, window, cx)
                        }),
                    )
                    .shortcut_action_in(&SelectAll, &input_focus)
                    .disabled(!has_content || all_selected),
                ]
            },
        )
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// What the composer tells its owner. `Submit` and `SubmitSteer` carry the
/// trimmed prompt; the remaining events report composer-level interactions
/// or mirror [`InputEvent`] from the embedded field.
#[derive(Clone)]
pub enum ComposerEvent {
    /// Enter: send the prompt, or queue it behind the running turn.
    Submit(String),
    /// Primary modifier + Enter: deliver the prompt into the running turn
    /// instead of queueing it behind the turn. An empty value means only
    /// the field held no text — staged attachments or annotations may
    /// still make a real draft, and with nothing staged at all the owner
    /// fires the displayed suggestion chip when one is up, otherwise
    /// steering the oldest queued follow-up instead.
    SubmitSteer(String),
    Focus,
    Edited,
    /// Backspace in an already-empty composer — the chat idiom for "remove
    /// the last staged attachment".
    BackspaceOnEmpty,
    /// A single click landed on an inline atom's painted label — the byte
    /// offset of its marker. The owner opens a paste atom's editor;
    /// session atoms keep their double-click activation.
    InlineAtomClicked(usize),
    /// A double-click landed on an inline atom's painted label — the byte
    /// offset of its marker. The owner expands a paste atom or opens a
    /// session atom.
    InlineAtomActivated(usize),
}

/// An image or file paste, re-emitted from the embedded field's
/// [`MediaPaste`]. The owning view persists the entries and presents them as
/// attachment chips.
#[derive(Clone)]
pub struct ComposerAttachmentPaste(pub Vec<ClipboardEntry>);

/// A large text paste, re-emitted from the embedded field's
/// [`CollapsedPaste`]. The owning view folds it into the composer as an
/// [`INLINE_ATOM_MARKER`] atom rather than as field content.
#[derive(Clone)]
pub struct ComposerTextPaste(pub String);

/// The owner should submit the current draft after a marked paste.
pub struct ComposerPasteSubmit;

/// Byte-level splice report, re-emitted from the embedded field's
/// [`ContentSplice`]. The owner remaps its inline-atom markers through it.
#[derive(Clone)]
pub struct ComposerSplice(pub ContentSplice);

/// The prompt composer, built on [`TextInput`]: a self-sizing multi-line
/// field where Enter submits the trimmed prompt and clears, the primary
/// modifier + Enter steers it into the running turn instead — or the other
/// way around under the "Enter steers" app setting — and image or file
/// pastes surface as attachments rather than text. Everything textual —
/// editing, IME, undo, selection — is the embedded field's; this component
/// owns only the prompt policy on top.
pub struct ComposerInput {
    input: Entity<TextInput>,
    read_only: bool,
    /// Clone of the embedded field's handle, so `focus()` needs no `cx`.
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ComposerInput {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut field = TextInput::new(window, cx);
            field.composer_hint = true;
            field
                .multi_line()
                .submit_on_enter()
                .auto_height()
                .min_height(px(36.0))
                .text_metrics(14.0, 24.0)
                .fade_overflow(Theme::current(cx).composer)
                .media_paste()
                .list_continuation()
                .wrap_selection()
                .syntax(Some("markdown"))
                .accessibility_label(tr!("a11y.composer"))
                .placeholder(tr!("input.do_anything"))
        });
        let focus_handle = input.read(cx).focus();
        let _subscriptions = vec![
            cx.subscribe(&input, |composer, _, event: &InputEvent, cx| match event {
                InputEvent::Submit(raw) => {
                    if composer.read_only {
                        return;
                    }
                    // Whether Enter has something to send — text, staged
                    // attachments, transcript annotations — is the owner's
                    // call; the field just reports the keystroke and clears
                    // only a real draft.
                    let value = raw.trim().to_owned();
                    if !value.is_empty() {
                        composer.input.update(cx, |input, cx| input.clear(cx));
                    }
                    cx.emit(ComposerEvent::Submit(value));
                }
                InputEvent::Focus => cx.emit(ComposerEvent::Focus),
                InputEvent::Edited => cx.emit(ComposerEvent::Edited),
                InputEvent::BackspaceOnEmpty => cx.emit(ComposerEvent::BackspaceOnEmpty),
                InputEvent::InlineAtomClicked(marker) => {
                    cx.emit(ComposerEvent::InlineAtomClicked(*marker))
                }
                InputEvent::InlineAtomActivated(marker) => {
                    cx.emit(ComposerEvent::InlineAtomActivated(*marker))
                }
            }),
            cx.subscribe(&input, |_, _, event: &MediaPaste, cx| {
                cx.emit(ComposerAttachmentPaste(event.0.clone()));
            }),
            cx.subscribe(&input, |_, _, event: &CollapsedPaste, cx| {
                cx.emit(ComposerTextPaste(event.0.clone()));
            }),
            cx.subscribe(&input, |_, _, _: &PasteSubmit, cx| {
                cx.emit(ComposerPasteSubmit);
            }),
            cx.subscribe(&input, |_, _, event: &ContentSplice, cx| {
                cx.emit(ComposerSplice(event.clone()));
            }),
        ];
        Self {
            input,
            read_only: false,
            focus_handle,
            _subscriptions,
        }
    }

    /// Forwarded [`TextInput::set_padding_x`], for the embedded field the
    /// constructor already created.
    pub fn padding_x(self, padding: Pixels, cx: &mut Context<Self>) -> Self {
        self.input
            .update(cx, |input, _| input.set_padding_x(padding));
        self
    }

    /// Keep the draft selectable while preventing editing and submission.
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only == read_only {
            return;
        }
        self.read_only = read_only;
        self.input.update(cx, |input, cx| {
            input.set_read_only(read_only);
            cx.notify();
        });
        cx.notify();
    }

    /// Opt the embedded field into [`CollapsedPaste`] and re-emit it as
    /// [`ComposerTextPaste`]. Only surfaces that stage the blocks should
    /// enable it — an unheard event drops the paste entirely.
    pub fn collapsed_paste(self, cx: &mut Context<Self>) -> Self {
        self.input
            .update(cx, |input, _| input.set_collapsed_paste(true));
        self
    }

    /// Recognize a submit marker and paste the prefix returned by `parse`.
    pub fn set_paste_submit_parser(
        &mut self,
        parse: Option<impl for<'a> Fn(&'a str) -> Option<&'a str> + 'static>,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, _| {
            input.paste_submit_text = parse.map(|parse| Box::new(parse) as PasteSubmitParser);
        });
    }

    /// Splice an [`INLINE_ATOM_MARKER`] over the current selection, inline:
    /// the marker flows in the text like a mention rather than forcing its
    /// own line, padded by a space only where it would otherwise abut a
    /// word. Returns the marker's byte offset, which the owner records
    /// beside the atom it stands for.
    pub fn insert_inline_marker(&mut self, cx: &mut Context<Self>) -> usize {
        let range = self.input.update(cx, |input, _| input.selected_range());
        self.insert_inline_marker_at(range, cx)
    }

    /// The same inline splice over an explicit range — the autocomplete's
    /// trigger token, which sits behind the selection.
    pub fn insert_inline_marker_at(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> usize {
        let (pad_before, pad_after) = self.input.update(cx, |input, _| {
            (
                input.content()[..range.start.min(input.content().len())]
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace()),
                input.content()[range.end.min(input.content().len())..]
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_whitespace()),
            )
        });
        let mut text = String::new();
        if pad_before {
            text.push(' ');
        }
        let marker = range.start + text.len();
        text.push(INLINE_ATOM_MARKER);
        if pad_after {
            text.push(' ');
        }
        self.input
            .update(cx, |input, cx| input.replace_range(range, &text, cx));
        marker
    }

    pub fn paste_clipboard_item(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.paste_clipboard_item(item, cx));
    }

    /// Forwarded [`TextInput::set_inline_atoms`] — the owner pushes its
    /// atoms here whenever the atom list changes.
    pub fn set_inline_atoms(&mut self, atoms: Vec<InlineAtom>, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_inline_atoms(atoms, cx));
    }

    /// Forwarded [`TextInput::inline_atom_label_bounds`] — the atom chip's
    /// painted bounds, for anchoring its floating editor.
    pub fn inline_atom_label_bounds(&self, marker: usize, cx: &App) -> Option<Bounds<Pixels>> {
        self.input.read(cx).inline_atom_label_bounds(marker)
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub fn content<'a>(&self, cx: &'a App) -> &'a str {
        self.input.read(cx).content()
    }

    /// Caret byte offset, for the autocomplete's trigger detection.
    pub fn cursor(&self, cx: &App) -> usize {
        self.input.read(cx).cursor()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.clear(cx));
    }

    pub fn set_content(&mut self, content: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_content(content, cx));
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
    }

    /// Forwarded [`TextInput::set_accessibility_label`], for a language
    /// switch after construction.
    pub fn set_accessibility_label(
        &mut self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.input
            .update(cx, |input, cx| input.set_accessibility_label(label, cx));
    }

    /// Splice `text` over `range`, as the `@`/`/` autocomplete accepts a row.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.replace_range(range, text, cx));
    }

    /// Splice `text` over the current selection, leaving the caret after it —
    /// the manual equivalent of a committed `insertText` for a caller that
    /// delivers text without going through the platform input handler.
    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.insert_text(text, cx));
    }

    pub fn preserve_visual_focus_for_context_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.input.update(cx, |input, cx| {
            input.preserve_visual_focus_for_context_menu(window, cx)
        })
    }

    pub fn release_visual_focus_for_context_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            input.release_visual_focus_for_context_menu(window, cx)
        });
    }

    /// Whether the embedded field's right-click menu is open.
    pub fn context_menu_open(&self, cx: &App) -> bool {
        self.input.read(cx).context_menu_open()
    }
}

impl Render for ComposerInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            // The `Composer` context is where the "Enter steers" setting's
            // swapped bindings scope to — the field itself stays `TextInput`.
            .key_context("Composer")
            // The embedded field propagates SubmitSteer; this ancestor
            // handler is where steering becomes a composer event.
            .on_action(cx.listener(|composer, _: &SubmitSteer, _, cx| {
                // Same contract as Enter: the owner knows whether staged
                // attachments or annotations make an empty field a real
                // draft, so the event always reports the keystroke.
                let value = composer.content(cx).trim().to_owned();
                if !value.is_empty() {
                    composer.input.update(cx, |input, cx| input.clear(cx));
                }
                cx.emit(ComposerEvent::SubmitSteer(value));
            }))
            .child(self.input.clone())
    }
}

impl Focusable for ComposerInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<ComposerEvent> for ComposerInput {}
impl EventEmitter<ComposerAttachmentPaste> for ComposerInput {}
impl EventEmitter<ComposerTextPaste> for ComposerInput {}
impl EventEmitter<ComposerPasteSubmit> for ComposerInput {}
impl EventEmitter<ComposerSplice> for ComposerInput {}

#[cfg(test)]
mod tests {
    use crate::clipboard::ClipboardAtom;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use gpui::{
        ClipboardEntry, ClipboardItem, Context, Entity, EntityInputHandler, ExternalPaths, Image,
        ImageFormat, Modifiers, Pixels, Render, TestAppContext, TextRun, Window, div, font, hsla,
        point, prelude::*, px,
    };

    use super::{ATOM_ICON_SLOT, AtomPaint, TokenClass, atom_ref_icon};
    use super::{
        AnnotationPaint, ComposerEvent, ComposerInput, DeleteToLineEnd, DeleteToLineStart,
        DeleteToParagraphEnd, EditHistory, FieldMode, InputEvent, Paste, SearchPaint, TextInput,
        UNDO_GROUP_INTERVAL, UNDO_HISTORY_CAP, Undo, collapsible_paste, copy_chip_text,
        cursor_should_be_visible, input_text_runs, media_paste_entries, next_word_boundary,
        nonbreaking_chip_text, pasted_text_for_mode, previous_word_boundary, single_line_scroll,
        trimmed_splice, visual_row_count, word_range_at,
    };

    #[test]
    fn project_reference_chip_uses_folder_icon() {
        assert_eq!(
            atom_ref_icon(waku_protocol::model::AtomRefKind::Project),
            "icons/folder.svg"
        );
    }

    #[test]
    fn chip_display_text_has_no_internal_line_breaks_and_copies_verbatim() {
        let source = "folder/sub-folder with spaces";
        let display = nonbreaking_chip_text(source);
        assert!(
            unicode_linebreak::linebreaks(&display).all(|(index, opportunity)| {
                index == display.len()
                    || opportunity == unicode_linebreak::BreakOpportunity::Mandatory
            })
        );
        assert_eq!(copy_chip_text(&display), source);
    }

    struct InputHarness {
        input: Entity<TextInput>,
        width: Pixels,
    }

    impl Render for InputHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).child(self.input.clone())
        }
    }

    struct ComposerHarness {
        composer: Entity<ComposerInput>,
    }

    impl Render for ComposerHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(300.)).child(self.composer.clone())
        }
    }

    fn setup_input<'a>(
        cx: &'a mut TestAppContext,
        content: &str,
        width: Pixels,
    ) -> (Entity<TextInput>, &'a mut gpui::VisualTestContext) {
        cx.update(super::init);
        let content = content.to_owned();
        let (harness, cx) = cx.add_window_view(move |window, cx| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).multi_line().auto_height();
                input.set_content(content, cx);
                input
            });
            InputHarness { input, width }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.update(|window, cx| window.focus(&input.read(cx).focus(), cx));
        cx.run_until_parked();
        (input, cx)
    }

    fn setup_composer<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<ComposerInput>, &'a mut gpui::VisualTestContext) {
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| {
            let composer = cx.new(|cx| ComposerInput::new(window, cx));
            ComposerHarness { composer }
        });
        let composer = cx.read_entity(&harness, |harness, _| harness.composer.clone());
        cx.update(|window, cx| window.focus(&composer.read(cx).focus(), cx));
        cx.run_until_parked();
        (composer, cx)
    }

    #[gpui::test]
    fn composer_fades_overflow_without_changing_its_height_cap(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);

        cx.read_entity(&composer, |composer, cx| {
            let input = composer.input.read(cx);
            assert!(input.auto_height);
            assert_eq!(input.max_lines, None);
            assert!(input.overflow_fade_surface.is_some());
        });
    }

    #[gpui::test]
    fn masked_fields_translate_layout_indices(cx: &mut TestAppContext) {
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| {
            // Multibyte content is the case where byte and char counts diverge.
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).masked();
                input.set_content("sëcret🔒", cx);
                input
            });
            InputHarness {
                input,
                width: px(200.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.run_until_parked();
        input.read_with(cx, |input, _| {
            let chars = "sëcret🔒".chars().count();
            // Display space is 3 bytes per char; content space is bytes.
            assert_eq!(input.display_index(0), 0);
            assert_eq!(input.display_index(1), 3);
            assert_eq!(input.display_index(input.content.len()), chars * 3);
            for (byte_index, _) in input.content.char_indices() {
                assert_eq!(
                    input.content_index(input.display_index(byte_index)),
                    byte_index
                );
            }
            assert_eq!(
                input.content_index(input.display_index(input.content.len())),
                input.content.len()
            );
        });
    }

    #[gpui::test]
    fn copying_and_cutting_paste_chips_preserves_hidden_text(cx: &mut TestAppContext) {
        use super::{INLINE_ATOM_MARKER as A, InlineAtom};
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| InputHarness {
            input: cx.new(|cx| {
                let mut input = TextInput::new(window, cx).multi_line();
                input.set_content(format!("before {A} between {A} after"), cx);
                input.set_inline_atoms(
                    ["first\n\n> nested", "second"]
                        .into_iter()
                        .map(|text| InlineAtom {
                            label: "Pasted text".into(),
                            clipboard_atom: Some(ClipboardAtom::PastedText {
                                text: text.to_owned(),
                                category: None,
                            }),
                            copy_text: Some(
                                waku_protocol::model::pasted_text_blockquote(text).into(),
                            ),
                            icon: Some(super::ATOM_PASTED_ICON),
                            avatar: None,
                            tooltip: None,
                        })
                        .collect(),
                    cx,
                );
                input
            }),
            width: px(400.),
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.update(|window, cx| input.update(cx, |input, cx| {
            input.selected_range = 0..input.content.len();
            input.copy(&super::Copy, window, cx);
            assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(),
                "before \n\n> **Pasted text**\n>\n> first\n> \n> > nested\n\n between \n\n> **Pasted text**\n>\n> second\n\n after");
            let copied = crate::clipboard::ChipContent::from_clipboard(&cx.read_from_clipboard().unwrap()).unwrap();
            assert_eq!(copied.text, format!("before {A} between {A} after"));
            assert_eq!(copied.atoms.len(), 2);
            // Selecting only the second chip must use its own payload.
            let start = input.content.rfind(A).unwrap();
            input.selected_range = start..start + A.len_utf8();
            input.cut(&super::Cut, window, cx);
            assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(),
                "\n\n> **Pasted text**\n>\n> second\n\n");
            let copied = crate::clipboard::ChipContent::from_clipboard(&cx.read_from_clipboard().unwrap()).unwrap();
            assert_eq!(copied.text, A.to_string());
            assert_eq!(copied.atoms, vec![(0, ClipboardAtom::PastedText { text: "second".into(), category: None })]);
            assert_eq!(input.content, format!("before {A} between  after"));
        }));
    }

    #[gpui::test]
    fn inline_atoms_translate_layout_indices(cx: &mut TestAppContext) {
        use super::{ATOM_SESSION_ICON, INLINE_ATOM_MARKER as A, InlineAtom};
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| {
            // "see {A} now" — one atom mid-text.
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).multi_line();
                input.set_content(format!("see {A} now"), cx);
                input.set_inline_atoms(
                    vec![InlineAtom {
                        label: "Big refactor".into(),
                        copy_text: None,
                        clipboard_atom: None,
                        icon: Some(ATOM_SESSION_ICON),
                        avatar: None,
                        tooltip: None,
                    }],
                    cx,
                );
                input
            });
            InputHarness {
                input,
                width: px(200.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.run_until_parked();
        input.read_with(cx, |input, _| {
            let marker = input.content.find(A).unwrap();
            let marker_len = A.len_utf8();
            // The painted substitution carries the icon slot ahead of the
            // label.
            let label_len = input.inline_atoms[0].display_len();
            // Before the marker: identity. Past it: shifted by the delta.
            assert_eq!(input.display_index(marker), marker);
            assert_eq!(input.display_index(marker + marker_len), marker + label_len);
            assert_eq!(
                input.display_index(input.content.len()),
                input.content.len() + label_len - marker_len
            );
            // A display index inside the label snaps to the marker's edges.
            assert_eq!(input.content_index(marker + 1), marker);
            assert_eq!(
                input.content_index(marker + label_len - 1),
                marker + marker_len
            );
            assert_eq!(input.content_index(marker + label_len), marker + marker_len);
            // Round-trip holds for every char boundary outside the marker.
            for (index, _) in input.content.char_indices() {
                if index == marker {
                    continue;
                }
                assert_eq!(input.content_index(input.display_index(index)), index);
            }
        });
    }

    #[gpui::test]
    fn a_click_on_an_atom_chip_reports_its_marker(cx: &mut TestAppContext) {
        use super::{ATOM_PASTED_ICON, INLINE_ATOM_MARKER as A, InlineAtom};
        cx.update(super::init);
        let previewed = Rc::new(std::cell::Cell::new(false));
        let preview_sink = previewed.clone();
        let (harness, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).multi_line();
                input.set_content(format!("see {A} now"), cx);
                input.set_inline_atoms(
                    vec![InlineAtom {
                        label: "pasted text".into(),
                        copy_text: None,
                        clipboard_atom: None,
                        icon: Some(ATOM_PASTED_ICON),
                        avatar: None,
                        tooltip: Some(Rc::new(move |window, cx| {
                            preview_sink.set(true);
                            crate::ui::tooltip::Tooltip::text("the pasted contents")(window, cx)
                        })),
                    }],
                    cx,
                );
                input
            });
            InputHarness {
                input,
                width: px(200.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.run_until_parked();
        let marker = input.read_with(cx, |input, _| input.content.find(A).unwrap());
        let chip = input
            .read_with(cx, |input, _| input.inline_atom_label_bounds(marker))
            .expect("a painted label reports chip bounds");
        assert!(chip.size.width > px(0.) && chip.size.height > px(0.));
        let events: Rc<RefCell<Vec<InputEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&input, move |_, event: &InputEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        // A wrapped chip's union can include empty space between its rows;
        // click a painted fragment rather than the union's center.
        let position = input.read_with(cx, |input, _| {
            let range = &input.atom_display_ranges()[0];
            super::atom_chip_bounds(input.last_layout.as_ref().unwrap(), range)[0].center()
        });
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(
            previewed.get(),
            "hovering the chip builds its content preview"
        );
        cx.simulate_click(position, Modifiers::none());
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, InputEvent::InlineAtomClicked(m) if *m == marker))
        );
        input.update(cx, |input, cx| {
            input.move_to(marker, cx);
        });
        cx.simulate_keystrokes("shift-right enter");
        assert!(
            matches!(events.borrow().last(), Some(InputEvent::InlineAtomClicked(m)) if *m == marker)
        );
        assert_eq!(
            input.read_with(cx, |input, _| input.content.to_string()),
            format!("see {A} now")
        );
        // Beside the chip is ordinary text — a click there reports nothing.
        let clicks = events
            .borrow()
            .iter()
            .filter(|event| matches!(event, InputEvent::InlineAtomClicked(_)))
            .count();
        cx.simulate_click(
            point(chip.origin.x + chip.size.width + px(6.0), chip.center().y),
            Modifiers::none(),
        );
        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|event| matches!(event, InputEvent::InlineAtomClicked(_)))
                .count(),
            clicks
        );
    }

    #[gpui::test]
    fn enter_reports_an_empty_composer(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        cx.simulate_keystrokes("enter");
        assert!(matches!(
            events.borrow().last(),
            Some(ComposerEvent::Submit(text)) if text.is_empty()
        ));
    }

    #[gpui::test]
    fn secondary_enter_reports_the_draft_or_an_empty_field(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        cx.simulate_keystrokes("secondary-enter");
        assert!(matches!(
            events.borrow().last(),
            Some(ComposerEvent::SubmitSteer(text)) if text.is_empty()
        ));

        composer.update(cx, |composer, cx| composer.set_content("hold on", cx));
        events.borrow_mut().clear();
        cx.simulate_keystrokes("secondary-enter");
        assert!(
            events.borrow().iter().any(
                |event| matches!(event, ComposerEvent::SubmitSteer(text) if text == "hold on")
            )
        );
        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "")
        });
    }

    #[gpui::test]
    fn enter_steers_under_the_composer_enter_swap(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        cx.update(|_, cx| super::install_composer_enter_swap(true, cx));
        let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        composer.update(cx, |composer, cx| composer.set_content("hold on", cx));
        cx.simulate_keystrokes("enter");
        assert!(
            events.borrow().iter().any(
                |event| matches!(event, ComposerEvent::SubmitSteer(text) if text == "hold on")
            )
        );

        composer.update(cx, |composer, cx| composer.set_content("queue me", cx));
        events.borrow_mut().clear();
        cx.simulate_keystrokes("secondary-enter");
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, ComposerEvent::Submit(text) if text == "queue me"))
        );

        // Toggling back off restores the default pair.
        cx.update(|_, cx| super::install_composer_enter_swap(false, cx));
        composer.update(cx, |composer, cx| composer.set_content("again", cx));
        events.borrow_mut().clear();
        cx.simulate_keystrokes("enter");
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, ComposerEvent::Submit(text) if text == "again"))
        );
        composer.update(cx, |composer, cx| composer.set_content("steer me", cx));
        events.borrow_mut().clear();
        cx.simulate_keystrokes("secondary-enter");
        assert!(
            events.borrow().iter().any(
                |event| matches!(event, ComposerEvent::SubmitSteer(text) if text == "steer me")
            )
        );
    }

    /// The composer card while the autocomplete popup has rows: the card
    /// declares `ComposerAutocomplete` above `Composer`, and `enter` must
    /// resolve to `ConfirmEntry` — the same accept path as `tab`.
    struct AutocompleteHarness {
        composer: Entity<ComposerInput>,
        confirms: Rc<RefCell<usize>>,
    }

    impl Render for AutocompleteHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let confirms = self.confirms.clone();
            div()
                .w(px(300.))
                .key_context("ComposerAutocomplete")
                .on_action(
                    cx.listener(move |_, _: &crate::ui::menu::ConfirmEntry, _, _| {
                        *confirms.borrow_mut() += 1;
                    }),
                )
                .child(self.composer.clone())
        }
    }

    #[gpui::test]
    fn enter_confirms_the_open_autocomplete(cx: &mut TestAppContext) {
        cx.update(super::init);
        // Mirrors the host's `app::autocomplete::init`: the popup's accept
        // keys live on the `ComposerAutocomplete > TextInput` context and
        // must win over the field's own `enter`/`tab` bindings.
        cx.update(|cx| {
            cx.bind_keys([
                gpui::KeyBinding::new(
                    "enter",
                    crate::ui::menu::ConfirmEntry,
                    Some("ComposerAutocomplete > TextInput"),
                ),
                gpui::KeyBinding::new(
                    "tab",
                    crate::ui::menu::ConfirmEntry,
                    Some("ComposerAutocomplete > TextInput"),
                ),
            ]);
        });
        cx.update(|cx| super::install_composer_enter_swap(false, cx));
        let confirms: Rc<RefCell<usize>> = Rc::default();
        let (harness, cx) = cx.add_window_view({
            let confirms = confirms.clone();
            move |window, cx| {
                let composer = cx.new(|cx| ComposerInput::new(window, cx));
                AutocompleteHarness { composer, confirms }
            }
        });
        let composer = cx.read_entity(&harness, |harness, _| harness.composer.clone());
        cx.update(|window, cx| window.focus(&composer.read(cx).focus(), cx));
        cx.run_until_parked();
        let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        composer.update(cx, |composer, cx| composer.set_content("draft", cx));

        cx.simulate_keystrokes("enter");
        assert_eq!(*confirms.borrow(), 1, "enter must reach ConfirmEntry");
        assert!(
            !events
                .borrow()
                .iter()
                .any(|event| matches!(event, ComposerEvent::Submit(_))),
            "enter must not submit while the menu is open"
        );
        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "draft")
        });

        cx.simulate_keystrokes("tab");
        assert_eq!(*confirms.borrow(), 2);

        // The "Enter steers" mode must not steal the keystroke either.
        cx.update(|_, cx| super::install_composer_enter_swap(true, cx));
        cx.simulate_keystrokes("enter");
        assert_eq!(*confirms.borrow(), 3);
        assert!(
            !events
                .borrow()
                .iter()
                .any(|event| matches!(event, ComposerEvent::SubmitSteer(_))),
            "enter must not steer while the menu is open"
        );
    }

    #[gpui::test]
    fn shift_enter_inserts_a_newline_at_the_caret(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "hello world", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(5..5, cx)));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "hello\n world");
            assert_eq!(input.cursor(), 6);
        });
    }

    #[gpui::test]
    fn tab_indents_a_later_bullet_and_shift_tab_restores_it(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        for marker in ["-", "*", "+", "- [x]"] {
            let original = format!("{marker} first\n{marker} café");
            composer.update(cx, |composer, cx| {
                composer.set_content(original.clone(), cx)
            });

            cx.simulate_keystrokes("tab");
            cx.read_entity(&composer, |composer, cx| {
                assert_eq!(
                    composer.content(cx),
                    format!("{marker} first\n  {marker} café")
                );
                assert_eq!(composer.cursor(cx), original.len() + 2);
            });

            cx.simulate_keystrokes("shift-tab");
            cx.read_entity(&composer, |composer, cx| {
                assert_eq!(composer.content(cx), original);
                assert_eq!(composer.cursor(cx), original.len());
            });

            cx.simulate_keystrokes("secondary-z");
            cx.read_entity(&composer, |composer, cx| {
                assert_eq!(
                    composer.content(cx),
                    format!("{marker} first\n  {marker} café")
                );
            });
            cx.simulate_keystrokes("secondary-z");
            cx.read_entity(&composer, |composer, cx| {
                assert_eq!(composer.content(cx), original)
            });
        }
    }

    #[gpui::test]
    fn tab_targets_the_carets_bullet(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        let text = "- first\n- second\n- third";
        composer.update(cx, |composer, cx| {
            composer.set_content(text, cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(3..3, cx));
        });
        cx.simulate_keystrokes("tab");
        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), text)
        });

        cx.update(|window, cx| window.focus(&composer.read(cx).focus(), cx));
        composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.select_range(12..12, cx));
        });
        cx.simulate_keystrokes("tab");
        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- first\n  - second\n- third");
            assert_eq!(composer.cursor(cx), 14);
        });
    }

    #[gpui::test]
    fn tab_leaves_the_first_bullet_unchanged(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        for text in ["- first", "  - first", "- old\n\n- first", "text\n- first"] {
            for key in ["tab", "shift-tab"] {
                composer.update(cx, |composer, cx| composer.set_content(text, cx));
                cx.update(|window, cx| window.focus(&composer.read(cx).focus(), cx));
                cx.simulate_keystrokes(key);
                cx.read_entity(&composer, |composer, cx| {
                    assert_eq!(composer.content(cx), text)
                });
            }
        }
    }

    #[gpui::test]
    fn shift_enter_continues_a_bullet_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- one", cx));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one\n- ");
            assert_eq!(composer.cursor(cx), "- one\n- ".len());
        });
    }

    #[gpui::test]
    fn shift_enter_continues_a_numbered_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("3. three", cx));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "3. three\n4. ");
        });
    }

    #[gpui::test]
    fn shift_enter_splits_an_item_at_the_caret(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("- one two", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(5..5, cx));
        });

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one\n-  two");
            assert_eq!(composer.cursor(cx), "- one\n- ".len());
        });
    }

    #[gpui::test]
    fn shift_enter_renumbers_the_rest_of_an_ordered_list(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("1. one\n2. two\n3. three", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(6..6, cx));
        });

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "1. one\n2. \n3. two\n4. three");
            assert_eq!(composer.cursor(cx), "1. one\n2. ".len());
        });
    }

    #[gpui::test]
    fn shift_enter_renumbers_past_a_nested_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("1. one\n   - nested\n2. two", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(6..6, cx));
        });

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "1. one\n2. \n   - nested\n3. two");
        });
    }

    #[gpui::test]
    fn a_blank_line_ends_the_ordered_run(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("1. one\n\n3. three", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(6..6, cx));
        });

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "1. one\n2. \n\n3. three");
        });
    }

    #[gpui::test]
    fn shift_enter_on_an_empty_item_exits_the_list(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- one\n- ", cx));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one\n");
            assert_eq!(composer.cursor(cx), "- one\n".len());
        });
    }

    #[gpui::test]
    fn shift_enter_continues_a_task_item_unchecked(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- [x] done", cx));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- [x] done\n- [ ] ");
        });
    }

    #[gpui::test]
    fn shift_enter_keeps_a_nested_items_indent(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("  - sub", cx));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "  - sub\n  - ");
        });
    }

    #[gpui::test]
    fn shift_enter_inside_the_marker_breaks_plainly(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("- one", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(0..0, cx));
        });

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "\n- one");
        });
    }

    #[gpui::test]
    fn shift_enter_without_list_continuation_breaks_plainly(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "- one", px(300.));

        cx.simulate_keystrokes("shift-enter");

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "- one\n");
        });
    }

    fn paste_clipboard(
        composer: &Entity<ComposerInput>,
        cx: &mut gpui::VisualTestContext,
        text: &str,
    ) {
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        });
        cx.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.paste(&Paste, window, cx));
            });
        });
    }

    #[gpui::test]
    fn paste_inside_a_blockquote_continues_the_quote(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("> ", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(2..2, cx));
        });

        paste_clipboard(&composer, cx, "one\ntwo");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "> one\n> two");
        });
    }

    #[gpui::test]
    fn paste_inside_a_nested_blockquote_keeps_its_depth(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content(">> ", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(3..3, cx));
        });

        paste_clipboard(&composer, cx, "one\ntwo");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), ">> one\n>> two");
        });
    }

    #[gpui::test]
    fn paste_inside_a_blockquote_keeps_blank_lines_quoted(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("> ", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(2..2, cx));
        });

        paste_clipboard(&composer, cx, "one\n\ntwo");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "> one\n>\n> two");
        });
    }

    #[gpui::test]
    fn paste_ahead_of_a_blockquote_marker_splices_plainly(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("> quoted", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(0..0, cx));
        });

        paste_clipboard(&composer, cx, "one\ntwo");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "one\ntwo> quoted");
        });
    }

    #[gpui::test]
    fn paste_inside_a_blockquote_without_list_continuation_splices_plainly(
        cx: &mut TestAppContext,
    ) {
        let (input, cx) = setup_input(cx, "> ", px(300.));
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("one\ntwo".to_owned()));
            input.update(cx, |input, cx| input.select_range(2..2, cx));
        });

        cx.update(|window, cx| input.update(cx, |input, cx| input.paste(&Paste, window, cx)));

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "> one\ntwo");
        });
    }

    #[gpui::test]
    fn backspace_on_an_empty_item_deletes_the_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- one\n- ", cx));

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one");
            assert_eq!(composer.cursor(cx), "- one".len());
        });
    }

    #[gpui::test]
    fn backspace_on_an_empty_item_between_siblings_keeps_the_break(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("- one\n- \n- three", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(8..8, cx));
        });

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one\n- three");
            assert_eq!(composer.cursor(cx), "- one".len());
        });
    }

    #[gpui::test]
    fn backspace_on_an_empty_task_item_deletes_the_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- one\n- [ ] ", cx));

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one");
            assert_eq!(composer.cursor(cx), "- one".len());
        });
    }

    #[gpui::test]
    fn backspace_on_an_empty_first_item_drops_the_line(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("- \ntext", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(2..2, cx));
        });

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "text");
            assert_eq!(composer.cursor(cx), 0);
        });
    }

    #[gpui::test]
    fn backspace_on_an_empty_item_renumbers_the_ordered_run(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("1. one\n2. \n3. three", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(10..10, cx));
        });

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "1. one\n2. three");
            assert_eq!(composer.cursor(cx), "1. one".len());
        });
    }

    #[gpui::test]
    fn backspace_renumbers_past_a_nested_item(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_content("1. one\n2. \n   - nested\n3. three", cx);
            composer
                .input
                .update(cx, |input, cx| input.select_range(10..10, cx));
        });

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "1. one\n   - nested\n2. three");
        });
    }

    #[gpui::test]
    fn backspace_inside_a_filled_item_deletes_a_grapheme(cx: &mut TestAppContext) {
        let (composer, cx) = setup_composer(cx);
        composer.update(cx, |composer, cx| composer.set_content("- one\n- two", cx));

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&composer, |composer, cx| {
            assert_eq!(composer.content(cx), "- one\n- tw");
        });
    }

    #[gpui::test]
    fn backspace_on_a_marker_only_line_without_list_continuation(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "- one\n- ", px(300.));

        cx.simulate_keystrokes("backspace");

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "- one\n-");
        });
    }

    #[gpui::test]
    fn vertical_arrows_keep_the_original_column_across_short_lines(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "abcdef\nx\nabcdef", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(5..5, cx)));

        cx.simulate_keystrokes("down");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 8));

        cx.simulate_keystrokes("down");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 14));

        cx.simulate_keystrokes("up");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 8));
    }

    #[gpui::test]
    fn vertical_arrows_advance_across_soft_wrap_boundaries(cx: &mut TestAppContext) {
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let (input, cx) = setup_input(cx, text, px(90.));
        cx.read_entity(&input, |input, _| {
            assert!(
                visual_row_count(input.last_layout.as_ref().unwrap()) >= 3,
                "fixture must wrap across at least three visual rows"
            );
        });
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(0..0, cx)));

        cx.simulate_keystrokes("down");
        let first_boundary = cx.read_entity(&input, |input, _| input.cursor());
        assert!(first_boundary > 0);

        cx.simulate_keystrokes("down");
        cx.read_entity(&input, |input, _| {
            assert!(
                input.cursor() > first_boundary,
                "the wrap-boundary affinity must not leave the caret stuck"
            );
        });
    }

    #[gpui::test]
    fn shift_arrows_extend_by_one_rendered_row(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "abcdef\nx\nabcdef", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(5..5, cx)));

        // The short middle row clamps the column, and the goal survives it.
        cx.simulate_keystrokes("shift-down");
        cx.read_entity(&input, |input, _| assert_eq!(input.selected_range, 5..8));

        cx.simulate_keystrokes("shift-down");
        cx.read_entity(&input, |input, _| assert_eq!(input.selected_range, 5..14));
    }

    #[gpui::test]
    fn shift_arrows_past_the_end_row_take_the_rest_of_the_field(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "abcdef\nx\nabcdef", px(300.));

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(5..5, cx)));
        cx.simulate_keystrokes("shift-up");
        cx.read_entity(&input, |input, _| assert_eq!(input.selected_range, 0..5));

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(14..14, cx)));
        cx.simulate_keystrokes("shift-down");
        cx.read_entity(&input, |input, _| assert_eq!(input.selected_range, 14..15));
    }

    #[gpui::test]
    fn the_line_ends_are_the_row_ends_not_the_field_ends(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "abcdef\nx\nabcdef", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(12..12, cx)));

        cx.update(|_, cx| input.update(cx, |input, cx| input.move_to_row_edge(false, false, cx)));
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 9));

        cx.update(|_, cx| input.update(cx, |input, cx| input.move_to_row_edge(true, false, cx)));
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 15));
    }

    #[gpui::test]
    fn a_soft_wrapped_row_has_its_own_ends(cx: &mut TestAppContext) {
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let (input, cx) = setup_input(cx, text, px(90.));
        cx.read_entity(&input, |input, _| {
            assert!(
                visual_row_count(input.last_layout.as_ref().unwrap()) >= 3,
                "fixture must wrap across at least three visual rows"
            );
        });
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(0..0, cx)));

        cx.update(|_, cx| input.update(cx, |input, cx| input.move_to_row_edge(true, false, cx)));
        cx.read_entity(&input, |input, _| {
            let cursor = input.cursor();
            assert!(
                cursor > 0 && cursor < text.len(),
                "the end of a wrapped row is not the end of the field, got {cursor}"
            );
        });
    }

    #[gpui::test]
    fn paragraph_motion_steps_between_the_line_breaks(cx: &mut TestAppContext) {
        // "first" 0..5, break at 5, "second" 6..12, break at 12, "third" 13..18.
        let (input, cx) = setup_input(cx, "first\nsecond\nthird", px(300.));

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(9..9, cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.paragraph_start_offset(), 6);
            assert_eq!(input.paragraph_end_offset(), 12);
        });

        // Already parked on an end, the chord has to keep going.
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(6..6, cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.paragraph_start_offset(), 0)
        });

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(12..12, cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.paragraph_end_offset(), 18)
        });
    }

    #[gpui::test]
    fn killing_to_the_line_end_stops_there_and_then_takes_the_break(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "first\nsecond", px(300.));

        // Both the row kill (cmd-delete) and the paragraph kill (ctrl-k)
        // behave the same on an unwrapped line.
        for paragraph_kill in [false, true] {
            let kill = |input: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>| {
                if paragraph_kill {
                    input.delete_to_paragraph_end(&DeleteToParagraphEnd, window, cx);
                } else {
                    input.delete_to_line_end(&DeleteToLineEnd, window, cx);
                }
            };
            cx.update(|_, cx| input.update(cx, |input, cx| input.set_content("first\nsecond", cx)));
            cx.run_until_parked();
            cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(2..2, cx)));
            cx.update(|window, cx| input.update(cx, |input, cx| kill(input, window, cx)));
            cx.read_entity(&input, |input, _| assert_eq!(input.content(), "fi\nsecond"));

            // Standing on the break itself, the kill joins the next line up.
            cx.update(|window, cx| input.update(cx, |input, cx| kill(input, window, cx)));
            cx.read_entity(&input, |input, _| assert_eq!(input.content(), "fisecond"));
        }
    }

    #[gpui::test]
    fn the_paragraph_kill_ignores_a_soft_wrap(cx: &mut TestAppContext) {
        let text = "one two three four five six seven eight nine ten\nlast";
        let (input, cx) = setup_input(cx, text, px(90.));
        cx.read_entity(&input, |input, _| {
            assert!(
                visual_row_count(input.last_layout.as_ref().unwrap()) >= 4,
                "fixture must soft-wrap the first paragraph"
            );
        });
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..4, cx)));

        // cmd-delete is row-scoped and stops at the wrap.
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.delete_to_line_end(&DeleteToLineEnd, window, cx);
            })
        });
        cx.read_entity(&input, |input, _| {
            assert!(input.content().starts_with("one "));
            assert!(
                input.content().len() > "one \nlast".len(),
                "the row kill must leave the rest of the paragraph: {:?}",
                input.content()
            );
        });

        // ctrl-k is paragraph-scoped and runs to the hard break.
        cx.update(|_, cx| input.update(cx, |input, cx| input.set_content(text, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..4, cx)));
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.delete_to_paragraph_end(&DeleteToParagraphEnd, window, cx);
            })
        });
        cx.read_entity(&input, |input, _| assert_eq!(input.content(), "one \nlast"));
    }

    #[gpui::test]
    fn a_row_kill_without_a_current_layout_stops_at_the_hard_break(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "first\nsecond", px(300.));

        // Replace the content and kill before the next paint: the stale layout
        // must not send the kill to the start of the field.
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.set_content("first\nsecond\nthird", cx);
                input.select_range(9..9, cx);
                assert_ne!(
                    input.last_layout.as_ref().unwrap().len(),
                    input.content.len()
                );
                input.delete_to_line_start(&DeleteToLineStart, window, cx);
            })
        });
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "first\nond\nthird")
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn ctrl_a_stops_at_the_paragraph_start_while_alt_up_keeps_stepping(cx: &mut TestAppContext) {
        // "first" 0..5, break at 5, "second" 6..12.
        let (input, cx) = setup_input(cx, "first\nsecond\nthird", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(9..9, cx)));

        cx.simulate_keystrokes("ctrl-a");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 6));
        cx.simulate_keystrokes("ctrl-a");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 6));

        cx.simulate_keystrokes("alt-up");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 0));

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(9..9, cx)));
        cx.simulate_keystrokes("ctrl-e");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 12));
        cx.simulate_keystrokes("ctrl-e");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 12));
        cx.simulate_keystrokes("alt-down");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 18));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn the_emacs_line_chords_reach_the_paragraph_ends_across_a_soft_wrap(cx: &mut TestAppContext) {
        let text = "one two three four five six seven eight nine ten\nlast";
        let (input, cx) = setup_input(cx, text, px(90.));
        let break_at = text.find('\n').unwrap();
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..4, cx)));

        cx.simulate_keystrokes("ctrl-e");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), break_at));

        cx.simulate_keystrokes("ctrl-a");
        cx.read_entity(&input, |input, _| assert_eq!(input.cursor(), 0));

        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..4, cx)));
        cx.simulate_keystrokes("ctrl-shift-e");
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.selected_range, 4..break_at)
        });

        // cmd-right stays on the rendered row.
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(0..0, cx)));
        cx.simulate_keystrokes("cmd-right");
        cx.read_entity(&input, |input, _| {
            assert!(input.cursor() > 0 && input.cursor() < break_at);
        });
    }

    #[test]
    fn image_and_file_first_clipboards_become_attachments() {
        let image = Image {
            format: ImageFormat::PNG,
            bytes: vec![1, 2, 3],
            id: 7,
        };
        let image_clipboard = ClipboardItem::new_image(&image);
        assert!(matches!(
            media_paste_entries(&image_clipboard).as_deref(),
            Some([ClipboardEntry::Image(found)]) if found == &image
        ));

        let paths = ExternalPaths(vec![PathBuf::from("/tmp/reference.png")].into());
        let file_clipboard = ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(paths.clone()),
                ClipboardEntry::from("/tmp/reference.png".to_owned()),
            ],
        };
        assert!(matches!(
            media_paste_entries(&file_clipboard).as_deref(),
            Some([ClipboardEntry::ExternalPaths(found)]) if found == &paths
        ));
    }

    #[test]
    fn text_first_clipboard_keeps_text_paste_priority() {
        let clipboard = ClipboardItem {
            entries: vec![
                ClipboardEntry::from("keep this text".to_owned()),
                ClipboardEntry::Image(Image {
                    format: ImageFormat::PNG,
                    bytes: vec![1, 2, 3],
                    id: 8,
                }),
            ],
        };
        assert!(media_paste_entries(&clipboard).is_none());
    }

    #[test]
    fn large_pastes_collapse() {
        // Twenty breaks is enough to swamp the composer; so is a long
        // unbroken run like minified JSON. Anything smaller splices in.
        let tall = &"a\n".repeat(20);
        assert!(collapsible_paste(FieldMode::MultiLine, tall));
        assert!(collapsible_paste(FieldMode::MultiLine, &"x".repeat(4097)));
        assert!(!collapsible_paste(FieldMode::MultiLine, &"a\n".repeat(19)));
        assert!(!collapsible_paste(FieldMode::MultiLine, &"x".repeat(4096)));
        // Single-line fields flatten breaks and never collapse.
        assert!(!collapsible_paste(FieldMode::SingleLine, tall));
        assert!(!collapsible_paste(FieldMode::SingleLine, &"x".repeat(4097)));
    }

    #[test]
    fn multi_line_paste_keeps_line_breaks() {
        assert_eq!(
            pasted_text_for_mode(FieldMode::MultiLine, "first\r\nsecond\rthird\nfourth"),
            "first\nsecond\nthird\nfourth"
        );
        // A one-line field is still one line.
        assert_eq!(
            pasted_text_for_mode(FieldMode::SingleLine, "first\r\nsecond"),
            "first  second"
        );
    }

    #[gpui::test]
    fn escape_clears_an_opted_in_field_first(cx: &mut TestAppContext) {
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).clear_on_escape();
                input.set_content("abc", cx);
                input
            });
            InputHarness {
                input,
                width: px(300.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.update(|window, cx| window.focus(&input.read(cx).focus(), cx));
        cx.run_until_parked();

        cx.simulate_keystrokes("escape");

        cx.read_entity(&input, |input, _| assert_eq!(input.content(), ""));
    }

    #[gpui::test]
    fn escape_leaves_a_field_that_did_not_opt_in(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "abc", px(300.));

        cx.simulate_keystrokes("escape");

        cx.read_entity(&input, |input, _| assert_eq!(input.content(), "abc"));
    }

    /// Typing a delimiter over a selection wraps the text in the pair and
    /// keeps the wrapped text selected — the editor behavior the composer
    /// opts into. A bracket's closer wraps as readily as its opener.
    #[gpui::test]
    fn a_delimiter_wraps_the_selection_in_an_opted_in_field(cx: &mut TestAppContext) {
        cx.update(super::init);
        let (harness, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).wrap_selection();
                input.set_content("say foo loudly", cx);
                input
            });
            InputHarness {
                input,
                width: px(300.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.run_until_parked();

        for (typed, open, close) in [
            ("(", "(", ")"),
            (")", "(", ")"),
            ("[", "[", "]"),
            ("{", "{", "}"),
            ("\"", "\"", "\""),
            ("'", "'", "'"),
            ("`", "`", "`"),
        ] {
            cx.update(|_, cx| {
                input.update(cx, |input, cx| {
                    input.set_content("say foo loudly", cx);
                    input.select_range(4..7, cx);
                })
            });
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    input.replace_text_in_range(None, typed, window, cx);
                })
            });
            cx.read_entity(&input, |input, _| {
                assert_eq!(
                    input.content(),
                    format!("say {open}foo{close} loudly"),
                    "typing {typed}"
                );
                assert_eq!(
                    input.selected_range(),
                    5..8,
                    "the wrapped text stays selected after typing {typed}"
                );
            });
        }

        // The wrap undoes as one step, restoring both text and selection.
        cx.update(|window, cx| input.update(cx, |input, cx| input.undo(&Undo, window, cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "say foo loudly");
            assert_eq!(input.selected_range(), 4..7);
        });

        // With nothing selected the same keystroke is a plain insert.
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(0..0, cx)));
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.replace_text_in_range(None, "(", window, cx);
            })
        });
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "(say foo loudly");
            assert_eq!(input.selected_range(), 1..1);
        });
    }

    /// A field that did not opt in keeps the plain replace, and so does a
    /// paste carrying a delimiter in one that did — the clipboard's text
    /// always wins over the wrapping affordance.
    #[gpui::test]
    fn a_delimiter_replaces_without_the_opt_in_or_on_paste(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "say foo loudly", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..7, cx)));
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.replace_text_in_range(None, "(", window, cx);
            })
        });
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "say ( loudly");
            assert_eq!(input.selected_range(), 5..5);
        });

        let (harness, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).wrap_selection();
                input.set_content("say foo loudly", cx);
                input
            });
            InputHarness {
                input,
                width: px(300.),
            }
        });
        let input = cx.read_entity(&harness, |harness, _| harness.input.clone());
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("(".to_owned()));
            input.update(cx, |input, cx| input.select_range(4..7, cx));
        });
        cx.update(|window, cx| input.update(cx, |input, cx| input.paste(&Paste, window, cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "say ( loudly");
            assert_eq!(input.selected_range(), 5..5);
        });
    }

    #[gpui::test]
    fn insert_text_pastes_at_the_caret_over_any_selection(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "say foo loudly", px(300.));
        // Bare caret: the text splices in where the caret sits and the
        // caret lands after it — the shape of a committed insertText.
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(4..4, cx)));
        cx.update(|_, cx| input.update(cx, |input, cx| input.insert_text("gently ", cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "say gently foo loudly");
            assert_eq!(input.selected_range(), 11..11);
        });
        // A standing selection collapses under the insert, like a paste.
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(0..3, cx)));
        cx.update(|_, cx| input.update(cx, |input, cx| input.insert_text("shout", cx)));
        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "shout gently foo loudly");
            assert_eq!(input.selected_range(), 5..5);
        });
    }

    /// Type each string in sequence at `at`, advancing the caret, the way
    /// keystrokes arrive: record first, then apply the splice.
    fn type_at(
        history: &mut EditHistory,
        content: &mut String,
        mut at: usize,
        keys: &[&str],
        start: Instant,
        gap: Duration,
    ) -> usize {
        for (index, key) in keys.iter().enumerate() {
            history.record(
                content,
                &(at..at),
                key,
                at..at,
                false,
                start + gap * index as u32,
            );
            content.insert_str(at, key);
            at += key.len();
        }
        at
    }

    #[test]
    fn a_typing_run_coalesces_into_one_undo_step() {
        let mut history = EditHistory::default();
        let mut content = String::from("fn main() {}");
        let start = Instant::now();
        type_at(
            &mut history,
            &mut content,
            3,
            &["a", "b", "c"],
            start,
            Duration::from_millis(50),
        );
        assert_eq!(content, "fn abcmain() {}");

        let (restored, selection, _) = history.undo(&content).unwrap();
        assert_eq!(restored, "fn main() {}");
        assert_eq!(selection, 3..3, "caret returns to where typing began");
        assert!(
            history.undo(&restored).is_none(),
            "the whole run is one step"
        );

        let (redone, selection, _) = history.redo(&restored).unwrap();
        assert_eq!(redone, "fn abcmain() {}");
        assert_eq!(selection, 6..6, "caret lands after the reapplied text");
    }

    #[test]
    fn a_pause_starts_a_new_undo_step() {
        let mut history = EditHistory::default();
        let mut content = String::new();
        let start = Instant::now();
        type_at(&mut history, &mut content, 0, &["a"], start, Duration::ZERO);
        type_at(
            &mut history,
            &mut content,
            1,
            &["b"],
            start + UNDO_GROUP_INTERVAL,
            Duration::ZERO,
        );
        assert_eq!(history.undo.len(), 2, "the group interval is exclusive");
    }

    #[test]
    fn a_backspace_run_undoes_as_one_step() {
        let mut history = EditHistory::default();
        let mut content = String::from("hello");
        let start = Instant::now();
        // Backspace twice: each records the extended selection it deletes.
        history.record(&content, &(4..5), "", 4..5, false, start);
        content.replace_range(4..5, "");
        history.record(
            &content,
            &(3..4),
            "",
            3..4,
            false,
            start + Duration::from_millis(50),
        );
        content.replace_range(3..4, "");
        assert_eq!(content, "hel");

        let (restored, selection, _) = history.undo(&content).unwrap();
        assert_eq!(restored, "hello");
        assert_eq!(selection, 4..5, "the first deletion's selection returns");
        assert!(history.undo(&restored).is_none());
    }

    #[test]
    fn typing_extends_a_replaced_selection_into_one_step() {
        let mut history = EditHistory::default();
        let mut content = String::from("abcdef");
        let start = Instant::now();
        // Type "x" over the selected "cde", then keep typing.
        history.record(&content, &(2..5), "x", 2..5, false, start);
        content.replace_range(2..5, "x");
        type_at(
            &mut history,
            &mut content,
            3,
            &["y"],
            start + Duration::from_millis(50),
            Duration::ZERO,
        );
        assert_eq!(content, "abxyf");

        let (restored, selection, _) = history.undo(&content).unwrap();
        assert_eq!(restored, "abcdef");
        assert_eq!(selection, 2..5, "the replaced selection comes back");
        assert!(history.undo(&restored).is_none());
    }

    #[test]
    fn sealed_steps_do_not_coalesce() {
        let mut history = EditHistory::default();
        let mut content = String::new();
        let start = Instant::now();
        type_at(&mut history, &mut content, 0, &["a"], start, Duration::ZERO);
        history.seal();
        type_at(
            &mut history,
            &mut content,
            1,
            &["b"],
            start + Duration::from_millis(10),
            Duration::ZERO,
        );
        assert_eq!(history.undo.len(), 2);
    }

    #[test]
    fn an_edit_after_undo_drops_the_redo_branch() {
        let mut history = EditHistory::default();
        let mut content = String::new();
        let start = Instant::now();
        type_at(&mut history, &mut content, 0, &["a"], start, Duration::ZERO);
        let (restored, ..) = history.undo(&content).unwrap();
        let mut content = restored;
        assert_eq!(history.redo.len(), 1);
        type_at(
            &mut history,
            &mut content,
            0,
            &["b"],
            start + UNDO_GROUP_INTERVAL * 2,
            Duration::ZERO,
        );
        assert!(history.redo.is_empty());
        assert!(history.redo(&content).is_none());
    }

    /// Replace All arrives as one whole-content splice; the record must keep
    /// only the span that changed, not two copies of the file.
    #[test]
    fn a_whole_content_replace_records_only_the_changed_span() {
        let mut history = EditHistory::default();
        let content = "xx aaa yy";
        let replaced = "xx bbb yy";
        history.record(
            content,
            &(0..content.len()),
            replaced,
            0..content.len(),
            false,
            Instant::now(),
        );
        let record = history.undo.last().unwrap();
        assert_eq!((record.start, record.old.as_str()), (3, "aaa"));
        assert_eq!(record.new, "bbb");

        let (restored, ..) = history.undo(replaced).unwrap();
        assert_eq!(restored, content);
    }

    #[test]
    fn trimmed_splices_respect_character_boundaries() {
        // "é" and "è" share their first UTF-8 byte; the shared byte must not
        // be trimmed off mid-character.
        assert_eq!(
            trimmed_splice("é", &(0..2), "è"),
            (0, "é".to_owned(), "è".to_owned())
        );
        assert_eq!(
            trimmed_splice("aé", &(0..3), "bé"),
            (0, "a".to_owned(), "b".to_owned())
        );
        assert_eq!(
            trimmed_splice("abc", &(0..3), "abcd"),
            (3, String::new(), "d".to_owned())
        );
    }

    /// Every marked-text revision and the final commit collapse into a
    /// single undo step, the way Zed groups everything since the first IME
    /// edit into one transaction.
    #[test]
    fn a_composition_undoes_as_one_step() {
        let mut history = EditHistory::default();
        let start = Instant::now();
        let mut content = String::from("ab");
        history.record_composition(&content, &(1..1), "k", 1..1, false, start);
        content.replace_range(1..1, "k");
        history.record_composition(&content, &(1..2), "か", 1..2, false, start);
        content.replace_range(1..2, "か");
        history.record_composition(&content, &(1..4), "漢字", 1..4, false, start);
        content.replace_range(1..4, "漢字");
        history.finalize_composition();
        assert_eq!(content, "a漢字b");
        assert_eq!(history.undo.len(), 1);

        let (restored, selection, _) = history.undo(&content).unwrap();
        assert_eq!(restored, "ab");
        assert_eq!(selection, 1..1);

        let (redone, ..) = history.redo(&restored).unwrap();
        assert_eq!(redone, "a漢字b");
    }

    #[test]
    fn a_canceled_composition_records_nothing() {
        let mut history = EditHistory::default();
        let start = Instant::now();
        let mut content = String::from("ab");
        history.record_composition(&content, &(1..1), "k", 1..1, false, start);
        content.replace_range(1..1, "k");
        history.record_composition(&content, &(1..2), "", 1..2, false, start);
        content.replace_range(1..2, "");
        history.finalize_composition();
        assert_eq!(content, "ab");
        assert!(history.undo.is_empty());
    }

    /// A step that no longer describes the content — the invariant only a
    /// bug could break — must drop the history rather than corrupt the text.
    #[test]
    fn a_stale_step_is_dropped_rather_than_applied() {
        let mut history = EditHistory::default();
        let mut content = String::new();
        type_at(
            &mut history,
            &mut content,
            0,
            &["abc"],
            Instant::now(),
            Duration::ZERO,
        );
        assert!(history.undo("unrelated content").is_none());
        assert!(history.undo.is_empty() && history.redo.is_empty());
    }

    #[test]
    fn history_is_capped() {
        let mut history = EditHistory::default();
        let mut content = String::new();
        let start = Instant::now();
        for step in 0..UNDO_HISTORY_CAP + 5 {
            let end = content.len();
            let at = type_at(
                &mut history,
                &mut content,
                end,
                &["x"],
                start + UNDO_GROUP_INTERVAL * step as u32,
                Duration::ZERO,
            );
            assert_eq!(at, content.len());
        }
        assert_eq!(history.undo.len(), UNDO_HISTORY_CAP);
    }

    #[test]
    fn word_navigation_matches_native_text_inputs() {
        let text = "hello, world  👋";

        assert_eq!(next_word_boundary(text, 0), 5);
        assert_eq!(next_word_boundary(text, 5), 6);
        assert_eq!(next_word_boundary(text, 6), 12);
        assert_eq!(next_word_boundary(text, 12), text.len());

        assert_eq!(previous_word_boundary(text, text.len()), 14);
        assert_eq!(previous_word_boundary(text, 14), 7);
        assert_eq!(previous_word_boundary(text, 7), 5);
        assert_eq!(previous_word_boundary(text, 5), 0);
    }

    #[test]
    fn double_click_ranges_follow_unicode_word_boundaries() {
        let text = "hello,  world 👋";

        assert_eq!(word_range_at(text, 1), 0..5);
        assert_eq!(word_range_at(text, 5), 5..6);
        assert_eq!(word_range_at(text, 6), 6..8);
        assert_eq!(word_range_at(text, 9), 8..13);
        assert_eq!(word_range_at(text, 14), 14..text.len());
        assert_eq!(word_range_at(text, text.len()), text.len()..text.len());
    }

    /// ASCII keeps UTF-16 and UTF-8 offsets in step, so composing after it has
    /// to land exactly where it always did.
    #[gpui::test]
    fn ime_composition_after_ascii_keeps_its_caret(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "hi", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(2..2, cx)));

        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "k", Some(1..1), window, cx);
            })
        });

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "hik");
            assert_eq!(input.marked_range, Some(2..3));
            assert_eq!(input.selected_range, 3..3);
        });
    }

    /// Multi-byte content ahead of the composition makes UTF-16 and UTF-8
    /// offsets diverge, which used to place the caret past the end of the
    /// content and abort the next slice.
    #[gpui::test]
    fn ime_selection_stays_inside_content_after_multibyte_text(cx: &mut TestAppContext) {
        let (input, cx) = setup_input(cx, "あ", px(300.));
        cx.update(|_, cx| input.update(cx, |input, cx| input.select_range(3..3, cx)));

        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "k", Some(1..1), window, cx);
            })
        });

        cx.read_entity(&input, |input, _| {
            assert_eq!(input.content(), "あk");
            assert_eq!(input.marked_range, Some(3..4));
            assert_eq!(input.selected_range, 4..4);
        });
    }

    #[test]
    fn context_menu_keeps_cursor_visible_while_it_owns_focus() {
        assert!(cursor_should_be_visible(true, false, true, false));
        assert!(!cursor_should_be_visible(true, false, false, true));
        assert!(!cursor_should_be_visible(false, false, true, true));
    }

    /// Syntax colours and the selection wash are independent layers over the
    /// same text, so their boundaries have to interleave without either losing
    /// coverage — the runs must still tile the content exactly.
    #[test]
    fn syntax_colours_and_selection_split_into_tiling_runs() {
        let selection = 4..12;
        let keyword = hsla(0.8, 0.5, 0.6, 1.0);
        let plain = hsla(0.0, 0.0, 1.0, 1.0);
        // "let" at 0..3 and "true" at 8..12, with a selection cutting across.
        let highlight = vec![(0..3, TokenClass::Keyword), (8..12, TokenClass::Literal)];
        let runs = input_text_runs(
            "012345678901",
            TextRun {
                len: 12,
                font: font(".SystemUIFont"),
                color: plain,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            Some(&selection),
            None,
            hsla(0.0, 0.0, 1.0, 0.18),
            &highlight,
            |class| match class {
                TokenClass::Keyword => keyword,
                _ => plain,
            },
            SearchPaint::none(),
            AnnotationPaint::none(),
            AtomPaint::none(),
        );

        assert_eq!(
            runs.iter().map(|run| run.len).sum::<usize>(),
            12,
            "runs must tile the content: {runs:?}"
        );
        // The keyword keeps its colour and stays outside the selection.
        assert_eq!(runs[0].len, 3);
        assert_eq!(runs[0].color, keyword);
        assert!(runs[0].background_color.is_none());
        // Everything inside the selection carries the wash.
        let selected_len: usize = runs
            .iter()
            .filter(|run| run.background_color.is_some())
            .map(|run| run.len)
            .sum();
        assert_eq!(selected_len, selection.len());
    }

    #[test]
    fn selection_and_ime_styles_survive_wrapped_text_run_splitting() {
        let selection = 2..8;
        let marked = 4..6;
        let runs = input_text_runs(
            "0123456789",
            TextRun {
                len: 10,
                font: font(".SystemUIFont"),
                color: hsla(0.0, 0.0, 1.0, 1.0),
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            Some(&selection),
            Some(&marked),
            hsla(0.0, 0.0, 1.0, 0.18),
            &[],
            |_| hsla(0.0, 0.0, 1.0, 1.0),
            SearchPaint::none(),
            AnnotationPaint::none(),
            AtomPaint::none(),
        );

        assert_eq!(
            runs.iter().map(|run| run.len).collect::<Vec<_>>(),
            [2, 2, 2, 2, 2]
        );
        assert_eq!(
            runs.iter()
                .map(|run| run.background_color.is_some())
                .collect::<Vec<_>>(),
            [false, true, true, true, false]
        );
        assert_eq!(
            runs.iter()
                .map(|run| run.underline.is_some())
                .collect::<Vec<_>>(),
            [false, false, true, false, false]
        );
    }

    /// Find washes tile with everything else, and the active match keeps its
    /// own colour even while it is also the selection — otherwise navigating
    /// (which selects the match) would make the current match look like any
    /// drag-selection.
    #[test]
    fn search_match_washes_layer_under_selection_except_the_active_one() {
        let plain = hsla(0.0, 0.0, 1.0, 1.0);
        let selection_color = hsla(0.6, 1.0, 0.5, 0.4);
        let match_color = hsla(0.1, 1.0, 0.5, 0.2);
        let active_color = hsla(0.1, 1.0, 0.5, 0.5);
        let matches = vec![2..4, 8..10, 14..16];
        let active = 8..10;
        // Selection covers the active match exactly, as after find-next.
        let selection = 8..10;
        let runs = input_text_runs(
            "01234567890123456789",
            TextRun {
                len: 20,
                font: font(".SystemUIFont"),
                color: plain,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            Some(&selection),
            None,
            selection_color,
            &[],
            |_| plain,
            SearchPaint {
                matches: &matches,
                active: Some(&active),
                match_color,
                active_color,
            },
            AnnotationPaint::none(),
            AtomPaint::none(),
        );

        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), 20);
        let background_at = |offset: usize| {
            let mut cursor = 0;
            runs.iter()
                .find_map(|run| {
                    let range = cursor..cursor + run.len;
                    cursor += run.len;
                    range.contains(&offset).then_some(run.background_color)
                })
                .unwrap()
        };
        assert_eq!(background_at(2), Some(match_color));
        assert_eq!(background_at(8), Some(active_color));
        assert_eq!(background_at(14), Some(match_color));
        assert_eq!(background_at(6), None);
    }

    /// An atom's icon slot shapes in `slot_font` — the platform face whose
    /// em/en spaces always advance — while the label keeps the field's font.
    /// A label family without those glyphs collapses the slot under the icon.
    #[test]
    fn atom_icon_slots_take_the_slot_font() {
        let plain = hsla(0.0, 0.0, 1.0, 1.0);
        let accent = hsla(0.5, 1.0, 0.5, 1.0);
        let slot = 4..4 + ATOM_ICON_SLOT.len();
        let ranges = [slot.clone()];
        let slots = [slot];
        let runs = input_text_runs(
            "0123456789012345678901",
            TextRun {
                len: 22,
                font: font("Test Sans"),
                color: plain,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            None,
            None,
            hsla(0.0, 0.0, 1.0, 0.18),
            &[],
            |_| plain,
            SearchPaint::none(),
            AnnotationPaint::none(),
            AtomPaint {
                ranges: &ranges,
                slots: &slots,
                slot_font: font("Slot Face"),
                color: accent,
            },
        );

        assert_eq!(
            runs.iter().map(|run| run.len).collect::<Vec<_>>(),
            [4, 12, 6]
        );
        assert_eq!(runs[1].font.family.as_ref(), "Slot Face");
        assert_eq!(runs[1].color, accent);
        assert_eq!(runs[2].font.family.as_ref(), "Test Sans");
    }

    /// The single-line scroll follows the caret with an em of lookahead and
    /// otherwise moves as little as possible.
    #[test]
    fn single_line_scroll_follows_the_caret() {
        use gpui::px;
        let caret = |x: f32| (px(x), px(x), px(x));

        // Text narrower than the viewport never scrolls, whatever is stale.
        assert_eq!(
            single_line_scroll(px(40.), px(200.), px(8.), px(100.), caret(100.), false),
            px(0.)
        );
        // Caret at the end of long text: the end comes into view with the
        // lookahead, which is exactly the maximum scroll.
        assert_eq!(
            single_line_scroll(px(0.), px(200.), px(8.), px(1000.), caret(1000.), false),
            px(808.)
        );
        // Caret already visible: the view holds still.
        assert_eq!(
            single_line_scroll(px(300.), px(200.), px(8.), px(1000.), caret(400.), false),
            px(300.)
        );
        // Caret left of the view: align it at the left edge.
        assert_eq!(
            single_line_scroll(px(300.), px(200.), px(8.), px(1000.), caret(250.), false),
            px(250.)
        );
        // Stale scroll past the end of shrunk text clamps back into range.
        assert_eq!(
            single_line_scroll(px(900.), px(200.), px(8.), px(400.), caret(0.), false),
            px(0.)
        );
    }

    /// Selections reveal their whole span when it fits; a wider partial
    /// selection follows its head, and select-all holds the view still.
    #[test]
    fn single_line_scroll_reveals_selections_by_zed_rules() {
        use gpui::px;

        // A selection that fits scrolls just enough to show all of it.
        assert_eq!(
            single_line_scroll(
                px(0.),
                px(200.),
                px(8.),
                px(1000.),
                (px(300.), px(400.), px(400.)),
                false
            ),
            px(208.)
        );
        // A partial selection wider than the viewport tracks its head.
        assert_eq!(
            single_line_scroll(
                px(0.),
                px(200.),
                px(8.),
                px(1000.),
                (px(100.), px(600.), px(600.)),
                false
            ),
            px(408.)
        );
        // …including a reversed head extending left.
        assert_eq!(
            single_line_scroll(
                px(400.),
                px(200.),
                px(8.),
                px(1000.),
                (px(100.), px(100.), px(600.)),
                false
            ),
            px(100.)
        );
        // Select-all keeps whatever was shown, only clamped into range.
        assert_eq!(
            single_line_scroll(
                px(300.),
                px(200.),
                px(8.),
                px(1000.),
                (px(0.), px(1000.), px(1000.)),
                true
            ),
            px(300.)
        );
    }
}
