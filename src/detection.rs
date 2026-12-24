use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use image::RgbImage;
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten::Model;

use crate::{capture, preferences, tray::Wake};

const BURST: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(400);
const MODEL_BASE: &str = "https://ocrs-models.s3-accelerate.amazonaws.com";

pub enum Event {
    Preparing(u64),
    Prepared(u64, Result<(), String>),
    Scanning,
    Text(String),
    Finished(Result<()>),
}

pub enum Request {
    Scan(Arc<AtomicBool>),
    Reload(u64),
}

pub fn start(wake: Wake) -> (Sender<Request>, Receiver<Event>) {
    let (request, requests) = mpsc::channel();
    let (events, receiver) = mpsc::channel();
    thread::spawn(move || {
        let report = |event| {
            let _ = events.send(event);
            wake.request_repaint();
        };
        let mut revision = 0;
        let mut engine = prepare(&report, revision).ok();
        while let Ok(request) = requests.recv() {
            match request {
                Request::Scan(cancelled) => {
                    report(Event::Finished(scan(
                        &mut engine,
                        cancelled,
                        &report,
                        revision,
                    )));
                }
                Request::Reload(next) => {
                    revision = next;
                    engine = prepare(&report, revision).ok();
                }
            }
        }
    });
    (request, receiver)
}

fn prepare(report: &impl Fn(Event), revision: u64) -> Result<OcrEngine> {
    report(Event::Preparing(revision));
    let result = load_engine();
    report(Event::Prepared(
        revision,
        result
            .as_ref()
            .map(|_| ())
            .map_err(|err| format!("{err:#}")),
    ));
    result
}

fn scan(
    engine: &mut Option<OcrEngine>,
    cancelled: Arc<AtomicBool>,
    report: &impl Fn(Event),
    revision: u64,
) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(());
    }
    ensure!(
        capture::game_title(),
        "Focus Dead by Daylight before using the detection hotkey."
    );
    if engine.is_none() {
        *engine = Some(prepare(report, revision)?);
    }

    report(Event::Scanning);
    let deadline = Instant::now() + BURST;
    let engine = engine.as_ref().context("OCR engine unavailable")?;
    while Instant::now() < deadline && !cancelled.load(Ordering::Relaxed) {
        let frame = capture::map_title()?;
        let text = read(engine, frame)?;
        if !text.is_empty() {
            report(Event::Text(text));
        }
        thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
    Ok(())
}

fn read(engine: &OcrEngine, frame: RgbImage) -> Result<String> {
    let source = ImageSource::from_bytes(frame.as_raw(), frame.dimensions())?;
    let input = engine.prepare_input(source)?;
    Ok(engine.get_text(&input)?)
}

pub fn offline_models() -> bool {
    env::var_os("DBD_OCR_MODELS_DIR").is_some()
}

pub fn model_folder() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("DBD_OCR_MODELS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if let Some(saved) = preferences::read("ocr-cache-folder.txt")? {
        return Ok(PathBuf::from(saved));
    }
    if let Some(dir) = env::var_os("DBD_OCR_CACHE_DIR") {
        return Ok(PathBuf::from(dir));
    }
    Ok(preferences::app_data()?.join("ocr-models"))
}

pub fn save_model_folder(folder: &str) -> Result<()> {
    ensure!(
        Path::new(folder).is_absolute(),
        "Enter an absolute Windows folder path."
    );
    preferences::save("ocr-cache-folder.txt", folder)
}

fn load_engine() -> Result<OcrEngine> {
    let dir = model_folder()?;
    if offline_models() {
        return engine_from_models(
            Model::load_file(dir.join("text-detection.onnx"))
                .context("Could not load text-detection.onnx")?,
            Model::load_file(dir.join("text-recognition.onnx"))
                .context("Could not load text-recognition.onnx")?,
        );
    }
    fs::create_dir_all(&dir).with_context(|| format!("Could not create {}", dir.display()))?;
    let detection = load_model(&dir, "text-detection.onnx")?;
    let recognition = load_model(&dir, "text-recognition.onnx")?;
    engine_from_models(detection, recognition)
}

