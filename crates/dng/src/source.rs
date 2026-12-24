use std::path::Path;

pub fn is_source(name: &str) -> bool {
    name.ends_with(".dg") || name.ends_with(".dng")
}

pub fn file_name(dir: &Path, module: &str) -> String {
    let name = format!("{module}.dg");
    let old = format!("{module}.dng");
    if !dir.join(&name).is_file() && dir.join(&old).is_file() {
        old
    } else {
        name
    }
}
