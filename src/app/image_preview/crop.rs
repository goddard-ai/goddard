use super::*;
use crate::persistence::ComposerDraftKey;
use composer::ComposerCard;
use gpui::{Bounds, MouseDownEvent, MouseMoveEvent, fill, point, size};
use std::{cell::Cell, io::Cursor, rc::Rc};

#[derive(Clone, Debug)]
pub(in crate::app) struct Crop {
    original: Arc<gpui::Image>,
    full: Rect,
    selection: Rect,
}

// Exclusive right and bottom edges, in original image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn width(self) -> i32 {
        self.right - self.left
    }
    fn height(self) -> i32 {
        self.bottom - self.top
    }
    fn dimensions(self) -> String {
        format!("{} × {}", self.width(), self.height())
    }

    fn adjust(
        self,
        full: Self,
        (x, y): (i32, i32),
        (mut dx, mut dy): (i32, i32),
        lock: bool,
    ) -> Self {
        if (x, y) == (0, 0) {
            dx = dx.clamp(-self.left, full.right - self.right);
            dy = dy.clamp(-self.top, full.bottom - self.bottom);
            return Self {
                left: self.left + dx,
                right: self.right + dx,
                top: self.top + dy,
                bottom: self.bottom + dy,
            };
        }
        let mut w = self.width().saturating_add(dx.saturating_mul(x));
        let mut h = self.height().saturating_add(dy.saturating_mul(y));
        let max_w = if x < 0 {
            self.right
        } else {
            full.right - self.left
        };
        let max_h = if y < 0 {
            self.bottom
        } else {
            full.bottom - self.top
        };
        if lock {
            let ratio = self.width() as f64 / self.height() as f64;
            if x == 0 || (y != 0 && dy.unsigned_abs() as f64 * ratio > dx.unsigned_abs() as f64) {
                w = (h as f64 * ratio).round() as i32;
            }
            w = w.min((max_h as f64 * ratio).round() as i32).clamp(1, max_w);
            h = (w as f64 / ratio).round() as i32;
        }
        w = w.clamp(1, max_w);
        h = h.clamp(1, max_h);
        let left = if x < 0 { self.right - w } else { self.left };
        let top = if y < 0 { self.bottom - h } else { self.top };
        Self {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }
}

impl Crop {
    fn encode(&self) -> image::ImageResult<Vec<u8>> {
        let r = self.selection;
        let decoded = image::load_from_memory(&self.original.bytes)?;
        let cropped = decoded.crop_imm(
            r.left as u32,
            r.top as u32,
            r.width() as u32,
            r.height() as u32,
        );
        let mut png = Cursor::new(Vec::new());
        cropped.write_to(&mut png, image::ImageFormat::Png)?;
        Ok(png.into_inner())
    }
}

#[derive(Clone, Copy)]
struct Frame {
    x: f32,
    y: f32,
    scale: f32,
}

struct Drag {
    start: gpui::Point<Pixels>,
    edges: (i32, i32),
    rect: Rect,
    scale: f32,
}

pub(super) struct Editor {
    surface: ComposerCard,
    owner: ComposerDraftKey,
    index: usize,
    saved: Crop,
    rect: Rect,
    frame: Rc<Cell<Option<Frame>>>,
    drag: Option<Drag>,
    pub(super) active: bool,
    saving: bool,
    failed: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Crop,
    Reset,
    Cancel,
    Apply,
}

