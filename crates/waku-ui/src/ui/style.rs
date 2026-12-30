//! Shared desktop roles. Geometry is authored at the default UI font size.
use crate::theme::{Theme, hairline, sp};
use gpui::{
    App, Bounds, BoxShadow, Div, Edges, Element, ElementId, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, Instant, LayoutId, PathBuilder, Pixels, Position, Stateful, Style, Window,
    black, canvas, div, point, prelude::*, px, transparent_black,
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
        let selected = selected && !multi_selected;
        let row = self.relative();
        let row = if selected {
            // Keep the selected fill on hover. A focus ring outside the fill
            // preserves both the selection and the row's layout.
            row.rounded(px(12.)).focus_visible(|style| {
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
            row.when(multi_selected, |row| row.bg(theme.accent.opacity(0.14)))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(transparent_black()))
                .active(|style| style.bg(transparent_black()))
                .child(sidebar_pointer_highlight(hover))
        };
        row.child(SidebarSelectionHighlight {
            selected,
            edge: theme.card_edge,
            fill: theme.navigation_selection,
        })
    }
}

const SIDEBAR_SELECTION_FADE: Duration = Duration::from_millis(300);

struct SidebarSelectionHighlight {
    selected: bool,
    edge: Hsla,
    fill: Hsla,
}

struct SelectionFade {
    selected: bool,
    from: f32,
    started_at: Instant,
}

impl Element for SidebarSelectionHighlight {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("sidebar-selection-highlight".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // List measurement and clipped rows must not keep a fade alive.
        // GPUI drops state when the element stops accessing it during a frame.
        if !bounds.intersects(&window.content_mask().bounds) {
            return;
        }

        let now = cx.background_executor().now();
        let target = u8::from(self.selected) as f32;
        let opacity = window.with_element_state(id.unwrap(), |previous, window| {
            let mut fade = previous.unwrap_or(SelectionFade {
                selected: self.selected,
                from: target,
                started_at: now,
            });
            if cx.reduce_motion() {
                fade.selected = self.selected;
                fade.from = target;
            }

            let old_target = u8::from(fade.selected) as f32;
            let opacity =
                if fade.from == old_target || now - fade.started_at >= SIDEBAR_SELECTION_FADE {
                    old_target
                } else {
                    let elapsed = (now - fade.started_at).as_secs_f32();
                    let progress = elapsed / SIDEBAR_SELECTION_FADE.as_secs_f32();
                    fade.from + (old_target - fade.from) * progress
                };
            if fade.selected != self.selected {
                fade = SelectionFade {
                    selected: self.selected,
                    from: opacity,
                    started_at: now,
                };
            }
            if opacity != target {
                window.request_animation_frame();
            }
            (opacity, fade)
        });

        if opacity > 0. {
            let mut shadow = card_shadow();
            shadow.color = shadow.color.opacity(opacity);
            window.paint_drop_shadows(bounds, px(12.).into(), &[shadow]);
            if bounds.size.width > px(2.) && bounds.size.height > px(2.) {
                for (inset, color) in [(px(0.), self.edge), (hairline(), self.fill)] {
                    if let Ok(path) = selection_outline(bounds, inset).build() {
                        window.paint_path(path, color.opacity(opacity));
                    }
                }
            }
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
            Card::File => (8., theme.surface),
            Card::Composer => (17., theme.composer),
        };
        self.rounded(px(radius))
            .shadow(vec![card_shadow()])
            .bg(fill)
            .border(hairline())
            .border_color(theme.card_edge)
    }
}

impl<T: Styled> DesktopStyle for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};

    struct SidebarRows {
        selected: u8,
        clip_first: bool,
    }

    impl Render for SidebarRows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::dark();
            div()
                .flex()
                .flex_col()
                .size(px(150.))
                .overflow_hidden()
                .child(
                    div()
                        .id("first-row")
                        .absolute()
                        .top(px(if self.clip_first { -50. } else { 0. }))
                        .w_full()
                        .h(px(40.))
                        .sidebar_selection(&theme, self.selected == 1, false),
                )
                .child(
                    div()
                        .id("second-row")
                        .mt(px(40.))
                        .w_full()
                        .h(px(40.))
                        .sidebar_selection(&theme, self.selected == 2, false),
                )
        }
    }

    #[gpui::test]
    fn sidebar_selection_only_animates_changes_to_visible_rows(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| SidebarRows {
            selected: 1,
            clip_first: false,
        });
        let next_frame = |cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap()
        };

        assert_eq!(next_frame(cx), 0);
        window
            .update(cx, |rows, _, cx| {
                rows.selected = 2;
                cx.notify();
            })
            .unwrap();
        // Both the incoming and outgoing highlights schedule animation.
        assert_eq!(next_frame(cx), 2);
        cx.executor().advance_clock(SIDEBAR_SELECTION_FADE / 2);
        assert_eq!(next_frame(cx), 2);
        cx.executor().advance_clock(SIDEBAR_SELECTION_FADE / 2);
        assert_eq!(next_frame(cx), 2);
        assert_eq!(next_frame(cx), 0);

        window
            .update(cx, |rows, _, cx| {
                rows.clip_first = true;
                cx.notify();
            })
            .unwrap();
        window
            .update(cx, |rows, _, cx| {
                rows.selected = 1;
                cx.notify();
            })
            .unwrap();
        assert_eq!(next_frame(cx), 1);
        cx.executor().advance_clock(SIDEBAR_SELECTION_FADE);
        assert_eq!(next_frame(cx), 1);
        assert_eq!(next_frame(cx), 0);
        window
            .update(cx, |rows, _, cx| {
                rows.clip_first = false;
                cx.notify();
            })
            .unwrap();
        // The returning selected row starts at full opacity.
        assert_eq!(next_frame(cx), 0);

        cx.update(|cx| cx.set_reduce_motion(true));
        window
            .update(cx, |rows, _, cx| {
                rows.selected = 2;
                cx.notify();
            })
            .unwrap();
        assert_eq!(next_frame(cx), 0);
    }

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
