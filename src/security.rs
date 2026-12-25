//! Cross-platform filesystem security primitives, safe file-manager reveal, and bounded
//! model file metadata inspection for `p2l-player`.
//!
//! Defends against CVE-class vulnerabilities:
//! - Path traversal (`../`, rooted/drive-letter overrides, mixed slashes)
//! - Symlink & Windows NTFS junction / reparse-point escape
//! - SMB/UNC NTLM credential leak (`\\server\share`, `//server/share`, `\\?\UNC\...`)
//! - Windows device & namespace abuse (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`,
//!   `\\.\...`, `\??\...`)
//! - NTFS Alternate Data Streams (`file.png:secret`, `file.png:$DATA`)
//! - Command & argument injection in OS file-manager reveal (no shell invocation)

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Hard caps for `collect_model_file_info` directory scan so huge folders always stay < 5 ms.
const INFO_SCAN_MAX_ENTRIES: usize = 512;
const INFO_SCAN_MAX_DEPTH: usize = 3;
const INFO_SCAN_MAX_DURATION: Duration = Duration::from_millis(4);

#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_REPARSE_POINT_MASK: u32 = 0x0000_0400;

/// Metadata summary gathered safely for the Independent Inspector Window's File Info tab.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct ModelFileInfo {
    /// Model file basename (e.g. `"hiyori.model3.json"`).
    pub file_name: String,
    /// Display-clean canonical path (strips local `\\?\` verbatim prefix on Windows).
    pub canonical_path: PathBuf,
    /// Display-clean parent directory path.
    pub parent_dir: PathBuf,
    /// Parent folder basename (e.g. `"hiyori_pro"`).
    pub parent_folder_name: String,
    /// Short format badge (`"model3"`, `"p2lrt"`, `"moc3"`, `"qdp"`, or extension).
    pub format_badge: String,
    /// Size of the model entry file in bytes.
    pub file_size_bytes: u64,
    /// Last-modified timestamp as Unix epoch seconds (`0` if unavailable).
    pub modified_unix_secs: i64,
    /// Total regular files counted in the model's folder (bounded scan, no symlinks).
    pub folder_file_count: usize,
    /// Total bytes of regular files in the model's folder (bounded scan).
    pub folder_total_bytes: u64,
    /// `true` if the bounded folder scan hit the entry/depth/time cap.
    pub folder_scan_capped: bool,
    /// Sibling texture files (`.png`, `.webp`, `.jpg`, `.jpeg`, `.ktx2`, `.dds`).
    pub sibling_texture_count: usize,
    /// Sibling motion files (`.motion3.json`, `.mtn`).
    pub sibling_motion_count: usize,
    /// Sibling expression files (`.exp3.json`, `.exp.json`).
    pub sibling_expression_count: usize,
    /// Populated if the path failed security validation or could not be inspected.
    pub error: Option<String>,
}

/// Returns `true` if `meta` represents a symlink (all platforms) or a Windows reparse point
/// (symlinks, NTFS directory junctions, mount points, AppExecLinks, etc.).
#[inline]
pub fn metadata_is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT_MASK) != 0 {
            return true;
        }
    }
    false
}

/// Checks via `symlink_metadata` (never follows symlinks) whether `path` is a symlink or
/// Windows reparse point.
pub fn is_symlink_or_reparse(path: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(metadata_is_symlink_or_reparse(&meta))
}

/// Returns `true` if `s` contains NUL or any Unicode/ASCII control character.
#[inline]
fn has_control_or_nul(s: &str) -> bool {
    s.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7F) || s.chars().any(char::is_control)
}

/// Checks an `OsStr` for NUL or ASCII control characters without losing raw byte/wide info.
fn os_str_has_control_or_nul(s: &OsStr) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide()
            .any(|u| u == 0 || u < 0x20 || u == 0x7F || (0x80..=0x9F).contains(&u))
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::ffi::OsStrExt;
        if s.as_bytes().iter().any(|&b| b == 0 || b < 0x20 || b == 0x7F) {
            return true;
        }
        s.to_str().is_some_and(|t| t.chars().any(char::is_control))
    }
}

/// Returns `true` if a path component matches a Windows reserved DOS device name
/// (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`, `CONIN$`, `CONOUT$`, `CLOCK$`),
/// accounting for case-insensitivity, extensions (`CON.png`), and trailing dots/spaces (`NUL .`).
pub fn is_windows_reserved_name(component: &str) -> bool {
    let trimmed = component.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return false;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let stem_trimmed = stem.trim_end_matches(' ');
    if stem_trimmed.eq_ignore_ascii_case("CON")
        || stem_trimmed.eq_ignore_ascii_case("PRN")
        || stem_trimmed.eq_ignore_ascii_case("AUX")
        || stem_trimmed.eq_ignore_ascii_case("NUL")
        || stem_trimmed.eq_ignore_ascii_case("CONIN$")
        || stem_trimmed.eq_ignore_ascii_case("CONOUT$")
        || stem_trimmed.eq_ignore_ascii_case("CLOCK$")
    {
        return true;
    }
    let bytes = stem_trimmed.as_bytes();
    if bytes.len() == 4 {
        let prefix = &bytes[0..3];
        let digit = bytes[3];
        if (prefix.eq_ignore_ascii_case(b"COM") || prefix.eq_ignore_ascii_case(b"LPT"))
            && (b'0'..=b'9').contains(&digit)
        {
            return true;
        }
    }
    // Windows also treats Unicode superscript digits ¹ ² ³ in COM¹/LPT¹ as device aliases.
    let mut chars = stem_trimmed.chars();
    if let (Some(c0), Some(c1), Some(c2), Some(c3), None) = (
        chars.next(),
        chars.next(),
        chars.next(),
        chars.next(),
        chars.next(),
    ) {
        let p = [
            c0.to_ascii_uppercase(),
            c1.to_ascii_uppercase(),
            c2.to_ascii_uppercase(),
        ];
        if (p == ['C', 'O', 'M'] || p == ['L', 'P', 'T'])
            && matches!(c3, '\u{00B9}' | '\u{00B2}' | '\u{00B3}')
        {
            return true;
        }
    }
    false
}

/// Returns `true` if a raw path string looks like a UNC share or Windows kernel/device namespace.
fn is_unc_or_device_raw(raw: &str) -> bool {
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        // Allow ONLY local verbatim drive paths `\\?\X:\...` (reject `\\?\UNC\...`, `\\.\...`,
        // `\\?\GLOBALROOT\...`, `\\?\Pipe\...`, `\\server\share`, `//server/share`).
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            let b = rest.as_bytes();
            let is_local_drive = b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && (b[2] == b'\\' || b[2] == b'/');
            return !is_local_drive;
        }
        return true;
    }
    if raw.starts_with(r"\??\") || raw.starts_with("/??/") {
        return true;
    }
    false
}

/// Asset role governing strict allowlisted extensions when a Live2D manifest references a
/// bounded sibling folder (up to 2 `..` parent levels, e.g. `../LiveroiD_A-Y02/blush.exp3.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live2dAssetRole {
    /// `.moc3`
    Moc,
    /// `.png`, `.jpg`, `.jpeg`, `.webp`
    Texture,
    /// `.json` (`.pose3.json`, `.physics3.json`, `.cdi3.json`, `.userdata3.json`,
    /// `.exp3.json`, `.motion3.json`)
    JsonSidecar,
    /// `.wav`, `.mp3`, `.ogg`
    Sound,
}