fn engine_from_models(detection: Model, recognition: Model) -> Result<OcrEngine> {
    Ok(OcrEngine::new(OcrEngineParams {
        detection_model: Some(detection),
        recognition_model: Some(recognition),
        ..Default::default()
    })?)
}

fn load_model(dir: &Path, name: &str) -> Result<Model> {
    let path = dir.join(name);
    if path.is_file() {
        if let Ok(model) = Model::load_file(&path) {
            return Ok(model);
        }
    }
    const MAX_BYTES: usize = 32 * 1024 * 1024;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut response = agent
        .get(&format!("{MODEL_BASE}/{name}"))
        .call()
        .with_context(|| format!("Could not download the OCR model {name}"))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "The OCR model exceeds the download limit."
    );
    let temporary = path.with_extension(format!("{}.part", std::process::id()));
    fs::write(&temporary, &bytes)?;
    let model = Model::load(bytes).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    fs::rename(temporary, path)?;
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires OCR models in DBD_OCR_MODELS_DIR"]
    fn recognizes_a_map_intro_fixture() -> Result<()> {
        ensure!(
            env::var_os("DBD_OCR_MODELS_DIR").is_some(),
            "Set DBD_OCR_MODELS_DIR first."
        );
        let engine = load_engine()?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/map-name-crop-forgotten-ruins.png");
        let frame = image::open(fixture)?.into_rgb8();
        let text = read(&engine, frame)?;
        let maps = crate::catalog::load();
        let detected = crate::catalog::recognize(&maps, &text);
        assert_eq!(
            detected.map(|i| maps[i].name.as_str()),
            Some("Forgotten Ruins"),
            "{text}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires OCR models in DBD_OCR_MODELS_DIR"]
    fn recognizes_the_tab_screen_fixture() -> Result<()> {
        ensure!(offline_models(), "Set DBD_OCR_MODELS_DIR first.");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/map-name-crop-hartshorne-mall.png");
        let frame = image::open(fixture)?.into_rgb8();
        let text = read(&load_engine()?, frame)?;
        let maps = crate::catalog::load();
        assert_eq!(
            crate::catalog::recognize(&maps, &text).map(|i| maps[i].name.as_str()),
            Some("Hartshorne Mall"),
            "{text}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires OCR models in DBD_OCR_MODELS_DIR"]
    fn prepares_models_before_receiving_a_scan_request() -> Result<()> {
        ensure!(
            env::var_os("DBD_OCR_MODELS_DIR").is_some(),
            "Set DBD_OCR_MODELS_DIR first."
        );
        let (requests, events) = start(Wake::new(eframe::egui::Context::default()));
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(10))?,
            Event::Preparing(0)
        ));
        match events.recv_timeout(Duration::from_secs(10))? {
            Event::Prepared(0, result) => result.map_err(anyhow::Error::msg)?,
            _ => panic!("expected model preparation to finish before any scan"),
        }
        requests.send(Request::Reload(1))?;
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(10))?,
            Event::Preparing(1)
        ));
        match events.recv_timeout(Duration::from_secs(10))? {
            Event::Prepared(1, result) => result.map_err(anyhow::Error::msg),
            _ => panic!("expected reloading to finish without a scan"),
        }
    }
}
#[test]
fn replaces_the_previous_cache_folder() -> Result<()> {
    let preference =
        env::temp_dir().join(format!("dbd-cache-folder-test-{}.txt", std::process::id()));
    let result = (|| {
        preferences::replace(&preference, r"C:\First model folder")?;
        preferences::replace(&preference, r"D:\New model folder")?;
        assert_eq!(fs::read_to_string(&preference)?, r"D:\New model folder");
        Ok(())
    })();
    let _ = fs::remove_file(preference);
    result
}
