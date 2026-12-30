//! Shared desktop roles. Geometry is authored at the default UI font size.
use crate::theme::{Theme, hairline, sp};
use gpui::{
    Animation, AnimationExt, Bounds, BoxShadow, Div, FontWeight, Hsla, PathBuilder, Pixels,
    Stateful, black, canvas, div, point, prelude::*, px, transparent_black,
};
use std::time::Duration;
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

fn selection_outline(bounds: Bounds<Pixels>, inset: Pixels) -> PathBuilder {
    selection_path(bounds, inset, SelectionShape::Card)
}

enum SelectionShape {
    Card,
    GroupTop(Pixels),
    GroupBottom,
}

/// Stroke just the exposed end of a group, extending its sides to the next row.
#[track_caller]
pub fn sidebar_group_end(top: bool, gap: Pixels, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |mut bounds, _, window, _| {
            let shape = if top {
                bounds.size.height -= gap;
                SelectionShape::GroupTop(gap)
            } else {
                SelectionShape::GroupBottom
            };
            if bounds.size.width <= px(1.) || bounds.size.height <= px(1.) {
                return;
            }
            if let Ok(path) = selection_path(bounds, px(0.5), shape).build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Paint the measured 12 pt, 72% smooth Sketch corner. Rotate the three
/// cubic segments of the top-right corner, retaining straight sides as the
/// sidebar resizes. Short action rows cap the corner before the arcs meet.
fn selection_path(bounds: Bounds<Pixels>, inset: Pixels, shape: SelectionShape) -> PathBuilder {
    let bounds = bounds.inset(inset);
    let extent = (px(20.64) - inset)
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let corners = [
        bounds.top_right(),
        bounds.bottom_right(),
        bounds.bottom_left(),
        bounds.origin,
    ];
    let (mut path, turns, ends): (_, &[usize], _) = match shape {
        SelectionShape::Card => (PathBuilder::fill(), &[0, 1, 2, 3], None),
        SelectionShape::GroupTop(gap) => (
            PathBuilder::stroke(inset * 2.),
            &[3, 0],
            Some((
                bounds.bottom_left() + point(px(0.), gap + inset),
                bounds.bottom_right() + point(px(0.), gap + inset),
            )),
        ),
        SelectionShape::GroupBottom => (
            PathBuilder::stroke(inset * 2.),
            &[1, 2],
            Some((
                bounds.top_right() - point(px(0.), inset),
                bounds.origin - point(px(0.), inset),
            )),
        ),
    };
    if let Some((start, _)) = ends {
        path.move_to(start);
    }
    for &turn in turns {
        let origin = corners[turn];
        let p = |x: f32, y: f32| {
            let x = extent * (x / 20.64);
            let y = extent * (y / 20.64);
            origin
                + match turn {
                    0 => point(-x, y),
                    1 => point(-y, -x),
                    2 => point(x, -y),
                    _ => point(y, x),
                }
        };
        if ends.is_none() && turn == 0 {
            path.move_to(p(20.64, 0.));
        } else {
            path.line_to(p(20.64, 0.));
        }
        path.cubic_bezier_to(p(5.570078, 1.868065), p(12.555785, 0.), p(8.513678, 0.));
        path.cubic_bezier_to(
            p(1.868065, 5.570078),
            p(4.078644, 2.814558),
            p(2.814558, 4.078644),
        );
        path.cubic_bezier_to(p(0., 20.64), p(0., 8.513678), p(0., 12.555785));
    }
    if let Some((_, end)) = ends {
        path.line_to(end);
    } else {
        path.close();
    }
    path
}

fn card_shadow() -> BoxShadow {
    BoxShadow {
        color: black().opacity(8. / 255.).into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
        inset: false,
    }
}

pub trait SidebarRowStyle {
    /// Apply before adding content so the selection paints behind the labels.
    #[track_caller]
    fn sidebar_selection(self, theme: &Theme, selected: bool, multi_selected: bool) -> Self;
}

impl SidebarRowStyle for Stateful<Div> {
    #[track_caller]
    fn sidebar_selection(self, theme: &Theme, selected: bool, multi_selected: bool) -> Self {
        if selected && !multi_selected {
            // Keep the selected fill on hover. A focus ring outside the fill
            // preserves both the selection and the row's layout.
            let card = div()
                .raised_card(theme, Card::Selected)
                .absolute()
                .inset_0()
                .with_animation(
                    "sidebar-selection",
                    Animation::new(Duration::from_millis(300)),
                    |card, progress| card.opacity(progress),
                );
            self.relative()
                .rounded(px(12.))
                .child(card)
                .focus_visible(|style| {
                    style.shadow(vec![BoxShadow {
                        color: theme.accent_text.into(),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.5),
                        inset: false,
                    }])
                })
        } else {
            let hover = if multi_selected {
                theme.accent.opacity(0.2)
            } else {
                theme.sidebar_item_background.opacity(0.6)
            };
            self.relative()
                .when(multi_selected, |row| row.bg(theme.accent.opacity(0.14)))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(transparent_black()))
                .active(|style| style.bg(transparent_black()))
                .child(sidebar_pointer_highlight(hover))
        }
    }
}

