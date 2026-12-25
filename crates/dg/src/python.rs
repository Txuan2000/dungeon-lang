use crate::cdeps::{CEnv, Manifest};
use crate::{toolchain, Target};
use std::path::Path;
use std::process::Stdio;

const PROBE: &str = r#"
import ctypes, os, site, sys, sysconfig
v = sysconfig.get_config_var
if sys.platform == "win32":
    names = [os.path.join(sys.base_prefix, "python%d%d.dll" % sys.version_info[:2])]
else:
    dirs = [v("LIBDIR"), v("PYTHONFRAMEWORKPREFIX"), os.path.join(v("LIBDIR") or "", v("MULTIARCH") or "")]
    files = [v("INSTSONAME"), v("LDLIBRARY")]
    names = [os.path.join(d, f) for d in dirs for f in files if d and f and not f.endswith(".a")]
    names = [n for n in names if os.path.exists(n)] + [f for f in files if f and not f.endswith(".a")]
def loads(name):
    try:
        ctypes.CDLL(name)
        return True
    except OSError:
        return False
found = next((n for n in names if loads(n)), None)
if sys.version_info < (3, 8):
    sys.exit("cần Python 3.8 trở lên")
if found is None:
    sys.exit("bản Python này không có thư viện dùng chung (libpython); trên Debian/Ubuntu cài gói libpython3-dev")
paths = [p for p in sys.path if p]
if sys.prefix == sys.base_prefix:
    paths.append(site.getusersitepackages())
sys.stdout.buffer.write("\n".join([found] + paths).encode())
"#;

pub fn target_for(m: Option<&Manifest>, target: &'static Target) -> &'static Target {
    let wanted = m.is_some_and(|m| m.host_deps.python.is_some());
    if wanted && target.triple.contains("musl") {
        return crate::find_target(&format!("{}-gnu", target.name)).unwrap_or(target);
    }
    target
}

pub fn setup(env: &mut CEnv, m: &Manifest, target: &Target, src: &Path) -> Result<(), String> {
    let Some(name) = &m.host_deps.python else {
        return Ok(());
    };
    if !matches!(target.os, "windows" | "linux" | "macos") {
        return Ok(());
    }
    if target.triple.contains("musl") {
        return Err(
            "gọi Python cần libc động: thêm `--target linux-x64-gnu` (hoặc bản gnu của máy này)"
                .into(),
        );
    }
    let out = toolchain::host_tool(name)
        .args(["-I", "-c", PROBE])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("[host-deps] python: không chạy được `{name}`: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("[host-deps] python: `{name}`: {}", why.trim()));
    }
    let found = String::from_utf8(out.stdout)
        .map_err(|_| format!("[host-deps] python: `{name}` trả lời không phải UTF-8"))?;
    let (library, paths) = found.split_once('\n').unwrap_or((&found, ""));
    let src = std::path::absolute(src).map_err(|e| e.to_string())?;
    env.python = Some(format!("{library}\n{}\n{paths}", src.display()));
    Ok(())
}
