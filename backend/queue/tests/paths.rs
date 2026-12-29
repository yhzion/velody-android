//! Storage must fail before a substituted path is opened or its target changed.

use std::fs::{self, Permissions};
use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use velody_queue::db::{self, Database, DbError};
use velody_queue::{backup, sys};

mod support;
use support::TestDir;

const FILES: [&str; 5] = [
    "queue.lock",
    "queue.db",
    "queue.db-wal",
    "queue.db-shm",
    "queue.db-journal",
];

fn mode(path: &Path) -> u32 {
    path.symlink_metadata().unwrap().permissions().mode() & 0o7777
}

fn fifo(path: &Path) {
    assert!(
        sys::status(Command::new("mkfifo").arg(path))
            .unwrap()
            .success()
    );
    assert!(path.symlink_metadata().unwrap().file_type().is_fifo());
}

fn rejected<T>(result: Result<T, DbError>, path: &Path) {
    let err = result.err().unwrap_or_else(|| panic!("accepted {path:?}"));
    assert_eq!(err.exit_code(), 2);
    assert!(
        matches!(&err, DbError::Io(p, _) | DbError::Symlink(p) if p == path),
        "{path:?}: {err}"
    );
}

#[test]
fn startup_does_not_follow_links_or_change_their_targets() {
    for name in ["", "backups", "work"].into_iter().chain(FILES) {
        let top = TestDir::new("storage-link");
        let home = top.join("queue");
        let target = top.join("target");
        let link = if name.is_empty() {
            home.clone()
        } else {
            fs::create_dir(&home).unwrap();
            home.join(name)
        };
        let directory = !FILES.contains(&name);
        let marker = if directory {
            fs::create_dir(&target).unwrap();
            target.join("keep")
        } else {
            target.clone()
        };
        sys::write_file(&marker, "unrelated").unwrap();
        let original = if directory { 0o750 } else { 0o640 };
        fs::set_permissions(&target, Permissions::from_mode(original)).unwrap();
        symlink(&target, &link).unwrap();
        rejected(db::prepare_storage(&home), &link);
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
        assert_eq!(mode(&target), original);
        if directory {
            assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
            fs::remove_dir_all(&target).unwrap();
        } else {
            fs::remove_file(&target).unwrap();
        }
        rejected(db::prepare_storage(&home), &link);
        assert!(!target.exists());
    }
}

#[test]
fn special_files_never_become_database_files_or_locks() {
    for name in FILES {
        for pipe in [false, true] {
            let home = TestDir::new("storage-type");
            let path = home.join(name);
            if pipe {
                fifo(&path);
            } else {
                fs::create_dir(&path).unwrap();
            }
            fs::set_permissions(&path, Permissions::from_mode(0o750)).unwrap();
            rejected(db::prepare_storage(&home), &path);
            assert_eq!(mode(&path), 0o750);
            assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
        }
    }
}

#[test]
fn opening_rechecks_the_database_and_sidecars_after_startup() {
    for name in FILES.into_iter().filter(|name| *name != "queue.lock") {
        let home = TestDir::new("storage-reopen");
        let store = db::prepare_storage(&home).unwrap();
        let path = home.join(name);
        let target = home.join("target");
        sys::write_file(&target, "unrelated").unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o640)).unwrap();
        symlink(&target, &path).unwrap();
        let open = || db::open_database(&store.db_path, &store.backups_dir);
        rejected(open(), &path);
        assert_eq!(mode(&target), 0o640);
        assert_eq!(fs::read(&target).unwrap(), b"unrelated");
        fs::remove_file(&path).unwrap();
        fifo(&path);
        rejected(open(), &path);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        rejected(open(), &path);
        fs::remove_dir(&path).unwrap();
        assert!(!store.db_path.exists());
        assert!(matches!(open(), Ok(Database::Ready(_))));
    }
}

#[test]
fn a_swapped_backup_folder_never_receives_a_copy_or_cleanup() {
    let home = TestDir::new("storage-backup");
    let store = db::prepare_storage(&home).unwrap();
    let db = db::open_database(&store.db_path, &store.backups_dir).unwrap();
    assert!(matches!(db, Database::Ready(_)));
    let outside = TestDir::new("outside-backups");
    let marker = outside.join("queue-20000101-000000.db.part");
    sys::write_file(&marker, "unrelated").unwrap();
    let check = || backup::check(&store.db_path, &store.backups_dir, || true, |_| {});
    fs::remove_dir(&store.backups_dir).unwrap();
    symlink(&outside, &store.backups_dir).unwrap();
    assert!(check().is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
    fs::remove_file(&store.backups_dir).unwrap();
    fifo(&store.backups_dir);
    assert!(check().is_err());
    fs::remove_file(&store.backups_dir).unwrap();
    fs::create_dir(&store.backups_dir).unwrap();
    let copy = check().unwrap().expect("first daily copy");
    assert_eq!(mode(&copy), 0o600);
}
