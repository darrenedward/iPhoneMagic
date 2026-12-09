//! Rebuild experiment: plan a two-way sync against an EMPTY
//! local folder with a FRESH state dir (no manifest/links), i.e.
//! exactly what a rebuild-from-phone would download if the real
//! library and sync memory were backed up and started over.
//! Read-only: computes the plan, writes the pull lists as TSVs
//! (remote, bucket, name, size) next to the state dir.
//! usage: probe-rebuild-plan <state-dir> <photos-dir>
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: probe-rebuild-plan <state-dir> <photos-dir>");
        std::process::exit(2);
    }
    let state = PathBuf::from(&args[1]);
    let photos_dir = PathBuf::from(&args[2]);
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&photos_dir).unwrap();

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

    let plan = iphonemagic::photosync::plan_sync(
        &conn,
        &state,
        &photos_dir,
        iphonemagic::photosync::PhotoSyncDirection::TwoWay,
        true,
    )
    .await
    .expect("plan");

    let aae = plan
        .pull
        .iter()
        .filter(|(r, _)| r.to_ascii_lowercase().ends_with(".aae"))
        .count();
    println!("pull (library downloads): {}", plan.pull.len());
    println!("pull .aae sidecars: {aae}");
    println!("album_pull (folder copies): {}", plan.album_pull.len());
    println!("push: {}", plan.push.len());
    println!(
        "album_push files: {}",
        plan.album_push.iter().map(|(_, f)| f.len()).sum::<usize>()
    );
    println!(
        "album_link files: {}",
        plan.album_link.iter().map(|(_, f)| f.len()).sum::<usize>()
    );
    println!("skipped_existing: {}", plan.skipped_existing);
    println!("skipped_nonpushable: {}", plan.skipped_nonpushable);
    println!("probable: {}", plan.probable.len());

    // TSVs for offline comparison with the real library.
    let mut out = String::from("remote\tbucket\tname\tsize\n");
    for (remote, _) in &plan.pull {
        let bucket = remote.split('/').nth(1).unwrap_or("");
        let name = remote.rsplit('/').next().unwrap_or(remote);
        out.push_str(&format!("{remote}\t{bucket}\t{name}\t0\n"));
    }
    std::fs::write(state.join("rebuild-pull.tsv"), out).unwrap();
    let mut out = String::from("remote\talbum\tname\tsize\n");
    for (remote, dest, size) in &plan.album_pull {
        let name = remote.rsplit('/').next().unwrap_or(remote);
        let _ = dest;
        out.push_str(&format!("{remote}\t\t{name}\t{size}\n"));
    }
    std::fs::write(state.join("rebuild-album-pull.tsv"), out).unwrap();
    println!("wrote TSVs to {}", state.display());
}
