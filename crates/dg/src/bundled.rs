use crate::cdeps::{CDep, Resolved, Source};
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

pub fn objects(program: &dg_ir::Program, target: &Target) -> Result<Vec<PathBuf>, String> {
    let mut objects = mbedtls(program, target)?;
    if target.arch != "wasm32" && calls(program, "dg_sqlite_") {
        objects.extend(sqlite(target)?);
    }
    Ok(objects)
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
