// A binary of its own: the processes this test spawns would hold, until
// their exec, the descriptors other tests close (a port probed then freed),
// and cargo runs one test binary at a time.

/// A closed store frees its base at once, even while other threads spawn
/// processes: a child holds a copy of the lock's descriptor until its exec,
/// and the lock went with the last copy.
#[test]
fn a_closed_store_frees_its_base_while_processes_spawn() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serfa.db");
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let (done, stopped) = std::sync::mpsc::channel();
    for _ in 0..4 {
        let (stop, done) = (stop.clone(), done.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                // A bounded wait would slow the spawns this test races with.
                #[allow(clippy::disallowed_methods, reason = "`true` exits at once")]
                std::process::Command::new("true").status().unwrap();
            }
            done.send(()).unwrap();
        });
    }
    // The same opens take about ten times longer on the macOS runner. 200 are
    // enough there: without the unlock, more than 170 were refused on a Mac.
    let opens = if cfg!(target_os = "macos") { 200 } else { 2000 };
    let refused: Vec<_> = (0..opens)
        .filter_map(|_| serfa::sqlite::SqliteStore::open(&db).err())
        .collect();
    stop.store(true, Ordering::Relaxed);
    for _ in 0..4 {
        stopped
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }
    assert!(
        refused.is_empty(),
        "{} opens refused, the first: {}",
        refused.len(),
        refused[0]
    );
}
