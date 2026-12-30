use crate::cdeps::{CDep, CEnv, HostDeps, Resolved, Source};
use crate::{toolchain, Target};
use std::path::{Path, PathBuf};

const URL: &str = "https://github.com/Mbed-TLS/mbedtls/archive/refs/tags/mbedtls-3.6.8.tar.gz";
const SHA256: &str = "245c192db137c25224b02f72c06f77144d1f2f29823648a022e20fc159b45260";
const SQLITE_URL: &str = "https://sqlite.org/2026/sqlite-amalgamation-3540100.zip";
const SQLITE_SHA256: &str = "0a9c8e34352dad46006aa82836d5383bff9dc6bc9ce5a60553c05aa30e6ad1f9";
const SQLITE_GLUE: &str = "dg_sqlite.c";
const SQLITE_DEFINES: &[&str] = &[
    "SQLITE_OMIT_LOAD_EXTENSION",
    "SQLITE_ENABLE_FTS5",
    "SQLITE_DQS=0",
];
const GLFW_URL: &str = "https://github.com/glfw/glfw/archive/refs/tags/3.4.tar.gz";
const GLFW_SHA256: &str = "c038d34200234d071fae9345bc455e4a8f2f544ab60150765d7704e08f3dac01";
const X11_URL: &str = "https://github.com/allyourcodebase/x11-headers/archive/947022308236478b13fd39b638bf8a2264725751.tar.gz";
const X11_SHA256: &str = "c7bd08f6b582317f2ed07e2ab3d293a9559824ea0f633f1e6bfc0d3c7d7c7808";
const GRAPHICS_GLUE: &str = "dg_graphics.c";
const GLFW_SHARED: &[&str] = &[
    "context.c",
    "egl_context.c",
    "init.c",
    "input.c",
    "monitor.c",
    "null_init.c",
    "null_joystick.c",
    "null_monitor.c",
    "null_window.c",
    "osmesa_context.c",
    "platform.c",
    "vulkan.c",
    "window.c",
];
const GLFW_WINDOWS: &[&str] = &[
    "wgl_context.c",
    "win32_init.c",
    "win32_joystick.c",
    "win32_module.c",
    "win32_monitor.c",
    "win32_thread.c",
    "win32_time.c",
    "win32_window.c",
];
const GLFW_LINUX: &[&str] = &[
    "glx_context.c",
    "linux_joystick.c",
    "posix_module.c",
    "posix_poll.c",
    "posix_thread.c",
    "posix_time.c",
    "x11_init.c",
    "x11_monitor.c",
    "x11_window.c",
    "xkb_unicode.c",
];
const GLFW_MACOS: &[&str] = &[
    "cocoa_init.m",
    "cocoa_joystick.m",
    "cocoa_monitor.m",
    "cocoa_time.c",
    "cocoa_window.m",
    "nsgl_context.m",
    "posix_module.c",
    "posix_thread.c",
];
const MACOS_FRAMEWORKS: &[&str] = &["Cocoa", "IOKit", "CoreFoundation", "OpenGL"];
const GLUE: &str = "dg_mbedtls.c";
const DTLS_GLUE: &str = "dg_mbedtls_dtls.c";
const READY: &str = "dg_mbedtls_ready.c";
const CONFIG: &str = "dg_mbedtls_config.h";
const CRL_RULES: &str = "dg_crl.h";

fn calls(program: &dg_ir::Program, prefix: &str) -> bool {
    program
        .funcs
        .iter()
        .filter_map(|f| f.extern_c.as_deref())
        .any(|name| name.starts_with(prefix))
}

fn library_sources(root: &Path) -> Result<Vec<String>, String> {
    let mut sources: Vec<String> = std::fs::read_dir(root.join("library"))
        .map_err(|e| format!("không đọc được mã nguồn mbedTLS: {e}"))?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".c"))
        .map(|name| format!("library/{name}"))
        .collect();
    sources.sort();
    Ok(sources)
}

fn part(
    name: &str,
    (url, sha256): (&str, &str),
    (root, id): (&Path, &str),
    sources: Vec<String>,
    include: Vec<String>,
    defines: &[String],
) -> Resolved {
    let dep = CDep {
        name: name.into(),
        source: Source::Url {
            url: url.into(),
            sha256: Some(sha256.into()),
        },
        include,
        host_flags: vec![],
        sources,
        defines: defines.to_vec(),
        libs: vec![],
        script: None,
        cargo: false,
    };
    Resolved {
        dep,
        build_dir: root.into(),
        root: root.into(),
        id: id.into(),
    }
}

fn draws(program: &dg_ir::Program) -> bool {
    calls(program, "dg_graphics_")
}

