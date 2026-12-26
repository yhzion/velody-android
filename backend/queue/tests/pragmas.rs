use velody_queue::db::open;

fn fresh_db() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("velody-queue-pragmas-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("queue.db");
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn pragmas_hold_on_a_live_connection() {
    let path = fresh_db();
    let conn = open(&path).expect("open through the crate entry");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode");
    assert_eq!(journal_mode, "wal");
    let synchronous: i64 = conn
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .expect("synchronous");
    assert_eq!(synchronous, 2, "FULL");
    let foreign_keys: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .expect("foreign_keys");
    assert_eq!(foreign_keys, 1);
    let busy_timeout: i64 = conn
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .expect("busy_timeout");
    assert_eq!(busy_timeout, 5000);
    let wal_autocheckpoint: i64 = conn
        .query_row("PRAGMA wal_autocheckpoint", [], |row| row.get(0))
        .expect("wal_autocheckpoint");
    assert_eq!(wal_autocheckpoint, 1000);
    let journal_size_limit: i64 = conn
        .query_row("PRAGMA journal_size_limit", [], |row| row.get(0))
        .expect("journal_size_limit");
    assert_eq!(journal_size_limit, 67_108_864);
    drop(conn);
    let _ = std::fs::remove_file(&path);
}
