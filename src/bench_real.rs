//! Real-world BEFORE vs AFTER microsecond profiler against a local Live2D collection.
//! Run with: `P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture`

use crate::fast_io;
use crate::fast_rig;
use crate::player::{self, LoadedRig};
use crate::scanner::{self, ModelEntry};
use crate::textures;
use p2l_runtime::ffi;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn pct(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)] as f64 / 1000.0
}

fn mean_ms(vals: &[u64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.iter().sum::<u64>() as f64 / vals.len() as f64 / 1000.0
}

fn sum_ms(vals: &[u64]) -> f64 {
    vals.iter().sum::<u64>() as f64 / 1000.0
}

#[derive(Default, Clone)]
struct FastRow {
    pages: usize,
    us_fast_rig: u64,
    us_tex_cold: u64,
    us_tex_warm: u64,
    us_eval: u64,
    us_total_cold: u64,
    us_total_warm: u64,
    cache_bytes: u64,
}

#[test]
#[ignore]
fn bench_real_collection() {
    let Ok(dir_str) = std::env::var("P2L_BENCH_DIR") else {
        println!("Skipping bench_real_collection: set P2L_BENCH_DIR to a model folder to run.");
        return;
    };
    let root = PathBuf::from(dir_str);
    if !root.is_dir() {
        println!(
            "Skipping bench_real_collection: directory not found ({})",
            root.display()
        );
        return;
    }

    // Isolate benchmark disk cache in a clean temp directory so Cold vs Warm numbers are 100% pure!
    let bench_cache = std::env::temp_dir().join(format!("p2l_bench_cache_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bench_cache);
    std::env::set_var("P2L_TEX_CACHE_DIR", &bench_cache);

    println!("\n======================================================================");
    println!("  REAL AFTER-OPTIMIZATION PROFILING REPORT: {}", root.display());
    println!("======================================================================");

    let t_cub = Instant::now();
    let ver = player::init_cubism_core_auto();
    println!(
        "[0] Cubism Core init: {:.2} ms (ver={}.{}.{})",
        t_cub.elapsed().as_secs_f64() * 1000.0,
        (ver >> 24) & 0xff,
        (ver >> 16) & 0xff,
        ver & 0xffff
    );

    // 1. Recursive Scanner Benchmark
    let mut entries = Vec::new();
    for run in 1..=2 {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut found = Vec::new();
        let t0 = Instant::now();
        let summary = scanner::scan_models_recursive(&root, &cancel, |batch| {
            found.extend(batch);
        });
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "[1] Scan run #{run}: {:6.2} ms | engine={} | total={}",
            ms,
            summary.engine.label(),
            found.len(),
        );
        if run == 2 {
            entries = found;
        }
    }

    // Deterministic sort matching GridBrowser default
    entries.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });

    // 2. Per-stage serial breakdown across 60 evenly sampled models (Cold vs Warm cache!)
    let sample_n = 60.min(entries.len());
    let stride = (entries.len() / sample_n.max(1)).max(1);
    let sample: Vec<&ModelEntry> = (0..sample_n)
        .map(|i| &entries[(i * stride).min(entries.len() - 1)])
        .collect();

    println!(
        "\n[2] Per-stage serial breakdown across {} evenly sampled models (512 LOD, NEW fast_rig + streaming SIMD PNG + P2LT cache):",
        sample.len()
    );
    let mut rows: Vec<FastRow> = Vec::with_capacity(sample.len());
    for e in &sample {
        let t_rig = Instant::now();
        let Some((handle, tex_paths)) = fast_rig::try_load_model3_fast_rig(&e.path, &|| true) else {
            continue;
        };
        let us_fast_rig = t_rig.elapsed().as_micros() as u64;

        // Cold decode (streaming png/fdeflate + fused L1-cache premul+downsample)
        let t_cold = Instant::now();
        let pages_cold = textures::decode_external_paths_fast(&tex_paths, Some(512), true, &|| true)
            .unwrap_or_default();
        let us_tex_cold = t_cold.elapsed().as_micros() as u64;

        let t_eval = Instant::now();
        unsafe { ffi::p2l_evaluate(handle) };
        let us_eval = t_eval.elapsed().as_micros() as u64;
        unsafe { ffi::p2l_rig_free(handle) };

        let mut cache_bytes = 0u64;
        for p in pages_cold.iter().flatten() {
            cache_bytes += fast_io::encode_p2lt(p).len() as u64;
        }

        rows.push(FastRow {
            pages: tex_paths.len(),
            us_fast_rig,
            us_tex_cold,
            us_tex_warm: 0,
            us_eval,
            us_total_cold: us_fast_rig + us_tex_cold + us_eval,
            us_total_warm: 0,
            cache_bytes,
        });
    }

    // Give the async background cache writer a brief moment to flush the 60 sampled models
    std::thread::sleep(Duration::from_millis(250));

    // Re-measure WARM cache hit timing on the exact same 60 models!
    for (e, row) in sample.iter().zip(rows.iter_mut()) {
        let Some((handle, tex_paths)) = fast_rig::try_load_model3_fast_rig(&e.path, &|| true) else {
            continue;
        };
        let t_warm = Instant::now();
        let _pages_warm = textures::decode_external_paths_fast(&tex_paths, Some(512), true, &|| true);
        row.us_tex_warm = t_warm.elapsed().as_micros() as u64;
        row.us_total_warm = row.us_fast_rig + row.us_tex_warm + row.us_eval;
        unsafe { ffi::p2l_rig_free(handle) };
    }

    let total_pages: usize = rows.iter().map(|r| r.pages).sum();
    let total_cache_mb = rows.iter().map(|r| r.cache_bytes).sum::<u64>() as f64 / (1024.0 * 1024.0);
    println!(
        "    Loaded {}/{} models | pages={} | total P2LT cache size = {:.2} MB ({:.1} KB/page)",
        rows.len(),
        sample.len(),
        total_pages,
        total_cache_mb,
        (total_cache_mb * 1024.0) / total_pages.max(1) as f64,
    );

    let print_metric = |label: &str, extract: fn(&FastRow) -> u64| {
        let mut vals: Vec<u64> = rows.iter().map(extract).collect();
        vals.sort_unstable();
        println!(
            "    {:<30} sum={:8.1} ms | avg={:6.2} ms | p50={:6.2} ms | p90={:6.2} ms | max={:7.2} ms",
            label,
            sum_ms(&vals),
            mean_ms(&vals),
            pct(&vals, 0.50),
            pct(&vals, 0.90),
            pct(&vals, 1.00),
        );
    };

    print_metric("NEW fast_rig (moc+pose+phys)", |r| r.us_fast_rig);
    print_metric("NEW tex decode COLD (fdeflate)", |r| r.us_tex_cold);
    print_metric("NEW tex decode WARM (P2LT)", |r| r.us_tex_warm);
    print_metric("p2l_evaluate", |r| r.us_eval);
    println!("    --------------------------------------------------------------------------------------------");
    print_metric("NEW TOTAL COLD (512 LOD)", |r| r.us_total_cold);
    print_metric("NEW TOTAL WARM (512 LOD)", |r| r.us_total_warm);

    // 3. Parallel 120-model jump benchmark (simulating 16-20 column viewport jump!)
    let batch_start = 100.min(entries.len().saturating_sub(120));
    let batch: Vec<PathBuf> = entries[batch_start..(batch_start + 120).min(entries.len())]
        .iter()
        .map(|e| e.path.clone())
        .collect();

    println!("\n[3] Parallel batch load of {} models (24 threads, simulating 16-20 col jump):", batch.len());
    for &(label, max_dim, wait_after_ms) in &[
        ("COLD first-ever visit (512 LOD)", 512u32, 400u64),
        ("WARM cache revisit   (512 LOD)", 512u32, 0u64),
        ("COLD first-ever visit (1024 LOD)", 1024u32, 400u64),
        ("WARM cache revisit   (1024 LOD)", 1024u32, 0u64),
    ] {
        let next_idx = AtomicUsize::new(0);
        let ok_cnt = AtomicUsize::new(0);
        let err_cnt = AtomicUsize::new(0);
        let total_out_bytes = AtomicU64::new(0);
        let t0 = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..24 {
                scope.spawn(|| loop {
                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                    if i >= batch.len() {
                        break;
                    }
                    let par_pages = batch.len().saturating_sub(i) < 12;
                    match LoadedRig::load_for_grid(&batch[i], Some(max_dim), par_pages, &|| true) {
                        Ok(Some(rig)) => {
                            let bytes: u64 = rig
                                .pending_pages
                                .iter()
                                .flatten()
                                .map(|p| p.bgra_premul.len() as u64)
                                .sum();
                            total_out_bytes.fetch_add(bytes, Ordering::Relaxed);
                            ok_cnt.fetch_add(1, Ordering::Relaxed);
                        }
                        _ => {
                            err_cnt.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ok = ok_cnt.load(Ordering::Relaxed);
        let err = err_cnt.load(Ordering::Relaxed);
        let out_mb = total_out_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "    {:<34} -> {:7.1} ms total | {:5.2} ms/model | {:6.1} models/sec | {:.2} GB/s decoded BGRA (ok={}, err={})",
            label,
            ms,
            ms / ok.max(1) as f64,
            ok as f64 / (ms / 1000.0),
            (out_mb / 1024.0) / (ms / 1000.0).max(1e-6),
            ok,
            err
        );
        if wait_after_ms > 0 {
            std::thread::sleep(Duration::from_millis(wait_after_ms));
        }
    }

    // 4. Raw fast_io parallel NVMe benchmark
    let io_batch: Vec<PathBuf> = entries[300.min(entries.len().saturating_sub(200))..(500).min(entries.len())]
        .iter()
        .map(|e| e.path.clone())
        .collect();
    let mut all_files: Vec<PathBuf> = Vec::new();
    for p in &io_batch {
        if let Some(dir) = p.parent() {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for de in rd.flatten() {
                    let fp = de.path();
                    if fp.is_file() {
                        all_files.push(fp);
                    } else if fp.is_dir() {
                        if let Ok(srd) = std::fs::read_dir(&fp) {
                            for sde in srd.flatten() {
                                if sde.path().is_file() {
                                    all_files.push(sde.path());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let next_idx = AtomicUsize::new(0);
    let total_bytes = AtomicU64::new(0);
    let t0 = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..24 {
            scope.spawn(|| loop {
                let i = next_idx.fetch_add(1, Ordering::Relaxed);
                if i >= all_files.len() {
                    break;
                }
                if let Ok(b) = fast_io::read_file_fast(&all_files[i]) {
                    total_bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
                }
            });
        }
    });
    let secs = t0.elapsed().as_secs_f64();
    let bytes = total_bytes.load(Ordering::Relaxed);
    println!(
        "\n[4] fast_io::read_file_fast (24 threads, {} files): {:.1} MB in {:.1} ms = {:.2} GB/s ({:.0} files/sec)",
        all_files.len(),
        bytes as f64 / (1024.0 * 1024.0),
        secs * 1000.0,
        (bytes as f64 / (1024.0 * 1024.0 * 1024.0)) / secs.max(1e-6),
        all_files.len() as f64 / secs.max(1e-6),
    );

    let _ = std::fs::remove_dir_all(&bench_cache);
    println!("======================================================================\n");
}
