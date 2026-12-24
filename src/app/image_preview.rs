//! Window-modal preview for image attachments.
//!
//! Daemon-owned image bytes are retained as GPUI images only while the desktop
//! needs them. Opening a preview therefore changes only in-memory UI state;
//! the frame path never probes the filesystem or performs RPC.

use gpui::{KeyBinding, actions};

use super::*;
mod crop;
pub(super) use crop::Crop;

actions!(waku_image_preview, [DismissImagePreview]);

const IMAGE_PREVIEW_CONTEXT: &str = "ImagePreview";
const IMAGE_PREVIEW_ANIMATION_DURATION: Duration = Duration::from_millis(140);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        DismissImagePreview,
        Some(IMAGE_PREVIEW_CONTEXT),
    )]);
}

pub(super) struct ImagePreviewState {
    editor: Option<crop::Editor>,
    image: Arc<gpui::Image>,
    name: SharedString,
    /// The attachment's on-disk path — the caption opens it in the default
    /// app on click.
    path: PathBuf,
    focus: FocusHandle,
    close_focus: FocusHandle,
    name_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    generation: u64,
}

pub(super) fn attachment_menu_items(path: PathBuf, can_reveal: bool) -> Vec<MenuItem> {
    vec![
        MenuItem::new(tr!("common.reveal_in_finder"), move |_, cx| {
            crate::platform::reveal_in_file_manager(&path, cx);
        })
        .icon("icons/folder.svg")
        .disabled(!can_reveal),
    ]
}

/// Entries retained while any rendered row could still name them.
/// `Image::bytes` is the encoded payload — the decoded RGBA frames live in
/// GPUI's asset cache — so the byte budget is a proxy; the entry cap bounds
/// how many decoded frames can exist regardless of their encoding.
const MAX_REMOTE_IMAGE_ENTRIES: usize = 64;
const MAX_REMOTE_IMAGE_BYTES: usize = 32 * 1024 * 1024;

struct RemoteImageEntry {
    state: RemoteImageState,
    last_used: u64,
    bytes: usize,
}

/// Least-recently-read cache for daemon-owned images. Evicting a `Ready`
/// entry also drops the decoded copy GPUI keeps per image id — callers pass
/// each returned image to `Image::remove_asset`.
pub(super) struct RemoteImageCache {
    entries: HashMap<String, RemoteImageEntry>,
    clock: u64,
    ready_bytes: usize,
}

impl RemoteImageCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            ready_bytes: 0,
        }
    }

    pub fn get(&mut self, reference: &str) -> Option<&RemoteImageState> {
        self.clock += 1;
        let entry = self.entries.get_mut(reference)?;
        entry.last_used = self.clock;
        Some(&entry.state)
    }

    /// Returns the evicted `Ready` images whose decoded assets must go too.
    pub fn insert(&mut self, reference: String, state: RemoteImageState) -> Vec<Arc<gpui::Image>> {
        self.clock += 1;
        let bytes = match &state {
            RemoteImageState::Ready(image) => image.bytes.len(),
            _ => 0,
        };
        if let Some(previous) = self.entries.insert(
            reference,
            RemoteImageEntry {
                state,
                last_used: self.clock,
                bytes,
            },
        ) {
            self.ready_bytes = self.ready_bytes.saturating_sub(previous.bytes);
        }
        self.ready_bytes += bytes;
        self.evict_over_budget()
    }

    fn evict_over_budget(&mut self) -> Vec<Arc<gpui::Image>> {
        let mut evicted = Vec::new();
        while self.entries.len() > MAX_REMOTE_IMAGE_ENTRIES
            || self.ready_bytes > MAX_REMOTE_IMAGE_BYTES
        {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let Some(entry) = self.entries.remove(&victim) else {
                break;
            };
            self.ready_bytes = self.ready_bytes.saturating_sub(entry.bytes);
            if let RemoteImageState::Ready(image) = entry.state {
                evicted.push(image);
            }
        }
        evicted
    }
}