fn sidebar_pointer_highlight(hover: Hsla) -> Stateful<Div> {
    div()
        .id("sidebar-pointer-highlight")
        .absolute()
        .inset_0()
        // GPUI resolves the state color on this underlay. Only its canvas
        // inherits the color, so the row's labels keep their own text styles.
        .text_color(transparent_black())
        .hover(|style| style.text_color(hover))
        .active(|style| style.text_color(hover))
        .child(
            canvas(
                |_, _, _| (),
                |bounds, _, window, _| {
                    let fill = window.text_style().color;
                    if fill.a > 0.
                        && let Ok(path) = selection_outline(bounds, px(0.)).build()
                    {
                        window.paint_path(path, fill);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
}

pub trait DesktopStyle: Styled + Sized {
    fn ui_text(self, role: TextRole) -> Self {
        let (size, line, weight) = role.metrics();
        self.text_size(sp(size))
            .line_height(sp(line))
            .font_weight(weight)
    }

    #[track_caller]
    fn raised_card(self, theme: &Theme, card: Card) -> Self
    where
        Self: ParentElement,
    {
        let (radius, fill) = match card {
            Card::Selected => (12., theme.navigation_selection),
            Card::File => (8., theme.surface),
            Card::Composer => (17., theme.composer),
        };
        let surface = self.rounded(px(radius)).shadow(vec![card_shadow()]);
        let edge = theme.card_edge;
        if matches!(card, Card::Selected) {
            // An absolute underlay keeps the inside edge out of flex sizing,
            // including when the user enables thick borders.
            surface.relative().child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if bounds.size.width <= px(2.) || bounds.size.height <= px(2.) {
                            return;
                        }
                        for (inset, color) in [(px(0.), edge), (hairline(), fill)] {
                            if let Ok(path) = selection_outline(bounds, inset).build() {
                                window.paint_path(path, color);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        } else {
            surface.bg(fill).border(hairline()).border_color(edge)
        }
    }
}

impl<T: Styled> DesktopStyle for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_selection_supports_action_identity_and_standard_rows() {
        for height in [30., 42., 48.] {
            for width in [180., 232., 400.] {
                let bounds =
                    Bounds::new(point(px(10.), px(268.)), gpui::size(px(width), px(height)));
                for inset in [0., 0.5, 1.] {
                    assert!(selection_outline(bounds, px(inset)).build().is_ok());
                }
                for end in [
                    SelectionShape::GroupTop(px(1.)),
                    SelectionShape::GroupBottom,
                ] {
                    assert!(selection_path(bounds, px(0.5), end).build().is_ok());
                }
            }
        }
    }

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
