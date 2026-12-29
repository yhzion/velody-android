use std::fs::{self, DirBuilder, Permissions};
use std::io::{ErrorKind, Write};
use std::ops::Deref;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir();
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{tag}-{}-{n}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                // A previous process with this pid may have left a folder behind.
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create test directory {path:?}: {e}"),
            }
        }
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        self
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let mut removed = fs::remove_dir_all(&self.0);
        // Tests of unreadable or unwritable folders can unwind before restoring access.
        if removed
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
            && fs::symlink_metadata(&self.0).is_ok_and(|m| m.is_dir())
        {
            removed = fs::set_permissions(&self.0, Permissions::from_mode(0o700))
                .and_then(|()| fs::remove_dir_all(&self.0));
        }
        if let Err(e) = removed
            && e.kind() != ErrorKind::NotFound
        {
            let path = &self.0;
            if std::thread::panicking() {
                drop(writeln!(
                    std::io::stderr(),
                    "remove test directory {path:?}: {e}"
                ));
            } else {
                panic!("remove test directory {path:?}: {e}");
            }
        }
    }
}
