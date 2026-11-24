//! Shared pulse clock for the repeating loaders.
//!
//! A repeating `with_animation` element requests a redraw every display frame
//! for as long as it is mounted — one working row pinned the whole window at
//! 120 Hz on a ProMotion panel. Loaders instead read their phase from one
//! shared clock: it ticks at up to 60 fps and queues one redraw per view on
//! its next window frame. A rendered loader registers for another tick, so
//! the clock parks when no loader needs a redraw. Every loader shares one
//! epoch, keeping multi-instance loaders phase-locked.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, AnyElement, AnyWindowHandle, App, Div, ElementId,
    EntityId, Global, Hsla, IntoElement, RenderOnce, Styled, Svg, Transformation, Window, div,
    ease_out_quint, percentage,
};

/// Repeat-tick interval, rounded up so spinner ticks never exceed 60 fps.
const PULSE_TICK: Duration = Duration::from_nanos(16_666_667);

/// Non-spinning pulses retain their ~30 fps cadence on the faster clock.
const PULSE_STRIDE: u32 = 2;

/// The rotating `loader-circle` spinners' period.
const SPINNER_PERIOD: Duration = Duration::from_millis(900);

/// The `spin_slow` loaders' period: beside a session title or status row the
/// shared period reads as a chase, so one orbit takes twice as long.
const SPINNER_PERIOD_SLOW: Duration = Duration::from_millis(1_800);

struct PulseClock {
    epoch: Instant,
    // The fastest loader determines its view's cadence until the next redraw.
    leases: HashMap<(AnyWindowHandle, EntityId), u32>,
    ticks: u64,
    running: bool,
}

impl Global for PulseClock {}

impl Default for PulseClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            leases: HashMap::new(),
            ticks: 0,
            running: false,
        }
    }
}

/// Keep the current view re-rendering at ~30 fps while it renews its lease.
pub fn pulse_lease(window: &Window, cx: &mut App) {
    pulse_lease_with_stride(window, PULSE_STRIDE, cx);
}

/// [`pulse_lease`] at half rate (~15 fps), for animations whose view
/// is expensive to rebuild and whose motion survives the coarser step — a
/// notify re-renders the view's whole subtree, so cadence is priced per
/// tick, not per animation.
pub fn pulse_lease_slow(window: &Window, cx: &mut App) {
    pulse_lease_with_stride(window, PULSE_STRIDE * 2, cx);
}

fn pulse_lease_with_stride(window: &Window, stride: u32, cx: &mut App) {
    if cx.reduce_motion() {
        return;
    }
    let clock = cx.default_global::<PulseClock>();
    clock
        .leases
        .entry((window.window_handle(), window.current_view()))
        .and_modify(|current| *current = (*current).min(stride))
        .or_insert(stride);
    if clock.running {
        return;
    }
    clock.running = true;
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(PULSE_TICK).await;
            let parked = cx.update(|cx| {
                let clock = cx.default_global::<PulseClock>();
                clock.ticks += 1;
                let ticks = clock.ticks;
                let due = clock
                    .leases
                    .extract_if(|_, stride| ticks.is_multiple_of(u64::from(*stride)))
                    .map(|(target, _)| target)
                    .collect::<Vec<_>>();
                // Give queued frames one tick to renew before parking. This
                // keeps the timer's cadence independent of display timing.
                let parked = due.is_empty() && clock.leases.is_empty();
                clock.running = !parked;
                for (handle, view) in due {
                    // Keep the redraw pending in GPUI even if the platform
                    // delays the frame. The next render decides whether to
                    // renew the lease and which cadence it needs.
                    let _ = handle.update(cx, |_, window, _| {
                        window.on_next_frame(move |_, cx| cx.notify(view));
                    });
                }
                parked
            });
            if parked {
                break;
            }
        }
    })
    .detach();
}

/// Seconds since the shared clock's epoch, plus a lease keeping the view
/// re-rendering while its loader stays mounted. Under reduce-motion this is a
/// constant 0 — every animation's first frame, matching what a repeating
/// `with_animation` held — and nothing is scheduled.
fn pulse_elapsed_secs(stride: u32, window: &Window, cx: &mut App) -> f32 {
    if cx.reduce_motion() {
        return 0.0;
    }
    let clock = cx.default_global::<PulseClock>();
    let elapsed = clock.epoch.elapsed().as_secs_f32();
    pulse_lease_with_stride(window, stride, cx);
    elapsed
}

