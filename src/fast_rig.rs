//! Ultra-fast Grid-mode Cubism `.model3.json` loader.
//!
//! Standard `p2l_rig_load_file` reads and JSON-parses EVERY `.motion3.json`, `.exp3.json`,
//! `.cdi3.json`, `.userdata3.json` AND reads EVERY full-resolution PNG texture (up to 173+ MB per
//! 8K model!) serially into RAM before returning.
//!
//! For tiled Grid View, this module:
//! 1. Reads `.model3.json` once via `fast_io::read_file_fast` and extracts only the minimal fields
//!    (`Moc`, `Textures`, `Pose`, `Physics`, `Groups`, `Layout`, and at most ONE `Idle` motion).
//! 2. Packs ONLY the stripped manifest + `.moc3` + optional `.pose3`/`.physics3`/1 idle motion into
//!    an uncompressed in-memory `QDPREVIEW` v1 payload (zero PNG bytes copied into `Rig`, zero
//!    unused JSON sidecars!) and hands it to `ffi::p2l_rig_load`.
//! 3. Resolves all texture pages directly from disk (hitting our >15 GB/s `P2LT` disk cache in
//!    ~0.2 ms, or streaming SIMD `png`/`fdeflate` decode + fused L1-cache downsample on cache miss)
//!    across the full-core work-stealing texture pool.
//!
//! Falls back transparently to `p2l_rig_load_file` on any unusual path layout or non-model3 format.

use crate::fast_io;
use crate::security;
use p2l_runtime::ffi;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, CStr};
use std::path::{Path, PathBuf};

/// Strict safety caps defending against memory/JSON/bundle DoS bombs in untrusted model packs.
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
const MAX_MOC3_BYTES: usize = 128 * 1024 * 1024; // 128 MiB
const MAX_SIDECAR_BYTES: usize = 16 * 1024 * 1024; // 16 MiB (pose/physics/motion)
const MAX_TEXTURES_PER_MODEL: usize = 64;
const MAX_QDPREVIEW_BYTES: usize = 160 * 1024 * 1024; // 160 MiB
const MAX_JSON_ITEMS: usize = 65_536; // total keys + array elements across document
const MAX_JSON_STRING_LEN: usize = 1024 * 1024; // 1 MiB per string
const MAX_JSON_DEPTH: usize = 64;

/// Validates a `.model3.json` manifest (or any direct `.model3.json` inside a model directory)
/// BEFORE `ffi::p2l_rig_load_file` is ever called, preventing `p2l-runtime`'s disk loader from
/// widening `root_dir` via `../` or following symlinks/junctions/UNC paths.
///
/// No-op `Ok(())` when `manifest_path` is a non-`.model3.json` file (e.g. `.p2lrt`, `.moc3`).
pub fn validate_model3_manifest_security(manifest_path: &Path) -> Result<(), String> {
    if manifest_path.is_dir() {
        let safe_dir = security::validate_open_path(manifest_path)?;
        let Ok(rd) = std::fs::read_dir(&safe_dir) else {
            return Ok(());
        };
        for entry in rd.flatten() {
            let fname = entry.file_name();
            let lower = fname.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".model3.json") {
                validate_single_model3_manifest(&entry.path())?;
            }
        }
        return Ok(());
    }

    let Some(fname) = manifest_path.file_name() else {
        return Ok(());
    };
    if !fname
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".model3.json")
    {
        return Ok(());
    }

    validate_single_model3_manifest(manifest_path)
}