impl Live2dAssetRole {
    /// Returns `true` if `file_name` ends with a strictly allowlisted Live2D extension for `self`.
    pub fn allows_filename(self, file_name: &str) -> bool {
        let lower = file_name.to_ascii_lowercase();
        match self {
            Self::Moc => lower.ends_with(".moc3"),
            Self::Texture => {
                lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".webp")
            }
            Self::JsonSidecar => lower.ends_with(".json"),
            Self::Sound => {
                lower.ends_with(".wav") || lower.ends_with(".mp3") || lower.ends_with(".ogg")
            }
        }
    }
}

/// Maximum parent `..` ascent levels allowed for bounded sibling Live2D package references
/// (e.g. `../LiveroiD_A-Y02/blush.exp3.json` or `../../shared/textures/texture_00.png`).
const MAX_SIBLING_ASCENT: usize = 2;

/// Minimum number of normal path components below drive/filesystem root required for an ancestor
/// package root when ascending via `..` (strictly non-root, e.g. `D:\collection\live2d\...`).
const MIN_PACKAGE_ROOT_DEPTH: usize = 2;

/// Strips the Windows `\\?\` verbatim prefix from standard local drive paths
/// (`\\?\D:\foo\bar` -> `D:\foo\bar`) for clean UI display, clipboard copy, and child-process args.
/// Leaves UNC (`\\?\UNC\...`), device (`\\.\...`), and non-Windows paths untouched.
pub fn clean_display_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        let is_local_drive = b.len() >= 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/');
        if is_local_drive {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Alias for [`clean_display_path`] kept for existing callers.
#[inline]
#[allow(dead_code)]
pub fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    clean_display_path(path)
}

/// Returns `true` if `ancestor_root` is too shallow (< 2 normal components below drive/root) or
/// points inside an OS system directory (`Windows`, `System32`, `etc`, `proc`, `sys`, `dev`, etc.).
fn is_disallowed_package_root(ancestor_root: &Path) -> bool {
    let cleaned = clean_display_path(ancestor_root);
    let normals: Vec<String> = cleaned
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();

    if normals.len() < MIN_PACKAGE_ROOT_DEPTH {
        return true;
    }

    // Never allow OS root directories at top level.
    let first = normals[0].as_str();
    if matches!(
        first,
        "windows"
            | "winnt"
            | "system32"
            | "syswow64"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "boot"
            | "recovery"
            | "$recycle.bin"
            | "system volume information"
            | "etc"
            | "proc"
            | "sys"
            | "dev"
            | "sbin"
            | "bin"
            | "usr"
            | "lib"
            | "lib64"
            | "root"
            | "system"
    ) {
        return true;
    }

    // Also reject nested `system32` / `syswow64` anywhere in the ancestor chain.
    if normals
        .iter()
        .any(|c| matches!(c.as_str(), "system32" | "syswow64"))
    {
        return true;
    }

    false
}

/// Validates and resolves a relative asset path `rel` strictly inside `base_dir` (zero `..`
/// ascent outside `base_dir`). The target file MUST exist as a regular file.
///
/// Rejects:
/// - Empty paths, NUL bytes, and control characters
/// - UNC paths (`\\server\share`, `//server/share`) and rooted/absolute paths (`/etc/...`, `\...`)
/// - Windows drive letters (`C:\...`, `C:foo`) and NTFS Alternate Data Streams (`tex.png:secret`)
/// - `..` parent traversal escaping `base_dir`
/// - Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`)
/// - Symlink and Windows junction / reparse-point components anywhere under `base_dir`
/// - Non-regular target files (directories, FIFOs, sockets, devices)
/// - Any canonical target escaping canonical `base_dir`
#[allow(dead_code)]
pub fn validate_contained_rel_path(base_dir: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_rel_path_inner(base_dir, rel, false, 0, None)?
        .ok_or_else(|| "asset file not found".to_string())
}

/// Validates and resolves a required Live2D asset path (`Moc` or `Texture`) relative to `base_dir`,
/// permitting bounded sibling package ascent (`..` up to 2 levels, e.g. `../textures/texture_00.png`)
/// ONLY when the ancestor package root is non-root & non-OS, the filename matches `role`'s strict
/// Live2D extension allowlist, and zero symlinks/reparse points/UNC/ADS/reserved names are present.
pub fn validate_live2d_asset_rel_path(
    base_dir: &Path,
    rel: &str,
    role: Live2dAssetRole,
) -> Result<PathBuf, String> {
    let canon_base = canonicalize_base_dir(base_dir)?;
    validate_live2d_asset_rel_path_from_canon(&canon_base, rel, role)
}

/// Fast variant of [`validate_live2d_asset_rel_path`] that reuses a pre-canonicalized `canon_base`,
/// avoiding redundant `canonicalize(base_dir)` syscalls when validating multiple manifest assets.
pub fn validate_live2d_asset_rel_path_from_canon(
    canon_base: &Path,
    rel: &str,
    role: Live2dAssetRole,
) -> Result<PathBuf, String> {
    validate_rel_path_from_canon(canon_base, rel, false, MAX_SIBLING_ASCENT, Some(role))?
        .ok_or_else(|| "asset file not found".to_string())
}

/// Fast variant of [`validate_optional_live2d_asset_rel_path`] reusing a pre-canonicalized `canon_base`.
pub fn validate_optional_live2d_asset_rel_path_from_canon(
    canon_base: &Path,
    rel: &str,
    role: Live2dAssetRole,
) -> Result<Option<PathBuf>, String> {
    validate_rel_path_from_canon(canon_base, rel, true, MAX_SIBLING_ASCENT, Some(role))
}

/// Canonicalizes `base_dir` and verifies it is a directory (used once per manifest before calling
/// `*_from_canon` validators).
pub fn canonicalize_base_dir(base_dir: &Path) -> Result<PathBuf, String> {
    let canon_base = fs::canonicalize(base_dir)
        .map_err(|e| format!("failed to canonicalize base directory: {e}"))?;
    let base_meta = fs::metadata(&canon_base)
        .map_err(|e| format!("failed to stat base directory: {e}"))?;
    if !base_meta.is_dir() {
        return Err("base path is not a directory".into());
    }
    Ok(canon_base)
}

/// Zero-syscall syntactic security validator for unopened sidecar paths in `.model3.json`
/// (e.g. hundreds/thousands of motion/sound/expression entries that Grid View never opens).
///
/// Rejects NUL/control chars, UNC/rooted paths, drive letters & NTFS ADS (`:`), Windows reserved
/// device names, `..` exceeding `MAX_SIBLING_ASCENT` (2), disallowed extensions on sibling ascent,
/// and sibling ascent into root or OS system directories — all without a single disk syscall!
pub fn validate_rel_path_syntax_only(
    canon_base: &Path,
    rel: &str,
    role: Live2dAssetRole,
) -> Result<(), String> {
    let (ascent, _segments) = parse_rel_path_lexical(rel, MAX_SIBLING_ASCENT, Some(role))?;
    if ascent > 0 {
        let mut cur = canon_base;
        for _ in 0..ascent {
            cur = cur
                .parent()
                .ok_or_else(|| "path traversal ('..') escapes filesystem root".to_string())?;
        }
        if is_unc_or_device_raw(&cur.to_string_lossy()) || is_disallowed_package_root(cur) {
            return Err("path traversal ('..') escapes into root or OS system directory".into());
        }
    }
    Ok(())
}

