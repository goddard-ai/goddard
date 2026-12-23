use gpui::{Action, App, Div, KeyContext, ParentElement, Styled, Window, div};

use crate::theme::{Theme, sp};
use crate::ui::shortcut::binding_label;

pub(super) fn hint(
    action: &dyn Action,
    context: &str,
    theme: &Theme,
    window: &Window,
    cx: &App,
) -> Option<Div> {
    let binding = match window.focused(cx) {
        Some(focus) if focus.is_rendered(window) => {
            window.highest_precedence_binding_for_action_in(action, &focus)
        }
        // The focus handle for a newly opened modal may precede its first layout.
        _ => window.highest_precedence_binding_for_action_in_context(
            action,
            KeyContext::parse(context).ok()?,
        ),
    }?;
    Some(
        div()
            .flex_none()
            .text_size(sp(12.5))
            .text_color(theme.text_secondary)
            .child(binding_label(&binding)),
    )
}
