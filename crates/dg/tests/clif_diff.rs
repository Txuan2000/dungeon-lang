#[path = "common/backends.rs"]
mod backends;

use backends::{assert_same_output, programs, root, zig_installed};
use std::path::Path;
use std::process::Command;

const NOTE: &str = "ghi chú: backend clif chưa hỗ trợ";

#[test]
fn host_backends_agree() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    assert_same_output(&["run", "--backend", "c"], &["run", "--backend", "clif"]);
}

fn wsl_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_start_matches("//?/");
    match s.split_once(':') {
        Some((d, rest)) => format!("/mnt/{}{rest}", d.to_lowercase()),
        None => s.to_string(),
    }
}

#[test]
fn linux_backends_agree_under_wsl() {
    if !cfg!(windows) || !zig_installed() {
        eprintln!("SKIPPED: needs Windows host + zig");
        return;
    }
    if std::env::var_os("DG_TEST_WSL").is_none()
        || !Command::new("wsl.exe")
            .args(["-e", "true"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    {
        eprintln!("SKIPPED: DG_TEST_WSL not set or wsl.exe not usable");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("dg-clif-linux-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut same, mut fell, mut zig_link, mut diff) = (0, 0, 0, vec![]);
    for f in programs() {
        let mut res = vec![];
        let mut flags = (false, false);
        for (i, clif) in [false, true].into_iter().enumerate() {
            let exe = tmp.join(format!("t{i}"));
            let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
            c.current_dir(root())
                .args(["build", "--target", "linux-x64"])
                .args(["--backend", if clif { "clif" } else { "c" }]);
            let b = c.arg(&f).arg("-o").arg(&exe).output().unwrap();
            let err = String::from_utf8_lossy(&b.stderr);
            assert!(b.status.success(), "{}: {err}", f.display());
            if clif {
                flags = (err.contains(NOTE), err.contains("linker riêng"));
            }
            let r = Command::new("wsl.exe")
                .args(["-e", &wsl_path(&exe)])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            res.push((r.stdout, r.stderr, r.status.code()));
        }
        fell += flags.0 as usize;
        zig_link += flags.1 as usize;
        if res[0] != res[1] {
            diff.push(format!(
                "{}: exit {:?} vs {:?}",
                f.display(),
                res[0].2,
                res[1].2
            ));
        } else if !flags.0 && !flags.1 {
            same += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!(
        "clif differential (linux-x64 own linker under WSL): identical {same}, fell back to C {fell}, linker fell back to zig {zig_link}, differed {}",
        diff.len()
    );
    assert!(
        diff.is_empty(),
        "backends differ:
{}",
        diff.join(
            "
"
        )
    );
    assert!(zig_link == 0, "own linker failed on {zig_link} programs");
    assert!(same > 0, "the clif backend built nothing");
}
