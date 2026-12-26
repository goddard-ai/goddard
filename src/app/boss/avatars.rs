//! Cache and render Boss and employee avatars.

use super::*;
use crate::ui::style::{DesktopStyle, TextRole};

pub(super) fn global_avatar_style_operation(avatar_style: AvatarStyle) -> BossOperation {
    BossOperation::SetAvatarStyle {
        session_id: None,
        avatar_style,
    }
}

/// The logical size a session-mention chip's avatar occupies in the
/// transcript — `ATOM_AVATAR_SCALE` of a body-text chip's height.
const MENTION_AVATAR_SIZE: f32 = 18.0;

/// Initial render plus two retries, shared by every surface requesting a key.
pub(super) const AVATAR_MAX_ATTEMPTS: u8 = 3;

/// The raster budget across every seed and bucket. Requests come only from
/// surfaces bounded by what is on screen — sidebar and roster rows, goal
/// rows, summon cards, composer atoms — so the working set stays well under
/// this even on a large roster.
pub(super) const AVATAR_CACHE_LIMIT: usize = 512;

/// Rasters are cached per display-size bucket because GPUI samples sprites
/// with a bilinear filter and no mipmaps: one shared 256px raster upscaled
/// into a 54px header loses its edges, and downscaled six-fold into a
/// mention chip aliases into hard pixel steps. Quantizing requested sizes
/// keeps the buckets per seed small while each raster lands near the
/// pixels it actually occupies.
pub(super) fn avatar_bucket(size: f32) -> u32 {
    (size.ceil().max(1.0) as u32).div_ceil(8) * 8
}

/// The scale passed to `SvgRenderer::render_single_frame` for a bucket.
/// GPUI multiplies it by its smooth-SVG factor of 2, so the raster comes
/// out at `2 * bucket` device pixels — a 1:1 sample on Retina displays and
/// a clean 2:1 minification elsewhere.
pub(super) fn avatar_scale(bucket: u32) -> f32 {
    bucket as f32 / AVATAR_SOURCE_SIZE
}

/// The Gaze style's `look` track — the schema's 6.4s drift between seated
/// glances, evaluated by hand since the app rasterizes a single frame.
const GAZE_LOOK_PERIOD: f32 = 6.4;

/// The style's `blink` track — one close per 4.4s cycle.
const GAZE_BLINK_PERIOD: f32 = 4.4;

/// `blink` squashes the eyes between 94% and 97% of its cycle. Swapping the
/// raster across that whole window keeps at least one closed frame on the
/// 15fps pulse while reading as the same ~130ms flick.
const GAZE_BLINK_CLOSED: (f32, f32) = (0.94, 0.97);

/// The `look` track's translateX keyframes — schema percentages as phase,
/// values in spacing units (hundredths of the canvas).
const GAZE_LOOK_X: &[(f32, f32)] = &[
    (0.00, 0.0),
    (0.16, 0.0),
    (0.24, -3.6),
    (0.38, -3.6),
    (0.46, 3.4),
    (0.60, 3.4),
    (0.68, 0.7),
    (0.82, 0.7),
    (0.90, 0.0),
    (1.00, 0.0),
];

/// The `look` track's translateY keyframes.
const GAZE_LOOK_Y: &[(f32, f32)] = &[
    (0.00, 0.0),
    (0.16, 0.0),
    (0.24, 0.9),
    (0.38, 0.9),
    (0.46, -0.7),
    (0.60, -0.7),
    (0.68, 1.7),
    (0.82, 1.7),
    (0.90, 0.0),
    (1.00, 0.0),
];

/// Whether a surface leases the pulse clock for this avatar: Gaze faces
/// only, and never under reduce-motion, which keeps the exact static
/// element.
pub(super) fn gaze_animates(style: AvatarStyle, reduce_motion: bool) -> bool {
    style == AvatarStyle::Gaze && !reduce_motion
}

/// Piecewise smoothstep interpolation over `(phase, value)` keyframes —
/// the schema's `easeInOut` timing without its CSS runtime.
fn gaze_track(phase: f32, keys: &[(f32, f32)]) -> f32 {
    let phase = phase.fract();
    let mut previous = keys[0];
    for &key in &keys[1..] {
        if phase < key.0 {
            let t = ((phase - previous.0) / (key.0 - previous.0)).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            return previous.1 + (key.1 - previous.1) * t;
        }
        previous = key;
    }
    keys.last().map_or(0.0, |key| key.1)
}

