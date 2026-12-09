// scratch: publish exactly one song (additive); not committed
#[tokio::main]
async fn main() {
    let source = std::path::Path::new("/tmp/one-song");
    let state = std::env::temp_dir().join("publish-one-state");
    std::fs::create_dir_all(&state).unwrap();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    match iphonemagic::musicmod::publish_music(
        source,
        &state,
        "iphonemagic",
        Some("00008101-000D19DC0E12001E".into()),
        None,
        cancel,
        |_ev| {
            println!("engine event");
            Ok(())
        },
        None,
        &[],
        &[],
    )
    .await
    {
        Ok(result) => println!("OK {result:#?}"),
        Err(e) => { println!("ERR {e:#}"); std::process::exit(1); }
    }
}
