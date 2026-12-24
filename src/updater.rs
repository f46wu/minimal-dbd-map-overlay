use std::{
    env, fs,
    io::{self, Read},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{self, Command},
    ptr::null_mut,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
};

const REPOSITORY: &str = "f46wu/minimal-dbd-map-overlay";
const ASSET_NAME: &str = "dbd-map-overlay.exe";
const APPLY: &str = "--apply-update";
const FINISH: &str = "--finish-update";
const MAX_ASSET_SIZE: usize = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    size: usize,
    digest: Option<String>,
}

#[derive(Clone)]
struct Update {
    tag: String,
    size: usize,
    hash: String,
}

impl Release {
    fn update(self, installed: &Version) -> Result<Option<Update>> {
        if self.draft || self.prerelease {
            return Ok(None);
        }
        let tag = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        let version =
            Version::parse(tag).context("GitHub's latest release has an invalid version tag")?;
        if !version.pre.is_empty() || !version.cmp_precedence(installed).is_gt() {
            return Ok(None);
        }
        let asset = self
            .assets
            .into_iter()
            .find(|asset| asset.name == ASSET_NAME)
            .context("The latest release has no Windows executable")?;
        ensure!(
            (1..=MAX_ASSET_SIZE).contains(&asset.size),
            "The release executable has an invalid size"
        );
        let hash = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .context("The release executable has no valid SHA-256 digest")?;
        Ok(Some(Update {
            tag: self.tag_name,
            size: asset.size,
            hash: hash.to_ascii_lowercase(),
        }))
    }
}

fn download(url: &str, limit: usize) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("User-Agent", "dbd-map-overlay")
        .call()?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "GitHub response exceeded its size limit"
    );
    Ok(bytes)
}

fn check() -> Result<Option<Update>> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let metadata = download(&url, 1024 * 1024).context("Could not check GitHub Releases")?;
    let release: Release = serde_json::from_slice(&metadata)?;
    release.update(&Version::parse(env!("CARGO_PKG_VERSION"))?)
}

fn verify(bytes: &[u8], hash: &str) -> Result<()> {
    ensure!(
        bytes.starts_with(b"MZ"),
        "The download is not a Windows executable"
    );
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == hash,
        "The executable did not match GitHub's SHA-256 digest"
    );
    Ok(())
}

struct Stage {
    dir: PathBuf,
    helper: PathBuf,
    replacement: PathBuf,
    backup: PathBuf,
}

impl Stage {
    fn new(dir: PathBuf) -> Self {
        Self {
            helper: dir.join("helper.exe"),
            replacement: dir.join("replacement.exe"),
            backup: dir.join("previous.exe"),
            dir,
        }
    }

    fn validate(exe: &Path, dir: PathBuf) -> Result<Self> {
        ensure!(
            exe.is_absolute()
                && dir.parent() == exe.parent()
                && dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| { name.starts_with(".dbd-map-overlay-update-") }),
            "Invalid update staging folder"
        );
        Ok(Self::new(dir))
    }

    fn clean(&self) {
        let _ = fs::remove_file(&self.replacement);
        let _ = fs::remove_file(&self.backup);
        let _ = fs::remove_file(&self.helper);
        let _ = fs::remove_dir(&self.dir);
    }
}

fn prepare(update: Update) -> Result<()> {
    let exe = env::current_exe()?;
    let timestamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let stage = Stage::new(exe.with_file_name(format!(
        ".dbd-map-overlay-update-{}-{timestamp}",
        process::id()
    )));
    let url = format!(
        "https://github.com/{REPOSITORY}/releases/download/{}/{ASSET_NAME}",
        update.tag
    );
    let bytes = download(&url, update.size).context("Could not download the update")?;
    ensure!(bytes.len() == update.size, "The download was incomplete");
    verify(&bytes, &update.hash)?;
    fs::create_dir(&stage.dir)
        .with_context(|| format!("Could not create the update folder {}", stage.dir.display()))?;
    let launch = || -> Result<()> {
        fs::write(&stage.replacement, bytes)?;
        fs::copy(&exe, &stage.helper)?;
        Command::new(&stage.helper)
            .arg(APPLY)
            .arg(&exe)
            .arg(process::id().to_string())
            .arg(update.hash)
            .spawn()
            .context("Could not start the update helper")?;
        Ok(())
    };
    launch().inspect_err(|_| stage.clean())
}