pub(super) fn button(action: Action, cx: &mut Context<Waku>) -> Stateful<Div> {
    let theme = Theme::current(cx);
    let (id, label) = match action {
        Action::Crop => ("image-crop-start", tr!("attachments.crop")),
        Action::Reset => ("image-crop-reset", tr!("common.reset")),
        Action::Cancel => ("image-crop-cancel", tr!("common.cancel")),
        Action::Apply => ("image-crop-apply", tr!("attachments.apply_crop")),
    };
    div()
        .id(id)
        .debug_selector(|| id.to_string())
        .tab_index(0)
        .rounded(px(8.))
        .px(px(14.))
        .py(px(6.))
        .bg(gpui::hsla(0., 0., 0.15, 0.95))
        .text_color(gpui::white())
        .text_size(sp(13.))
        .hover(|s| s.bg(gpui::hsla(0., 0., 0.3, 1.)))
        .focus_visible(|s| s.bg(theme.focus_highlight()))
        .child(label)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| this.crop_action(action, window, cx)))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.crop_action(action, window, cx);
                cx.stop_propagation();
            }
        }))
}

impl Waku {
    pub(in crate::app) fn open_attachment_preview(
        &mut self,
        surface: ComposerCard,
        index: usize,
        image: Arc<gpui::Image>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(attachment) = self
            .composer_attachments_mut(&surface)
            .and_then(|a| a.get(index))
            .filter(|a| a.path == path)
        else {
            return;
        };
        let saved = attachment.crop.clone();
        let name = attachment.name.clone();
        self.open_image_preview(image.clone(), name, path, window, cx);
        let Some(owner) = self.attachment_draft_key(&surface) else {
            return;
        };
        let generation = self.image_preview_generation;
        cx.spawn(async move |this, cx| {
            let crop = cx
                .background_executor()
                .spawn(async move {
                    if saved.is_some() {
                        return saved;
                    }
                    if image.format == gpui::ImageFormat::SVG
                        || image.format == gpui::ImageFormat::GIF
                    {
                        return None;
                    }
                    let (w, h) = image::ImageReader::new(Cursor::new(&image.bytes))
                        .with_guessed_format()
                        .ok()?
                        .into_dimensions()
                        .ok()?;
                    if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
                        return None;
                    }
                    let full = Rect {
                        left: 0,
                        top: 0,
                        right: w as i32,
                        bottom: h as i32,
                    };
                    Some(Crop {
                        original: image,
                        selection: full,
                        full,
                    })
                })
                .await;
            let Some(saved) = crop else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = this
                    .image_preview
                    .as_mut()
                    .filter(|p| p.generation == generation)
                {
                    p.editor = Some(Editor {
                        surface,
                        owner,
                        index,
                        rect: saved.selection,
                        saved,
                        frame: Default::default(),
                        drag: None,
                        active: false,
                        saving: false,
                        failed: false,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn editor(&mut self) -> Option<&mut Editor> {
        self.image_preview.as_mut()?.editor.as_mut()
    }

    fn crop_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.image_preview.as_mut() else {
            return;
        };
        let Some(e) = p.editor.as_mut() else { return };
        if e.saving {
            return;
        }
        window.focus(&p.focus, cx);
        e.drag = None;
        e.failed = false;
        cx.notify();
        match action {
            Action::Crop => {
                e.active = true;
                e.rect = e.saved.selection;
            }
            Action::Cancel => e.active = false,
            Action::Reset => e.rect = e.saved.full,
            Action::Apply => {
                if e.rect == e.saved.selection {
                    self.close_image_preview(window, cx);
                    return;
                }
                e.saving = true;
                let (surface, owner, index) = (e.surface.clone(), e.owner, e.index);
                let mut crop = e.saved.clone();
                crop.selection = e.rect;
                let generation = p.generation;
                let path = p.path.clone();
                let daemon = self.daemon_for_draft_key(owner);
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let png = crop.encode().ok()?;
                            let response = daemon?
                                .client()
                                .request(
                                    Uuid::nil(),
                                    Uuid::nil(),
                                    waku_client::Command::StoreBlob {
                                        mime_type: "image/png".into(),
                                        bytes: png.clone(),
                                    },
                                )
                                .ok()?;
                            let waku_client::ResponsePayload::BlobStored { reference, path } =
                                response
                            else {
                                return None;
                            };
                            Some((
                                path,
                                reference,
                                Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::PNG, png)),
                                crop,
                            ))
                        })
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.image_preview_generation != generation {
                            return;
                        }
                        if this.attachment_draft_key(&surface) != Some(owner) {
                            this.close_image_preview(window, cx);
                            return;
                        }
                        let Some((new_path, reference, image, crop)) = result else {
                            if let Some(e) = this.editor() {
                                e.saving = false;
                                e.failed = true;
                            }
                            cx.notify();
                            return;
                        };
                        if let Some(a) = this
                            .composer_attachments_mut(&surface)
                            .and_then(|v| v.get_mut(index))
                            .filter(|a| a.path == path)
                        {
                            a.mention = new_path.display().to_string();
                            a.path = new_path;
                            a.name = Path::new(a.name.as_ref())
                                .with_extension("png")
                                .to_string_lossy()
                                .into_owned()
                                .into();
                            a.blob_reference = Some(reference);
                            a.client_preview_image = Some(image);
                            a.crop = Some(crop);
                            this.composer_attachments_edited(&surface, cx);
                        }
                        this.close_image_preview(window, cx);
                    });
                })
                .detach();
            }
        }
    }
    pub(super) fn render_crop(
        &self,
        p: &ImagePreviewState,
        e: &Editor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frame = e.frame.clone();
        let full = e.saved.full;
        let rect = e.rect;
        let overlay = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let scale = (w / full.width() as f32).min(h / full.height() as f32);
                if scale <= 0. {
                    frame.set(None);
                    return;
                }
                let x = f32::from(bounds.origin.x) + (w - scale * full.width() as f32) / 2.;
                let y = f32::from(bounds.origin.y) + (h - scale * full.height() as f32) / 2.;
                let f = Frame { x, y, scale };
                frame.set(Some(f));
                let [l, t, r, b] = f.edges(rect);
                let mut paint = |x: f32, y: f32, w: f32, h: f32, color: gpui::Hsla| {
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                        color,
                    ));
                };
                let shade = gpui::hsla(0., 0., 0., 0.6);
                let white = gpui::hsla(0., 0., 1., 1.);
                let [_, _, right, bottom] = f.edges(full);
                paint(x, y, right - x, t - y, shade);
                paint(x, b, right - x, bottom - b, shade);
                paint(x, t, l - x, b - t, shade);
                paint(r, t, right - r, b - t, shade);
                for x in [l, r] {
                    paint(x - 1., t, 2., b - t, white);
                }
                for y in [t, b] {
                    paint(l, y - 1., r - l, 2., white);
                }
                for x in [l, (l + r) / 2., r] {
                    for y in [t, (t + b) / 2., b] {
                        if x == l || x == r || y == t || y == b {
                            paint(x - 5., y - 5., 10., 10., shade);
                            paint(x - 4., y - 4., 8., 8., white);
                        }
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        let layer = div()
            .id("image-crop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&p.focus)
            .key_context(IMAGE_PREVIEW_CONTEXT)
            .tab_group()
            .tab_stop(false)
            .bg(gpui::hsla(0., 0., 0., 0.92))
            .text_color(gpui::white())
            .text_size(sp(13.))
            .flex()
            .flex_col()
            .items_center()
            .p(px(32.))
            .gap(px(18.))
            .on_action(cx.listener(|this, _: &DismissImagePreview, window, cx| {
                this.crop_action(Action::Cancel, window, cx)
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(e) = this.editor() else { return };
                if e.saving {
                    return;
                }
                let delta = match event.keystroke.key.as_str() {
                    "enter" => {
                        this.crop_action(Action::Apply, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "left" => (-1, 0),
                    "right" => (1, 0),
                    "up" => (0, -1),
                    "down" => (0, 1),
                    _ => return,
                };
                let edges = if event.keystroke.modifiers.shift {
                    (1, 1)
                } else {
                    (0, 0)
                };
                e.rect = e.rect.adjust(e.saved.full, edges, delta, false);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(e) = this.editor() else { return };
                let Some(d) = &e.drag else { return };
                if !event.dragging() {
                    e.drag = None;
                    return;
                }
                let delta = event.position - d.start;
                e.rect = d.rect.adjust(
                    e.saved.full,
                    d.edges,
                    (
                        (f32::from(delta.x) / d.scale).round() as i32,
                        (f32::from(delta.y) / d.scale).round() as i32,
                    ),
                    event.modifiers.shift,
                );
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(e) = this.editor() {
                        e.drag = None;
                    }
                }),
            )
            .child(format!("{} → {}", full.dimensions(), rect.dimensions()))
            .child(
                div()
                    .debug_selector(|| "image-crop-stage".to_string())
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(
                        img(e.saved.original.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(overlay)
                    .child(div().absolute().inset(px(-10.)).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            let Some(p) = this.image_preview.as_mut() else {
                                return;
                            };
                            let Some(e) = p.editor.as_mut() else { return };
                            if e.saving {
                                return;
                            }
                            let Some(f) = e.frame.get() else { return };
                            let [l, t, r, b] = f.edges(e.rect);
                            let x = f32::from(event.position.x);
                            let y = f32::from(event.position.y);
                            if x < l - 10. || x > r + 10. || y < t - 10. || y > b + 10. {
                                return;
                            }
                            let edge = |p: f32, a: f32, b: f32| {
                                if (p - a).abs().min((b - p).abs()) > 10. {
                                    0
                                } else if p < (a + b) / 2. {
                                    -1
                                } else {
                                    1
                                }
                            };
                            window.focus(&p.focus, cx);
                            e.drag = Some(Drag {
                                start: event.position,
                                edges: (edge(x, l, r), edge(y, t, b)),
                                rect: e.rect,
                                scale: f.scale,
                            });
                        }),
                    )),
            )
            .child(div().text_size(sp(12.)).child(if e.failed {
                tr!("attachments.crop_failed")
            } else {
                tr!("attachments.crop_keys")
            }))
            .child(div().flex().gap(px(10.)).when_else(
                e.saving,
                |row| row.child(tr!("attachments.saving_crop")),
                |row| {
                    row.child(button(Action::Reset, cx))
                        .child(button(Action::Cancel, cx))
                        .child(button(Action::Apply, cx))
                },
            ));
        gpui::deferred(layer).with_priority(5).into_any_element()
    }
}

impl Frame {
    fn edges(self, r: Rect) -> [f32; 4] {
        [
            self.x + r.left as f32 * self.scale,
            self.y + r.top as f32 * self.scale,
            self.x + r.right as f32 * self.scale,
            self.y + r.bottom as f32 * self.scale,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_blob_only_contains_selected_pixels_and_can_be_expanded_again() {
        let source =
            image::RgbaImage::from_fn(6, 4, |x, y| image::Rgba([x as u8, y as u8, 17, 73]));
        let mut bytes = Cursor::new(Vec::new());
        source
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let full = Rect {
            left: 0,
            top: 0,
            right: 6,
            bottom: 4,
        };
        let mut crop = Crop {
            original: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::PNG,
                bytes.into_inner(),
            )),
            full,
            selection: full.adjust(full, (1, 1), (-3, -2), false).adjust(
                full,
                (0, 0),
                (2, 1),
                false,
            ),
        };
        let result = image::load_from_memory(&crop.encode().unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(
            result,
            image::imageops::crop_imm(&source, 2, 1, 3, 2).to_image()
        );
        crop.selection = crop
            .selection
            .adjust(full, (-1, -1), (-100, -100), false)
            .adjust(full, (1, 1), (100, 100), false);
        assert_eq!(
            image::load_from_memory(&crop.encode().unwrap())
                .unwrap()
                .to_rgba8(),
            source
        );
    }
}
