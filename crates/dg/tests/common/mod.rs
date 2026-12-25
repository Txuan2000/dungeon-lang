//! Shared by the package tests: self-cleaning temp dirs.
#![allow(dead_code)]
use std::path::{Path, PathBuf};

/// Unique temp dir `<root>/<prefix><name>_<pid>`; on drop (also when the test fails) it clears the
/// read-only bits that `pkg::seal` set and removes the tree. Only ever removes a path directly
/// inside `root` whose name starts with `prefix`.
pub struct TmpDir {
    path: PathBuf,
    root: PathBuf,
    prefix: String,
}

impl TmpDir {
    pub fn new(root: &Path, prefix: &str, name: &str) -> TmpDir {
        assert!(!prefix.is_empty() && !name.contains(['/', '\\']));
        let t = TmpDir {
            path: root.join(format!("{prefix}{name}_{}", std::process::id())),
            root: root.to_path_buf(),
            prefix: prefix.to_string(),
        };
        t.cleanup(); // leftovers of a previous run with the same pid
        std::fs::create_dir_all(&t.path).unwrap();
        t
    }

    fn cleanup(&self) {
        let guarded = self.path.parent() == Some(self.root.as_path())
            && self
                .path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(&self.prefix));
        if !guarded || !self.path.exists() {
            return;
        }
        fn unseal(p: &Path) {
            let Ok(rd) = std::fs::read_dir(p) else { return };
            for e in rd.flatten() {
                let q = e.path();
                if q.is_dir() {
                    unseal(&q);
                } else if let Ok(m) = std::fs::metadata(&q) {
                    let mut perm = m.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perm.set_readonly(false);
                    let _ = std::fs::set_permissions(&q, perm);
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
            }
        }
        unseal(&self.path);
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl std::ops::Deref for TmpDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        self.cleanup();
    }
}