/// Validates an optional Live2D sidecar path (`Pose`, `Physics`, `DisplayInfo`, `UserData`,
/// `Expressions[*].File`, `Motions[*][*].File`, `Motions[*][*].Sound`), permitting bounded sibling
/// package ascent (`..` up to 2 levels, e.g. `../LiveroiD_A-Y02/blush.exp3.json`) under strict
/// extension allowlisting, non-root/non-OS ancestor checks, and zero symlink/reparse-point traversal.
///
/// Returns `Ok(None)` ONLY when the path passes all security checks and simply does not exist on disk.
#[allow(dead_code)]
pub fn validate_optional_live2d_asset_rel_path(
    base_dir: &Path,
    rel: &str,
    role: Live2dAssetRole,
) -> Result<Option<PathBuf>, String> {
    let canon_base = canonicalize_base_dir(base_dir)?;
    validate_optional_live2d_asset_rel_path_from_canon(&canon_base, rel, role)
}

fn parse_rel_path_lexical<'a>(
    rel: &'a str,
    max_ascent: usize,
    role: Option<Live2dAssetRole>,
) -> Result<(usize, Vec<&'a str>), String> {
    if rel.is_empty() || rel.trim().is_empty() {
        return Err("empty relative path".into());
    }
    if has_control_or_nul(rel) {
        return Err("path contains NUL or control characters".into());
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err("rooted or UNC path is not allowed in relative asset reference".into());
    }
    if rel.ends_with('/') || rel.ends_with('\\') {
        return Err("relative file path must not end with a directory separator".into());
    }
    if rel.contains(':') {
        return Err("colon (drive letter or NTFS Alternate Data Stream) is not allowed".into());
    }

    let mut ascent: usize = 0;
    let mut segments: Vec<&'a str> = Vec::new();
    for seg in rel.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if segments.pop().is_none() {
                ascent += 1;
                if ascent > max_ascent {
                    return Err("path traversal ('..') escapes base directory".into());
                }
            }
            continue;
        }
        if is_windows_reserved_name(seg) {
            return Err(format!("reserved Windows device name rejected: {seg}"));
        }
        segments.push(seg);
    }

    if segments.is_empty() {
        return Err("relative path resolves to base directory itself".into());
    }

    // When ascending to a sibling folder (`ascent > 0`), enforce strict allowlisted Live2D asset
    // extensions BEFORE touching the filesystem so arbitrary non-Live2D files (`../secret.txt`,
    // `../.env`, `../hosts`, etc.) are always rejected.
    if ascent > 0 {
        let Some(r) = role else {
            return Err("path traversal ('..') escapes base directory".into());
        };
        let target_name = segments[segments.len() - 1];
        if !r.allows_filename(target_name) {
            return Err(format!(
                "path traversal ('..') rejected: disallowed extension for {r:?} asset: {target_name}"
            ));
        }
    }

    Ok((ascent, segments))
}

fn validate_rel_path_inner(
    base_dir: &Path,
    rel: &str,
    allow_missing: bool,
    max_ascent: usize,
    role: Option<Live2dAssetRole>,
) -> Result<Option<PathBuf>, String> {
    let canon_base = canonicalize_base_dir(base_dir)?;
    validate_rel_path_from_canon(&canon_base, rel, allow_missing, max_ascent, role)
}

fn validate_rel_path_from_canon(
    canon_base: &Path,
    rel: &str,
    allow_missing: bool,
    max_ascent: usize,
    role: Option<Live2dAssetRole>,
) -> Result<Option<PathBuf>, String> {
    let (ascent, segments) = parse_rel_path_lexical(rel, max_ascent, role)?;

    // Resolve bounded ancestor package root when `ascent > 0`, rejecting symlinks/reparse points,
    // filesystem/drive roots (< 2 normal components), and OS system directories.
    let package_root = if ascent == 0 {
        canon_base.to_path_buf()
    } else {
        let mut cur = canon_base.to_path_buf();
        for _ in 0..ascent {
            let cur_meta = fs::symlink_metadata(&cur)
                .map_err(|e| format!("cannot verify ancestor directory: {e}"))?;
            if metadata_is_symlink_or_reparse(&cur_meta) {
                return Err("symlink or Windows reparse point rejected during parent ascent".into());
            }
            let parent = cur
                .parent()
                .ok_or_else(|| "path traversal ('..') escapes filesystem root".to_string())?
                .to_path_buf();
            let parent_meta = fs::symlink_metadata(&parent)
                .map_err(|e| format!("cannot verify parent package directory: {e}"))?;
            if metadata_is_symlink_or_reparse(&parent_meta) || !parent_meta.file_type().is_dir() {
                return Err("symlink or non-directory ancestor rejected during parent ascent".into());
            }
            cur = parent;
        }
        let canon_root = fs::canonicalize(&cur)
            .map_err(|e| format!("failed to canonicalize ancestor package root: {e}"))?;
        if is_unc_or_device_raw(&canon_root.to_string_lossy())
            || is_disallowed_package_root(&canon_root)
        {
            return Err("path traversal ('..') escapes into root or OS system directory".into());
        }
        canon_root
    };

    // Walk component-by-component under `package_root`, rejecting any symlink or NTFS junction.
    let mut current = package_root.clone();
    let mut final_meta: Option<fs::Metadata> = None;
    for (idx, seg) in segments.iter().enumerate() {
        current.push(seg);
        let meta = match fs::symlink_metadata(&current) {
            Ok(m) => m,
            Err(e) if allow_missing && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(format!("asset path component inaccessible ({seg}): {e}"));
            }
        };
        if metadata_is_symlink_or_reparse(&meta) {
            return Err(format!(
                "symlink or Windows reparse point rejected in asset path: {seg}"
            ));
        }
        if idx + 1 < segments.len() {
            if !meta.file_type().is_dir() {
                return Err(format!("expected directory component: {seg}"));
            }
        } else {
            final_meta = Some(meta);
        }
    }

    let meta = final_meta.ok_or_else(|| "missing target file metadata".to_string())?;
    if !meta.file_type().is_file() {
        return Err("resolved asset target is not a regular file".into());
    }

    // Fast path: when `ascent == 0` and `segments.len() == 1`, `package_root` is already
    // canonicalized and `symlink_metadata` just proved this direct child is a regular non-symlink
    // file (impossible to escape `package_root`). Skip redundant `GetFinalPathNameByHandleW`.
    if ascent == 0 && segments.len() == 1 {
        if is_unc_or_device_raw(&current.to_string_lossy()) {
            return Err("target path resolved to UNC or device location".into());
        }
        return Ok(Some(current));
    }

    let canon_target = fs::canonicalize(&current)
        .map_err(|e| format!("failed to canonicalize target asset path: {e}"))?;
    if is_unc_or_device_raw(&canon_target.to_string_lossy()) {
        return Err("canonicalized target path resolved to UNC or device location".into());
    }
    if !canon_target.starts_with(&package_root) || canon_target == package_root {
        return Err("canonicalized target path escapes package boundary".into());
    }

    Ok(Some(canon_target))
}