/// The `look` offset in rendered pixels at `phase` of the drift cycle.
/// Values are spacing units — hundredths of the avatar canvas — with the
/// eye group's ~1× scale and ±11° tilt inside the body approximated away:
/// the drift tops out under a pixel, where that error is invisible.
pub(super) fn gaze_look_offset(phase: f32, size: f32) -> (f32, f32) {
    let unit = size / 100.0;
    (
        gaze_track(phase, GAZE_LOOK_X) * unit,
        gaze_track(phase, GAZE_LOOK_Y) * unit,
    )
}

/// The `blink` swap window — raster-level truth for a ~130ms close.
pub(super) fn gaze_blink_closed(phase: f32) -> bool {
    let phase = phase.fract();
    (GAZE_BLINK_CLOSED.0..=GAZE_BLINK_CLOSED.1).contains(&phase)
}

/// Per-seed `(look, blink)` phase offsets in `[0, 1)` so neighboring Gaze
/// faces neither glance nor blink in sync.
pub(super) fn gaze_eye_shift(seed: &str) -> (f32, f32) {
    (
        (sidebar::mix_str(0, seed) % 1024) as f32 / 1024.0,
        (sidebar::mix_str(1, seed) % 1024) as f32 / 1024.0,
    )
}

/// The eye-group rasters a Gaze avatar splits into — the body without eyes,
/// the eye pair at its seated spot, and the pair mid-blink — each a
/// full-canvas raster that overlays at the avatar's rendered size.
pub(in crate::app) struct GazeFaces {
    pub(super) body: Arc<gpui::RenderImage>,
    pub(super) eyes: Arc<gpui::RenderImage>,
    pub(super) eyes_closed: Arc<gpui::RenderImage>,
}

/// The rasters one (seed, style, bucket) render job caches — the still every
/// surface paints, plus the split layers only the animated Gaze path reads.
pub(super) struct AvatarFaces {
    pub(super) still: Arc<gpui::RenderImage>,
    pub(super) gaze: Option<Arc<GazeFaces>>,
}

/// One frame of the animated Gaze face — the body raster with the eye-group
/// raster over it, drifted by the `look` phase and swapped to its mid-blink
/// frame inside the `blink` window. Resting phases paint the same pixels
/// the still does.
pub(super) fn gaze_eye_frame(
    faces: &GazeFaces,
    size: f32,
    elapsed: f32,
    shift: (f32, f32),
) -> AnyElement {
    let (dx, dy) = gaze_look_offset(elapsed / GAZE_LOOK_PERIOD + shift.0, size);
    let eyes = if gaze_blink_closed(elapsed / GAZE_BLINK_PERIOD + shift.1) {
        &faces.eyes_closed
    } else {
        &faces.eyes
    };
    div()
        .size(px(size))
        .overflow_hidden()
        .child(
            gpui::img(faces.body.clone())
                .size(px(size))
                .rounded(px(6.0)),
        )
        .child(
            div()
                .absolute()
                .left(px(dx))
                .top(px(dy))
                .size(px(size))
                .child(gpui::img(eyes.clone()).size(px(size)).rounded(px(6.0))),
        )
        .into_any_element()
}

impl BossUi {
    pub(super) fn retry_avatar(&self, seed: (String, AvatarStyle), bucket: u32, attempt: u8) {
        if attempt < AVATAR_MAX_ATTEMPTS {
            self.avatar_queue
                .borrow_mut()
                .push_back((seed.0, seed.1, bucket, attempt + 1));
        }
    }

    pub(super) fn cache_avatar(
        &mut self,
        seed: (String, AvatarStyle),
        bucket: u32,
        faces: AvatarFaces,
    ) -> Option<AvatarFaces> {
        let cached: usize = self.avatars.values().map(|buckets| buckets.len()).sum();
        let evicted = if cached >= AVATAR_CACHE_LIMIT {
            let key = self.avatars.iter().find_map(|(seed, buckets)| {
                buckets.keys().next().map(|bucket| (seed.clone(), *bucket))
            });
            key.and_then(|(old_seed, old_bucket)| {
                let buckets = self.avatars.get_mut(&old_seed)?;
                let image = buckets.remove(&old_bucket);
                if buckets.is_empty() {
                    self.avatars.remove(&old_seed);
                }
                // Release the evicted key's dedup mark so the next request
                // requeues it. Only on-screen surfaces enqueue renders, so
                // the churn the mark used to prevent — mention preparation
                // requeueing the whole roster — cannot recur.
                self.avatar_requested
                    .borrow_mut()
                    .remove(&(old_seed, old_bucket));
                image
            })
        } else {
            None
        };
        self.avatars.entry(seed).or_default().insert(bucket, faces);
        evicted
    }
}