impl Waku {
    pub(super) fn toggle_pasted_text_attachment(
        &mut self,
        message_id: Uuid,
        index: usize,
        attachment: &waku_protocol::model::MessageAttachment,
        cx: &mut Context<Self>,
    ) {
        let key = (message_id, index);
        if self
            .expanded_pasted_text
            .borrow_mut()
            .remove(&key)
            .is_some()
        {
            cx.notify();
            return;
        }
        self.expanded_pasted_text.borrow_mut().insert(key, None);
        let reference = attachment.blob_reference.clone();
        let daemon_path = attachment.path.clone();
        let daemon = self.daemon_for_path(&daemon_path);
        let Some(daemon) = daemon else {
            self.expanded_pasted_text.borrow_mut().insert(
                key,
                Some("Pasted text is unavailable from this host.".to_owned()),
            );
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let content = cx
                .background_executor()
                .spawn(async move {
                    let reference = reference?;
                    let bytes = waku_client::persistence::read_remote_reference(
                        &reference,
                        Some(&daemon_path),
                        &daemon,
                    )?;
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if waku.expanded_pasted_text.borrow().contains_key(&key) {
                    waku.expanded_pasted_text.borrow_mut().insert(
                        key,
                        Some(content.unwrap_or_else(|| "Could not load pasted text.".to_owned())),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Resolve one daemon-owned image for a visible row. Frames consult only
    /// in-memory state; the first miss starts a deduplicated background RPC and
    /// a later notification lets GPUI render the returned bytes from memory.
    pub(super) fn image_for_reference(
        &self,
        reference: &str,
        daemon_path: Option<&Path>,
        name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::Image>> {
        let attachment_reference =
            reference.starts_with(waku_protocol::attachments::ATTACHMENT_SCHEME);
        if !waku_protocol::blob::is_reference(reference) && !attachment_reference {
            return None;
        }
        if let Some(state) = self.remote_images.borrow_mut().get(reference) {
            return match state {
                RemoteImageState::Ready(image) => Some(image.clone()),
                RemoteImageState::Loading | RemoteImageState::Unavailable => None,
            };
        }

        let Some(format) = name
            .and_then(image_format_for_name)
            .or_else(|| image_format_for_name(reference))
        else {
            self.release_remote_images(
                self.remote_images
                    .borrow_mut()
                    .insert(reference.to_owned(), RemoteImageState::Unavailable),
                cx,
            );
            return None;
        };

        self.release_remote_images(
            self.remote_images
                .borrow_mut()
                .insert(reference.to_owned(), RemoteImageState::Loading),
            cx,
        );
        let cache_key = reference.to_owned();
        let fetch_reference = cache_key.clone();
        // The blob lives on the daemon that staged it — resolve by the
        // attachment's host path. No path hint means the local daemon.
        let daemon = match daemon_path {
            Some(path) => match self.daemon_for_path(path) {
                Some(daemon) => daemon,
                None => {
                    self.release_remote_images(
                        self.remote_images
                            .borrow_mut()
                            .insert(reference.to_owned(), RemoteImageState::Unavailable),
                        cx,
                    );
                    return None;
                }
            },
            None => self.daemon.clone(),
        };
        let daemon_path = daemon_path.map(Path::to_path_buf);
        cx.spawn(async move |waku, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    waku_client::persistence::read_remote_reference(
                        &fetch_reference,
                        daemon_path.as_deref(),
                        &daemon,
                    )
                    .map(|bytes| Arc::new(gpui::Image::from_bytes(format, bytes)))
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                let evicted = waku.remote_images.borrow_mut().insert(
                    cache_key,
                    image.map_or(RemoteImageState::Unavailable, RemoteImageState::Ready),
                );
                waku.release_remote_images(evicted, cx);
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// Drop the decoded frames GPUI holds for evicted cache entries — the
    /// `Arc<Image>` only carries the encoded bytes; the asset cache is where
    /// the real memory went.
    pub(super) fn release_remote_images(&self, evicted: Vec<Arc<gpui::Image>>, cx: &mut App) {
        for image in evicted {
            image.remove_asset(cx);
        }
    }

    /// An image at a plain filesystem path — received transfer payloads have
    /// no daemon blob reference to resolve. Same contract as
    /// [`Self::image_for_reference`]: frames read only the cache, a miss
    /// starts one background read, and the notify lands when bytes arrive.
    pub(super) fn local_image_for_path(
        &self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::Image>> {
        let key = path.to_string_lossy().into_owned();
        if let Some(state) = self.remote_images.borrow_mut().get(&key) {
            return match state {
                RemoteImageState::Ready(image) => Some(image.clone()),
                RemoteImageState::Loading | RemoteImageState::Unavailable => None,
            };
        }
        let Some(format) = image_format_for_name(&key) else {
            self.release_remote_images(
                self.remote_images
                    .borrow_mut()
                    .insert(key, RemoteImageState::Unavailable),
                cx,
            );
            return None;
        };
        self.release_remote_images(
            self.remote_images
                .borrow_mut()
                .insert(key.clone(), RemoteImageState::Loading),
            cx,
        );
        let read_path = path.to_path_buf();
        cx.spawn(async move |waku, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    std::fs::read(&read_path)
                        .ok()
                        .map(|bytes| Arc::new(gpui::Image::from_bytes(format, bytes)))
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                let evicted = waku.remote_images.borrow_mut().insert(
                    key,
                    image.map_or(RemoteImageState::Unavailable, RemoteImageState::Ready),
                );
                waku.release_remote_images(evicted, cx);
                cx.notify();
            });
        })
        .detach();
        None
    }

    pub(super) fn open_image_preview(
        &mut self,
        image: Arc<gpui::Image>,
        name: SharedString,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.image_preview_generation = self.image_preview_generation.wrapping_add(1);
        let generation = self.image_preview_generation;
        let focus = cx.focus_handle();
        self.image_preview = Some(ImagePreviewState {
            editor: None,
            image,
            name,
            path,
            focus: focus.clone(),
            close_focus: cx.focus_handle(),
            name_focus: cx.focus_handle(),
            previous_focus: window.focused(cx),
            generation,
        });

        // The preview is deferred onto GPUI's overlay plane. Wait until that
        // subtree has joined the dispatch tree before focusing it, so Escape
        // is reliable on the first key press.
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let mut should_focus = false;
                let _ = weak.update(cx, |this, _| {
                    should_focus = this
                        .image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.generation == generation);
                });
                if should_focus {
                    window.focus(&focus, cx);
                }
            });
        });
        cx.notify();
    }

    fn close_image_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.image_preview.take() else {
            return;
        };
        self.image_preview_generation = self.image_preview_generation.wrapping_add(1);
        if let Some(previous_focus) = preview.previous_focus {
            window.focus(&previous_focus, cx);
        } else {
            let focus = self.composer_focus(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn render_image_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let preview = self.image_preview.as_ref()?;
        if let Some(editor) = &preview.editor
            && editor.active
        {
            return Some(self.render_crop(preview, editor, cx));
        }
        let theme = Theme::current(cx);
        let image_source = preview.image.clone();
        let name = preview.name.clone();
        let path = preview.path.clone();
        let focus = preview.focus.clone();
        let close_focus = preview.close_focus.clone();
        let name_focus = preview.name_focus.clone();
        let generation = preview.generation;
        let weak = cx.entity().downgrade();

        let close = div()
            .id("image-preview-close")
            .absolute()
            .top(px(14.0))
            .right(px(14.0))
            .track_focus(&close_focus)
            .tab_index(0)
            .size(px(32.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.48))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|style| style.bg(gpui::hsla(0.0, 0.0, 0.0, 0.66)))
            .active(|style| style.opacity(0.8))
            .tooltip(Tooltip::text(tr!("attachments.close_preview")))
            .child(icon("icons/x.svg", 13.0, gpui::white()))
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_image_preview(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.close_image_preview(window, cx);
                    cx.stop_propagation();
                }
            }));

