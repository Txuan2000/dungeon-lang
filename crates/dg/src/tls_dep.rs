use crate::cdeps::{CDep, Resolved, Source};
use crate::{toolchain, Target};
use std::path::{Path, PathBuf};

const URL: &str = "https://github.com/Mbed-TLS/mbedtls/archive/refs/tags/mbedtls-3.6.8.tar.gz";
const SHA256: &str = "245c192db137c25224b02f72c06f77144d1f2f29823648a022e20fc159b45260";
const GLUE: &str = "dg_mbedtls.c";
const CONFIG: &str = "dg_mbedtls_config.h";

fn wanted(program: &dg_ir::Program, target: &Target) -> bool {
    (target.triple.contains("-linux-musl") || target.os == "macos")
        && program
            .funcs
            .iter()
            .filter_map(|f| f.extern_c.as_deref())
            .any(|name| name.starts_with("dg_tls_"))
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

fn part(root: PathBuf, id: String, sources: Vec<String>, include: Vec<String>) -> Resolved {
    let dep = CDep {
        name: "mbedtls".into(),
        source: Source::Url {
            url: URL.into(),
            sha256: Some(SHA256.into()),
        },
        include,
        host_include: vec![],
        sources,
        defines: vec![format!("MBEDTLS_USER_CONFIG_FILE=\"{CONFIG}\"")],
        libs: vec![],
        script: None,
        cargo: false,
    };
    Resolved {
        dep,
        build_dir: root.clone(),
        root,
        id,
    }
}

pub fn objects(program: &dg_ir::Program, target: &Target) -> Result<Vec<PathBuf>, String> {
    if !wanted(program, target) {
        return Ok(vec![]);
    }
    let (library, id) = toolchain::fetch_source(URL, Some(SHA256))?;
    let (glue, glue_id) = toolchain::keep_files(
        "mbedtls",
        &[(GLUE, dg_cgen::TLS_GLUE), (CONFIG, dg_cgen::TLS_CONFIG)],
    )?;
    let glue_dir = glue.to_string_lossy().into_owned();
    let headers = library.join("include").to_string_lossy().into_owned();
    let id = format!("{id} {glue_id}");
    let parts = [
        part(
            library.clone(),
            id.clone(),
            library_sources(&library)?,
            vec!["include".into(), "library".into(), glue_dir],
        ),
        part(glue, id, vec![GLUE.into()], vec![headers, ".".into()]),
    ];
    toolchain::build_objects(&parts, target, true)
}
