//! Offline/live probe: engine pull (snapshot capture only, no device
//! writes) and report the phone track count.
//! usage: probe-pull <state-dir>
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let state = PathBuf::from(std::env::args().nth(1).expect("usage: probe-pull <state-dir>"));
    rustunes::engine::Engine::init_source_cache(state.join("source-cache"), true);
    let device = rustunes::engine::DeviceConfig::new(None, None).expect("device config");
    let engine = rustunes::engine::Engine::new(
        rustunes::engine::Config {
            device,
            deadline: None,
            cancelled: Arc::new(AtomicBool::new(false)),
        },
        |ev| {
            match &ev {
                rustunes::engine::Event::ReadingDeviceSnapshot => println!("reading device snapshot"),
                rustunes::engine::Event::Observation(obs) => {
                    println!("observation: {:?}", std::mem::discriminant(obs))
                }
                other => println!("event: {:?}", std::mem::discriminant(other)),
            }
            Ok(())
        },
    );
    let req = rustunes::engine::PullRequest {
        state: &state,
        library: None,
        recursive: true,
        dry_run: false,
        seconds: 300,
        tracks_into: None,
    };
    match engine.pull(req).await {
        Ok(report) => {
            println!(
                "OK phone_tracks={} matched={} copied={} unbound={} gone={} carried={}",
                report.phone_tracks,
                report.matched,
                report.copied.len(),
                report.unbound.len(),
                report.gone,
                report.carried
            );
            println!("run={}", report.run.display());
        }
        Err(e) => {
            println!("ERR {e:#}");
            std::process::exit(1);
        }
    }
}
