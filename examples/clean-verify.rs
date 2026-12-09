// scratch: normalize + read verify a cleaned local copy; not committed
fn main() {
    let db = std::path::Path::new("/tmp/phone-cleaned/MediaLibrary.sqlitedb");
    let scratch = std::env::temp_dir().join("clean-verify-scratch"); std::fs::create_dir_all(&scratch).unwrap();
    let rep = iphonemagic::sync::normalize::normalize_album_artists(db).expect("normalize");
    println!("normalize report: {rep:?}");
    match music_protocol::catalogue::sqlite::read_snapshot(db, None, &scratch) {
        Ok(cat) => println!("READ OK tracks={} albums={} artists={} user_version={}",
            cat.tracks().len(), cat.albums().len(), cat.artists().len(), cat.user_version()),
        Err(e) => { println!("READ ERR {e}"); std::process::exit(1); }
    }
}
