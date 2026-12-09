// Probe: run the catalogue reader over a captured MediaLibrary copy.
fn main() {
    let db = std::env::args().nth(1).expect("usage: probe-catalog <MediaLibrary.sqlitedb>");
    let scratch = std::path::Path::new("/tmp/probe-scratch");
    std::fs::create_dir_all(scratch).unwrap();
    match music_protocol::catalogue::sqlite::read_snapshot(std::path::Path::new(&db), None, scratch) {
        Ok(cat) => println!("OK tracks={} albums={} artists={}", cat.tracks().len(), cat.albums().len(), cat.artists().len()),
        Err(e) => { println!("ERR {e:#}"); std::process::exit(1); }
    }
}