        let unavailable_color = gpui::white().opacity(0.78);
        let image = div()
            .size_full()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .child(
                img(image_source)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || {
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(sp(12.5))
                            .text_color(unavailable_color)
                            .child(icon("icons/alert.svg", 18.0, unavailable_color))
                            .child(tr_cow!("attachments.preview_unavailable"))
                            .into_any_element()
                    }),
            );
        let content = div()
            .relative()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.0))
            .child(div().w_full().flex_1().min_h_0().child(image))
            .child(file_link(
                div()
                    .id("image-preview-name")
                    .max_w(px(560.0))
                    .px(px(11.0))
                    .py(px(5.0))
                    .rounded_full()
                    .bg(gpui::hsla(0.0, 0.0, 0.0, 0.48))
                    .text_size(sp(12.5))
                    .text_color(gpui::white().opacity(0.9))
                    .truncate()
                    .child(name),
                &name_focus,
                path.to_string_lossy().into_owned(),
                self,
                &weak,
                "file-link-menu-image-preview",
                cx,
            ))
            .children(preview.editor.as_ref().map(|_| {
                crop::button(crop::Action::Crop, cx)
                    .absolute()
                    .top(px(14.))
                    .right(px(56.))
            }))
            .child(close);

        let layer = div()
            .id(SharedString::from(format!(
                "image-preview-layer-{generation}"
            )))
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&focus)
            .key_context(IMAGE_PREVIEW_CONTEXT)
            .on_action(cx.listener(|this, _: &DismissImagePreview, window, cx| {
                this.close_image_preview(window, cx);
            }))
            .tab_group()
            .tab_stop(false)
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.82))
            .p(px(36.0))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_image_preview(window, cx);
                }),
            )
            .child(content)
            .with_animation(
                SharedString::from(format!("image-preview-enter-{generation}")),
                Animation::new(IMAGE_PREVIEW_ANIMATION_DURATION).with_easing(ease_out_quint()),
                |element, delta| element.opacity(delta),
            );

        Some(gpui::deferred(layer).with_priority(5).into_any_element())
    }
}

