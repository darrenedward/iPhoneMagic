//! Probe for phone photo albums + push (device-writing; use with care).
//! usage: probe-albums <state-dir> list
//!        probe-albums <state-dir> create <title>
//!        probe-albums <state-dir> delete <id>
//!        probe-albums <state-dir> add <id> <phone-path>...
//!        probe-albums <state-dir> remove <id> <phone-path>...
//!        probe-albums <state-dir> push <local-file>...
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("{}", usage());
        std::process::exit(2);
    }
    let state = PathBuf::from(&args[1]);
    let cmd = args[2].clone();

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

    if let Err(e) = run(&conn, &state, &cmd, &args).await {
        println!("ERR {e:#}");
        std::process::exit(1);
    }
}

async fn run(
    conn: &ios_core::ConnectedDevice,
    state: &PathBuf,
    cmd: &str,
    args: &[String],
) -> anyhow::Result<()> {
    let progress = |m: String| println!("{m}");
    match cmd {
        "list" => {
            let albums = iphonemagic::photosync::list_albums(conn, state).await?;
            for a in &albums {
                println!("ALBUM {} {:?} count={}", a.id, a.title, a.count);
                for m in a.members.iter().take(5) {
                    println!("  MEMBER {m}");
                }
                if a.members.len() > 5 {
                    println!("  MEMBER …and {} more", a.members.len() - 5);
                }
            }
            println!("{} albums", albums.len());
            Ok(())
        }
        "create" => {
            let title = args.get(3).expect("album title");
            let (msg, _) = iphonemagic::photosync::mutate_album(
                conn,
                state,
                iphonemagic::photosync::AlbumMutation::Create(title.clone()),
                &progress,
            )
            .await?;
            println!("{msg}");
            Ok(())
        }
        "delete" => {
            let id: i64 = args[3].parse().expect("album id");
            let (msg, _) = iphonemagic::photosync::mutate_album(
                conn,
                state,
                iphonemagic::photosync::AlbumMutation::Delete(id),
                &progress,
            )
            .await?;
            println!("{msg}");
            Ok(())
        }
        "add" | "remove" => {
            let id: i64 = args[3].parse().expect("album id");
            let files: Vec<String> = args[4..].to_vec();
            let mutation = if cmd == "add" {
                iphonemagic::photosync::AlbumMutation::Add(id, files)
            } else {
                iphonemagic::photosync::AlbumMutation::Remove(id, files)
            };
            let (msg, _) =
                iphonemagic::photosync::mutate_album(conn, state, mutation, &progress).await?;
            println!("{msg}");
            Ok(())
        }
        "repair" => {
            let n = iphonemagic::photosync::repair_asset_states(conn, state).await?;
            println!("repaired {n} state value(s)");
            Ok(())
        }
        "pushalbum" => {
            // usage: pushalbum <album-id|new:Title> <file>...
            let spec = args[3].clone();
            let target = if let Some(title) = spec.strip_prefix("new:") {
                iphonemagic::photosync::AlbumTarget::New(title.to_string())
            } else {
                iphonemagic::photosync::AlbumTarget::Existing(spec.parse().expect("album id"))
            };
            let files: Vec<PathBuf> = args[4..].iter().map(PathBuf::from).collect();
            let msg =
                iphonemagic::photosync::push_and_add_to_album(conn, state, &files, &target, &progress)
                    .await?;
            println!("{msg}");
            Ok(())
        }
        "push" => {
            let files: Vec<PathBuf> = args[3..].iter().map(PathBuf::from).collect();
            let paths =
                iphonemagic::photosync::push_photos(conn, state, &files, &progress).await?;
            println!("pushed {} photo(s): {:?}", paths.len(), paths);
            Ok(())
        }
        other => {
            eprintln!("unknown command {other}\n{}", usage());
            std::process::exit(2);
        }
    }
}

fn usage() -> String {
    "usage: probe-albums <state-dir> list|create <title>|delete <id>|add <id> <path>...|remove <id> <path>...|pushalbum <id|new:Title> <file>...|push <file>...".into()
}
