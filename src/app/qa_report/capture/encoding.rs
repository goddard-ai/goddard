use anyhow::{Context as _, Result, ensure};
use image::{Frame, Rgba, RgbaImage};
use std::{io::Cursor, time::Duration};
use waku_protocol::qa_reports::{QA_REPORT_MAX_MEDIA_BYTES, QaReportMediaKind};

pub(crate) const RECORDING_LIMIT: Duration = Duration::from_secs(15);
pub(crate) const FRAME_INTERVAL: Duration = Duration::from_millis(250);
pub(crate) const REDACTION_COLUMNS: usize = 4;

pub(crate) struct Capture {
    pub kind: QaReportMediaKind,
    pub frames: Vec<RgbaImage>,
}

impl Capture {
    pub fn encode(&self, mask: u16) -> Result<Vec<u8>> {
        fn redacted(mut frame: RgbaImage, mask: u16) -> RgbaImage {
            let (width, height) = frame.dimensions();
            for (x, y, pixel) in frame.enumerate_pixels_mut() {
                let row = y as usize * REDACTION_COLUMNS / height as usize;
                let column = x as usize * REDACTION_COLUMNS / width as usize;
                if mask & (1 << (row * REDACTION_COLUMNS + column)) != 0 {
                    *pixel = Rgba([0, 0, 0, 255]);
                } else {
                    // Capture colors are premultiplied. Flatten to opaque black
                    // so transparent pixels cannot carry hidden RGB data.
                    pixel.0[3] = 255;
                }
            }
            frame
        }

        let mut bytes = Vec::new();
        let first = self.frames.first().context("No frames were captured")?;
        match self.kind {
            QaReportMediaKind::Screenshot => redacted(first.clone(), mask)
                .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)?,
            QaReportMediaKind::Recording => {
                let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut bytes, 10);
                encoder.set_repeat(image::codecs::gif::Repeat::Infinite)?;
                let delay = image::Delay::from_saturating_duration(FRAME_INTERVAL);
                for frame in &self.frames {
                    ensure!(
                        first.dimensions() == frame.dimensions(),
                        "The tested window was resized during recording"
                    );
                    encoder.encode_frame(Frame::from_parts(
                        redacted(frame.clone(), mask),
                        0,
                        0,
                        delay,
                    ))?;
                }
            }
        }
        ensure!(
            bytes.len() <= QA_REPORT_MAX_MEDIA_BYTES,
            "The attachment is too large. Capture a shorter recording."
        );
        Ok(bytes)
    }
}

#[cfg(test)]
mod logic_tests {
    use super::*;
    use image::AnimationDecoder as _;

    #[test]
    fn reviewed_recording_covers_the_same_region_in_every_frame() -> Result<()> {
        let capture = Capture {
            kind: QaReportMediaKind::Recording,
            frames: [
                RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255])),
                RgbaImage::from_pixel(8, 8, Rgba([0, 255, 0, 255])),
            ]
            .into(),
        };
        let bytes = capture.encode(1)?;
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?
            .into_frames()
            .collect_frames()?;
        assert_eq!(frames.len(), 2);
        for (frame, original) in frames.iter().zip(&capture.frames) {
            for (x, y, pixel) in frame.buffer().enumerate_pixels() {
                if x < 2 && y < 2 {
                    assert_eq!(*pixel, Rgba([0, 0, 0, 255]));
                } else {
                    assert_eq!(pixel, original.get_pixel(x, y));
                }
            }
        }
        Ok(())
    }
}
