use crate::cdeps::{CDep, Resolved, Source};
use crate::{toolchain, Target};
use std::path::{Path, PathBuf};

const URL: &str = "https://github.com/Mbed-TLS/mbedtls/archive/refs/tags/mbedtls-3.6.8.tar.gz";
const SHA256: &str = "245c192db137c25224b02f72c06f77144d1f2f29823648a022e20fc159b45260";
const GLUE: &str = "dg_mbedtls.c";
const DTLS_GLUE: &str = "dg_mbedtls_dtls.c";
const CONFIG: &str = "dg_mbedtls_config.h";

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
    root: PathBuf,
    id: String,
    sources: Vec<String>,
    include: Vec<String>,
    dtls: bool,
) -> Resolved {
    let mut defines = vec![format!("MBEDTLS_USER_CONFIG_FILE=\"{CONFIG}\"")];
    if dtls {
        defines.push("DGM_DTLS=1".into());
    }
    let dep = CDep {
        name: "mbedtls".into(),
        source: Source::Url {
            url: URL.into(),
            sha256: Some(SHA256.into()),
        },
        include,
        host_flags: vec![],
        sources,
        defines,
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
            (CONFIG, dg_cgen::TLS_CONFIG),
        ],
    )?;
    let glue_dir = glue.to_string_lossy().into_owned();
    let headers = library.join("include").to_string_lossy().into_owned();
    let id = format!("{id} {glue_id}");
    let glue_sources = [(tls, GLUE), (dtls, DTLS_GLUE)]
        .into_iter()
        .filter(|(used, _)| *used)
        .map(|(_, name)| name.to_string())
        .collect();
    let parts = [
        part(
            library.clone(),
            id.clone(),
            library_sources(&library)?,
            vec!["include".into(), "library".into(), glue_dir],
            dtls,
        ),
        part(glue, id, glue_sources, vec![headers, ".".into()], dtls),
    ];
    toolchain::build_objects(&parts, target, true)
}
