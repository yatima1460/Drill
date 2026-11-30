use gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit, Repeat};
use std::{io::Cursor, num::NonZeroU64};

const SIDE: u32 = 32;

// Two little-endian u32s: frame count and extra repetitions (MAX for infinite).
// Each frame is a millisecond delay followed by 32 × 32 straight-alpha RGBA.
pub(super) fn extract(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(4 << 20)?));
    options.check_frame_consistency(true);
    let mut decoder = options.read_info(Cursor::new(bytes)).ok()?;
    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
        return None;
    }
    let frame_limit = (80_000_000 / (width * height)).min(96);
    let transparent = [0; 4];
    let global_palette = decoder.global_palette().unwrap_or_default().to_vec();
    let background = decoder
        .bg_color()
        .and_then(|index| global_palette.get(index * 3..index * 3 + 3))
        .map_or(transparent, |rgb| [rgb[0], rgb[1], rgb[2], 255]);
    // GIF compositing and disposal are per-pixel. Track only the source pixels
    // sampled by the fitted icon, instead of copying and resizing the whole canvas.
    let longest = width.max(height);
    let fitted_width = (SIDE * width / longest).max(1);
    let fitted_height = (SIDE * height / longest).max(1);
    let inset_x = (SIDE - fitted_width) / 2;
    let inset_y = (SIDE - fitted_height) / 2;
    let mut samples = Vec::new();
    for y in 0..fitted_height {
        for x in 0..fitted_width {
            let offset = (((inset_y + y) * SIDE + inset_x + x) * 4) as usize;
            let source_x = (2 * x + 1) * width / (2 * fitted_width);
            let source_y = (2 * y + 1) * height / (2 * fitted_height);
            samples.push((offset, source_x, source_y));
        }
    }
    let mut icon = [0_u8; (SIDE * SIDE * 4) as usize];
    let mut output = vec![0; 8];
    let mut count = 0_u32;
    while count < frame_limit {
        let Some(frame) = decoder.read_next_frame().ok()? else {
            break;
        };
        let (x, y) = (u32::from(frame.left), u32::from(frame.top));
        let (w, h) = (u32::from(frame.width), u32::from(frame.height));
        if w == 0 || h == 0 || x + w > width || y + h > height {
            return None;
        }
        let frame_background = if frame.transparent.is_some() {
            transparent
        } else {
            background
        };
        if count == 0 && frame_background != transparent {
            for &(offset, _, _) in &samples {
                icon[offset..offset + 4].copy_from_slice(&frame_background);
            }
        }
        let previous = (frame.dispose == DisposalMethod::Previous).then_some(icon);
        let affected = || {
            samples
                .iter()
                .filter(|&&(_, sx, sy)| (x..x + w).contains(&sx) && (y..y + h).contains(&sy))
        };
        let palette = frame.palette.as_deref().unwrap_or(&global_palette);
        for &(offset, sx, sy) in affected() {
            let source = ((sy - y) * w + sx - x) as usize;
            let index = *frame.buffer.get(source)?;
            if frame.transparent != Some(index) {
                let start = usize::from(index) * 3;
                let rgb = palette.get(start..start + 3)?;
                icon[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        let delay = (u32::from(frame.delay) * 10).clamp(100, 10_000);
        output.extend_from_slice(&delay.to_le_bytes());
        output.extend_from_slice(&icon);
        match frame.dispose {
            DisposalMethod::Previous => icon = previous?,
            DisposalMethod::Background => {
                for &(offset, _, _) in affected() {
                    icon[offset..offset + 4].copy_from_slice(&frame_background);
                }
            }
            _ => {}
        }
        count += 1;
    }
    if count == 0 {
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
    fn preserves_background_and_restores_previous_partial_frames() {
        use gif::{DisposalMethod, Encoder, Frame};
        use std::borrow::Cow;

        let mut bytes = Vec::new();
        {
            let palette = &[0, 255, 0, 255, 0, 0, 0, 0, 255];
            let mut encoder = Encoder::new(&mut bytes, 32, 16, palette).unwrap();
            for (left, color, dispose) in [
                (0, 1, DisposalMethod::Background),
                (8, 2, DisposalMethod::Previous),
                (16, 1, DisposalMethod::Keep),
            ] {
                encoder
                    .write_frame(&Frame {
                        left,
                        width: 8,
                        height: 16,
                        dispose,
                        palette: (left == 8).then(|| vec![0, 0, 0, 0, 0, 0, 0, 255, 255]),
                        buffer: Cow::Owned(vec![color; 8 * 16]),
                        ..Frame::default()
                    })
                    .unwrap();
            }
        }
        let result = extract(&bytes).unwrap();
        let green = &[0, 255, 0, 255];
        let pixel = |frame: usize, x: usize| {
            let index = 12 + frame * (4 + 4096) + (16 * 32 + x) * 4;
            &result[index..index + 4]
        };
        assert_eq!(pixel(0, 3), &[255, 0, 0, 255]);
        assert_eq!(pixel(0, 11), green);
        assert_eq!(pixel(1, 3), green);
        assert_eq!(pixel(1, 11), &[0, 255, 255, 255]);
        assert_eq!(pixel(2, 11), green);
        assert_eq!(pixel(2, 19), &[255, 0, 0, 255]);
    }

    #[test]
    fn long_gifs_keep_a_bounded_animation_excerpt() {
        use gif::{Encoder, Frame, Repeat};

        for (side, expected) in [(16_u16, 96_usize), (2048, 19)] {
            let mut bytes = Vec::new();
            {
                let mut encoder =
                    Encoder::new(&mut bytes, side, side, &[255, 0, 0, 0, 0, 255]).unwrap();
                encoder.set_repeat(Repeat::Infinite).unwrap();
                for index in 0..100 {
                    let frame = Frame::from_indexed_pixels(1, 1, [index % 2], None);
                    encoder.write_frame(&frame).unwrap();
                }
            }
            let result = extract(&bytes).unwrap();
            assert_eq!(result.len(), 8 + expected * (4 + 4096));
            assert_eq!(result[..4], (expected as u32).to_le_bytes());
        }
    }

    #[test]
    fn returns_one_frame_for_a_still_gif() {
        use gif::{Encoder, Frame};

        let mut bytes = Vec::new();
        {
            let mut encoder = Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 0, 0]).unwrap();
            let frame = Frame::from_indexed_pixels(1, 1, [0], None);
            encoder.write_frame(&frame).unwrap();
        }
        let result = extract(&bytes).unwrap();
        assert_eq!(result.len(), 8 + 4 + 4096);
        assert_eq!(&result[..4], &1_u32.to_le_bytes());
        assert_eq!(&result[12..16], &[255, 0, 0, 255]);
    }

    #[test]
    fn rejects_oversized_and_truncated_inputs() {
        let mut oversized = GIF.to_vec();
        oversized[6..8].copy_from_slice(&2049_u16.to_le_bytes());
        assert!(extract(&oversized).is_none());
        assert!(extract(&GIF[..15]).is_none());
    }
}
