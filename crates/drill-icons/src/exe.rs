//! The PE and ICNS guest receives only a bounded snapshot and has no host imports.
use crate::RGBA_BYTES;
use wasmi::{Linker, Module, Store, StoreLimits};

const PE_FUEL: u64 = 80_000_000;
// Some ICNS files contain only a 1024px PNG. Inflating and resizing the
// single frame in LM Studio's icon used 328 million fuel on the shipped guest.
const ICNS_FUEL: u64 = 400_000_000;
const GIF_FUEL: u64 = 6_000_000_000;
// A 12.6 MP RGBA PNG used 4.31 billion fuel on the bundled decoder.
const PNG_THUMBNAIL_FUEL: u64 = 6_000_000_000;
// A 15.9 MP progressive JPEG used 13.23 billion fuel.
const JPEG_THUMBNAIL_FUEL: u64 = 16_000_000_000;
pub(super) const THUMBNAIL_BYTES: usize = 96 * 96 * 4;

pub(super) struct Decoder {
    module: Module,
}
impl Decoder {
    pub(super) fn new() -> Option<Self> {
        let module = crate::compile_guest(include_bytes!("../../../src/assets/exe-icon.wasm"))?;
        // The fixed decoder must not receive filesystem, process, network, or any other host imports.
        if module.imports().next().is_some() {
            return None;
        }
        Some(Self { module })
    }
    pub(super) fn decode(&self, bytes: &[u8], export: &'static str) -> Option<Vec<u8>> {
        let (memory_limit, fuel) = match export {
            "decode_gif" => (128 << 20, GIF_FUEL),
            "decode_thumbnail" if bytes.starts_with(&[0xff, 0xd8, 0xff]) => {
                (160 << 20, JPEG_THUMBNAIL_FUEL)
            }
            "decode_thumbnail" => (160 << 20, PNG_THUMBNAIL_FUEL),
            "decode_icns" => (64 << 20, ICNS_FUEL),
            _ => (64 << 20, PE_FUEL),
        };
        let limits = crate::guest_limits(memory_limit);
        let mut store = Store::new(self.module.engine(), limits);
        store.limiter(|limits: &mut StoreLimits| limits);
        store.set_fuel(fuel).ok()?;
        let linker = Linker::new(self.module.engine());
        let instance = linker
            .instantiate_and_start(&mut store, &self.module)
            .ok()?;
        let memory = instance.get_memory(&store, "memory")?;
        let allocate = instance
            .get_typed_func::<u32, u32>(&store, "allocate")
            .ok()?;
        let decode = instance
            .get_typed_func::<(u32, u32), u32>(&store, export)
            .ok()?;
        let len = u32::try_from(bytes.len()).ok()?;
        let input = allocate.call(&mut store, len).ok()?;
        memory.write(&mut store, input as usize, bytes).ok()?;
        let output = decode.call(&mut store, (input, len)).ok()?;
        if output == 0 {
            return None;
        }
        let length = if export == "decode_gif" {
            let mut header = [0; 4];
            memory.read(&store, output as usize, &mut header).ok()?;
            let frames = u32::from_le_bytes(header) as usize;
            if !(1..=crate::GIF_MAX_FRAMES).contains(&frames) {
                return None;
            }
            8 + frames * (4 + RGBA_BYTES)
        } else if export == "decode_thumbnail" {
            THUMBNAIL_BYTES
        } else {
            RGBA_BYTES
        };
        let mut pixels = vec![0; length];
        memory.read(&store, output as usize, &mut pixels).ok()?;
        Some(pixels)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_input_is_rejected_and_decoder_has_no_imports() {
        let decoder = Decoder::new().expect("decoder must instantiate");
        assert!(decoder.decode(b"MZ not an executable", "decode").is_none());
    }
    #[test]
    fn extracts_pe32_and_pe64_icons_inside_the_guest() {
        let decoder = Decoder::new().expect("decoder must instantiate");
        for fixture in [
            &include_bytes!("../../../tools/exe-icon-wasm/tests/fixtures/icon-pe32.exe")[..],
            &include_bytes!("../../../tools/exe-icon-wasm/tests/fixtures/icon-pe64.exe")[..],
        ] {
            let pixels = decoder
                .decode(fixture, "decode")
                .expect("valid embedded icon");
            assert_eq!(pixels.len(), RGBA_BYTES);
            assert_eq!(&pixels[..4], &[0, 255, 0, 255]);
        }
    }

    #[test]
    fn decodes_an_icns_with_only_a_1024_pixel_frame() {
        let png = include_bytes!("../../../src/assets/drill-macos.png");
        let mut icon = b"icns".to_vec();
        icon.extend_from_slice(&((16 + png.len()) as u32).to_be_bytes());
        icon.extend_from_slice(b"ic10");
        icon.extend_from_slice(&((8 + png.len()) as u32).to_be_bytes());
        icon.extend_from_slice(png);

        let decoder = Decoder::new().unwrap();
        let pixels = decoder.decode(&icon, "decode_icns").expect("1024 px ICNS");
        assert_eq!(pixels.len(), RGBA_BYTES);
        assert!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0));
    }

    #[test]
    fn snapshots_decode_to_a_fixed_thumbnail_inside_the_guest() {
        let decoder = Decoder::new().unwrap();
        for bytes in [
            &include_bytes!("../../../src/assets/drill-macos.png")[..],
            &include_bytes!(
                "../../../tools/exe-icon-wasm/tests/fixtures/thumbnail-progressive.jpg"
            )[..],
        ] {
            let result = decoder.decode(bytes, "decode_thumbnail").unwrap();
            assert_eq!(result.len(), THUMBNAIL_BYTES);
            assert!(result.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0));
            assert!(decoder.decode(&bytes[..100], "decode_thumbnail").is_none());
        }
    }

    #[test]
    fn malformed_resource_headers_do_not_escape_or_crash_decoder() {
        let decoder = Decoder::new().expect("decoder must instantiate");
        let fixture = include_bytes!("../../../tools/exe-icon-wasm/tests/fixtures/icon-pe32.exe");
        for offset in [0x3c, 0x80, 0x100, 0x200, 0x400, 0x800] {
            let mut input = fixture.to_vec();
            for byte in &mut input[offset..offset + 4] {
                *byte = 0xff;
            }
            if let Some(pixels) = decoder.decode(&input, "decode") {
                assert_eq!(pixels.len(), RGBA_BYTES);
            }
        }
    }
}
