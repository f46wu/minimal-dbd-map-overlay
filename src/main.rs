#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod catalog;
mod detection;
mod hotkeys;
mod overlay;
mod preferences;
mod tray;
mod updater;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, Sender},
};

use anyhow::Result;
use eframe::egui;

use crate::{
    catalog::Map,
    detection::{Event, Request},
    hotkeys::Hotkeys,
    overlay::{Overlay, Placement},
};

const MAX_WIDTH: u32 = 600;
struct App {
    tray: Option<tray::Tray>,
    wake: tray::Wake,
    maps: Vec<Map>,
    query: String,
    selected: Option<usize>,
    map_image: Option<image::RgbaImage>,
    overlay: Option<Overlay>,
    overlay_hidden: bool,
    width: f32,
    opacity: f32,
    position: egui::Pos2,
    status: String,
    updater: updater::Panel,
    model_status: String,
    model_folder: String,
    model_revision: u64,
    offline_models: bool,
    hotkeys: Hotkeys,
    detection_requests: Sender<Request>,
    scan_events: Receiver<Event>,
    scan: Option<Arc<AtomicBool>>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let wake = tray::Wake::new(ctx.clone());
        let (detection_requests, scan_events) = detection::start(wake.clone());
        Self {
            tray: None,
            maps: catalog::load(),
            query: String::new(),
            selected: None,
            map_image: None,
            overlay: None,
            overlay_hidden: false,
            width: 360.0,
            opacity: 0.85,
            position: egui::pos2(16.0, 16.0),
            status: String::new(),
            updater: updater::Panel::default(),
            model_status: "Preparing OCR models…".into(),
            model_folder: detection::model_folder()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default(),
            model_revision: 0,
            offline_models: detection::offline_models(),
            hotkeys: Hotkeys::new(wake.clone()),
            wake,
            detection_requests,
            scan_events,
            scan: None,
        }
    }

    fn show_map(&mut self, index: usize) -> Result<()> {
        let map = &self.maps[index];
        let image = map.decode()?;
        let image = if image.width().max(image.height()) > MAX_WIDTH * 2 {
            image.resize(
                MAX_WIDTH * 2,
                MAX_WIDTH * 2,
                image::imageops::FilterType::Triangle,
            )
        } else {
            image
        };
        self.map_image = Some(image.into_rgba8());
        self.overlay_hidden = false;
        if let Some(overlay) = &mut self.overlay {
            overlay.invalidate();
        }
        self.selected = Some(index);
        Ok(())
    }

    fn cancel_scan(&self) {
        if let Some(scan) = &self.scan {
            scan.store(true, Ordering::Relaxed);
        }
    }

    fn save_model_folder(&mut self) -> Result<()> {
        let input = self.model_folder.trim();
        let folder = input
            .strip_prefix('"')
            .and_then(|path| path.strip_suffix('"'))
            .unwrap_or(input);
        detection::save_model_folder(folder)?;
        self.model_folder = folder.to_owned();
        self.cancel_scan();
        self.model_revision += 1;
        self.detection_requests
            .send(Request::Reload(self.model_revision))
            .map_err(|_| {
                anyhow::anyhow!("OCR worker unavailable. Restart the app to load this folder.")
            })?;
        self.model_status = "Preparing OCR models…".into();
        Ok(())
    }

    fn toggle_overlay(&mut self) {
        if self.overlay_hidden {
            self.overlay_hidden = false;
        } else if self.map_image.is_some() || self.scanning() {
            self.cancel_scan();
            self.overlay_hidden = true;
            self.status.clear();
        }
    }

    fn scanning(&self) -> bool {
        self.scan
            .as_ref()
            .is_some_and(|flag| !flag.load(Ordering::Relaxed))
    }

    fn update_detection(&mut self, ctx: &egui::Context) {
        let (detect, hide) = self.hotkeys.poll(ctx);
        if hide {
            self.toggle_overlay();
        }
        while let Ok(event) = self.scan_events.try_recv() {
            let cancelled = self
                .scan
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed));
            match event {
                Event::Finished(result) => {
                    self.scan = None;
                    if !cancelled {
                        self.status = match result {
                            Ok(()) => {
                                "No map found. Use the detection hotkey as the map title appears."
                                    .into()
                            }
                            Err(err) => format!("{err:#}"),
                        };
                    }
                }
                Event::Prepared(revision, result) if revision == self.model_revision => {
                    self.model_status = match result {
                        Ok(()) => "OCR models ready".into(),
                        Err(err) => {
                            format!(
                                "OCR models unavailable. Use the detection hotkey in-game to retry. {err}"
                            )
                        }
                    };
                }
                Event::Preparing(revision) if revision == self.model_revision => {
                    self.model_status = "Preparing OCR models…".into();
                }
                Event::Prepared(..) | Event::Preparing(_) => {}
                Event::Scanning => {
                    if !cancelled {
                        self.status = "Reading the map title…".into();
                    }
                }
                _ if cancelled => {}
                Event::Text(text) => {
                    if let Some(index) = catalog::recognize(&self.maps, &text) {
                        self.cancel_scan();
                        self.status = match self.show_map(index) {
                            Ok(()) => format!("Detected {}", self.maps[index].name),
                            Err(err) => format!("Could not open map: {err}"),
                        };
                    }
                }
            }
        }

        if detect && !hide && self.scan.is_none() && !self.maps.is_empty() {
            if !capture::game_title() {
                self.status = "Focus Dead by Daylight before using the detection hotkey.".into();
                return;
            }
            let flag = Arc::new(AtomicBool::new(false));
            if self
                .detection_requests
                .send(Request::Scan(flag.clone()))
                .is_ok()
            {
                self.scan = Some(flag);
                self.overlay_hidden = false;
                self.status = "Starting detection…".into();
            } else {
                self.status = "The OCR worker is unavailable. Restart the app to retry.".into();
            }
        }
    }

    fn update_overlay(&mut self, ctx: &egui::Context) -> Result<()> {
        let scanning = self.scanning();
        if self.overlay_hidden || (!scanning && self.map_image.is_none()) {
            self.overlay = None;
            return Ok(());
        }
        let overlay = match &mut self.overlay {
            Some(overlay) => overlay,
            slot @ None => slot.insert(Overlay::new()?),
        };
        let scale = ctx.pixels_per_point();
        if scanning {
            overlay.show_detection_notice(self.position.x as i32, self.position.y as i32, scale)?;
        } else if let Some(image) = &self.map_image {
            overlay.update(
                image,
                Placement {
                    x: self.position.x as i32,
                    y: self.position.y as i32,
                    width: (self.width * scale).round().clamp(1.0, 4096.0) as u32,
                    opacity: (self.opacity * 255.0).round() as u8,
                },
            )?;
        }
        Ok(())
    }

    fn picker(&mut self, ui: &mut egui::Ui) {
        ui.heading("Status");
        ui.label(&self.model_status);
        if self.offline_models {
            ui.small(format!("Model folder: {}", self.model_folder));
            ui.small("Offline folder set by DBD_OCR_MODELS_DIR.");
        } else {
            ui.horizontal(|ui| {
                ui.label("Model folder");
                let field_width = (ui.available_width() - 90.0).max(64.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.model_folder)
                        .hint_text("D:\\DBD OCR Models")
                        .desired_width(field_width),
                );
                let saved = ui.button("Save folder").clicked();
                if (saved
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                    && let Err(err) = self.save_model_folder()
                {
                    self.model_status = format!("Could not save the model folder. {err:#}");
                }
            });
        }
        self.updater.ui(ui, &self.wake);
        if let Some(tray) = &self.tray {
            let mut enabled = tray.close_to_tray();
            if ui.checkbox(&mut enabled, "Close to tray").changed()
                && let Err(err) = tray.set_close_to_tray(enabled)
            {
                self.status = format!("Could not save Close to tray. {err:#}");
            }
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }

        ui.separator();
        ui.heading("Hotkeys");
        self.hotkeys.ui(ui);

        ui.separator();
        ui.heading("Overlay Settings");
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.maps.is_empty(), egui::Button::new("Preview overlay"))
                .clicked()
            {
                self.cancel_scan();
                let index = self.selected.unwrap_or(0);
                self.status = match self.show_map(index) {
                    Ok(()) => format!("Previewing {}", self.maps[index].name),
                    Err(err) => format!("Could not open the preview map: {err}"),
                };
            }
            if ui
                .add_enabled(
                    self.map_image.is_some() || self.scanning(),
                    egui::Button::new(if self.overlay_hidden {
                        "Show map"
                    } else {
                        "Hide map"
                    }),
                )
                .clicked()
            {
                self.toggle_overlay();
            }
        });
        ui.add(egui::Slider::new(&mut self.width, 120.0..=MAX_WIDTH as f32).text("Width"));
        ui.add(egui::Slider::new(&mut self.opacity, 0.1..=1.0).text("Opacity"));
        ui.horizontal(|ui| {
            ui.label("Position");
            ui.add(
                egui::DragValue::new(&mut self.position.x)
                    .prefix("X ")
                    .speed(2.0),
            );
            ui.add(
                egui::DragValue::new(&mut self.position.y)
                    .prefix("Y ")
                    .speed(2.0),
            );
        });
        ui.separator();

        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search Hens333 maps and realms")
                .desired_width(f32::INFINITY),
        );
        let query = catalog::fold(&self.query);
        let mut picked = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, map) in self.maps.iter().enumerate() {
                    if map.matches(&query)
                        && ui
                            .selectable_label(
                                self.selected == Some(index) && self.map_image.is_some(),
                                &map.label,
                            )
                            .clicked()
                    {
                        picked = Some(index);
                    }
                }
            });
        if let Some(index) = picked {
            self.cancel_scan();
            self.status = self
                .show_map(index)
                .map(|_| String::new())
                .unwrap_or_else(|err| format!("Could not open map: {err}"));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.update_detection(ctx);
        egui::CentralPanel::default().show(ctx, |ui| self.picker(ui));
        if let Err(err) = self.update_overlay(ctx) {
            self.cancel_scan();
            self.overlay = None;
            self.map_image = None;
            self.status = format!("Could not display the overlay: {err:#}");
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_map_search_and_results_below_the_settings_sections() {
        fn label_y(shape: &egui::Shape, label: &str) -> Option<f32> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.y),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| label_y(shape, label)),
                _ => None,
            }
        }

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        let first_map = app.maps.first().expect("Hens333 map fixture").label.clone();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(435.0, 460.0),
            )),
            ..Default::default()
        };
        let frame = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.picker(ui));
        });
        let labels = [
            "Status",
            "Hotkeys",
            "Overlay Settings",
            "Search Hens333 maps and realms",
            &first_map,
        ];
        let positions = labels.map(|label| {
            frame
                .shapes
                .iter()
                .find_map(|shape| label_y(&shape.shape, label))
                .unwrap_or_else(|| panic!("{label} is missing from the picker"))
        });
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn toggling_reuses_the_loaded_map_even_after_cancelling_a_scan() -> Result<()> {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        app.position = egui::pos2(-10000.0, -10000.0);
        let map = image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 50, 100, 255]));
        app.map_image = Some(map.clone());
        let scan = Arc::new(AtomicBool::new(false));
        app.scan = Some(scan.clone());

        app.toggle_overlay();
        app.update_overlay(&ctx)?;
        assert!(app.overlay.is_none());
        assert!(scan.load(Ordering::Relaxed));

        app.toggle_overlay();
        app.update_overlay(&ctx)?;
        assert!(app.overlay.is_some());
        assert_eq!(app.map_image.as_ref(), Some(&map));
        assert!(!app.scanning());
        Ok(())
    }
}

fn main() -> eframe::Result {
    if updater::handle_startup() {
        return Ok(());
    }
    let icon = image::load_from_memory_with_format(
        include_bytes!("../assets/app.ico"),
        image::ImageFormat::Ico,
    )
    .expect("embedded app icon must be a valid ICO")
    .into_rgba8();
    let icon = egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    };
    eframe::run_native(
        "DBD Map Overlay",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_icon(icon)
                .with_inner_size([540.0, 590.0])
                .with_min_inner_size([435.0, 460.0]),
            ..Default::default()
        },
        Box::new(|creation| {
            let mut app = App::new(&creation.egui_ctx);
            match tray::Tray::attach(creation, app.wake.clone()) {
                Ok(tray) => app.tray = Some(tray),
                Err(err) => app.status = format!("Could not enable Close to tray. {err:#}"),
            }
            Ok(Box::new(app))
        }),
    )
}