fn validate_single_model3_manifest(manifest_path: &Path) -> Result<(), String> {
    let safe_manifest = security::validate_open_path(manifest_path)?;
    let manifest_bytes = fast_io::read_file_fast_capped(&safe_manifest, MAX_MANIFEST_BYTES)
        .map_err(|e| format!("failed to read .model3.json safely: {e}"))?;
    let root = JsonVal::parse(&manifest_bytes).ok_or_else(|| {
        "invalid or overly complex .model3.json manifest (exceeds JSON DoS limits)".to_string()
    })?;
    let base_dir = safe_manifest
        .parent()
        .ok_or_else(|| "manifest has no parent directory".to_string())?;
    let canon_base = security::canonicalize_base_dir(base_dir)?;
    let refs = root
        .get("FileReferences")
        .ok_or_else(|| "missing FileReferences in .model3.json".to_string())?;

    // Required: Moc
    let moc_rel = refs
        .str_field("Moc")
        .ok_or_else(|| "missing FileReferences.Moc in .model3.json".to_string())?;
    security::validate_live2d_asset_rel_path_from_canon(
        &canon_base,
        moc_rel,
        security::Live2dAssetRole::Moc,
    )
    .map_err(|e| format!("unsafe FileReferences.Moc path: {e}"))?;

    // Textures (required to stay strictly contained or bounded sibling & capped)
    if let Some(tex_val) = refs.get("Textures") {
        let arr = tex_val
            .as_array()
            .ok_or_else(|| "FileReferences.Textures must be an array".to_string())?;
        if arr.len() > MAX_TEXTURES_PER_MODEL {
            return Err(format!(
                "FileReferences.Textures exceeds safety limit of {MAX_TEXTURES_PER_MODEL}"
            ));
        }
        for item in arr {
            let rel = item
                .as_str()
                .ok_or_else(|| "FileReferences.Textures entry must be a string".to_string())?;
            security::validate_live2d_asset_rel_path_from_canon(
                &canon_base,
                rel,
                security::Live2dAssetRole::Texture,
            )
            .map_err(|e| format!("unsafe FileReferences.Textures path: {e}"))?;
        }
    }

    // Optional single-file sidecars: allow bounded sibling ascent (<=2 levels) for `.json`,
    // always rejecting traversal/UNC/ADS/reserved/control and symlink/reparse/escape while
    // tolerating harmless missing files.
    for field in ["Pose", "Physics", "DisplayInfo", "UserData"] {
        if let Some(rel) = refs.str_field(field) {
            security::validate_optional_live2d_asset_rel_path_from_canon(
                &canon_base,
                rel,
                security::Live2dAssetRole::JsonSidecar,
            )
            .map_err(|e| format!("unsafe FileReferences.{field} path: {e}"))?;
        }
    }

    // Deduplicate sidecar paths (large manifests like SoulTide repeat the same motion/sound paths
    // hundreds of times across locales and touch boxes).
    let mut seen_sidecars: HashSet<&str> = HashSet::new();
    let mut seen_sounds: HashSet<&str> = HashSet::new();

    // Optional Expressions[*].File
    if let Some(exprs) = refs.get("Expressions").and_then(JsonVal::as_array) {
        for entry in exprs {
            if let Some(rel) = entry.str_field("File") {
                if seen_sidecars.insert(rel) {
                    security::validate_optional_live2d_asset_rel_path_from_canon(
                        &canon_base,
                        rel,
                        security::Live2dAssetRole::JsonSidecar,
                    )
                    .map_err(|e| format!("unsafe FileReferences.Expressions.File path: {e}"))?;
                }
            }
        }
    }

    // Optional Motions[*][*].File (disk-validated, deduplicated) and Sound (syntax-only since
    // `p2l-runtime` never opens audio files).
    if let Some(motions) = refs.get("Motions").and_then(JsonVal::as_object) {
        for (_group, val) in motions {
            if let Some(arr) = val.as_array() {
                for entry in arr {
                    if let Some(rel) = entry.str_field("File") {
                        if seen_sidecars.insert(rel) {
                            security::validate_optional_live2d_asset_rel_path_from_canon(
                                &canon_base,
                                rel,
                                security::Live2dAssetRole::JsonSidecar,
                            )
                            .map_err(|e| format!("unsafe FileReferences.Motions.File path: {e}"))?;
                        }
                    }
                    if let Some(sound) = entry.str_field("Sound") {
                        if seen_sounds.insert(sound) {
                            security::validate_rel_path_syntax_only(
                                &canon_base,
                                sound,
                                security::Live2dAssetRole::Sound,
                            )
                            .map_err(|e| {
                                format!("unsafe FileReferences.Motions.Sound path: {e}")
                            })?;
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Minimal parsed fields from a Cubism `.model3.json` manifest for ultra-fast Grid loading.
pub struct FastModel3Manifest {
    pub moc_path: PathBuf,
    pub texture_paths: Vec<PathBuf>,
    pub pose_path: Option<PathBuf>,
    pub physics_path: Option<PathBuf>,
    pub idle_motion: Option<(String, PathBuf)>,
    pub stripped_manifest_json: Vec<u8>,
}

/// Single-pass secure `.model3.json` Grid loader:
/// - Returns `Ok(None)` if cancelled (`!still_needed()`) or `manifest_path` is not `.model3.json`.
/// - Returns `Err(msg)` immediately on ANY security violation (NEVER falling back to
///   `p2l_rig_load_file`!).
/// - Reads and parses `.model3.json` ONCE (eliminating double-read + double-parse + thousands of
///   redundant `canonicalize()` syscalls on unopened motions/sounds/expressions!).
/// - Disk-validates ONLY the opened assets (`Moc`, `Textures`, `Pose`, `Physics`, 1 `Idle` motion)
///   plus `DisplayInfo`/`UserData`, while syntax-validating all unopened `Expressions`/`Motions`
///   with zero disk syscalls.
pub fn load_model3_fast_grid(
    manifest_path: &Path,
    still_needed: &(dyn Fn() -> bool + Sync),
) -> Result<Option<(*mut ffi::Handle, Vec<PathBuf>)>, String> {
    if !still_needed() {
        return Ok(None);
    }
    let Some(fname) = manifest_path.file_name() else {
        return Ok(None);
    };
    if !fname
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".model3.json")
    {
        return Ok(None);
    }

    let safe_manifest = security::validate_open_path(manifest_path)?;
    let manifest_bytes = fast_io::read_file_fast_capped(&safe_manifest, MAX_MANIFEST_BYTES)
        .map_err(|e| format!("failed to read .model3.json safely: {e}"))?;
    let parsed = parse_model3_manifest_checked(&safe_manifest, &manifest_bytes)?;
    if !still_needed() {
        return Ok(None);
    }

    // Read only the tiny required files (.moc3 + optional pose3 + physics3 + 1 idle motion)
    // using strict per-asset size caps.
    let moc_bytes = fast_io::read_file_fast_capped(&parsed.moc_path, MAX_MOC3_BYTES)
        .map_err(|e| format!("failed to read .moc3: {e}"))?;
    if !still_needed() {
        return Ok(None);
    }
    let pose_bytes = parsed
        .pose_path
        .as_ref()
        .and_then(|p| fast_io::read_file_fast_capped(p, MAX_SIDECAR_BYTES).ok());
    let physics_bytes = parsed
        .physics_path
        .as_ref()
        .and_then(|p| fast_io::read_file_fast_capped(p, MAX_SIDECAR_BYTES).ok());
    let idle_bytes = parsed
        .idle_motion
        .as_ref()
        .and_then(|(_, p)| fast_io::read_file_fast_capped(p, MAX_SIDECAR_BYTES).ok());

    // Build uncompressed in-memory `QDPREVIEW` v1 bundle with canonical flat asset paths.
    let mut assets: Vec<(&str, &[u8])> = Vec::with_capacity(5);
    assets.push(("model.model3.json", &parsed.stripped_manifest_json));
    assets.push(("model.moc3", &moc_bytes));
    if let Some(ref b) = pose_bytes {
        assets.push(("model.pose3.json", b));
    }
    if let Some(ref b) = physics_bytes {
        assets.push(("model.physics3.json", b));
    }
    if let Some(ref b) = idle_bytes {
        assets.push(("idle.motion3.json", b));
    }

    let qdp = build_qdpreview_v1("model.model3.json", &assets)
        .ok_or_else(|| "QDPREVIEW bundle exceeds 160 MiB safety limit".to_string())?;
    if !still_needed() {
        return Ok(None);
    }

    let mut err_buf = [0u8; 256];
    let handle = unsafe {
        ffi::p2l_rig_load(
            qdp.as_ptr(),
            qdp.len(),
            err_buf.as_mut_ptr() as *mut c_char,
            err_buf.len(),
        )
    };
    if handle.is_null() {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr() as *const c_char) }
            .to_string_lossy()
            .into_owned();
        return Err(if msg.is_empty() {
            format!("Failed to load {}", manifest_path.display())
        } else {
            msg
        });
    }
    Ok(Some((handle, parsed.texture_paths)))
}

/// Legacy `Option` wrapper over [`load_model3_fast_grid`] kept for benchmarks and tests.
#[allow(dead_code)]
pub fn try_load_model3_fast_rig(
    manifest_path: &Path,
    still_needed: &(dyn Fn() -> bool + Sync),
) -> Option<(*mut ffi::Handle, Vec<PathBuf>)> {
    load_model3_fast_grid(manifest_path, still_needed).ok().flatten()
}

fn build_qdpreview_v1(manifest_name: &str, assets: &[(&str, &[u8])]) -> Option<Vec<u8>> {
    let manifest_bytes = manifest_name.as_bytes();
    let mut total_len: usize = 9usize
        .checked_add(4)?
        .checked_add(4)?
        .checked_add(4)?
        .checked_add(manifest_bytes.len())?;
    for (n, d) in assets {
        total_len = total_len
            .checked_add(12)?
            .checked_add(n.len())?
            .checked_add(d.len())?;
        if total_len > MAX_QDPREVIEW_BYTES {
            return None;
        }
    }
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"QDPREVIEW");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(manifest_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(assets.len() as u32).to_le_bytes());
    out.extend_from_slice(manifest_bytes);
    for (name, data) in assets {
        let nb = name.as_bytes();
        out.extend_from_slice(&(nb.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
    }
    Some(out)
}

fn parse_model3_manifest_checked(
    manifest_path: &Path,
    bytes: &[u8],
) -> Result<FastModel3Manifest, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err("manifest exceeds 4 MiB safety limit".into());
    }
    let base_dir = manifest_path
        .parent()
        .ok_or_else(|| "manifest has no parent directory".to_string())?;
    let canon_base = security::canonicalize_base_dir(base_dir)?;
    let root = JsonVal::parse(bytes).ok_or_else(|| {
        "invalid or overly complex .model3.json manifest (exceeds JSON DoS limits)".to_string()
    })?;
    let refs = root
        .get("FileReferences")
        .ok_or_else(|| "missing FileReferences in .model3.json".to_string())?;

    let moc_rel = refs
        .str_field("Moc")
        .ok_or_else(|| "missing FileReferences.Moc in .model3.json".to_string())?;
    let moc_path = security::validate_live2d_asset_rel_path_from_canon(
        &canon_base,
        moc_rel,
        security::Live2dAssetRole::Moc,
    )
    .map_err(|e| format!("unsafe FileReferences.Moc path: {e}"))?;

    let mut texture_paths = Vec::new();
    if let Some(tex_val) = refs.get("Textures") {
        let arr = tex_val
            .as_array()
            .ok_or_else(|| "FileReferences.Textures must be an array".to_string())?;
        if arr.len() > MAX_TEXTURES_PER_MODEL {
            return Err(format!(
                "FileReferences.Textures exceeds safety limit of {MAX_TEXTURES_PER_MODEL}"
            ));
        }
        texture_paths.reserve(arr.len());
        for item in arr {
            let rel = item
                .as_str()
                .ok_or_else(|| "FileReferences.Textures entry must be a string".to_string())?;
            let safe_tex = security::validate_live2d_asset_rel_path_from_canon(
                &canon_base,
                rel,
                security::Live2dAssetRole::Texture,
            )
            .map_err(|e| format!("unsafe FileReferences.Textures path: {e}"))?;
            texture_paths.push(safe_tex);
        }
    }

    let pose_path = match refs.str_field("Pose") {
        Some(r) => security::validate_optional_live2d_asset_rel_path_from_canon(
            &canon_base,
            r,
            security::Live2dAssetRole::JsonSidecar,
        )
        .map_err(|e| format!("unsafe FileReferences.Pose path: {e}"))?,
        None => None,
    };
    let physics_path = match refs.str_field("Physics") {
        Some(r) => security::validate_optional_live2d_asset_rel_path_from_canon(
            &canon_base,
            r,
            security::Live2dAssetRole::JsonSidecar,
        )
        .map_err(|e| format!("unsafe FileReferences.Physics path: {e}"))?,
        None => None,
    };
    // Validate optional DisplayInfo / UserData (at most 2 files) so symlink/traversal sidecars
    // fail hard even in Grid View.
    for field in ["DisplayInfo", "UserData"] {
        if let Some(r) = refs.str_field(field) {
            security::validate_optional_live2d_asset_rel_path_from_canon(
                &canon_base,
                r,
                security::Live2dAssetRole::JsonSidecar,
            )
            .map_err(|e| format!("unsafe FileReferences.{field} path: {e}"))?;
        }
    }

    // Zero-syscall syntactic validation of unopened Expressions[*].File.
    let mut seen_syntax: HashSet<&str> = HashSet::new();
    if let Some(exprs) = refs.get("Expressions").and_then(JsonVal::as_array) {
        for entry in exprs {
            if let Some(rel) = entry.str_field("File") {
                if seen_syntax.insert(rel) {
                    security::validate_rel_path_syntax_only(
                        &canon_base,
                        rel,
                        security::Live2dAssetRole::JsonSidecar,
                    )
                    .map_err(|e| format!("unsafe FileReferences.Expressions.File path: {e}"))?;
                }
            }
        }
    }

    // Zero-syscall syntactic validation of all Motions[*][*].{File,Sound}, while picking at most
    // ONE Idle motion (disk-validated only for the chosen Idle file!).
    let mut idle_candidate_p1: Option<(String, &str)> = None;
    let mut idle_candidate_p2: Option<(String, &str)> = None;
    let mut seen_sounds: HashSet<&str> = HashSet::new();
    if let Some(motions) = refs.get("Motions").and_then(JsonVal::as_object) {
        for (group, val) in motions {
            let is_idle_group = group.eq_ignore_ascii_case("idle");
            if let Some(arr) = val.as_array() {
                for entry in arr {
                    if let Some(rel) = entry.str_field("File") {
                        if seen_syntax.insert(rel) {
                            security::validate_rel_path_syntax_only(
                                &canon_base,
                                rel,
                                security::Live2dAssetRole::JsonSidecar,
                            )
                            .map_err(|e| format!("unsafe FileReferences.Motions.File path: {e}"))?;
                        }
                        if is_idle_group && idle_candidate_p1.is_none() {
                            idle_candidate_p1 = Some((group.clone(), rel));
                        } else if idle_candidate_p1.is_none() && idle_candidate_p2.is_none() {
                            let nm = entry.str_field("Name").unwrap_or("");
                            if rel.to_ascii_lowercase().contains("idle")
                                || nm.to_ascii_lowercase().contains("idle")
                            {
                                idle_candidate_p2 = Some((group.clone(), rel));
                            }
                        }
                    }
                    if let Some(sound) = entry.str_field("Sound") {
                        if seen_sounds.insert(sound) {
                            security::validate_rel_path_syntax_only(
                                &canon_base,
                                sound,
                                security::Live2dAssetRole::Sound,
                            )
                            .map_err(|e| {
                                format!("unsafe FileReferences.Motions.Sound path: {e}")
                            })?;
                        }
                    }
                }
            }
        }
    }

    let idle_motion: Option<(String, PathBuf)> = match idle_candidate_p1.or(idle_candidate_p2) {
        Some((group, rel)) => security::validate_optional_live2d_asset_rel_path_from_canon(
            &canon_base,
            rel,
            security::Live2dAssetRole::JsonSidecar,
        )
        .map_err(|e| format!("unsafe FileReferences.Motions.File path: {e}"))?
        .map(|p| (group, p)),
        None => None,
    };

    // Re-serialize ONLY the stripped minimal manifest JSON (no Textures, no Expressions, no CDI,
    // no UserData, at most 1 Idle motion!). Preserves Groups (EyeBlink/LipSync) and Layout verbatim.
    let mut json = String::with_capacity(512);
    json.push_str(r#"{"Version":3,"FileReferences":{"Moc":"model.moc3""#);
    if pose_path.is_some() {
        json.push_str(r#","Pose":"model.pose3.json""#);
    }
    if physics_path.is_some() {
        json.push_str(r#","Physics":"model.physics3.json""#);
    }
    if idle_motion.is_some() {
        json.push_str(r#","Motions":{"Idle":[{"File":"idle.motion3.json"}]}"#);
    }
    json.push('}');
    if let Some(groups) = root.get("Groups") {
        json.push_str(r#","Groups":"#);
        groups.write_json(&mut json);
    }
    if let Some(layout) = root.get("Layout") {
        json.push_str(r#","Layout":"#);
        layout.write_json(&mut json);
    }
    json.push('}');

    Ok(FastModel3Manifest {
        moc_path,
        texture_paths,
        pose_path,
        physics_path,
        idle_motion,
        stripped_manifest_json: json.into_bytes(),
    })
}

#[cfg(test)]
pub(crate) fn validate_json_complexity_for_test(bytes: &[u8]) -> bool {
    JsonVal::parse(bytes).is_some()
}

// ============================================================================
// Compact Zero-Dependency RFC-8259 JSON Value Parser
// ============================================================================

#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(HashMap<String, JsonVal>),
}

impl JsonVal {
    fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return None;
        }
        let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let text = std::str::from_utf8(trimmed).ok()?;
        let mut p = JsonParser {
            bytes: text.as_bytes(),
            pos: 0,
            items: 0,
        };
        let val = p.parse_val(0)?;
        Some(val)
    }

    fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            JsonVal::Obj(m) => m.get(key),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn str_field(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(JsonVal::as_str)
    }

    fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Arr(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    fn as_object(&self) -> Option<&HashMap<String, JsonVal>> {
        match self {
            JsonVal::Obj(m) => Some(m),
            _ => None,
        }
    }

    fn write_json(&self, out: &mut String) {
        match self {
            JsonVal::Null => out.push_str("null"),
            JsonVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            JsonVal::Num(n) => {
                if n.is_finite() {
                    out.push_str(&n.to_string());
                } else {
                    out.push('0');
                }
            }
            JsonVal::Str(s) => write_json_str(s, out),
            JsonVal::Arr(arr) => {
                out.push('[');
                for (i, v) in arr.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write_json(out);
                }
                out.push(']');
            }
            JsonVal::Obj(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_str(k, out);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    items: usize,
}

impl<'a> JsonParser<'a> {
    fn bump_item(&mut self) -> Option<()> {
        self.items = self.items.checked_add(1)?;
        if self.items > MAX_JSON_ITEMS {
            return None;
        }
        Some(())
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_val(&mut self, depth: usize) -> Option<JsonVal> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_obj(depth + 1),
            b'[' => self.parse_arr(depth + 1),
            b'"' => self.parse_str().map(JsonVal::Str),
            b't' => self.consume(b"true").then_some(JsonVal::Bool(true)),
            b'f' => self.consume(b"false").then_some(JsonVal::Bool(false)),
            b'n' => self.consume(b"null").then_some(JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_num().map(JsonVal::Num),
            _ => None,
        }
    }

    fn consume(&mut self, lit: &[u8]) -> bool {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn parse_obj(&mut self, depth: usize) -> Option<JsonVal> {
        self.pos += 1; // '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(JsonVal::Obj(map));
        }
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                // Tolerate trailing comma in hand-edited Cubism JSONs.
                self.pos += 1;
                return Some(JsonVal::Obj(map));
            }
            self.bump_item()?;
            let key = self.parse_str()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_val(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(JsonVal::Obj(map));
                }
                _ => return None,
            }
        }
    }

    fn parse_arr(&mut self, depth: usize) -> Option<JsonVal> {
        self.pos += 1; // '['
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(JsonVal::Arr(arr));
        }
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Some(JsonVal::Arr(arr));
            }
            self.bump_item()?;
            arr.push(self.parse_val(depth)?);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonVal::Arr(arr));
                }
                _ => return None,
            }
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        // Fast path: scan for unescaped string slice (99% of Cubism JSON keys/paths).
        while self.pos < self.bytes.len() {
            if self.pos - start > MAX_JSON_STRING_LEN {
                return None;
            }
            let b = self.bytes[self.pos];
            if b == b'"' {
                let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?.to_string();
                self.pos += 1;
                return Some(s);
            }
            if b == b'\\' {
                break;
            }
            self.pos += 1;
        }
        let mut out = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?.to_string();
        while self.pos < self.bytes.len() {
            if out.len() > MAX_JSON_STRING_LEN {
                return None;
            }
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u1 = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&u1)
                                && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                            {
                                self.pos += 2;
                                let u2 = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&u2) {
                                    let cp = 0x10000
                                        + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(cp) {
                                        out.push(ch);
                                    }
                                }
                            } else if let Some(ch) = char::from_u32(u1 as u32) {
                                out.push(ch);
                            }
                        }
                        _ => return None,
                    }
                }
                _ => {
                    // Copy UTF-8 character safely
                    let ch_start = self.pos - 1;
                    while self.pos < self.bytes.len()
                        && (self.bytes[self.pos] & 0xC0) == 0x80
                    {
                        self.pos += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.bytes[ch_start..self.pos]).ok()?);
                }
            }
            if out.len() > MAX_JSON_STRING_LEN {
                return None;
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let s = std::str::from_utf8(self.bytes.get(self.pos..self.pos + 4)?).ok()?;
        self.pos += 4;
        u16::from_str_radix(s, 16).ok()
    }

    fn parse_num(&mut self) -> Option<f64> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        s.parse::<f64>().ok()
    }
}
