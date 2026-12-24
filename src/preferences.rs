use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

pub fn app_data() -> Result<PathBuf> {
    let local = env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?;
    Ok(PathBuf::from(local).join("dbd-map-overlay-rust"))
}

pub fn read(name: &str) -> Result<Option<String>> {
    let path = app_data()?.join(name);
    match fs::read_to_string(&path) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("Could not read {}", path.display())),
    }
}

pub fn save(name: &str, value: &str) -> Result<()> {
    let dir = app_data()?;
    fs::create_dir_all(&dir)?;
    replace(&dir.join(name), value)
}

pub fn replace(path: &Path, value: &str) -> Result<()> {
    let temporary = path.with_extension(format!("{}.part", std::process::id()));
    fs::write(&temporary, value)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    Ok(())
}
