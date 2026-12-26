//! Shared desktop roles. Geometry is authored at the default UI font size.
use crate::theme::{Theme, hairline, sp};
use gpui::{BoxShadow, FontWeight, Styled, black, point, px};
use waku_client::persistence::{DEFAULT_UI_FONT_SIZE, sanitized_ui_font_size};

#[derive(Clone, Copy)]
pub enum TextRole {
    Header,
    Section,
    Group,
    RowTitle,
    Detail,
    Action,
    Compact,
    FieldLabel,
    Description,
    FileTitle,
    Event,
}

impl TextRole {
    // Font size, line height and weight. Color is a property of the state.
    pub const fn metrics(self) -> (f32, f32, FontWeight) {
        use TextRole::*;
        match self {
            Header => (14., 16., FontWeight::MEDIUM),
            Section => (12., 15., FontWeight::MEDIUM),
            Group => (10., 15., FontWeight::SEMIBOLD),
            RowTitle | Action => (13., 17., FontWeight::NORMAL),
            Detail => (12., 15., FontWeight::NORMAL),
            Compact => (12., 14., FontWeight::NORMAL),
            FieldLabel => (13., 17., FontWeight::MEDIUM),
            Description => (12., 18., FontWeight::NORMAL),
            FileTitle => (13., 16., FontWeight::MEDIUM),
            Event => (13., 15., FontWeight::NORMAL),
        }
    }
}

#[derive(Clone, Copy)]
pub struct NavigationRow {
    pub inset: f32,
    pub line_gap: f32,
    pub after: f32,
}

impl NavigationRow {
    pub const STANDARD: Self = Self {
        inset: 6.,
        line_gap: 4.,
        after: 1.,
    };
    pub const IDENTITY: Self = Self {
        inset: 5.,
        line_gap: 0.,
        after: 0.,
    };
    pub const AVATAR: f32 = 28.;
    pub const AVATAR_GAP: f32 = 6.;

    pub fn height(self, ui_font_size: f32) -> f32 {
        let scale = sanitized_ui_font_size(ui_font_size) / DEFAULT_UI_FONT_SIZE;
        let lines = TextRole::RowTitle.metrics().1 + TextRole::Detail.metrics().1;
        2. * self.inset + self.line_gap + (lines * scale).max(Self::AVATAR)
    }

    pub fn step(self, ui_font_size: f32) -> f32 {
        self.height(ui_font_size) + self.after
    }
}

#[derive(Clone, Copy)]
pub enum Card {
    Selected,
    File,
    Composer,
}

pub trait DesktopStyle: Styled + Sized {
    fn ui_text(self, role: TextRole) -> Self {
        let (size, line, weight) = role.metrics();
        self.text_size(sp(size))
            .line_height(sp(line))
            .font_weight(weight)
    }

    fn raised_card(self, theme: &Theme, card: Card) -> Self {
        let (radius, fill) = match card {
            Card::Selected => (12., theme.navigation_selection),
            Card::File => (8., theme.surface),
            Card::Composer => (17., theme.composer),
        };
        self.rounded(px(radius))
            .bg(fill)
            .border(hairline())
            .border_color(theme.card_edge)
            .shadow(vec![BoxShadow {
                color: black().opacity(8. / 255.).into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(2.),
                spread_radius: px(0.),
                inset: false,
            }])
    }
}

impl<T: Styled> DesktopStyle for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_steps_include_the_gap_once_and_follow_text_scale() {
        let row = NavigationRow::STANDARD;
        assert_eq!(row.height(14.), 48.);
        assert_eq!(row.step(14.), 49.);
        assert_eq!(NavigationRow::IDENTITY.step(14.), 42.);
        assert_eq!(
            NavigationRow {
                line_gap: 5.,
                ..row
            }
            .step(14.),
            50.
        );
        let delta = row.step(18.) - row.step(14.);
        assert!((delta - 32. * 4. / 14.).abs() < 0.001);
    }
}
