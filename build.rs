use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    embed_resource::compile("app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("could not embed the Windows application icon");
    println!("cargo:rerun-if-changed=maps/Hens333");
    bundle_maps().expect("could not bundle the Hens333 map pack");
}

fn bundle_maps() -> io::Result<()> {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let pack = root.join("maps/Hens333");
    let mut entries = Vec::new();
    for realm in fs::read_dir(pack)? {
        let realm = realm?;
        if !realm.file_type()?.is_dir() {
            continue;
        }
        for image in fs::read_dir(realm.path())? {
            let image = image?;
            let path = image.path();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            if image.file_type()?.is_file()
                && matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "gif" | "png" | "jpg" | "jpeg" | "webp"
                )
            {
                entries.push(path);
            }
        }
    }
    if entries.is_empty() {
        return Err(io::Error::other("no map images in maps/Hens333"));
    }
    entries.sort();
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bundled_maps.rs");
    let mut output = io::BufWriter::new(fs::File::create(output)?);
    writeln!(output, "const BUNDLED_MAPS: &[(&str, &str, &[u8])] = &[")?;
    for path in entries {
        let realm = path.parent().and_then(|dir| dir.file_name()).unwrap();
        let name = path.file_stem().unwrap();
        writeln!(
            output,
            "    ({:?}, {:?}, include_bytes!({:?})),",
            realm.to_string_lossy(),
            name.to_string_lossy(),
            path.to_string_lossy()
        )?;
    }
    writeln!(output, "];")?;
    output.flush()
}
