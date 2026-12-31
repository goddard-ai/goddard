mod encoding;

#[cfg(any(test, target_os = "macos"))]
mod target;

#[cfg(target_os = "macos")]
pub(super) use target::Target;

use anyhow::Result;
pub(super) use encoding::{Capture, FRAME_INTERVAL, RECORDING_LIMIT, REDACTION_COLUMNS};
use image::RgbaImage;

#[cfg(target_os = "macos")]
mod mac {
    use super::{
        target::{WindowIdentity, select_window},
        *,
    };
    use anyhow::{Context as _, ensure};
    use block2::RcBlock;
    use objc2::{
        AnyThread, msg_send,
        rc::{Allocated, Retained},
        runtime::AnyObject,
    };
    use objc2_app_kit::{NSBitmapFormat, NSBitmapImageRep};
    use objc2_core_graphics::{
        CGImage, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
    };
    use objc2_foundation::{NSArray, NSRect};
    use std::{
        sync::{OnceLock, mpsc},
        time::Duration,
    };

    fn load_capture_framework() -> Result<()> {
        static LOADED: OnceLock<bool> = OnceLock::new();
        // SAFETY: This is a fixed Apple framework path. Keep it loaded for
        // the process lifetime so asynchronous callbacks remain valid.
        let available = *LOADED.get_or_init(|| unsafe {
            !libc::dlopen(
                c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            )
            .is_null()
        });
        ensure!(available, "ScreenCaptureKit is unavailable");
        Ok(())
    }

    struct ShareableContent(Retained<AnyObject>);

    // SAFETY: SCShareableContent is an immutable snapshot. Its documented
    // callbacks deliver the snapshot off the main thread for use by clients.
    unsafe impl Send for ShareableContent {}

    pub(in super::super) fn request_permission() -> Result<()> {
        ensure!(
            CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess(),
            "Allow Goddard to record the screen in System Settings to capture the tested window."
        );
        Ok(())
    }