pub fn target_for(program: &dg_ir::Program, target: &'static Target) -> &'static Target {
    if draws(program) && target.triple.contains("musl") {
        return crate::find_target(&format!("{}-gnu", target.name)).unwrap_or(target);
    }
    target
}

pub fn objects(
    program: &dg_ir::Program,
    target: &Target,
    env: &mut CEnv,
) -> Result<Vec<PathBuf>, String> {
    let mut objects = mbedtls(program, target)?;
    if target.arch != "wasm32" && calls(program, "dg_sqlite_") {
        objects.extend(sqlite(target)?);
    }
    if target.arch != "wasm32" && draws(program) {
        objects.extend(graphics(target, env)?);
    }
    Ok(objects)
}

fn graphics(target: &Target, env: &mut CEnv) -> Result<Vec<PathBuf>, String> {
    if target.triple.contains("musl") {
        return Err(format!(
            "std.graphics nạp thư viện X11 và OpenGL của máy lúc chạy nên cần bản glibc: đổi `--target {}` thành `linux-x64-gnu` hoặc `linux-arm64-gnu`",
            target.name
        ));
    }
    let host = HostDeps {
        frameworks: match target.os {
            "macos" => MACOS_FRAMEWORKS.iter().map(|f| f.to_string()).collect(),
            _ => vec![],
        },
        ..HostDeps::default()
    };
    if target.os == "macos" && (!cfg!(target_os = "macos") || host.sdk().is_none()) {
        return Err(
            "std.graphics cho macOS cần SDK của Apple: build trên máy Mac đã chạy `xcode-select --install`".into(),
        );
    }
    let (library, id) = toolchain::fetch_source(GLFW_URL, Some(GLFW_SHA256))?;
    let (glue, glue_id) =
        toolchain::keep_files("graphics", &[(GRAPHICS_GLUE, dg_cgen::GRAPHICS_GLUE)])?;
    let (own, defines): (&[&str], &[&str]) = match target.os {
        "windows" => (GLFW_WINDOWS, &["_GLFW_WIN32", "UNICODE", "_UNICODE"]),
        "macos" => (GLFW_MACOS, &["_GLFW_COCOA", "GL_SILENCE_DEPRECATION"]),
        _ => (GLFW_LINUX, &["_GLFW_X11", "_GNU_SOURCE"]),
    };
    let defines: Vec<String> = defines.iter().map(|d| d.to_string()).collect();
    let mut include = vec!["include".to_string()];
    if target.os == "linux" {
        let (headers, _) = toolchain::fetch_source(X11_URL, Some(X11_SHA256))?;
        include.push(headers.to_string_lossy().into_owned());
    }
    let sources = GLFW_SHARED.iter().chain(own);
    let from = (GLFW_URL, GLFW_SHA256);
    let mut window = part(
        "glfw",
        from,
        (&library, &id),
        sources.map(|s| format!("src/{s}")).collect(),
        include,
        &defines,
    );
    window.dep.host_flags = host.compile_flags();
    let at = |dir: &str| library.join(dir).to_string_lossy().into_owned();
    let drawing = part(
        "glfw",
        from,
        (&glue, &glue_id),
        vec![GRAPHICS_GLUE.into()],
        vec![at("include"), at("deps")],
        &defines,
    );
    if target.os == "windows" {
        env.libs
            .extend(["gdi32", "user32", "shell32"].map(String::from));
    } else if target.os == "linux" {
        env.libs.extend(["m", "dl", "pthread"].map(String::from));
    }
    env.add_host(&host);
    toolchain::build_objects(&[window, drawing], target, true)
}

fn sqlite(target: &Target) -> Result<Vec<PathBuf>, String> {
    let from = (SQLITE_URL, SQLITE_SHA256);
    let (library, id) = toolchain::fetch_source(SQLITE_URL, Some(SQLITE_SHA256))?;
    let (glue, glue_id) = toolchain::keep_files("sqlite", &[(SQLITE_GLUE, dg_cgen::SQLITE_GLUE)])?;
    let headers = library.to_string_lossy().into_owned();
    let defines: Vec<String> = SQLITE_DEFINES.iter().map(|d| d.to_string()).collect();
    let id = format!("{id} {glue_id}");
    let parts = [
        part(
            "sqlite",
            from,
            (&library, &id),
            vec!["sqlite3.c".into()],
            vec![".".into()],
            &defines,
        ),
        part(
            "sqlite",
            from,
            (&glue, &id),
            vec![SQLITE_GLUE.into()],
            vec![headers],
            &defines,
        ),
    ];
    toolchain::build_objects(&parts, target, true)
}

fn mbedtls(program: &dg_ir::Program, target: &Target) -> Result<Vec<PathBuf>, String> {
    let bundled = target.triple.contains("-linux-musl") || target.os == "macos";
    let tls = bundled && calls(program, "dg_tls_");
    let dtls = target.arch != "wasm32" && calls(program, "dg_dtls_");
    if !tls && !dtls {
        return Ok(vec![]);
    }
    let (library, id) = toolchain::fetch_source(URL, Some(SHA256))?;
    let (glue, glue_id) = toolchain::keep_files(
        "mbedtls",
        &[
            (GLUE, dg_cgen::TLS_GLUE),
            (DTLS_GLUE, dg_cgen::DTLS_GLUE),
            (READY, dg_cgen::TLS_READY),
            (CONFIG, dg_cgen::TLS_CONFIG),
            (CRL_RULES, dg_cgen::CRL_RULES),
        ],
    )?;
    let glue_dir = glue.to_string_lossy().into_owned();
    let headers = library.join("include").to_string_lossy().into_owned();
    let id = format!("{id} {glue_id}");
    let glue_sources = [(true, READY), (tls, GLUE), (dtls, DTLS_GLUE)]
        .into_iter()
        .filter(|(used, _)| *used)
        .map(|(_, name)| name.to_string())
        .collect();
    let from = (URL, SHA256);
    let mut defines = vec![format!("MBEDTLS_USER_CONFIG_FILE=\"{CONFIG}\"")];
    if dtls {
        defines.push("DGM_DTLS=1".into());
    }
    let parts = [
        part(
            "mbedtls",
            from,
            (&library, &id),
            library_sources(&library)?,
            vec!["include".into(), "library".into(), glue_dir],
            &defines,
        ),
        part(
            "mbedtls",
            from,
            (&glue, &id),
            glue_sources,
            vec![headers, ".".into()],
            &defines,
        ),
    ];
    toolchain::build_objects(&parts, target, true)
}
