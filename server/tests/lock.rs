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
    let spawners: Vec<_> = (0..4)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    #[allow(clippy::disallowed_methods, reason = "true exits at once")]
                    std::process::Command::new("true").status().unwrap();
                }
            })
        })
        .collect();
    let refused: Vec<_> = (0..2000)
        .filter_map(|_| serfa::sqlite::SqliteStore::open(&db).err())
        .collect();
    stop.store(true, Ordering::Relaxed);
    for spawner in spawners {
        #[allow(
            clippy::disallowed_methods,
            reason = "a spawner stops after its current `true`"
        )]
        spawner.join().unwrap();
    }
    assert!(
        refused.is_empty(),
        "{} opens refused, the first: {}",
        refused.len(),
        refused[0]
    );
}