fn wait_for_exit(pid: u32) -> Result<()> {
    // Open a synchronization handle only. The process may already have exited.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) && pid != 0 {
            return Ok(());
        }
        return Err(error).context("Could not wait for the original process");
    }
    let result = unsafe {
        let result = WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
        result
    };
    ensure!(
        result == WAIT_OBJECT_0,
        "Timed out waiting for the app to close"
    );
    Ok(())
}

fn install(exe: &Path, stage: &Stage, restart: impl FnOnce() -> io::Result<()>) -> Result<()> {
    fs::copy(exe, &stage.backup).context("Could not back up the current executable")?;
    fs::rename(&stage.replacement, exe).context("Could not replace the current executable")?;
    if let Err(error) = restart() {
        fs::rename(&stage.backup, exe).with_context(|| {
            format!(
                "Could not restart or restore the app. The backup is at {}",
                stage.backup.display()
            )
        })?;
        return Err(error)
            .context("Could not restart the update. The previous version was restored");
    }
    Ok(())
}

fn restart(exe: &Path, stage: &Stage) -> io::Result<()> {
    Command::new(exe)
        .arg(FINISH)
        .arg(process::id().to_string())
        .arg(&stage.dir)
        .spawn()
        .map(|_| ())
}

fn show_error(error: &anyhow::Error) {
    let message = format!("{error:#}");
    let message: Vec<u16> = std::ffi::OsStr::new(&message)
        .encode_wide()
        .chain([0])
        .collect();
    let caption: Vec<u16> = "DBD Map Overlay update failed"
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe { MessageBoxW(null_mut(), message.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
}

pub fn handle_startup() -> bool {
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some(APPLY) => {
            let mut apply = || -> Result<()> {
                let exe = PathBuf::from(args.next().context("Missing executable path")?);
                let pid = args
                    .next()
                    .and_then(|arg| arg.to_str()?.parse().ok())
                    .context("Invalid app process ID")?;
                let hash = args.next().context("Missing executable digest")?;
                let helper = env::current_exe()?;
                let dir = helper.parent().context("Missing update staging folder")?;
                let stage = Stage::validate(&exe, dir.to_owned())?;
                ensure!(helper == stage.helper, "Invalid update helper path");
                wait_for_exit(pid)?;
                let swap = || -> Result<()> {
                    let lock_path = exe.with_extension("exe.update-lock");
                    let lock = fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .share_mode(0)
                        .open(&lock_path)
                        .context("Could not lock the app for updating")?;
                    let result = (|| -> Result<()> {
                        ensure!(
                            fs::read(&exe)? == fs::read(&stage.helper)?,
                            "The executable changed during the update"
                        );
                        let bytes = fs::read(&stage.replacement)?;
                        verify(&bytes, hash.to_str().context("Invalid executable digest")?)?;
                        install(&exe, &stage, || restart(&exe, &stage))
                    })();
                    drop(lock);
                    let _ = fs::remove_file(lock_path);
                    result
                };
                if let Err(error) = swap() {
                    // Relaunch only when the previous executable is still in place.
                    if let (Ok(installed), Ok(original)) = (fs::read(&exe), fs::read(&stage.helper))
                        && installed == original
                    {
                        show_error(&error);
                        return restart(&exe, &stage)
                            .context("Could not reopen the previous version");
                    }
                    return Err(error);
                }
                Ok(())
            };
            if let Err(error) = (apply)() {
                show_error(&error);
            }
            true
        }
        Some(FINISH) => {
            if let (Some(pid), Some(dir)) = (
                args.next().and_then(|arg| arg.to_str()?.parse().ok()),
                args.next(),
            ) {
                thread::spawn(move || {
                    if wait_for_exit(pid).is_ok()
                        && let Ok(exe) = env::current_exe()
                        && let Ok(stage) = Stage::validate(&exe, PathBuf::from(dir))
                    {
                        stage.clean();
                    }
                });
            }
            false
        }
        _ => false,
    }
}

enum Outcome {
    Checked(Option<Update>),
    Restart,
}

#[derive(Default)]
pub struct Panel {
    job: Option<Receiver<Result<Outcome>>>,
    available: Option<Update>,
    status: String,
}

impl Panel {
    fn start(
        &mut self,
        ctx: egui::Context,
        status: &str,
        work: impl FnOnce() -> Result<Outcome> + Send + 'static,
    ) {
        let (send, receive) = mpsc::channel();
        self.job = Some(receive);
        self.status = status.into();
        thread::spawn(move || {
            let _ = send.send(work());
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if let Some(job) = &self.job {
            let result = match job.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Update worker stopped")))
                }
            };
            if let Some(result) = result {
                self.job = None;
                self.status = match result {
                    Ok(Outcome::Checked(Some(update))) => {
                        let message = format!("{} is available.", update.tag);
                        self.available = Some(update);
                        message
                    }
                    Ok(Outcome::Checked(None)) => "You have the latest version.".into(),
                    Ok(Outcome::Restart) => {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    Err(error) => format!("{error:#}"),
                };
            }
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.job.is_none(), egui::Button::new("Check for updates"))
                .clicked()
            {
                self.available = None;
                self.start(ui.ctx().clone(), "Checking GitHub Releases…", || {
                    check().map(Outcome::Checked)
                });
            }
            if let Some(update) = &self.available
                && ui
                    .add_enabled(self.job.is_none(), egui::Button::new("Update and restart"))
                    .clicked()
            {
                let update = update.clone();
                self.start(ui.ctx().clone(), "Downloading update…", move || {
                    prepare(update).map(|()| Outcome::Restart)
                });
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_a_newer_stable_release_with_a_verified_asset() -> Result<()> {
        fn release(tag: &str, digest: Option<String>) -> Release {
            Release {
                tag_name: tag.into(),
                draft: false,
                prerelease: false,
                assets: vec![ReleaseAsset {
                    name: ASSET_NAME.into(),
                    size: 42,
                    digest,
                }],
            }
        }

        let installed = Version::parse("0.1.0")?;
        assert!(release("v0.1.0", None).update(&installed)?.is_none());
        assert!(release("v0.2.0-rc.1", None).update(&installed)?.is_none());
        assert!(release("v0.2.0", None).update(&installed).is_err());
        let digest = format!("sha256:{}", "a".repeat(64));
        let update = release("v0.2.0", Some(digest)).update(&installed)?.unwrap();
        assert_eq!(update.tag, "v0.2.0");
        Ok(())
    }

    #[test]
    fn rejects_an_executable_with_the_wrong_digest() -> Result<()> {
        let bytes = b"MZ expected download";
        let digest = format!("{:x}", Sha256::digest(bytes));
        verify(bytes, &digest)?;
        assert!(verify(b"MZ modified download", &digest).is_err());
        Ok(())
    }

    #[test]
    fn restores_the_previous_executable_when_relaunch_fails() -> Result<()> {
        let dir = env::temp_dir().join(format!("dbd-updater-test-{}", process::id()));
        fs::create_dir(&dir)?;
        let exe = dir.join(ASSET_NAME);
        let stage = Stage::new(dir.join("stage"));
        let outcome = (|| -> Result<()> {
            fs::create_dir(&stage.dir)?;
            fs::write(&exe, b"previous")?;
            fs::write(&stage.replacement, b"new")?;
            let result = install(&exe, &stage, || {
                assert_eq!(fs::read(&exe)?, b"new");
                Err(io::Error::other("test launch failure"))
            });
            assert!(result.is_err());
            assert_eq!(fs::read(&exe)?, b"previous");
            Ok(())
        })();
        stage.clean();
        fs::remove_file(exe)?;
        fs::remove_dir(dir)?;
        outcome
    }
}
