use gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit, Repeat};
use image::{DynamicImage, Rgba, RgbaImage};
use std::{io::Cursor, num::NonZeroU64};

const SIDE: u32 = 32;

// Two little-endian u32s: frame count and extra repetitions (MAX for infinite).
// Each frame is a millisecond delay followed by 32 × 32 straight-alpha RGBA.
pub(super) fn extract(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(4 << 20)?));
    options.check_frame_consistency(true);
    let mut decoder = options.read_info(Cursor::new(bytes)).ok()?;
    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
        return None;
    }
    let frame_limit = (8_000_000 / (width * height)).min(32);
    let mut canvas = RgbaImage::new(width, height);
    let mut output = vec![0; 8];
    let mut count = 0_u32;
    while let Some(frame) = decoder.read_next_frame().ok()? {
        if count == frame_limit {
            return None;
        }
        let (x, y) = (u32::from(frame.left), u32::from(frame.top));
        let (w, h) = (u32::from(frame.width), u32::from(frame.height));
        if w == 0 || h == 0 || x + w > width || y + h > height {
            return None;
        }
        let previous = (frame.dispose == DisposalMethod::Previous).then(|| canvas.clone());
        for (index, pixel) in frame.buffer.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                let index = index as u32;
                canvas.put_pixel(x + index % w, y + index / w, Rgba(pixel.try_into().ok()?));
            }
        }
        let fitted = DynamicImage::ImageRgba8(canvas.clone())
            .thumbnail(SIDE, SIDE)
            .into_rgba8();
        let mut icon = RgbaImage::new(SIDE, SIDE);
        image::imageops::replace(
            &mut icon,
            &fitted,
            i64::from((SIDE - fitted.width()) / 2),
            i64::from((SIDE - fitted.height()) / 2),
        );
        let delay = (u32::from(frame.delay) * 10).clamp(100, 10_000);
        output.extend_from_slice(&delay.to_le_bytes());
        output.extend_from_slice(icon.as_raw());
        match frame.dispose {
            DisposalMethod::Previous => canvas = previous?,
            DisposalMethod::Background => {
                for row in y..y + h {
                    for col in x..x + w {
                        canvas.put_pixel(col, row, Rgba([0; 4]));
                    }
                }
            }
            _ => {}
        }
        count += 1;
    }
    if count < 2 {
        return None;
    }
    let repetitions = match decoder.repeat() {
        Repeat::Infinite => u32::MAX,
        Repeat::Finite(count) => u32::from(count),
    };
    output[..4].copy_from_slice(&count.to_le_bytes());
    output[4..8].copy_from_slice(&repetitions.to_le_bytes());
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::extract;
    const GIF: &[u8] = include_bytes!("../../../native/macos/tests/fixtures/drill-animated.GIF");

    #[test]
    fn animates_two_frames_with_padding_and_repetitions() {
        let result = extract(GIF).unwrap();
        let stride = 4 + 32 * 32 * 4;
        assert_eq!(result.len(), 8 + 2 * stride);
        assert_eq!(&result[..8], &[2, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(&result[8..12], &300_u32.to_le_bytes());
        let center = 12 + (16 * 32 + 16) * 4;
        assert_eq!(&result[center..center + 4], &[255, 0, 0, 255]);
        assert_eq!(
            &result[center + stride..center + stride + 4],
            &[0, 255, 255, 255]
        );
        assert_eq!(&result[12..16], &[0; 4]);
    }

    #[test]
    fn rejects_oversized_and_truncated_inputs() {
        let mut oversized = GIF.to_vec();
        oversized[6..8].copy_from_slice(&1025_u16.to_le_bytes());
        assert!(extract(&oversized).is_none());
        assert!(extract(&GIF[..15]).is_none());
    }
}
