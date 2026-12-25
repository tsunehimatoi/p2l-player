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

/// Estimates GPU VRAM bytes occupied by `pages` including the mipmap chain (`~1.33×` L0).
pub fn estimate_pages_vram_bytes(pages: &[Option<DecodedPage>]) -> usize {
    pages
        .iter()
        .flatten()
        .map(|p| {
            let l0 = (p.width as usize)
                .saturating_mul(p.height as usize)
                .saturating_mul(4);
            l0.saturating_add(l0 / 3)
        })
        .sum()
}

/// Extracts and decodes all texture pages for `rig` in parallel using `std::thread::scope`,
/// converting directly into premultiplied BGRA8 on worker threads so GPU upload is zero-copy.
/// Optionally downsamples pages by exact 2×2 premultiplied halving passes until
/// `max(width, height) <= max_dim`.
pub fn decode_rig_textures_capped(
    rig: *const ffi::Handle,
    base_dir: Option<&Path>,
    max_dim: Option<u32>,
) -> Vec<Option<DecodedPage>> {
    decode_rig_textures_ex(rig, base_dir, max_dim, true, &|| true).unwrap_or_default()
}

/// Extended texture decoder supporting optional single-thread page decoding (to avoid thread
/// oversubscription inside a multi-worker grid pool) and early cancellation via `still_needed`.
/// Returns `None` if cancelled before completing all pages.
pub fn decode_rig_textures_ex(
    rig: *const ffi::Handle,
    base_dir: Option<&Path>,
    max_dim: Option<u32>,
    parallel_pages: bool,
    still_needed: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<Option<DecodedPage>>> {
    if !still_needed() {
        return None;
    }
    let count = unsafe { ffi::p2l_texture_count(rig) };
    if count == 0 {
        return Some(Vec::new());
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
                // Safety: `rig` remains alive and immutable for the entire duration of this function.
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

    if !parallel_pages || sources.len() == 1 {
        let mut out = Vec::with_capacity(sources.len());
        for src in &sources {
            if !still_needed() {
                return None;
            }
            out.push(decode_single(src, max_dim));
        }
        return Some(out);
    }

    let pages = std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| {
                scope.spawn(move || {
                    if !still_needed() {
                        return None;
                    }
                    Some(decode_single(src, max_dim))
                })
            })
            .collect();
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            match h.join().ok().flatten() {
                Some(page) => out.push(page),
                None => return None,
            }
        }
        Some(out)
    });
    pages
}

fn decode_single(src: &PageSource<'_>, max_dim: Option<u32>) -> Option<DecodedPage> {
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
    let mut w = image.width;
    let mut h = image.height;
    let mut pixels = image.rgba;
    if let Some(limit) = max_dim.filter(|&l| l > 0) {
        while (w > limit || h > limit) && (w > 1 || h > 1) {
            let (nw, nh, next) = downsample_half_bgra_premul(&pixels, w, h);
            w = nw;
            h = nh;
            pixels = next;
        }
    }
    Some(DecodedPage {
        width: w,
        height: h,
        bgra_premul: pixels,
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

/// 2×2 box-filter downsampling on premultiplied BGRA8 pixels (exact, halo-free, auto-vectorized).
pub(crate) fn downsample_half_bgra_premul(src: &[u8], w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let pw = w as usize;
    let ph = h as usize;
    let nw = (pw / 2).max(1);
    let nh = (ph / 2).max(1);
    let mut dst = vec![0u8; nw * nh * 4];

    if pw == nw * 2 && ph == nh * 2 {
        let src_stride = pw * 4;
        let dst_stride = nw * 4;
        for (y, dst_row) in dst.chunks_exact_mut(dst_stride).enumerate() {
            let r0 = &src[(y * 2) * src_stride..(y * 2 + 1) * src_stride];
            let r1 = &src[(y * 2 + 1) * src_stride..(y * 2 + 2) * src_stride];
            for ((out, p0), p1) in dst_row
                .chunks_exact_mut(4)
                .zip(r0.chunks_exact(8))
                .zip(r1.chunks_exact(8))
            {
                out[0] = ((p0[0] as u16 + p0[4] as u16 + p1[0] as u16 + p1[4] as u16 + 2) >> 2) as u8;
                out[1] = ((p0[1] as u16 + p0[5] as u16 + p1[1] as u16 + p1[5] as u16 + 2) >> 2) as u8;
                out[2] = ((p0[2] as u16 + p0[6] as u16 + p1[2] as u16 + p1[6] as u16 + 2) >> 2) as u8;
                out[3] = ((p0[3] as u16 + p0[7] as u16 + p1[3] as u16 + p1[7] as u16 + 2) >> 2) as u8;
            }
        }
    } else {
        for y in 0..nh {
            let sy0 = (y * 2).min(ph - 1);
            let sy1 = (y * 2 + 1).min(ph - 1);
            let r0 = &src[sy0 * pw * 4..(sy0 + 1) * pw * 4];
            let r1 = &src[sy1 * pw * 4..(sy1 + 1) * pw * 4];
            let dst_row = &mut dst[y * nw * 4..(y + 1) * nw * 4];
            for x in 0..nw {
                let sx0 = (x * 2).min(pw - 1) * 4;
                let sx1 = (x * 2 + 1).min(pw - 1) * 4;
                let out = &mut dst_row[x * 4..x * 4 + 4];
                for c in 0..4 {
                    let s = r0[sx0 + c] as u16
                        + r0[sx1 + c] as u16
                        + r1[sx0 + c] as u16
                        + r1[sx1 + c] as u16;
                    out[c] = ((s + 2) >> 2) as u8;
                }
            }
        }
    }
    (nw as u32, nh as u32, dst)
}

#[cfg(test)]
mod tests {
    use super::{downsample_half_bgra_premul, premul_u8, rgba_to_bgra_premul_in_place};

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

    #[test]
    fn downsample_half_averages_2x2_blocks_cleanly() {
        // 4x2 image: left 2x2 block is [40,80,120,200], right 2x2 block is [0,0,0,0].
        let mut src = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..2 {
                let off = (y * 4 + x) * 4;
                src[off..off + 4].copy_from_slice(&[40, 80, 120, 200]);
            }
        }
        let (nw, nh, dst) = downsample_half_bgra_premul(&src, 4, 2);
        assert_eq!((nw, nh), (2, 1));
        assert_eq!(&dst[0..4], &[40, 80, 120, 200]);
        assert_eq!(&dst[4..8], &[0, 0, 0, 0]);
    }
}
