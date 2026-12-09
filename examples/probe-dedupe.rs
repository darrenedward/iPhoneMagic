//! One-off cleanup: delete duplicate phone assets listed in a
//! file (one DCIM path per line) via the same locked surgery as
//! the GUI's photo delete.
//! usage: probe-dedupe <state-dir> <paths.txt>
use std::io::BufRead;
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: probe-dedupe <state-dir> <paths.txt>");
        std::process::exit(2);
    }
    let state = PathBuf::from(&args[1]);
    let paths: Vec<String> = std::io::BufReader::new(
        std::fs::File::open(&args[2]).expect("open paths file"),
    )
    .lines()
    .map(|l| l.unwrap_or_default())
    .filter(|l| !l.trim().is_empty())
    .collect();
    println!("deleting {} path(s)", paths.len());

    let devices = ios_core::list_devices().await.expect("list devices");
    let dev = devices.first().expect("no device");
    let conn = ios_core::connect(
        &dev.udid,
        ios_core::ConnectOptions {
            pair_record_path: None,
            skip_tunnel: true,
            ..Default::default()
        },
    )
    .await
    .expect("connect");

    let progress = |m: String| println!("{m}");
    match iphonemagic::photosync::delete_phone_photos(&conn, &state, &paths, &progress).await {
        Ok(msg) => println!("DONE {msg}"),
        Err(e) => {
            println!("ERR {e:#}");
            std::process::exit(1);
        }
    }
}
