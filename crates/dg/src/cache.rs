use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const MAX_BUILDS: u64 = 3 << 30;
const MAX_ZIG: u64 = 2 << 30;
const REBUILT_ON_DEMAND: [&str; 7] = ["build", "llvm", "clif", "obj", "cbind", "script", "rust"];

struct Use {
    cache: PathBuf,
    lock: Option<File>,
}

static USE: Mutex<Option<Use>> = Mutex::new(None);

fn lock_file(cache: &Path) -> std::io::Result<File> {
    fs::create_dir_all(cache)?;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("in-use.lock"))
}

pub fn hold(cache: &Path) {
    let mut used = USE.lock().unwrap_or_else(|e| e.into_inner());
    if used.as_ref().is_some_and(|u| u.lock.is_some()) {
        return;
    }
    *used = Some(Use {
        cache: cache.to_path_buf(),
        lock: lock_file(cache)
            .ok()
            .filter(|file| file.lock_shared().is_ok()),
    });
}

pub fn release() {
    if let Some(used) = USE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        used.lock = None;
    }
}

struct Entry {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
}

fn size_of(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| size_of(&e.path()))
            .sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

fn entries(dir: &Path) -> Vec<Entry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            Some(Entry {
                modified: e.metadata().ok()?.modified().ok()?,
                size: size_of(&e.path()),
                path: e.path(),
            })
        })
        .collect()
}

fn outdated(mut all: Vec<Entry>, now: SystemTime, limit: u64) -> Vec<Entry> {
    all.sort_by_key(|e| std::cmp::Reverse(e.modified));
    let mut kept = 0;
    all.retain(|e| {
        let age = now.duration_since(e.modified).unwrap_or_default();
        kept += e.size;
        age > MAX_AGE || kept > limit
    });
    all
}

fn tidied_recently(stamp: &Path, now: SystemTime) -> bool {
    fs::metadata(stamp)
        .and_then(|m| m.modified())
        .is_ok_and(|t| now.duration_since(t).unwrap_or_else(|e| e.duration()) < DAY)
}

pub fn tidy_after_use() {
    let used = USE.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(Use { cache, lock }) = used else {
        return;
    };
    drop(lock);
    let freed = tidy_to(&cache, SystemTime::now(), MAX_BUILDS, MAX_ZIG);
    if freed >= 1 << 20 {
        eprintln!("đã dọn {} MB cache cũ của dg", freed >> 20);
    }
}

fn tidy_to(cache: &Path, now: SystemTime, max_builds: u64, max_zig: u64) -> u64 {
    let stamp = cache.join("tidied");
    if tidied_recently(&stamp, now) {
        return 0;
    }
    let Ok(lock) = lock_file(cache) else { return 0 };
    let mark = || File::create(&stamp)?.set_modified(now);
    if lock.try_lock().is_err() || mark().is_err() {
        return 0;
    }
    let builds = REBUILT_ON_DEMAND
        .iter()
        .flat_map(|sub| entries(&cache.join(sub)))
        .collect();
    let mut old = outdated(builds, now, max_builds);
    let zig = cache.join("zig");
    let size = size_of(&zig);
    if size > max_zig {
        old.push(Entry {
            path: zig,
            modified: now,
            size,
        });
    }
    let trash = cache.join("trash");
    let _ = fs::remove_dir_all(&trash);
    if old.is_empty() || fs::create_dir_all(&trash).is_err() {
        return 0;
    }
    let freed = old
        .iter()
        .enumerate()
        .filter(|(i, e)| fs::rename(&e.path, trash.join(i.to_string())).is_ok())
        .map(|(_, e)| e.size)
        .sum();
    drop(lock);
    let _ = fs::remove_dir_all(&trash);
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache_with(name: &str, files: &[(&str, u64, usize)]) -> (PathBuf, SystemTime) {
        let dir = std::env::temp_dir().join(format!("dg-cache-{name}-{}", std::process::id()));
        let now = SystemTime::now();
        for (file, days, size) in files {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![0; *size]).unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(now - DAY * *days as u32).unwrap();
        }
        (dir, now)
    }

    fn left(dir: &Path, files: &[&str]) -> Vec<bool> {
        files.iter().map(|f| dir.join(f).exists()).collect()
    }

    #[test]
    fn old_builds_go_and_downloads_stay() {
        let (dir, now) = cache_with(
            "age",
            &[
                ("llvm/old.o", 15, 10),
                ("llvm/new.o", 13, 10),
                ("src/kept/main.c", 99, 10),
                ("pkg/kept/dg.toml", 99, 10),
            ],
        );
        assert_eq!(tidy_to(&dir, now, 1000, 1000), 10);
        let files = [
            "llvm/old.o",
            "llvm/new.o",
            "src/kept/main.c",
            "pkg/kept/dg.toml",
            "trash",
        ];
        assert_eq!(left(&dir, &files), [false, true, true, true, false]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_oldest_builds_go_when_the_cache_is_too_big() {
        let (dir, now) = cache_with(
            "size",
            &[
                ("clif/a.o", 1, 40),
                ("llvm/b.o", 2, 40),
                ("clif/c.o", 3, 40),
                ("zig/o/x.o", 1, 101),
            ],
        );
        assert_eq!(tidy_to(&dir, now, 100, 100), 141);
        assert_eq!(
            left(&dir, &["clif/a.o", "llvm/b.o", "clif/c.o", "zig"]),
            [true, true, false, false]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cache_in_use_is_left_alone() {
        let (dir, now) = cache_with("busy", &[("obj/old.o", 30, 10)]);
        let other = lock_file(&dir).unwrap();
        other.lock_shared().unwrap();
        assert_eq!(tidy_to(&dir, now, 1000, 1000), 0);
        assert!(dir.join("obj/old.o").exists());
        drop(other);
        assert_eq!(tidy_to(&dir, now, 1000, 1000), 10);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn it_runs_once_a_day() {
        let (dir, now) = cache_with("daily", &[("obj/a.o", 1, 10)]);
        assert_eq!(tidy_to(&dir, now, 1000, 1000), 0);
        assert_eq!(tidy_to(&dir, now, 0, 0), 0);
        let later = now + DAY * 2;
        assert_eq!(tidy_to(&dir, later, 0, 0), 10);
        fs::write(dir.join("obj/b.o"), [0; 7]).unwrap();
        assert_eq!(tidy_to(&dir, later, 0, 0), 0);
        assert_eq!(tidy_to(&dir, later + DAY * 2, 0, 0), 7);
        fs::remove_dir_all(&dir).unwrap();
    }
}
