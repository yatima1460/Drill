use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use std::io::Cursor;

const SIDE: u32 = 96;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u32 = 4096 * 4096;

pub(super) fn extract(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format() != Some(ImageFormat::Png) {
        return None;
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(u64::from(MAX_PIXELS) * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width.checked_mul(height)? > MAX_PIXELS {
        return None;
    }

    let orientation = decoder.orientation().ok()?;
    let mut fitted = DynamicImage::from_decoder(decoder)
        .ok()?
        .thumbnail(SIDE, SIDE);
    // Orient after scaling so rotations and flips touch at most 96 × 96 pixels.
    fitted.apply_orientation(orientation);
    let fitted = fitted.into_rgba8();
    let mut thumbnail = RgbaImage::new(SIDE, SIDE);
    image::imageops::replace(
        &mut thumbnail,
        &fitted,
        i64::from((SIDE - fitted.width()) / 2),
        i64::from((SIDE - fitted.height()) / 2),
    );
    Some(thumbnail.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    // TIFF header and one EXIF IFD entry: orientation 6 (rotate 90° clockwise).
    const ROTATE_90_EXIF: &[u8] =
        b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(
                &color.repeat((width * height) as usize),
                width,
                height,
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn fits_both_aspect_ratios_with_transparent_padding_and_straight_alpha() {
        let color = [120, 60, 30, 128];
        for (width, height) in [(192, 96), (96, 192)] {
            let result = extract(&png(width, height, color)).unwrap();
            let output = RgbaImage::from_raw(SIDE, SIDE, result).unwrap();
            let (left, top) = if width > height { (0, 24) } else { (24, 0) };
            for (x, y, pixel) in output.enumerate_pixels() {
                let expected = if (left..SIDE - left).contains(&x) && (top..SIDE - top).contains(&y)
                {
                    color
                } else {
                    [0; 4]
                };
                assert_eq!(pixel.0, expected);
            }
        }
    }

    #[test]
    fn rejects_dimension_and_area_overflows() {
        assert!(extract(&png(MAX_DIMENSION + 1, 1, [0; 4])).is_none());
        assert!(extract(&png(MAX_DIMENSION, MAX_PIXELS / MAX_DIMENSION + 1, [0; 4])).is_none());
    }

    #[test]
    fn honors_png_exif_orientation() {
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder.set_exif_metadata(ROTATE_90_EXIF.to_vec()).unwrap();
        encoder
            .write_image(&[255, 0, 0, 0, 0, 255], 2, 1, ExtendedColorType::Rgb8)
            .unwrap();
        let output = RgbaImage::from_raw(SIDE, SIDE, extract(&bytes).unwrap()).unwrap();
        assert_eq!(output.get_pixel(0, 48).0, [0; 4]);
        assert_eq!(output.get_pixel(48, 0).0, [255, 0, 0, 255]);
        assert_eq!(output.get_pixel(48, 95).0, [0, 0, 255, 255]);
    }

    #[test]
    fn rejects_invalid_and_truncated_png_and_other_formats() {
        let data = png(120, 60, [0; 4]);
        assert!(extract(&data[..data.len() / 2]).is_none());
        let mut invalid = data;
        invalid[28] = 123; // Invalid interlacing method in IHDR.
        assert!(extract(&invalid).is_none());
        assert!(extract(include_bytes!("../tests/fixtures/drill-animated.GIF")).is_none());
    }
}
