use p2l_runtime::ffi;
use p2l_runtime::png;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::ptr;

/// A decoded texture page ready for zero-copy GPU upload (premultiplied BGRA8).
pub struct DecodedPage {
    pub width: u32,
    pub height: u32,
    pub bgra_premul: Vec<u8>,
}

enum PageSource<'a> {
    EmbeddedPng(&'a [u8]),
    ExternalFile(PathBuf),
    Unsupported,
}

/// Extracts and decodes all texture pages for `rig` in parallel using `std::thread::scope`,
/// converting directly into premultiplied BGRA8 on worker threads so GPU upload is zero-copy.
pub fn decode_rig_textures(rig: *const ffi::Handle, base_dir: Option<&Path>) -> Vec<Option<DecodedPage>> {
    let count = unsafe { ffi::p2l_texture_count(rig) };
    if count == 0 {
        return Vec::new();
    }

    let mut sources = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut kind: i32 = -1;
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let mut data: *const u8 = ptr::null();
        let mut len: usize = 0;
        let uri_ptr = unsafe { ffi::p2l_texture_info(rig, i, &mut kind, &mut w, &mut h, &mut data, &mut len) };
        let uri = if uri_ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(uri_ptr) }.to_string_lossy().into_owned()
        };

        let src = match kind {
            0 if !data.is_null() && len > 0 => {
                // Safety: `rig` remains alive and immutable for the entire duration of `std::thread::scope`.
                let slice = unsafe { std::slice::from_raw_parts(data, len) };
                PageSource::EmbeddedPng(slice)
            }
            2 if !uri.is_empty() => {
                let path = match base_dir {
                    Some(dir) => dir.join(&uri),
                    None => PathBuf::from(&uri),
                };
                PageSource::ExternalFile(path)
            }
            _ => PageSource::Unsupported,
        };
        sources.push(src);
    }

    if sources.len() == 1 {
        return vec![decode_single(&sources[0])];
    }

    std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| scope.spawn(move || decode_single(src)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().ok().flatten())
            .collect()
    })
}

fn decode_single(src: &PageSource<'_>) -> Option<DecodedPage> {
    let bytes_owned;
    let bytes: &[u8] = match src {
        PageSource::EmbeddedPng(b) => b,
        PageSource::ExternalFile(path) => {
            bytes_owned = std::fs::read(path).ok()?;
            bytes_owned.as_slice()
        }
        PageSource::Unsupported => return None,
    };

    let mut image = png::decode(bytes)?;
    rgba_to_bgra_premul_in_place(&mut image.rgba);
    Some(DecodedPage {
        width: image.width,
        height: image.height,
        bgra_premul: image.rgba,
    })
}

/// Exact integer premultiplication `(c * a + 127) / 255` without division or branches so LLVM
/// auto-vectorizes across pixels.
#[inline(always)]
fn premul_u8(c: u32, a: u32) -> u8 {
    let t = c * a + 128;
    ((t + (t >> 8)) >> 8) as u8
}

fn rgba_to_bgra_premul_in_place(pixels: &mut [u8]) {
    for px in pixels.chunks_exact_mut(4) {
        let r = px[0] as u32;
        let g = px[1] as u32;
        let b = px[2] as u32;
        let a = px[3] as u32;
        px[0] = premul_u8(b, a);
        px[1] = premul_u8(g, a);
        px[2] = premul_u8(r, a);
    }
}

#[cfg(test)]
mod tests {
    use super::{premul_u8, rgba_to_bgra_premul_in_place};

    #[test]
    fn premul_u8_matches_exact_rounded_division_for_all_inputs() {
        for a in 0..=255u32 {
            for c in 0..=255u32 {
                let expected = ((c * a + 127) / 255) as u8;
                assert_eq!(premul_u8(c, a), expected, "mismatch at c={c}, a={a}");
            }
        }
    }

    #[test]
    fn rgba_to_bgra_swizzles_and_premultiplies_in_place() {
        let mut px = vec![
            200, 100, 50, 255, // opaque
            200, 100, 50, 0,   // fully transparent
            255, 128, 64, 128, // semi-transparent
        ];
        rgba_to_bgra_premul_in_place(&mut px);
        assert_eq!(&px[0..4], &[50, 100, 200, 255]);
        assert_eq!(&px[4..8], &[0, 0, 0, 0]);
        assert_eq!(&px[8..12], &[32, 64, 128, 128]);
    }
}