/// Validates a user- or CLI-supplied local file/directory path before opening or revealing it.
///
/// Rejects:
/// - Empty paths, NUL bytes, and control characters
/// - UNC remote paths (`\\server\share`, `//server/share`, `\\?\UNC\...`)
/// - Windows kernel/device paths (`\\.\...`, `\??\...`) and reserved DOS device names
/// - NTFS Alternate Data Streams (`:` in any normal path component)
/// - Symlink / Windows reparse-point target files or directories
/// - Special non-file/non-dir handles (pipes, sockets, char/block devices)
pub fn validate_open_path(path: &Path) -> Result<PathBuf, String> {
    let os = path.as_os_str();
    if os.is_empty() {
        return Err("empty path".into());
    }
    if os_str_has_control_or_nul(os) {
        return Err("path contains NUL or control characters".into());
    }

    let lossy = path.to_string_lossy();
    if is_unc_or_device_raw(&lossy) {
        return Err("UNC remote path or Windows device path is not allowed".into());
    }

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => {
                use std::path::Prefix;
                match prefix.kind() {
                    Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
                    _ => {
                        return Err(
                            "UNC or Windows device namespace prefix is not allowed".into(),
                        );
                    }
                }
            }
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains(':') {
                    return Err(format!(
                        "colon (NTFS Alternate Data Stream) rejected in path component: {s}"
                    ));
                }
                if is_windows_reserved_name(&s) {
                    return Err(format!("reserved Windows device name rejected: {s}"));
                }
            }
            Component::RootDir | Component::CurDir | Component::ParentDir => {}
        }
    }

    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot inspect path metadata: {e}"))?;
    if metadata_is_symlink_or_reparse(&meta) {
        return Err("symlink or Windows reparse point target is not allowed".into());
    }
    let ft = meta.file_type();
    if !ft.is_file() && !ft.is_dir() {
        return Err("target is neither a regular file nor a directory".into());
    }

    let canon = fs::canonicalize(path)
        .map_err(|e| format!("failed to canonicalize path: {e}"))?;
    let canon_lossy = canon.to_string_lossy();
    if is_unc_or_device_raw(&canon_lossy) {
        return Err("canonicalized path resolved to a UNC or device location".into());
    }
    let canon_meta = fs::symlink_metadata(&canon)
        .map_err(|e| format!("cannot verify canonicalized path: {e}"))?;
    if metadata_is_symlink_or_reparse(&canon_meta) {
        return Err("canonicalized target is a symlink or reparse point".into());
    }
    if !canon_meta.file_type().is_file() && !canon_meta.file_type().is_dir() {
        return Err("canonicalized target is not a regular file or directory".into());
    }

    Ok(canon)
}

/// Validates and builds the safe executable + OS argument vector for `reveal_in_file_manager`.
/// Never uses a shell (`cmd /C`, `sh -c`, etc.).
fn build_reveal_command_args(path: &Path) -> Result<(PathBuf, Vec<std::ffi::OsString>), String> {
    let canon = validate_open_path(path)?;
    let is_dir = fs::metadata(&canon)
        .map(|m| m.is_dir())
        .unwrap_or(false);

    #[cfg(target_os = "windows")]
    {
        let clean = strip_windows_verbatim_prefix(&canon);
        let clean_str = clean.to_string_lossy();
        if has_control_or_nul(&clean_str) || is_unc_or_device_raw(&clean_str) {
            return Err("refusing to pass unsafe path to Explorer".into());
        }
        // Resolve `%SystemRoot%\explorer.exe` to prevent current-working-directory EXE hijacking.
        let explorer = std::env::var_os("SystemRoot")
            .map(|sr| PathBuf::from(sr).join("explorer.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("explorer.exe"));
        let args = if is_dir {
            vec![clean.into_os_string()]
        } else {
            vec![
                std::ffi::OsString::from("/select,"),
                clean.into_os_string(),
            ]
        };
        Ok((explorer, args))
    }

    #[cfg(target_os = "macos")]
    {
        let open_bin = if Path::new("/usr/bin/open").is_file() {
            PathBuf::from("/usr/bin/open")
        } else {
            PathBuf::from("open")
        };
        let args = if is_dir {
            vec![std::ffi::OsString::from("--"), canon.into_os_string()]
        } else {
            vec![
                std::ffi::OsString::from("-R"),
                std::ffi::OsString::from("--"),
                canon.into_os_string(),
            ]
        };
        Ok((open_bin, args))
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let target_dir = if is_dir {
            canon
        } else {
            canon
                .parent()
                .ok_or_else(|| "file has no parent directory".to_string())?
                .to_path_buf()
        };
        if target_dir.to_string_lossy().starts_with('-') {
            return Err("refusing to pass option-like path to xdg-open".into());
        }
        Ok((PathBuf::from("xdg-open"), vec![target_dir.into_os_string()]))
    }
}

/// Safely opens the OS file manager at `path` (selecting the file on Windows & macOS, opening the
/// containing folder on Linux). Never invokes a shell; rejects control chars, UNC paths, devices,
/// and symlinks.
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    let (exe, args) = build_reveal_command_args(path)?;
    Command::new(&exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("failed to launch file manager ({}): {e}", exe.display()))?;
    Ok(())
}

/// Safely collects file size, modified timestamp, canonical path, parent folder summary, and
/// sibling Live2D asset counts for `path` (bounded scan guarantees < 5 ms even on huge folders).
pub fn collect_model_file_info(path: &Path) -> ModelFileInfo {
    let fallback_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let format_badge = detect_format_badge(&fallback_name);

    let canon = match validate_open_path(path) {
        Ok(c) => c,
        Err(err) => {
            return ModelFileInfo {
                file_name: fallback_name,
                canonical_path: clean_display_path(path),
                parent_dir: path.parent().map(clean_display_path).unwrap_or_default(),
                parent_folder_name: path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                format_badge,
                error: Some(err),
                ..ModelFileInfo::default()
            };
        }
    };

    let display_path = clean_display_path(&canon);
    let file_name = display_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(fallback_name);
    let format_badge = detect_format_badge(&file_name);

    let meta = match fs::symlink_metadata(&canon) {
        Ok(m) => m,
        Err(e) => {
            return ModelFileInfo {
                file_name,
                canonical_path: display_path,
                format_badge,
                error: Some(format!("failed to read file metadata: {e}")),
                ..ModelFileInfo::default()
            };
        }
    };

    let file_size_bytes = if meta.is_file() { meta.len() } else { 0 };
    let modified_unix_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);

    let scan_root = if meta.is_dir() {
        canon.clone()
    } else {
        canon
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| canon.clone())
    };
    let parent_dir = clean_display_path(&scan_root);
    let parent_folder_name = parent_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| parent_dir.to_string_lossy().into_owned());

    let mut info = ModelFileInfo {
        file_name,
        canonical_path: display_path,
        parent_dir,
        parent_folder_name,
        format_badge,
        file_size_bytes,
        modified_unix_secs,
        ..ModelFileInfo::default()
    };

    // Bounded BFS scan of `scan_root` (no symlinks/reparse points, capped by entry count, depth,
    // and elapsed time so huge directories never stall the UI).
    let start = Instant::now();
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((scan_root, 0));
    let mut visited_entries = 0usize;

    'bfs: while let Some((dir, depth)) = queue.pop_front() {
        if start.elapsed() >= INFO_SCAN_MAX_DURATION {
            info.folder_scan_capped = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            visited_entries += 1;
            if visited_entries > INFO_SCAN_MAX_ENTRIES {
                info.folder_scan_capped = true;
                break 'bfs;
            }
            if (visited_entries & 31) == 0 && start.elapsed() >= INFO_SCAN_MAX_DURATION {
                info.folder_scan_capped = true;
                break 'bfs;
            }

            let ep = entry.path();
            let Ok(emeta) = fs::symlink_metadata(&ep) else {
                continue;
            };
            if metadata_is_symlink_or_reparse(&emeta) {
                continue;
            }
            let ft = emeta.file_type();
            if ft.is_dir() {
                if depth < INFO_SCAN_MAX_DEPTH {
                    queue.push_back((ep, depth + 1));
                } else {
                    info.folder_scan_capped = true;
                }
            } else if ft.is_file() {
                info.folder_file_count += 1;
                info.folder_total_bytes = info.folder_total_bytes.saturating_add(emeta.len());

                let ename = entry.file_name();
                let lower = ename.to_string_lossy().to_ascii_lowercase();
                if lower.ends_with(".png")
                    || lower.ends_with(".webp")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".ktx2")
                    || lower.ends_with(".dds")
                {
                    info.sibling_texture_count += 1;
                } else if lower.ends_with(".motion3.json") || lower.ends_with(".mtn") {
                    info.sibling_motion_count += 1;
                } else if lower.ends_with(".exp3.json") || lower.ends_with(".exp.json") {
                    info.sibling_expression_count += 1;
                }
            }
        }
    }

    info
}