/// A loader element styled from the shared clock's phase. Resolving the phase
/// is deferred to render, where the owning view is known, so call sites need
/// neither a `Window` nor an `EntityId` in scope.
pub fn pulse(period: Duration, render: impl FnOnce(f32) -> AnyElement + 'static) -> Pulse {
    let period = period.as_secs_f32();
    pulse_elapsed(move |elapsed| render((elapsed / period).fract()))
}

/// A loader element styled from the shared clock's elapsed seconds — for
/// animations layering several periods that a single phase can't express.
pub fn pulse_elapsed(render: impl FnOnce(f32) -> AnyElement + 'static) -> Pulse {
    Pulse {
        stride: PULSE_STRIDE,
        render: Box::new(render),
    }
}

/// A rotating loader icon riding the shared clock at up to 60 fps.
pub fn spin(icon: Svg) -> AnyElement {
    spin_with(icon, SPINNER_PERIOD, 1)
}

/// A rotating loader at every second tick (~30 fps) on a slower period.
/// For loaders on expensive surfaces: the
/// sidebar rebuilds its whole subtree per notify, and a session row's working
/// spinner is not worth pricing that at full rate.
pub fn spin_slow(icon: Svg) -> AnyElement {
    spin_with(icon, SPINNER_PERIOD_SLOW, 2)
}

fn spin_with(icon: Svg, period: Duration, stride: u32) -> AnyElement {
    let mut pulse = pulse(period, move |phase| {
        icon.with_transformation(Transformation::rotate(percentage(phase)))
            .into_any_element()
    });
    pulse.stride = stride;
    pulse.into_any_element()
}

#[derive(IntoElement)]
pub struct Pulse {
    stride: u32,
    render: Box<dyn FnOnce(f32) -> AnyElement>,
}

impl Pulse {
    /// Tick every `stride`-th ~30 fps pulse instead of every one. A view's whole
    /// subtree rebuilds per notify — the pane ticks at the fastest of its
    /// lessees — so a loader mounted for a whole turn on an expensive
    /// surface should ride the coarser cadence.
    pub fn every(mut self, stride: u32) -> Self {
        self.stride = stride.max(1).saturating_mul(PULSE_STRIDE);
        self
    }
}

impl RenderOnce for Pulse {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let elapsed = pulse_elapsed_secs(self.stride, window, cx);
        (self.render)(elapsed)
    }
}

/// How long a side panel takes to slide open or shut. 200ms is long enough to
/// read as travel rather than a jump cut, short enough that the layout is
/// settled before the pointer arrives anywhere else.
pub const PANEL_SLIDE: Duration = Duration::from_millis(200);

/// A one-shot width slide, evaluated from `render` instead of wrapped around
/// an element.
///
/// `with_animation` cannot drive this. The width feeds the flex layout of the
/// panel's *siblings* — the transcript column takes whatever the panels leave
/// — and gpui keys an animation element by its element-id path, so a wrapper
/// that remounts would replay the slide from zero. Evaluating by hand keeps
/// the element tree's shape constant: a finished or dropped tween is exactly
/// the steady state.
#[derive(Clone, Copy, Debug)]
pub struct WidthTween {
    from: f32,
    started: Instant,
}

impl WidthTween {
    /// Start a slide from the width the panel currently occupies, so a toggle
    /// mid-slide reverses from where the edge actually is instead of jumping
    /// back to the far end.
    pub fn new(from: f32) -> Self {
        Self {
            from,
            started: Instant::now(),
        }
    }

    /// Eased width on the way to `target`, or `None` once the slide is over —
    /// the caller then drops the tween and reads `target` directly, which is
    /// also what retires a closed panel from the element tree.
    pub fn width_toward(&self, target: f32) -> Option<f32> {
        width_at(self.from, target, self.started.elapsed())
    }
}

fn width_at(from: f32, target: f32, elapsed: Duration) -> Option<f32> {
    let progress = elapsed.as_secs_f32() / PANEL_SLIDE.as_secs_f32();
    (progress < 1.0).then(|| from + (target - from) * ease_out_quint()(progress.max(0.0)))
}

/// How long a menu or popover takes to fade in — short enough to read as
/// instant.
pub const SURFACE_ENTER: Duration = Duration::from_millis(120);

/// The window-modal equivalent: the card is larger, so its fade runs a touch
/// longer.
pub const MODAL_ENTER: Duration = Duration::from_millis(140);