pub(super) fn image_format_for_name(name: &str) -> Option<gpui::ImageFormat> {
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some(gpui::ImageFormat::PNG),
        "jpg" | "jpeg" => Some(gpui::ImageFormat::JPEG),
        "webp" => Some(gpui::ImageFormat::WEBP),
        "gif" => Some(gpui::ImageFormat::GIF),
        "svg" => Some(gpui::ImageFormat::SVG),
        "bmp" => Some(gpui::ImageFormat::BMP),
        "tif" | "tiff" => Some(gpui::ImageFormat::TIFF),
        "ico" => Some(gpui::ImageFormat::ICO),
        "pnm" | "pbm" | "pgm" | "ppm" => Some(gpui::ImageFormat::PNM),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(bytes: usize) -> RemoteImageState {
        RemoteImageState::Ready(Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::PNG,
            vec![0u8; bytes],
        )))
    }

    #[test]
    fn remote_image_cache_evicts_coldest_over_budget() {
        let mut cache = RemoteImageCache::new();
        for index in 0..MAX_REMOTE_IMAGE_ENTRIES {
            assert!(cache.insert(format!("ref-{index}"), image(8)).is_empty());
        }
        // Reading an entry makes it newest — it survives the next eviction.
        assert!(matches!(
            cache.get("ref-0"),
            Some(RemoteImageState::Ready(_))
        ));

        let evicted = cache.insert("fresh".to_owned(), image(8));
        assert_eq!(evicted.len(), 1);
        // ref-1 is now the coldest; ref-0 was just read.
        assert!(cache.get("ref-0").is_some());
        assert!(cache.get("ref-1").is_none());
        assert!(matches!(
            cache.get("fresh"),
            Some(RemoteImageState::Ready(_))
        ));
    }

    /// Regression test for the blank file-image preview: a bare `canvas` has
    /// an auto height, so inside a `size_full` column it collapsed to zero
    /// bounds and the image never painted. The viewport must size it.
    #[gpui::test]
    fn svg_render_image_resolves_through_canvas_prepaint(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        struct Probe {
            image: Arc<gpui::Image>,
            outcomes: Rc<RefCell<Vec<(f32, f32, bool)>>>,
        }
        impl gpui::Render for Probe {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                let image = self.image.clone();
                let outcomes = self.outcomes.clone();
                gpui::div().size_full().child(
                    gpui::canvas(
                        move |bounds, window, cx| {
                            outcomes.borrow_mut().push((
                                f32::from(bounds.size.width),
                                f32::from(bounds.size.height),
                                image.clone().use_render_image(window, cx).is_some(),
                            ));
                        },
                        |_, _, _window, _cx| {},
                    )
                    .size_full(),
                )
            }
        }

        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/friends.svg"
        ))
        .unwrap();
        let outcomes = Rc::new(RefCell::new(Vec::new()));
        let (_view, cx) = cx.add_window_view(|_, _| Probe {
            image: Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::SVG, bytes)),
            outcomes: outcomes.clone(),
        });
        for _ in 0..5 {
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
        }
        cx.run_until_parked();

        assert!(
            outcomes
                .borrow()
                .iter()
                .all(|(width, height, _)| { *width > 0.0 && *height > 0.0 }),
            "canvas bounds collapsed: {:?}",
            outcomes.borrow()
        );
        assert!(
            outcomes.borrow().last().map(|r| r.2) == Some(true),
            "(width, height, render_ready) across draws: {:?}",
            outcomes.borrow()
        );
    }

    #[test]
    fn remote_image_cache_honors_the_byte_budget() {
        let mut cache = RemoteImageCache::new();
        // The entry that just overflowed the budget is itself the coldest
        // victim — the cache does not pin an oversized insert.
        assert_eq!(
            cache
                .insert("big".to_owned(), image(MAX_REMOTE_IMAGE_BYTES + 1))
                .len(),
            1
        );
        assert!(cache.get("big").is_none());
    }
}
