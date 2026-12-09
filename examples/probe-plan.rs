//! Offline probe: run the sync-engine plan over a retained snapshot,
//! with per-phase timing. No device contact.
//! usage: probe-plan <snapshot-dir> <journal.sqlite|-> <source-dir> [include-file]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: probe-plan <snapshot-dir> <journal.sqlite|-> <source-dir> [include-file]");
        std::process::exit(2);
    }
    // Optional: persist source cache across probe runs (LOCAL PATCH build).
    if std::env::var("PROBE_SOURCE_CACHE").is_ok() {
        let dir = PathBuf::from(std::env::var("PROBE_SOURCE_CACHE").unwrap());
        rustunes::engine::Engine::init_source_cache(dir, true);
        println!("source cache initialised");
    }
    let snapshot = PathBuf::from(&args[1]);
    let journal = if args[2] == "-" { None } else { Some(PathBuf::from(&args[2])) };
    let journal_ref = journal.as_deref();
    let source = PathBuf::from(&args[3]);
    let selection = if let Some(inc) = args.get(4) {
        let text = std::fs::read_to_string(inc).expect("read include file");
        let include: BTreeSet<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        println!("include subset: {} paths", include.len());
        rustunes::engine::SelectionOptions { recursive: true, include, exclude: BTreeSet::new() }
    } else {
        rustunes::engine::SelectionOptions::default()
    };
    let t0 = Instant::now();
    let device = rustunes::engine::DeviceConfig::new(None, None).expect("device config");
    let engine = rustunes::engine::Engine::new(
        rustunes::engine::Config { device, deadline: None, cancelled: Arc::new(AtomicBool::new(false)) },
        move |ev| {
            let e = t0.elapsed().as_secs_f64();
            match &ev {
                rustunes::engine::Event::InspectingSources { done, total } => {
                    println!("[{e:8.2}s] inspecting {done}/{total}");
                }
                rustunes::engine::Event::ReadingSavedSnapshot => println!("[{e:8.2}s] reading saved snapshot"),
                rustunes::engine::Event::ComparingSources => println!("[{e:8.2}s] comparing sources"),
                rustunes::engine::Event::PlanSaved(p) => println!("[{e:8.2}s] plan saved {:?}", p),
                other => println!("[{e:8.2}s] event {:?}", std::mem::discriminant(other)),
            }
            Ok(())
        },
    );
    let req = rustunes::engine::PlanRequest {
        source: &source,
        snapshot: &snapshot,
        journal: journal_ref,
        output: None,
        selection: &selection,
        add_only: true,
        flac_to_alac: false,
    };
    match engine.plan(req) {
        Ok(planned) => {
            println!(
                "OK in {:.2}s additions={} matched={} updates={} conflicts={} skipped={} source_exclusions={}",
                t0.elapsed().as_secs_f64(), planned.additions, planned.matched, planned.updates,
                planned.conflicts, planned.skipped, planned.source_exclusions
            );
            // Save plan json for inspection if asked.
            if let Ok(out) = std::env::var("PROBE_PLAN_OUT") {
                std::fs::write(&out, &planned.serialized).expect("write plan");
                println!("plan written to {out} ({} bytes)", planned.serialized.len());
            }
        }
        Err(e) => {
            println!("ERR after {:.2}s: {e:#}", t0.elapsed().as_secs_f64());
            std::process::exit(1);
        }
    }
    let _ = Path::new("");
}