impl Waku {
    /// The employees a boss chat's transcript can name, paired with the
    /// avatar images their chips paint — fed to the markdown renderer's
    /// `with_session_mentions`.
    pub(in crate::app) fn boss_session_mentions(
        &self,
        key: DaemonKey,
    ) -> (
        Rc<Vec<md::render::SessionMention>>,
        Rc<HashMap<Uuid, Arc<gpui::RenderImage>>>,
    ) {
        let mut mentions = Vec::new();
        let mut avatars = HashMap::new();
        for id in self.boss_ui.recent.get(&key).into_iter().flatten() {
            let Some(identity) = self.boss_ui.identities.get(id) else {
                continue;
            };
            if let Some(image) = self.boss_avatar_cached(identity, MENTION_AVATAR_SIZE) {
                avatars.insert(*id, image);
            }
            mentions.push(md::render::SessionMention {
                name: SharedString::from(identity.name.clone()),
                session: *id,
            });
        }
        (Rc::new(mentions), Rc::new(avatars))
    }

    /// Every managed identity's mention avatar across bosses — the
    /// avatar half of [`Self::boss_session_mentions`] without the prose
    /// name matching. A `@`-typed session chip in any transcript paints
    /// the face the mention row and sidebar row wear; only boss surfaces
    /// additionally resolve bare names in prose.
    pub(in crate::app) fn all_mention_avatars(&self) -> Rc<HashMap<Uuid, Arc<gpui::RenderImage>>> {
        // Planning sessions stay out of the map on purpose — their chips
        // keep the compass glyph rather than the boss's face.
        let chats = self
            .boss_ui
            .states
            .values()
            .filter_map(|state| state.session_id.map(|id| (id, &state.identity)));
        let employees = self
            .boss_ui
            .identities
            .iter()
            .map(|(id, identity)| (*id, identity));
        Rc::new(
            chats
                .chain(employees)
                .filter_map(|(id, identity)| {
                    self.boss_avatar_cached(identity, MENTION_AVATAR_SIZE)
                        .map(|image| (id, image))
                })
                .collect(),
        )
    }

    /// The avatar map a composer's session atoms paint from. Unlike the
    /// mention pools this sweeps only the sessions the atoms name — a
    /// handful per field — so a miss may queue a render the way a visible
    /// surface's does.
    pub(in crate::app) fn session_atom_avatars(
        &self,
        atoms: &[composer::ComposerInlineAtom],
    ) -> Rc<HashMap<Uuid, Arc<gpui::RenderImage>>> {
        Rc::new(
            atoms
                .iter()
                .filter_map(composer::ComposerInlineAtom::session_id)
                .filter_map(|id| {
                    let identity = self.boss_session_identity(id)?;
                    self.boss_avatar_image(&identity, MENTION_AVATAR_SIZE)
                        .map(|image| (id, image))
                })
                .collect(),
        )
    }