fn detect_format_badge(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".model3.json") {
        "model3".into()
    } else if lower.ends_with(".p2lrt") {
        "p2lrt".into()
    } else if lower.ends_with(".moc3") {
        "moc3".into()
    } else if lower == "qdpreview" || lower.ends_with(".qdpreview") {
        "qdp".into()
    } else if let Some((_, ext)) = lower.rsplit_once('.') {
        ext.to_string()
    } else {
        "file".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fast_io;
    use crate::fast_rig;
    use crate::textures;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "p2l_sec_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn contained_rel_path_blocks_traversal_absolute_unc_ads_reserved_and_control() {
        let base = unique_temp_dir("contained");
        fs::create_dir_all(base.join("textures")).unwrap();
        let valid_tex = base.join("textures").join("tex_00.png");
        fs::write(&valid_tex, b"PNG").unwrap();

        // Legitimate relative paths succeed
        let ok1 = validate_contained_rel_path(&base, "textures/tex_00.png").unwrap();
        assert_eq!(ok1, fs::canonicalize(&valid_tex).unwrap());
        let ok2 = validate_contained_rel_path(&base, r".\textures\tex_00.png").unwrap();
        assert_eq!(ok2, fs::canonicalize(&valid_tex).unwrap());

        // Parent traversal escaping base_dir
        assert!(validate_contained_rel_path(&base, "../secret.txt").is_err());
        assert!(validate_contained_rel_path(&base, r"..\..\Windows\System32\drivers\etc\hosts").is_err());
        assert!(validate_contained_rel_path(&base, "textures/../../outside.png").is_err());

        // Absolute / rooted overrides
        assert!(validate_contained_rel_path(&base, "/etc/passwd").is_err());
        assert!(validate_contained_rel_path(&base, r"\Windows\win.ini").is_err());
        assert!(validate_contained_rel_path(&base, r"C:\Windows\win.ini").is_err());
        assert!(validate_contained_rel_path(&base, "C:relative_drive.png").is_err());

        // UNC SMB NTLM-leak paths
        assert!(validate_contained_rel_path(&base, r"\\evil\share\leak.png").is_err());
        assert!(validate_contained_rel_path(&base, "//evil/share/leak.png").is_err());
        assert!(validate_contained_rel_path(&base, r"\\?\UNC\evil\share\leak.png").is_err());

        // NTFS Alternate Data Streams
        assert!(validate_contained_rel_path(&base, "textures/tex_00.png:secret").is_err());
        assert!(validate_contained_rel_path(&base, "textures/tex_00.png:$DATA").is_err());

        // Windows reserved device names (with and without extensions / trailing dots)
        for bad in [
            "NUL",
            "CON",
            "PRN",
            "AUX",
            "COM1",
            "COM9",
            "LPT1",
            "LPT9",
            "textures/con.png",
            "textures/nul .txt",
            "textures/LPT1.moc3",
        ] {
            assert!(
                validate_contained_rel_path(&base, bad).is_err(),
                "expected reserved device path to be rejected: {bad}"
            );
        }

        // NUL byte and control characters
        assert!(validate_contained_rel_path(&base, "textures/tex_00.png\0.jpg").is_err());
        assert!(validate_contained_rel_path(&base, "textures/tex_00.png\n").is_err());
        assert!(validate_contained_rel_path(&base, "textures/tex\r00.png").is_err());
        assert!(validate_contained_rel_path(&base, "").is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn contained_rel_path_blocks_symlink_escape() {
        let root = unique_temp_dir("symlink");
        let model_dir = root.join("model_pack");
        let secret_dir = root.join("secret_host");
        fs::create_dir_all(&model_dir).unwrap();
        fs::create_dir_all(&secret_dir).unwrap();
        let secret_file = secret_dir.join("host_secret.txt");
        fs::write(&secret_file, b"TOP_SECRET").unwrap();

        let link_file = model_dir.join("evil_link.png");
        let link_dir = model_dir.join("evil_dir");

        #[cfg(unix)]
        let file_link_created = std::os::unix::fs::symlink(&secret_file, &link_file).is_ok();
        #[cfg(unix)]
        let dir_link_created = std::os::unix::fs::symlink(&secret_dir, &link_dir).is_ok();

        #[cfg(target_os = "windows")]
        let file_link_created = std::os::windows::fs::symlink_file(&secret_file, &link_file).is_ok();
        #[cfg(target_os = "windows")]
        let dir_link_created = std::os::windows::fs::symlink_dir(&secret_dir, &link_dir).is_ok()
            || {
                // Fallback on non-elevated Windows: create an NTFS directory junction via mklink /J
                // so reparse-point blocking is STILL verified without Developer Mode!
                Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link_dir)
                    .arg(&secret_dir)
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false)
            };

        if file_link_created {
            assert!(
                validate_contained_rel_path(&model_dir, "evil_link.png").is_err(),
                "symlinked file must be rejected"
            );
            assert!(
                validate_open_path(&link_file).is_err(),
                "validate_open_path must reject symlinked file"
            );
        }
        if dir_link_created {
            assert!(
                validate_contained_rel_path(&model_dir, "evil_dir/host_secret.txt").is_err(),
                "symlink/junction directory escape must be rejected"
            );
            assert!(
                is_symlink_or_reparse(&link_dir).unwrap_or(false),
                "reparse point / symlink dir must be detected"
            );
        }

        // Remove junction/symlink before remove_dir_all so host secret dir is cleanly deleted.
        let _ = fs::remove_dir(&link_dir);
        let _ = fs::remove_file(&link_file);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn open_path_and_reveal_reject_unc_device_ads_and_command_injection() {
        assert!(validate_open_path(Path::new(r"\\evil\share\model.p2lrt")).is_err());
        assert!(validate_open_path(Path::new("//evil/share/model.p2lrt")).is_err());
        assert!(validate_open_path(Path::new(r"\\.\PhysicalDrive0")).is_err());
        assert!(validate_open_path(Path::new(r"\\?\UNC\evil\share\a.moc3")).is_err());
        assert!(validate_open_path(Path::new("NUL")).is_err());
        assert!(validate_open_path(Path::new("CON.model3.json")).is_err());
        assert!(validate_open_path(Path::new("model.moc3:ads")).is_err());
        assert!(validate_open_path(Path::new("model.moc3\0evil")).is_err());
        assert!(validate_open_path(Path::new("model.moc3\n& calc.exe")).is_err());

        // Command-injection metacharacters in nonexistent or control-injected paths are rejected,
        // and valid paths with shell metacharacters (e.g. `&` in filename) are passed as raw OS
        // arguments (never `cmd /C` or `sh -c`).
        assert!(build_reveal_command_args(Path::new("foo\r\ncalc.exe")).is_err());
        assert!(build_reveal_command_args(Path::new(r"\\evil\share\x & calc.exe")).is_err());

        let base = unique_temp_dir("reveal");
        let weird = base.join("model & demo (1).p2lrt");
        fs::write(&weird, b"P2L").unwrap();
        let (exe, args) = build_reveal_command_args(&weird).unwrap();
        let exe_lower = exe.to_string_lossy().to_ascii_lowercase();
        assert!(!exe_lower.contains("cmd"), "must never invoke cmd.exe");
        assert!(!exe_lower.ends_with("sh"), "must never invoke sh");
        assert!(!args.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn collect_model_file_info_gathers_metadata_and_sibling_counts() {
        let base = unique_temp_dir("info");
        fs::create_dir_all(base.join("textures")).unwrap();
        fs::create_dir_all(base.join("motions")).unwrap();
        fs::create_dir_all(base.join("expressions")).unwrap();

        let model = base.join("hero.model3.json");
        fs::write(&model, br#"{"Version":3}"#).unwrap();
        fs::write(base.join("textures/t0.png"), vec![1u8; 1024]).unwrap();
        fs::write(base.join("textures/t1.png"), vec![2u8; 2048]).unwrap();
        fs::write(base.join("motions/idle.motion3.json"), b"{}").unwrap();
        fs::write(base.join("expressions/happy.exp3.json"), b"{}").unwrap();

        let info = collect_model_file_info(&model);
        assert!(info.error.is_none(), "unexpected error: {:?}", info.error);
        assert_eq!(info.file_name, "hero.model3.json");
        assert_eq!(info.format_badge, "model3");
        assert_eq!(info.file_size_bytes, 13);
        assert_eq!(info.folder_file_count, 5);
        assert_eq!(info.sibling_texture_count, 2);
        assert_eq!(info.sibling_motion_count, 1);
        assert_eq!(info.sibling_expression_count, 1);
        assert!(info.folder_total_bytes >= 13 + 1024 + 2048 + 4);
        assert!(!info.folder_scan_capped);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn p2lt_rejects_oversized_and_corrupt_rle_tokens() {
        // Oversized dimensions (> 16384)
        let mut hdr = Vec::new();
        hdr.extend_from_slice(b"P2LT");
        hdr.extend_from_slice(&1u32.to_le_bytes());
        hdr.extend_from_slice(&20000u32.to_le_bytes());
        hdr.extend_from_slice(&20000u32.to_le_bytes());
        assert!(fast_io::decode_p2lt(&hdr).is_none());

        // Dimension just above 16K cap (16385 x 16385)
        let mut hdr2 = Vec::new();
        hdr2.extend_from_slice(b"P2LT");
        hdr2.extend_from_slice(&1u32.to_le_bytes());
        hdr2.extend_from_slice(&16385u32.to_le_bytes());
        hdr2.extend_from_slice(&16385u32.to_le_bytes());
        assert!(fast_io::decode_p2lt(&hdr2).is_none());

        // Corrupt RLE zero run overflowing pixel_count
        let mut corrupt = Vec::new();
        corrupt.extend_from_slice(b"P2LT");
        corrupt.extend_from_slice(&1u32.to_le_bytes());
        corrupt.extend_from_slice(&4u32.to_le_bytes());
        corrupt.extend_from_slice(&4u32.to_le_bytes());
        corrupt.extend_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        assert!(fast_io::decode_p2lt(&corrupt).is_none());

        // Corrupt literal token claiming more bytes than present
        let mut trunc = Vec::new();
        trunc.extend_from_slice(b"P2LT");
        trunc.extend_from_slice(&1u32.to_le_bytes());
        trunc.extend_from_slice(&4u32.to_le_bytes());
        trunc.extend_from_slice(&4u32.to_le_bytes());
        trunc.extend_from_slice(&(0x8000_0000u32 | 16).to_le_bytes());
        trunc.extend_from_slice(&[0u8; 8]);
        assert!(fast_io::decode_p2lt(&trunc).is_none());
    }

    #[test]
    fn fast_rig_enforces_json_dos_caps_and_path_containment() {
        // Deep nesting bomb (> 64 levels)
        let mut deep = Vec::new();
        deep.extend(std::iter::repeat_n(b'[', 80));
        deep.extend(std::iter::repeat_n(b']', 80));
        assert!(!fast_rig::validate_json_complexity_for_test(&deep));

        // Element-count bomb (> 65,536 elements)
        let mut many = String::from("[");
        for i in 0..66_000 {
            if i > 0 {
                many.push(',');
            }
            many.push('0');
        }
        many.push(']');
        assert!(!fast_rig::validate_json_complexity_for_test(many.as_bytes()));

        // Oversized string bomb (> 1 MiB)
        let mut big_str = String::with_capacity(1024 * 1024 + 64);
        big_str.push('"');
        for _ in 0..(1024 * 1024 + 16) {
            big_str.push('A');
        }
        big_str.push('"');
        assert!(!fast_rig::validate_json_complexity_for_test(big_str.as_bytes()));

        // Traversal inside manifest Moc/Textures must be rejected
        let base = unique_temp_dir("manifest_traversal");
        let evil_manifest = base.join("evil.model3.json");
        fs::write(
            &evil_manifest,
            br#"{"Version":3,"FileReferences":{"Moc":"../../secret.moc3","Textures":["\\\\evil\\share\\a.png"]}}"#,
        )
        .unwrap();
        assert!(fast_rig::try_load_model3_fast_rig(&evil_manifest, &|| true).is_none());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn textures_rejects_png_decompression_bomb_header() {
        // Craft a minimal PNG signature + IHDR claiming 16384 x 8192 (512 MiB raw) in 33 bytes
        // -> triggers both ratio guard and prevents any allocation.
        let mut fake_png = Vec::new();
        fake_png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG sig
        fake_png.extend_from_slice(&13u32.to_be_bytes()); // IHDR length
        fake_png.extend_from_slice(b"IHDR");
        fake_png.extend_from_slice(&16384u32.to_be_bytes()); // width
        fake_png.extend_from_slice(&8192u32.to_be_bytes()); // height (128 MPix = 512 MiB)
        fake_png.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
        fake_png.extend_from_slice(&[0u8; 4]); // dummy CRC
        assert!(textures::decode_png_bytes_fast(&fake_png, None, &|| true)
            .unwrap()
            .is_none());

        // Oversized dimensions (> 16384)
        let mut huge_dim = fake_png.clone();
        huge_dim[16..20].copy_from_slice(&32768u32.to_be_bytes());
        huge_dim[20..24].copy_from_slice(&100u32.to_be_bytes());
        assert!(textures::decode_png_bytes_fast(&huge_dim, None, &|| true)
            .unwrap()
            .is_none());
    }

    #[test]
    fn fast_io_capped_rejects_oversized_and_device_handles() {
        let base = unique_temp_dir("fast_io_cap");
        let f = base.join("sample.bin");
        fs::write(&f, vec![0x5Au8; 4096]).unwrap();

        assert!(fast_io::read_file_fast_capped(&f, 4096).is_ok());
        assert!(fast_io::read_file_fast_capped(&f, 1024).is_err());
        assert!(fast_io::read_file_fast_capped(&base, 4096).is_err());

        #[cfg(target_os = "windows")]
        {
            // Device handle `\\.\NUL` must fail GetFileType == FILE_TYPE_DISK check.
            assert!(fast_io::read_file_fast_capped(Path::new(r"\\.\NUL"), 4096).is_err());
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn model3_manifest_guard_and_loaded_rig_hard_reject_traversal_unc_and_symlink() {
        use crate::player::LoadedRig;

        let root = unique_temp_dir("model3_hard_reject");
        let pack = root.join("pack");
        let outside = root.join("outside");
        fs::create_dir_all(&pack).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let valid_moc = pack.join("model.moc3");
        let valid_tex = pack.join("tex.png");
        let outside_secret = outside.join("secret.json");
        fs::write(&valid_moc, b"MOC3").unwrap();
        fs::write(&valid_tex, b"PNG").unwrap();
        fs::write(&outside_secret, b"{}").unwrap();

        // 1. Valid manifest with harmless missing optional sidecar passes guard.
        let good_manifest = pack.join("good.model3.json");
        fs::write(
            &good_manifest,
            br#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"Pose":"missing.pose3.json","Expressions":[{"Name":"e","File":"missing.exp3.json"}]}}"#,
        )
        .unwrap();
        assert!(
            fast_rig::validate_model3_manifest_security(&good_manifest).is_ok(),
            "legitimate manifest with missing optional sidecar should pass"
        );

        // 2. Non-.model3.json file is a no-op Ok(()).
        assert!(fast_rig::validate_model3_manifest_security(&valid_moc).is_ok());

        // 3. Valid bounded sibling Live2D package references (1-level & 2-level) PASS when
        //    ancestor root is non-root/non-OS, extension is allowlisted, and no symlinks exist.
        let sibling_dir = root.join("LiveroiD_A-Y02");
        fs::create_dir_all(&sibling_dir).unwrap();
        fs::write(sibling_dir.join("blush.exp3.json"), b"{}").unwrap();
        let sibling_manifest = pack.join("sibling_ok.model3.json");
        fs::write(
            &sibling_manifest,
            br#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"Expressions":[{"Name":"blush","File":"../LiveroiD_A-Y02/blush.exp3.json"}]}}"#,
        )
        .unwrap();
        assert!(
            fast_rig::validate_model3_manifest_security(&sibling_manifest).is_ok(),
            "legitimate 1-level sibling expression ../LiveroiD_A-Y02/blush.exp3.json must pass"
        );

        // 4. Malicious traversal (disallowed extensions like .txt/.env, >2 levels ascent,
        //    OS system directories, wrong role extension, UNC, ADS) must fail BOTH
        //    `validate_model3_manifest_security` AND `LoadedRig::{load_from_path, load_for_grid}`
        //    with a security error (never falling back to p2l_rig_load_file).
        let outside_txt = outside.join("secret.txt");
        let outside_env = outside.join(".env");
        fs::write(&outside_txt, b"SECRET").unwrap();
        fs::write(&outside_env, b"API_KEY=123").unwrap();

        let cases: &[(&str, &str)] = &[
            (
                "trav_moc_wrong_ext.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"../outside/secret.json","Textures":["tex.png"]}}"#,
            ),
            (
                "trav_txt.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"Pose":"../outside/secret.txt"}}"#,
            ),
            (
                "trav_env.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"UserData":"../outside/.env"}}"#,
            ),
            (
                "trav_too_deep.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"Motions":{"Idle":[{"File":"../../../etc/passwd"}]}}}"#,
            ),
            (
                "trav_win_hosts.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"Pose":"../../../Windows/System32/drivers/etc/hosts"}}"#,
            ),
            (
                "unc_tex.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["\\\\evil\\share\\t.png"]}}"#,
            ),
            (
                "ads_tex.model3.json",
                r#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png:secret"]}}"#,
            ),
        ];

        for (name, body) in cases {
            let mpath = pack.join(name);
            fs::write(&mpath, body.as_bytes()).unwrap();

            let guard_err = fast_rig::validate_model3_manifest_security(&mpath)
                .expect_err(&format!("expected guard rejection for {name}"));
            assert!(
                guard_err.contains("traversal")
                    || guard_err.contains("UNC")
                    || guard_err.contains("rooted")
                    || guard_err.contains("escapes")
                    || guard_err.contains("colon"),
                "unexpected guard error for {name}: {guard_err}"
            );

            let single_err = LoadedRig::load_from_path(&mpath)
                .err()
                .expect(&format!("LoadedRig::load_from_path must reject {name}"));
            assert!(
                single_err.contains("traversal")
                    || single_err.contains("UNC")
                    || single_err.contains("rooted")
                    || single_err.contains("escapes")
                    || single_err.contains("colon"),
                "Single View bypassed manifest guard for {name}: {single_err}"
            );

            let grid_err = LoadedRig::load_for_grid(&mpath, Some(512), false, &|| true)
                .err()
                .expect(&format!("LoadedRig::load_for_grid must reject {name}"));
            assert!(
                grid_err.contains("traversal")
                    || grid_err.contains("UNC")
                    || grid_err.contains("rooted")
                    || grid_err.contains("escapes")
                    || grid_err.contains("colon"),
                "Grid View bypassed manifest guard for {name}: {grid_err}"
            );
        }

        // 5. Symlink / Windows NTFS junction escape in sibling or local dir is rejected.
        let link_dir = pack.join("linked_dir");
        #[cfg(unix)]
        let link_ok = std::os::unix::fs::symlink(&outside, &link_dir).is_ok();
        #[cfg(target_os = "windows")]
        let link_ok = std::os::windows::fs::symlink_dir(&outside, &link_dir).is_ok()
            || Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_dir)
                .arg(&outside)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);

        if link_ok {
            let sym_manifest = pack.join("sym.model3.json");
            fs::write(
                &sym_manifest,
                br#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["tex.png"],"UserData":"linked_dir/secret.json"}}"#,
            )
            .unwrap();
            let err = fast_rig::validate_model3_manifest_security(&sym_manifest)
                .expect_err("symlink/junction sidecar must be rejected");
            assert!(err.contains("symlink") || err.contains("reparse"));
            let single_err = LoadedRig::load_from_path(&sym_manifest)
                .err()
                .expect("LoadedRig::load_from_path must reject symlink sidecar");
            assert!(single_err.contains("symlink") || single_err.contains("reparse"));
            let grid_err = LoadedRig::load_for_grid(&sym_manifest, Some(512), false, &|| true)
                .err()
                .expect("LoadedRig::load_for_grid must reject symlink sidecar");
            assert!(grid_err.contains("symlink") || grid_err.contains("reparse"));
        }

        let _ = fs::remove_dir(&link_dir);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clean_display_path_strips_windows_verbatim_local_prefix_only() {
        assert_eq!(
            clean_display_path(Path::new(r"\\?\D:\models\ライブ2D\hiyori.model3.json")),
            PathBuf::from(r"D:\models\ライブ2D\hiyori.model3.json")
        );
        assert_eq!(
            clean_display_path(Path::new(r"D:\models\a.p2lrt")),
            PathBuf::from(r"D:\models\a.p2lrt")
        );
        // Must NOT strip UNC verbatim prefix into a raw UNC share.
        assert_eq!(
            clean_display_path(Path::new(r"\\?\UNC\server\share\a.p2lrt")),
            PathBuf::from(r"\\?\UNC\server\share\a.p2lrt")
        );
    }

    #[test]
    fn real_world_16k_and_sibling_models_pass_manifest_security_when_present() {
        // Self-contained test: 2-level sibling texture + 1-level sibling expression + clean
        // display path without `\\?\` always runs unconditionally in a temp directory.
        let root = unique_temp_dir("sibling_and_clean");
        let pkg = root.join("Live2DModels");
        let model_a = pkg.join("ModelA");
        let model_b = pkg.join("ModelB");
        let shared_tex = root.join("shared_textures");
        fs::create_dir_all(&model_a).unwrap();
        fs::create_dir_all(&model_b).unwrap();
        fs::create_dir_all(&shared_tex).unwrap();

        fs::write(model_a.join("model.moc3"), b"MOC3").unwrap();
        fs::write(shared_tex.join("atlas_16k.png"), b"PNG").unwrap();
        fs::write(model_b.join("blush.exp3.json"), b"{}").unwrap();

        let manifest = model_a.join("model.model3.json");
        fs::write(
            &manifest,
            br#"{"Version":3,"FileReferences":{"Moc":"model.moc3","Textures":["../../shared_textures/atlas_16k.png"],"Expressions":[{"Name":"blush","File":"../ModelB/blush.exp3.json"}]}}"#,
        )
        .unwrap();
        fast_rig::validate_model3_manifest_security(&manifest)
            .expect("bounded 1- and 2-level sibling Live2D assets should pass");

        let info = collect_model_file_info(&manifest);
        assert!(info.error.is_none());
        assert!(
            !info.canonical_path.to_string_lossy().starts_with(r"\\?\"),
            "canonical_path must not have verbatim prefix: {:?}",
            info.canonical_path
        );
        assert!(
            !info.parent_dir.to_string_lossy().starts_with(r"\\?\"),
            "parent_dir must not have verbatim prefix: {:?}",
            info.parent_dir
        );
        let _ = fs::remove_dir_all(&root);

        // Optional external collection smoke check when `P2L_BENCH_DIR` is explicitly provided.
        let Ok(bench_dir) = std::env::var("P2L_BENCH_DIR") else {
            return;
        };
        let bench_root = PathBuf::from(bench_dir);
        if !bench_root.is_dir() {
            return;
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut entries = Vec::new();
        crate::scanner::scan_models_recursive(&bench_root, &cancel, |b| entries.extend(b));
        for e in entries
            .iter()
            .filter(|e| e.kind == crate::scanner::ModelFileKind::Model3Json)
            .take(5)
        {
            let info = collect_model_file_info(&e.path);
            assert!(info.error.is_none());
            assert!(!info.canonical_path.to_string_lossy().starts_with(r"\\?\"));
            assert!(!info.parent_dir.to_string_lossy().starts_with(r"\\?\"));
        }
    }

    #[test]
    #[ignore]
    fn bench_top20_largest_model3() {
        use crate::player::{self, LoadedRig};
        use crate::scanner;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let Ok(dir_str) = std::env::var("P2L_BENCH_DIR") else {
            println!("Skipping bench_top20_largest_model3: set P2L_BENCH_DIR to a model folder to run.");
            return;
        };
        let root = PathBuf::from(dir_str);
        if !root.is_dir() {
            return;
        }
        let _ = player::init_cubism_core_auto();
        let bench_cache = std::env::temp_dir().join(format!(
            "p2l_top20_cache_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&bench_cache);
        std::env::set_var("P2L_TEX_CACHE_DIR", &bench_cache);

        let cancel = Arc::new(AtomicBool::new(false));
        let mut entries = Vec::new();
        let summary = scanner::scan_models_recursive(&root, &cancel, |b| entries.extend(b));
        println!(
            "Scan: {:.2} ms | engine={} | total={}",
            summary.elapsed_ms,
            summary.engine.label(),
            entries.len()
        );

        entries.sort_by(|a, b| b.file_size.cmp(&a.file_size));
        let top20: Vec<_> = entries
            .iter()
            .filter(|e| e.kind == scanner::ModelFileKind::Model3Json)
            .take(20)
            .collect();

        let mut tot_sec = 0.0f64;
        let mut tot_fast = 0.0f64;
        let mut tot_grid = 0.0f64;
        let mut fast_ok = 0usize;
        let mut grid_ok = 0usize;

        for (i, e) in top20.iter().enumerate() {
            let t0 = Instant::now();
            let sec_res = fast_rig::validate_model3_manifest_security(&e.path);
            let ms_sec = t0.elapsed().as_secs_f64() * 1000.0;
            tot_sec += ms_sec;

            let t1 = Instant::now();
            let fast_res = fast_rig::try_load_model3_fast_rig(&e.path, &|| true);
            let ms_fast = t1.elapsed().as_secs_f64() * 1000.0;
            tot_fast += ms_fast;
            if let Some((h, _)) = fast_res {
                fast_ok += 1;
                unsafe { p2l_runtime::ffi::p2l_rig_free(h) };
            }

            let t2 = Instant::now();
            let grid_res = LoadedRig::load_for_grid(&e.path, Some(512), false, &|| true);
            let ms_grid = t2.elapsed().as_secs_f64() * 1000.0;
            tot_grid += ms_grid;
            if matches!(grid_res, Ok(Some(_))) {
                grid_ok += 1;
            }
            if i < 5 {
                println!(
                    "  [{i:2}] {:6.1} KB | sec={:6.2} ms ({:?}) | fast={:6.2} ms | grid_cold={:6.2} ms | {}",
                    e.file_size as f64 / 1024.0,
                    ms_sec,
                    sec_res.is_ok(),
                    ms_fast,
                    ms_grid,
                    e.display_name
                );
            }
        }
        println!(
            "TOP-20 SERIAL TOTAL: sec={tot_sec:.1} ms | fast_rig={tot_fast:.1} ms ({fast_ok}/20) | load_for_grid_cold={tot_grid:.1} ms ({grid_ok}/20)"
        );

        let _ = fs::remove_dir_all(&bench_cache);
    }
}