/// The scrim behind a modal fades on its own, quicker clock.
pub const SCRIM_ENTER: Duration = Duration::from_millis(120);

/// The shared entrance for a floating surface — menu, popover, or dialog:
/// a bare fade with no movement or resize. The drop shadow rides the same
/// opacity: the shadow shader already cuts the silhouette out of the card
/// interior, so a translucent card never lets it read through and no clip is
/// needed to keep it off the fade. Driven by `with_animation`; under
/// reduce-motion the oneshot delta is 1 and it renders settled.
pub fn surface_enter<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    fade_surface(id, element, SURFACE_ENTER)
}

/// The window-modal entrance: the same fade on a slightly longer clock.
pub fn modal_enter<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    fade_surface(id, element, MODAL_ENTER)
}

/// A bare one-shot fade, for the scrim under a modal.
///
/// Never wrap this around an element that contains another entrance
/// animation (`surface_enter`/`modal_enter`): `element_opacity` multiplies
/// through nested `with_animation` elements, so a card inside a fading
/// layer renders at delta² while its siblings render at delta — the scrim
/// bleeds through the card as a dark veil mid-fade. Animate siblings
/// instead.
pub fn fade_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, Animation::new(SCRIM_ENTER), |element, delta| {
        element.opacity(delta)
    })
}

/// The faded scrim under a modal, as a child of the modal's layer rather
/// than its animated ancestor — keeps the scrim's fade on `SCRIM_ENTER`
/// and the card's on `MODAL_ENTER` without multiplying their opacities.
pub fn scrim_enter(id: impl Into<ElementId>, color: Hsla) -> AnimationElement<Div> {
    fade_in(id, div().absolute().inset_0().bg(color))
}

fn fade_surface<E>(id: impl Into<ElementId>, element: E, duration: Duration) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    // The ease spends most of the span near opaque, so the deep-translucency
    // phase is only the first frames.
    element.with_animation(
        id,
        Animation::new(duration).with_easing(ease_out_quint()),
        |element, delta| element.opacity(delta),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Context, ParentElement, Render, TestAppContext};

    use super::*;

    struct PulseView {
        renders: Rc<Cell<usize>>,
        show_loader: bool,
    }

    impl Render for PulseView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let renders = self.renders.clone();
            div().children(self.show_loader.then(|| {
                pulse_elapsed(move |_| {
                    renders.set(renders.get() + 1);
                    div().into_any_element()
                })
            }))
        }
    }

    #[gpui::test]
    fn pulse_resumes_after_a_delayed_frame_and_stops_when_removed(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let window = cx.add_window(|_, _| PulseView {
            renders: renders.clone(),
            show_loader: true,
        });
        cx.run_until_parked();
        assert_eq!(renders.get(), 1);

        // Hold back platform frames much longer than the old lease timeout.
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert_eq!(renders.get(), 1);
        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            1
        );
        assert_eq!(renders.get(), 2);

        // The delivered frame re-arms the pulse without any input.
        cx.executor().advance_clock(PULSE_TICK * 3);
        cx.run_until_parked();
        window
            .update(cx, |view, window, cx| {
                assert_eq!(window.simulate_next_frame(cx), 1);
                view.show_loader = false;
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(PULSE_TICK * 4);
        cx.run_until_parked();
        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0
        );
        assert_eq!(renders.get(), 2);
    }

    #[test]
    fn a_slide_eases_out_and_then_retires() {
        let start = width_at(0.0, 260.0, Duration::ZERO).expect("a fresh slide is in flight");
        assert!(start.abs() < 0.01, "the slide opens from its start width");

        let half = width_at(0.0, 260.0, PANEL_SLIDE / 2).expect("halfway is in flight");
        assert!(
            half > 130.0,
            "ease-out covers most of the distance early, got {half}"
        );

        assert_eq!(
            width_at(0.0, 260.0, PANEL_SLIDE),
            None,
            "an elapsed slide reports no width so the caller settles on the target"
        );
    }

    #[test]
    fn a_slide_reversed_mid_flight_leaves_from_where_it_is() {
        let interrupted = width_at(0.0, 260.0, PANEL_SLIDE / 4).expect("in flight");
        let reversed = width_at(interrupted, 0.0, Duration::ZERO).expect("in flight");
        assert!(
            (reversed - interrupted).abs() < 0.01,
            "the reversed slide starts at the interrupted width"
        );
    }
}