    pub(in super::super) fn frame(
        groups: &[i32],
        target: &mut Option<Target>,
        max_dimension: u32,
    ) -> Result<RgbaImage> {
        use objc2::runtime::AnyClass;
        load_capture_framework()?;
        let shareable = AnyClass::get(c"SCShareableContent")
            .context("Window capture requires macOS 14 or later")?;
        let screenshots = AnyClass::get(c"SCScreenshotManager")
            .context("Window capture requires macOS 14 or later")?;

        // ScreenCaptureKit returns retained objects on a background callback.
        // Retain the result before passing it to the waiting capture worker.
        let (send, receive) = mpsc::sync_channel(1);
        let block = RcBlock::new(move |content: *mut AnyObject, _error: *mut AnyObject| {
            // SAFETY: the completion handler supplies a live SCShareableContent or null.
            let _ = send.try_send(unsafe { Retained::retain(content) }.map(ShareableContent));
        });
        // SAFETY: the selector and block signature are declared by ScreenCaptureKit.
        unsafe {
            let _: () = msg_send![shareable, getShareableContentExcludingDesktopWindows: true,
                onScreenWindowsOnly: true, completionHandler: &*block];
        }
        let ShareableContent(content) = receive
            .recv_timeout(Duration::from_secs(3))?
            .context("Could not enumerate windows. Check screen recording permission.")?;
        // SAFETY: content, windows and applications use the ScreenCaptureKit property types.
        let windows: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*content, windows] };
        let candidates = windows.iter().filter_map(|window| {
            // SAFETY: these are ScreenCaptureKit properties of the live
            // SCWindow and its SCRunningApplication.
            let (id, pid, layer) = unsafe {
                let owner: Option<Retained<AnyObject>> = msg_send![&*window, owningApplication];
                let owner = owner?;
                let pid: i32 = msg_send![&*owner, processID];
                let id: u32 = msg_send![&*window, windowID];
                let layer: isize = msg_send![&*window, windowLayer];
                (id, pid, layer)
            };
            if pid <= 0 {
                return None;
            }
            // SAFETY: getpgid takes a process ID and reports an error for an exited process.
            let process_group = unsafe { libc::getpgid(pid) };
            Some((
                WindowIdentity {
                    target: Target { id, pid },
                    process_group,
                    layer,
                },
                window,
            ))
        });
        let (identity, window) = select_window(candidates, groups, *target)?;
        *target = Some(identity);

        // SAFETY: the filter is initialized with exactly one SCWindow and no
        // display or application filter. The image configuration sets no audio.
        let (filter, config) = unsafe {
            let filter_class =
                AnyClass::get(c"SCContentFilter").context("Window capture is unavailable")?;
            let config_class =
                AnyClass::get(c"SCStreamConfiguration").context("Window capture is unavailable")?;
            let allocated: Allocated<AnyObject> = msg_send![filter_class, alloc];
            let filter: Retained<AnyObject> =
                msg_send![allocated, initWithDesktopIndependentWindow: &*window];
            let config: Retained<AnyObject> = msg_send![config_class, new];
            let rect: NSRect = msg_send![&*window, frame];
            ensure!(
                rect.size.width > 0.0 && rect.size.height > 0.0,
                "The tested window has no capture area."
            );
            let scale = (f64::from(max_dimension) / rect.size.width.max(rect.size.height)).min(1.0);
            let width = (rect.size.width * scale).round().max(1.0) as usize;
            let height = (rect.size.height * scale).round().max(1.0) as usize;
            let _: () = msg_send![&*config, setWidth: width];
            let _: () = msg_send![&*config, setHeight: height];
            let _: () = msg_send![&*config, setShowsCursor: false];
            let _: () = msg_send![&*config, setIgnoreShadowsSingleWindow: true];
            (filter, config)
        };
        let (send, receive) = mpsc::sync_channel(1);
        let block = RcBlock::new(move |image: *mut CGImage, _error: *mut AnyObject| {
            // SAFETY: the completion handler supplies a live CGImage or null.
            let frame = unsafe { image.as_ref() }
                .context("The tested window could not be captured.")
                .and_then(copy_pixels);
            let _ = send.try_send(frame);
        });
        // SAFETY: these are the filter, configuration and completion handler types required by the selector.
        unsafe {
            let _: () = msg_send![screenshots, captureImageWithFilter: &*filter, configuration: &*config,
                completionHandler: &*block];
        }
        receive.recv_timeout(Duration::from_secs(3))?
    }

    fn copy_pixels(image: &CGImage) -> Result<RgbaImage> {
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
        ensure!(
            !rep.isPlanar() && rep.bitsPerSample() == 8,
            "Unsupported capture pixels"
        );
        let width = usize::try_from(rep.pixelsWide())?;
        let height = usize::try_from(rep.pixelsHigh())?;
        let stride = usize::try_from(rep.bytesPerRow())?;
        let samples = usize::try_from(rep.samplesPerPixel())?;
        let format = rep.bitmapFormat();
        let data = rep.bitmapData();
        ensure!(!data.is_null(), "Window capture returned no pixels");
        // SAFETY: the bitmap owns stride bytes per row for the lifetime of rep.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                data,
                stride.checked_mul(height).context("Capture too large")?,
            )
        };
        let mut rgba = crate::browser::bgra_from_bitmap(
            bytes,
            width,
            height,
            stride,
            samples,
            format.contains(NSBitmapFormat::AlphaFirst),
            format.contains(NSBitmapFormat::ThirtyTwoBitLittleEndian),
        )
        .context("Unsupported window capture format")?;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            let alpha = pixel[3];
            if alpha == 0 {
                pixel[..3].fill(0);
            } else if format.contains(NSBitmapFormat::AlphaNonpremultiplied) {
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * u16::from(alpha)) / 255) as u8;
                }
            }
        }
        RgbaImage::from_raw(u32::try_from(width)?, u32::try_from(height)?, rgba)
            .context("Capture dimensions do not match its pixels")
    }
}

#[cfg(target_os = "macos")]
pub(super) use mac::{frame, request_permission};

#[cfg(not(target_os = "macos"))]
pub(super) type Target = ();

#[cfg(not(target_os = "macos"))]
pub(super) fn request_permission() -> Result<()> {
    anyhow::bail!("Tested-window capture is available on macOS.")
}

#[cfg(not(target_os = "macos"))]
pub(super) fn frame(_: &[i32], _: &mut Option<Target>, _: u32) -> Result<RgbaImage> {
    anyhow::bail!("Tested-window capture is unavailable.")
}
