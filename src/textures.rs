use p2l_runtime::ffi;
use p2l_runtime::png;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::ptr;

/// A decoded texture page ready for GPU upload (straight RGBA8).
pub struct DecodedPage {
    pub width: u32,
    pub height: u32,
    pub rgba_straight: Vec<u8>,
}

enum PageSource {
    EmbeddedPng(Vec<u8>),
    ExternalFile(PathBuf),
    Unsupported,
}

/// Extracts and decodes all texture pages for `rig` in parallel using `std::thread::scope`.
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
                let slice = unsafe { std::slice::from_raw_parts(data, len) };
                PageSource::EmbeddedPng(slice.to_vec())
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

fn decode_single(src: &PageSource) -> Option<DecodedPage> {
    let bytes_owned;
    let bytes: &[u8] = match src {
        PageSource::EmbeddedPng(b) => b.as_slice(),
        PageSource::ExternalFile(path) => {
            bytes_owned = std::fs::read(path).ok()?;
            bytes_owned.as_slice()
        }
        PageSource::Unsupported => return None,
    };

    let image = png::decode(bytes)?;
    Some(DecodedPage {
        width: image.width,
        height: image.height,
        rgba_straight: image.rgba,
    })
}
