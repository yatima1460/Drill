use image::{
    DynamicImage, GenericImageView, ImageBuffer, ImageDecoder, ImageFormat, ImageReader, Limits,
    Pixel, Primitive, Rgba, RgbaImage,
};
use std::io::Cursor;

const SIDE: u32 = 96;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u32 = 4096 * 4096;

pub(super) fn extract(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Jpeg | ImageFormat::Png)) {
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
    let mut fitted = match DynamicImage::from_decoder(decoder).ok()? {
        DynamicImage::ImageLumaA8(image) => thumbnail_with_alpha(&image),
        DynamicImage::ImageRgba8(image) => thumbnail_with_alpha(&image),
        DynamicImage::ImageLumaA16(image) => thumbnail_with_alpha(&image),
        DynamicImage::ImageRgba16(image) => thumbnail_with_alpha(&image),
        opaque => opaque.thumbnail(SIDE, SIDE),
    };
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

// Expose premultiplied samples on demand to avoid another source-sized allocation.
// Multiplying alpha by the channel maximum keeps all four samples in the same range.
// A u32 holds the exact products even for 16-bit channels.
struct Premultiplied<'a, P: Pixel>(&'a ImageBuffer<P, Vec<P::Subpixel>>);

impl<P: Pixel> GenericImageView for Premultiplied<'_, P>
where
    P::Subpixel: Into<u32>,
{
    type Pixel = Rgba<u32>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let [red, green, blue, alpha] = self.0.get_pixel(x, y).to_rgba().0.map(Into::into);
        let max: u32 = P::Subpixel::DEFAULT_MAX_VALUE.into();
        Rgba([red * alpha, green * alpha, blue * alpha, max * alpha])
    }
}

fn thumbnail_with_alpha<P>(image: &ImageBuffer<P, Vec<P::Subpixel>>) -> DynamicImage
where
    P: Pixel,
    P::Subpixel: Into<u32>,
{
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    let fit = |dimension: u32| ((dimension * SIDE + longest / 2) / longest).max(1);
    let (width, height) = (fit(width), fit(height));
    let averaged = image::imageops::thumbnail(&Premultiplied(image), width, height);
    let max: u32 = P::Subpixel::DEFAULT_MAX_VALUE.into();
    let max_alpha = u64::from(max).pow(2);
    let straight = RgbaImage::from_fn(width, height, |x, y| {
        let [red, green, blue, alpha] = averaged.get_pixel(x, y).0.map(u64::from);
        let alpha8 = ((alpha * 255 + max_alpha / 2) / max_alpha) as u8;
        if alpha8 == 0 {
            return Rgba([0; 4]);
        }
        let [red, green, blue] =
            [red, green, blue].map(|channel| ((channel * 255 + alpha / 2) / alpha) as u8);
        Rgba([red, green, blue, alpha8])
    });
    DynamicImage::ImageRgba8(straight)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
        ExtendedColorType, ImageEncoder,
    };

    // TIFF header and one EXIF IFD entry: orientation 6 (rotate 90° clockwise).
    const ROTATE_90_EXIF: &[u8] =
        b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";
    const PROGRESSIVE_JPEG: &[u8] = include_bytes!("../tests/fixtures/thumbnail-progressive.jpg");

    fn two_color_jpeg(exif: &[u8]) -> Vec<u8> {
        let row = [[255, 0, 0]; 16]
            .into_iter()
            .chain([[0, 0, 255]; 16])
            .flatten()
            .collect::<Vec<_>>();
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        encoder
            .write_image(&row.repeat(16), 32, 16, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    fn assert_primary_color(pixel: Rgba<u8>, channel: usize) {
        assert_eq!(pixel[3], 255);
        for (index, &value) in pixel.0[..3].iter().enumerate() {
            assert!(if index == channel {
                value >= 250
            } else {
                value <= 5
            });
        }
    }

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
        let color = [121, 61, 31, 128];
        for (width, height) in [(192, 96), (96, 192), (8, 4), (4, 8)] {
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
    fn resizes_rgba_without_blending_hidden_colors() {
        let pixels = [255, 0, 0, 255, 0, 0, 255, 0].repeat(96 * 96);
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&pixels, 192, 96, ExtendedColorType::Rgba8)
            .unwrap();
        let output = RgbaImage::from_raw(SIDE, SIDE, extract(&bytes).unwrap()).unwrap();
        assert_eq!(output.get_pixel(0, 48).0, [255, 0, 0, 128]);
        assert_eq!(output.get_pixel(95, 48).0, [255, 0, 0, 128]);
    }

    #[test]
    fn resizes_rgba16_and_grayscale_alpha_with_straight_output() {
        for (color_type, samples, expected) in [
            (ExtendedColorType::La8, vec![61, 128], [61, 61, 61, 128]),
            (
                ExtendedColorType::La16,
                vec![61, 61, 128, 128],
                [61, 61, 61, 128],
            ),
            (
                ExtendedColorType::Rgba16,
                vec![121, 121, 61, 61, 31, 31, 128, 128],
                [121, 61, 31, 128],
            ),
        ] {
            let mut bytes = Vec::new();
            PngEncoder::new(&mut bytes)
                .write_image(&samples, 1, 1, color_type)
                .unwrap();
            let output = extract(&bytes).unwrap();
            assert!(output
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == expected));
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
    fn fits_baseline_and_progressive_jpeg() {
        let baseline = two_color_jpeg(&[]);
        for input in [&baseline[..], PROGRESSIVE_JPEG] {
            let tile = RgbaImage::from_raw(SIDE, SIDE, extract(input).unwrap()).unwrap();
            assert_eq!(tile.get_pixel(48, 23).0, [0; 4]);
            assert_primary_color(*tile.get_pixel(8, 48), 0);
            assert_primary_color(*tile.get_pixel(88, 48), 2);
        }
    }

    #[test]
    fn honors_jpeg_exif_orientation() {
        let tile = extract(&two_color_jpeg(ROTATE_90_EXIF)).unwrap();
        let tile = RgbaImage::from_raw(SIDE, SIDE, tile).unwrap();
        assert_eq!(tile.get_pixel(23, 48).0, [0; 4]);
        assert_primary_color(*tile.get_pixel(48, 8), 0);
        assert_primary_color(*tile.get_pixel(48, 88), 2);
    }

    #[test]
    fn rejects_invalid_truncated_and_oversized_jpeg() {
        assert!(extract(b"\xff\xd8\xff malformed").is_none());
        assert!(extract(&PROGRESSIVE_JPEG[..100]).is_none());

        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .write_image(
                &vec![0; MAX_DIMENSION as usize + 1],
                MAX_DIMENSION + 1,
                1,
                ExtendedColorType::L8,
            )
            .unwrap();
        assert!(extract(&bytes).is_none());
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