    /// The session-chip glyph overrides every transcript shares —
    /// planning sessions paint the compass wherever a chip names them,
    /// matching the sidebar row and the `@` row that staged the mention.
    pub(in crate::app) fn mention_glyphs(&self) -> Rc<HashMap<Uuid, &'static str>> {
        Rc::new(
            self.state
                .sessions
                .iter()
                .filter(|session| session.is_planning())
                .map(|session| (session.id, crate::input::ATOM_PLANNING_ICON))
                .collect(),
        )
    }
    /// Re-roll the managed session's avatar seed — the top bar's
    /// double-click on the face. The boss passes `None`; an employee its
    /// own session id.
    pub(in crate::app) fn regenerate_managed_avatar(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some((key, ..)) = self.managed_session_meta(session_id) else {
            return;
        };
        let is_counsel = self
            .boss_ui
            .states
            .get(&key)
            .is_some_and(|state| state.counsel.session_id == Some(session_id));
        let operation = if is_counsel {
            BossOperation::Counsel {
                action: waku_protocol::counsel::CounselOperation::RegenerateAvatar,
            }
        } else {
            BossOperation::RegenerateAvatar {
                session_id: (!self.managed_session_is_boss(key, session_id)).then_some(session_id),
            }
        };
        self.boss_request(key, operation, BossReply::List, cx);
    }

    /// The generator style is a global Boss setting shared by the boss and
    /// every employee.
    pub(in crate::app) fn set_boss_avatar_style(
        &mut self,
        key: DaemonKey,
        avatar_style: AvatarStyle,
        cx: &mut Context<Self>,
    ) {
        if avatar_style == AvatarStyle::Mascots {
            boss_moods::mascots::prefetch();
        }
        self.boss_request(
            key,
            global_avatar_style_operation(avatar_style),
            BossReply::List,
            cx,
        );
    }

    /// The identity block a managed session's top bar shows in place of the
    /// plain title: avatar, name, and job title. Double-clicking the name
    /// swaps in the shared inline rename field; double-clicking the avatar
    /// deals a new face. Both carry focus stops so the actions are also
    /// keyboard-operable.
    pub(in crate::app) fn render_managed_session_identity(
        &self,
        session_id: Uuid,
        identity: &BossIdentity,
        job_title: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let boss_chat = self.selected_session().is_some_and(|session| {
            session.id == session_id && self.boss_chat_key_for(session).is_some()
        });
        let avatar_focus = self.transcript_control_focus("managed-avatar-regenerate", cx);
        let avatar = div()
            .id(SharedString::from(format!("managed-avatar-{session_id}")))
            .track_focus(&avatar_focus)
            .tab_index(0)
            .flex_none()
            .rounded(px(8.0))
            .cursor_default()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(tr!("boss.new_face")))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.regenerate_managed_avatar(session_id, cx);
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.regenerate_managed_avatar(session_id, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.boss_avatar(identity, 24.0, cx));
        let name: AnyElement = if self.session_rename == Some(session_id) {
            div()
                .id(SharedString::from(format!(
                    "session-rename-field-{session_id}"
                )))
                .key_context(sidebar::SESSION_RENAME_PARENT_CONTEXT)
                .on_action(
                    cx.listener(|this, _: &sidebar::CancelSessionRename, window, cx| {
                        this.cancel_session_rename(window, cx);
                    }),
                )
                .h(px(22.0))
                .w(px(200.0))
                .px(px(4.0))
                .rounded(px(4.0))
                .border(hairline())
                .border_color(theme.accent)
                .bg(theme.inset)
                .flex()
                .items_center()
                .text_size(sp(13.0))
                .text_color(theme.text)
                .child(self.session_rename_input.clone())
                .into_any_element()
        } else {
            let focus = self.transcript_control_focus("managed-name-rename", cx);
            div()
                .id(SharedString::from(format!("managed-name-{session_id}")))
                .track_focus(&focus)
                .tab_index(0)
                .min_w_0()
                .truncate()
                .rounded(px(4.0))
                .ui_text(TextRole::Header)
                .text_color(theme.text)
                .cursor_default()
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .tooltip(Tooltip::text(tr!("common.rename")))
                .on_click(
                    cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            this.begin_session_rename(session_id, window, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" {
                        this.begin_session_rename(session_id, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(SharedString::from(identity.name.clone()))
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap(px(if boss_chat { 9. } else { 7. }))
            .when(boss_chat, |row| row.relative().top(px(-2.)).ml(px(4.)))
            .min_w_0()
            .child(avatar)
            .child(name)
            .when(!boss_chat, |row| {
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(sp(12.5))
                        .text_color(theme.text_tertiary)
                        .child(SharedString::from(job_title.to_owned())),
                )
            })
            .children(self.employee_assignment_popover(session_id, &theme, cx))
            .children(
                self.boss_employee_record(session_id)
                    .and_then(|(key, employee)| {
                        self.employee_plan_recovery_controls(key, employee, "header", &theme, cx)
                    }),
            )
            .into_any_element()
    }
    /// The raster cached for `(seed, style, size bucket)` — a lookup with no side
    /// effects. Callers that sweep every managed identity (mention pools,
    /// transcript chips) read through here: queueing on their path would
    /// enqueue renders the cache cannot hold and evict the faces on-screen
    /// surfaces asked for.
    pub(in crate::app) fn boss_avatar_cached(
        &self,
        identity: &BossIdentity,
        size: f32,
    ) -> Option<Arc<gpui::RenderImage>> {
        self.boss_ui
            .avatars
            .get(&(identity.avatar_seed.clone(), identity.avatar_style))
            .and_then(|buckets| buckets.get(&avatar_bucket(size)))
            .map(|faces| faces.still.clone())
    }

    /// The Gaze layer rasters cached for `(seed, size bucket)` — `None` for
    /// other styles, for a missing still, and while the render is in flight.
    fn gaze_faces(&self, identity: &BossIdentity, size: f32) -> Option<Arc<GazeFaces>> {
        self.boss_ui
            .avatars
            .get(&(identity.avatar_seed.clone(), identity.avatar_style))
            .and_then(|buckets| buckets.get(&avatar_bucket(size)))
            .and_then(|faces| faces.gaze.clone())
    }

    /// The raster cached for `(seed, style, size bucket)`, queueing a render when
    /// it is missing. Returns `None` while the raster is in flight so
    /// callers can draw their placeholder. Failures retry up to twice and
    /// exhausted renders keep the placeholder; evicted rasters requeue on
    /// the next miss. Only surfaces bounded by what is on screen call this —
    /// all-identity sweeps go through [`Self::boss_avatar_cached`].
    pub(in crate::app) fn boss_avatar_image(
        &self,
        identity: &BossIdentity,
        size: f32,
    ) -> Option<Arc<gpui::RenderImage>> {
        if let Some(image) = self.boss_avatar_cached(identity, size) {
            return Some(image);
        }
        // Warm the pack while the queued render job waits on it — Once +
        // thread spawn only, no I/O on this path.
        if identity.avatar_style == AvatarStyle::Mascots {
            boss_moods::mascots::prefetch();
        }
        let bucket = avatar_bucket(size);
        if self.boss_ui.avatar_requested.borrow_mut().insert((
            (identity.avatar_seed.clone(), identity.avatar_style),
            bucket,
        )) {
            self.boss_ui.avatar_queue.borrow_mut().push_back((
                identity.avatar_seed.clone(),
                identity.avatar_style,
                bucket,
                1,
            ));
            signal_event_pump(&self.event_wake_tx);
        }
        None
    }

    pub(in crate::app) fn boss_avatar(
        &self,
        identity: &BossIdentity,
        size: f32,
        cx: &App,
    ) -> AnyElement {
        let circular = boss_moods::circular_frame(identity.avatar_style);
        if let Some(image) = self.boss_avatar_image(identity, size) {
            let image = gpui::img(image).size(px(size));
            return if circular {
                image.rounded_full().into_any_element()
            } else {
                image.rounded(px(6.0)).into_any_element()
            };
        }
        let placeholder = div().size(px(size));
        let placeholder = if circular {
            placeholder.rounded_full()
        } else {
            placeholder.rounded(px(6.0))
        };
        placeholder
            .bg(Theme::current(cx).overlay)
            .flex()
            .items_center()
            .justify_center()
            .child(identity.name.chars().next().unwrap_or('B').to_string())
            .into_any_element()
    }

    /// `boss_avatar` for surfaces that can afford a recurring pulse lease —
    /// sidebar rows and employee cards, whose host view already rebuilds for
    /// `spin_slow` loaders. A Gaze face keeps its body still while its eyes
    /// drift through the style's `look` track and blink on its `blink` clock;
    /// every other style, and every style under reduce-motion, returns the
    /// static element untouched.
    pub(in crate::app) fn boss_avatar_animated(
        &self,
        identity: &BossIdentity,
        size: f32,
        cx: &App,
    ) -> AnyElement {
        if !gaze_animates(identity.avatar_style, cx.reduce_motion()) {
            return self.boss_avatar(identity, size, cx);
        }
        let Some(faces) = self.gaze_faces(identity, size) else {
            // Layers render in the same job as the still, so a miss means the
            // render is in flight — the still or placeholder covers the wait.
            return self.boss_avatar(identity, size, cx);
        };
        let shift = gaze_eye_shift(&identity.avatar_seed);
        // The eye group rides the shared clock as an overlaid raster — `img`
        // takes no `Transformation`, so the drift moves an absolute wrapper
        // and the blink swaps which eyes raster is mounted.
        motion::pulse_elapsed(move |elapsed| gaze_eye_frame(&faces, size, elapsed, shift))
            .every(2)
            .into_any_element()
    }

    /// `boss_avatar_animated`'s choice resolved to prepared rasters — the
    /// animated Gaze layers when the style animates and they are already
    /// rendered, else the still or its placeholder. Callers fill the
    /// shared row's avatar field while they still hold the view.
    pub(in crate::app) fn prepare_boss_employee_avatar(
        &self,
        identity: &BossIdentity,
        size: f32,
        cx: &App,
    ) -> BossEmployeeAvatar {
        if gaze_animates(identity.avatar_style, cx.reduce_motion())
            && let Some(faces) = self.gaze_faces(identity, size)
        {
            return BossEmployeeAvatar::Gaze {
                faces,
                shift: gaze_eye_shift(&identity.avatar_seed),
            };
        }
        BossEmployeeAvatar::Still {
            image: self.boss_avatar_image(identity, size),
            circular: boss_moods::circular_frame(identity.avatar_style),
            initial: SharedString::from(identity.name.chars().next().unwrap_or('B').to_string()),
        }
    }

    pub(super) fn pump_boss_avatars(&mut self, cx: &mut Context<Self>) {
        while self.boss_ui.avatar_active < 4 {
            let Some((seed, style, bucket, attempt)) =
                self.boss_ui.avatar_queue.borrow_mut().pop_front()
            else {
                break;
            };
            self.boss_ui.avatar_active += 1;
            let renderer = cx.svg_renderer();
            let avatar_seed = seed.clone();
            cx.spawn(async move |this, cx| {
                let image = cx.background_executor().spawn(async move {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        // Mascots are raster files from the cloned pack, not
                        // generated SVG — decode straight to a RenderImage.
                        if style == AvatarStyle::Mascots {
                            let still =
                                boss_moods::mascots::avatar_image(&avatar_seed, bucket)?;
                            return Ok::<_, anyhow::Error>(AvatarFaces {
                                still,
                                gaze: None,
                            });
                        }
                        let scale = avatar_scale(bucket);
                        let svg = boss_moods::avatar_svg_for_style(&avatar_seed, style, bucket);
                        let still = renderer
                            .render_single_frame(&svg, scale)
                            .map_err(anyhow::Error::from)?;
                        // Gaze faces split off their eye group so the
                        // animated path can drift and blink it while the body
                        // stays put — three extra rasters on the same
                        // background render job.
                        let gaze = (style == AvatarStyle::Gaze)
                            .then(|| {
                                let layers = boss_moods::gaze_layers(&avatar_seed);
                                Ok::<_, anyhow::Error>(Arc::new(GazeFaces {
                                    body: renderer
                                        .render_single_frame(&layers.body, scale)
                                        .map_err(anyhow::Error::from)?,
                                    eyes: renderer
                                        .render_single_frame(&layers.eyes, scale)
                                        .map_err(anyhow::Error::from)?,
                                    eyes_closed: renderer
                                        .render_single_frame(&layers.eyes_closed, scale)
                                        .map_err(anyhow::Error::from)?,
                                }))
                            })
                            .transpose()?;
                        Ok::<_, anyhow::Error>(AvatarFaces { still, gaze })
                    }))
                    .unwrap_or_else(|panic| {
                        let message = panic
                            .downcast_ref::<String>()
                            .map(String::as_str)
                            .or_else(|| panic.downcast_ref::<&str>().copied())
                            .unwrap_or("non-string panic payload");
                        Err(anyhow::anyhow!("avatar renderer panicked: {message}"))
                    });
                    // Log off the UI thread, once per requested seed/size key;
                    // retries preserve the dedup mark and cannot flood the log.
                    if attempt == 1 {
                        if let Err(error) = &result {
                            eprintln!(
                                "Goddard: avatar render failed for seed {avatar_seed:?}, bucket {bucket} (up to {AVATAR_MAX_ATTEMPTS} attempts): {error:#}"
                            );
                        }
                    }
                    result
                }).await;
                let _ = this.update(cx, |this, cx| {
                    this.boss_ui.avatar_active -= 1;
                    match image {
                        Ok(faces) => {
                            if let Some(evicted) = this.boss_ui.cache_avatar((seed, style), bucket, faces) {
                                cx.drop_image(evicted.still, None);
                                if let Some(gaze) = evicted.gaze {
                                    cx.drop_image(gaze.body.clone(), None);
                                    cx.drop_image(gaze.eyes.clone(), None);
                                    cx.drop_image(gaze.eyes_closed.clone(), None);
                                }
                            }
                        }
                        Err(_) => this.boss_ui.retry_avatar((seed, style), bucket, attempt),
                    }
                    signal_event_pump(&this.event_wake_tx); cx.notify();
                });
            }).detach();
        }
    }
}
