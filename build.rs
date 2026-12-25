//! Precompiles host shaders at build time (DXBC on Windows hosts, Metal `.metallib` on macOS hosts)
//! so `p2l-player` skips runtime shader compilation on cold startup.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(p2l_player_precompiled_shaders)");
    println!("cargo:rustc-check-cfg=cfg(p2l_player_precompiled_metal_shaders)");
    println!("cargo:rerun-if-changed=src/gfx/shaders.hlsl");
    println!("cargo:rerun-if-changed=src/gfx/shaders.metal");
    println!("cargo:rerun-if-changed=assets/icons/p2l-player.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    match target_os.as_str() {
        "windows" => {
            #[cfg(target_os = "windows")]
            {
                if precompile_host_shaders() {
                    println!("cargo:rustc-cfg=p2l_player_precompiled_shaders");
                }
                embed_windows_icon();
            }
        }
        "macos" => {
            #[cfg(target_os = "macos")]
            if precompile_metal_shaders() {
                println!("cargo:rustc-cfg=p2l_player_precompiled_metal_shaders");
            }
        }
        _ => {}
    }
}

#[cfg(target_os = "windows")]
fn precompile_host_shaders() -> bool {
    use std::ffi::{c_char, c_void, CStr};
    use std::fs;
    use std::path::PathBuf;
    use std::ptr;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    }

    type D3DCompileFn = unsafe extern "system" fn(
        *const c_void,
        usize,
        *const c_char,
        *const c_void,
        *const c_void,
        *const c_char,
        *const c_char,
        u32,
        u32,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> i32;

    let Ok(out_dir) = std::env::var("OUT_DIR") else { return false };
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else { return false };
    let hlsl_path = PathBuf::from(&manifest_dir).join("src/gfx/shaders.hlsl");
    let Ok(src) = fs::read(&hlsl_path) else { return false };

    let entries: &[(&CStr, &CStr, &str)] = &[
        (c"vs_ui", c"vs_5_0", "vs_ui.dxbc"),
        (c"ps_ui", c"ps_5_0", "ps_ui.dxbc"),
        (c"vs_quad", c"vs_5_0", "vs_quad.dxbc"),
        (c"ps_blit", c"ps_5_0", "ps_blit.dxbc"),
        (c"ps_checker", c"ps_5_0", "ps_checker.dxbc"),
    ];

    unsafe {
        let d3dc = LoadLibraryA(c"d3dcompiler_47.dll".as_ptr());
        if d3dc.is_null() {
            return false;
        }
        let proc = GetProcAddress(d3dc, c"D3DCompile".as_ptr());
        if proc.is_null() {
            return false;
        }
        let compile: D3DCompileFn = std::mem::transmute(proc);

        for &(entry, profile, filename) in entries {
            let mut code_blob: *mut c_void = ptr::null_mut();
            let mut err_blob: *mut c_void = ptr::null_mut();
            let hr = compile(
                src.as_ptr() as *const c_void,
                src.len(),
                c"shaders.hlsl".as_ptr(),
                ptr::null(),
                ptr::null(),
                entry.as_ptr(),
                profile.as_ptr(),
                1 << 15, // D3DCOMPILE_OPTIMIZATION_LEVEL3
                0,
                &mut code_blob,
                &mut err_blob,
            );
            if !err_blob.is_null() {
                let vt = *(err_blob as *const *const *const c_void);
                let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
                release(err_blob);
            }
            if hr < 0 || code_blob.is_null() {
                return false;
            }
            let vt = *(code_blob as *const *const *const c_void);
            let get_ptr: unsafe extern "system" fn(*mut c_void) -> *const c_void = std::mem::transmute(*vt.add(3));
            let get_size: unsafe extern "system" fn(*mut c_void) -> usize = std::mem::transmute(*vt.add(4));
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
            let p = get_ptr(code_blob) as *const u8;
            let n = get_size(code_blob);
            let bytes = std::slice::from_raw_parts(p, n);
            let out_path = PathBuf::from(&out_dir).join(filename);
            if fs::write(&out_path, bytes).is_err() {
                release(code_blob);
                return false;
            }
            release(code_blob);
        }
    }
    true
}

#[cfg(target_os = "windows")]
fn find_rc_exe() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    use std::process::Command;

    if Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    // `rc.exe` runs on the build host, so prefer the host architecture before falling back.
    let arches: &[&str] = if cfg!(target_arch = "aarch64") {
        &["arm64", "x64", "x86"]
    } else if cfg!(target_arch = "x86") {
        &["x86", "x64"]
    } else {
        &["x64", "arm64", "x86"]
    };

    let mut roots = Vec::new();
    if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
        roots.push(PathBuf::from(pf86).join("Windows Kits").join("10").join("bin"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        roots.push(PathBuf::from(pf).join("Windows Kits").join("10").join("bin"));
    }

    for bin_root in roots {
        let Ok(entries) = std::fs::read_dir(&bin_root) else { continue };
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for ver in versions.into_iter().rev() {
            for arch in arches {
                let candidate = ver.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        for arch in arches {
            let direct = bin_root.join(arch).join("rc.exe");
            if direct.is_file() {
                return Some(direct);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn embed_windows_icon() {
    use std::path::PathBuf;
    use std::process::Command;

    let Ok(out_dir) = std::env::var("OUT_DIR") else { return };
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else { return };
    let ico_path = PathBuf::from(&manifest_dir).join("assets/icons/p2l-player.ico");
    if !ico_path.is_file() {
        return;
    }
    let Some(rc_exe) = find_rc_exe() else { return };

    let rc_path = PathBuf::from(&out_dir).join("p2l_player_icon.rc");
    let res_path = PathBuf::from(&out_dir).join("p2l_player_icon.res");
    let escaped = ico_path.to_string_lossy().replace('\\', "/");
    if std::fs::write(&rc_path, format!("1 ICON \"{escaped}\"\r\n")).is_err() {
        return;
    }

    let ok = Command::new(rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok && res_path.is_file() {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

#[cfg(target_os = "macos")]
fn precompile_metal_shaders() -> bool {
    use std::path::PathBuf;
    use std::process::Command;

    let Ok(out_dir) = std::env::var("OUT_DIR") else { return false };
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else { return false };
    let metal_src = PathBuf::from(&manifest_dir).join("src/gfx/shaders.metal");
    let air_path = PathBuf::from(&out_dir).join("shaders.air");
    let lib_path = PathBuf::from(&out_dir).join("shaders.metallib");

    let ok_air = Command::new("xcrun")
        .args(["-sdk", "macosx", "metal", "-O2", "-c"])
        .arg(&metal_src)
        .arg("-o")
        .arg(&air_path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok_air {
        return false;
    }

    Command::new("xcrun")
        .args(["-sdk", "macosx", "metallib"])
        .arg(&air_path)
        .arg("-o")
        .arg(&lib_path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
