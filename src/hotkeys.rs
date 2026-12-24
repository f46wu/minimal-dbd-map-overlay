use std::sync::mpsc::{self, Receiver};

use anyhow::{Context, Result};
use eframe::egui;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};

use crate::{preferences, tray::Wake};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Detect,
    Hide,
}

impl Action {
    fn preference(self) -> &'static str {
        match self {
            Self::Detect => "detection-hotkey.txt",
            Self::Hide => "hide-hotkey.txt",
        }
    }
}

struct Binding {
    manager: GlobalHotKeyManager,
    key: HotKey,
}

impl Binding {
    fn register(text: &str) -> Result<Self> {
        let key = text
            .parse::<HotKey>()
            .context("That key is unavailable as a Windows shortcut.")?;
        let manager = GlobalHotKeyManager::new()?;
        manager
            .register(key)
            .with_context(|| format!("Could not register {text}"))?;
        Ok(Self { manager, key })
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.key);
    }
}

pub struct Hotkeys {
    presses: Receiver<u32>,
    detect: Option<Binding>,
    hide: Option<Binding>,
    capture: Option<Action>,
    status: String,
}

impl Hotkeys {
    pub fn new(wake: Wake) -> Self {
        let (trigger, presses) = mpsc::channel();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = trigger.send(event.id);
                wake.request_repaint();
            }
        }));
        let mut hotkeys = Self {
            presses,
            detect: None,
            hide: None,
            capture: None,
            status: String::new(),
        };
        for (action, default) in [(Action::Detect, "F8"), (Action::Hide, "")] {
            let binding = preferences::read(action.preference()).and_then(|saved| {
                let key = saved.as_deref().unwrap_or(default);
                if key.is_empty() {
                    Ok(None)
                } else {
                    Binding::register(key).map(Some)
                }
            });
            match binding {
                Ok(binding) => *hotkeys.binding_mut(action) = binding,
                Err(err) => {
                    if !hotkeys.status.is_empty() {
                        hotkeys.status.push('\n');
                    }
                    hotkeys.status.push_str(&format!("{err:#}"));
                }
            }
        }
        hotkeys
    }

    fn binding_mut(&mut self, action: Action) -> &mut Option<Binding> {
        match action {
            Action::Detect => &mut self.detect,
            Action::Hide => &mut self.hide,
        }
    }

    fn save(&mut self, action: Action, text: &str) -> Result<()> {
        let slot = self.binding_mut(action);
        if slot
            .as_ref()
            .is_some_and(|binding| text.parse::<HotKey>().ok() == Some(binding.key))
        {
            return Ok(());
        }
        let replacement = if text.is_empty() {
            None
        } else {
            Some(Binding::register(text)?)
        };
        preferences::save(action.preference(), text)?;
        *slot = replacement;
        Ok(())
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> (bool, bool) {
        let mut detect = false;
        let mut hide = false;
        for id in self.presses.try_iter() {
            detect |= self
                .detect
                .as_ref()
                .is_some_and(|binding| binding.key.id() == id);
            hide |= self
                .hide
                .as_ref()
                .is_some_and(|binding| binding.key.id() == id);
        }
        let Some(action) = self.capture else {
            return (detect, hide);
        };
        if !ctx.input(|input| input.focused) {
            self.capture = None;
            return (false, false);
        }
        let existing = if detect {
            self.detect.as_ref()
        } else if hide {
            self.hide.as_ref()
        } else {
            None
        };
        let key = existing
            .map(|binding| Some(binding.key.to_string()))
            .or_else(|| {
                ctx.input(|input| {
                    input.events.iter().find_map(|event| match event {
                        egui::Event::Key {
                            key,
                            physical_key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        } => Some(
                            (*key != egui::Key::Escape)
                                .then(|| shortcut(physical_key.unwrap_or(*key), *modifiers)),
                        ),
                        _ => None,
                    })
                })
            });
        if let Some(key) = key {
            self.capture = None;
            if let Some(key) = key {
                self.status = self
                    .save(action, &key)
                    .err()
                    .map(|err| format!("{err:#}"))
                    .unwrap_or_default();
            }
        }
        (false, false)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        for (action, label, binding) in [
            (Action::Detect, "Detect map", self.detect.as_ref()),
            (Action::Hide, "Hide/show overlay", self.hide.as_ref()),
        ]
        .map(|(action, label, binding)| (action, label, binding.map(|value| value.key.to_string())))
        {
            ui.horizontal(|ui| {
                ui.label(label);
                let waiting = self.capture == Some(action);
                let button = ui.button(if waiting {
                    "Press a key…"
                } else {
                    binding.as_deref().unwrap_or("Set shortcut")
                });
                if button.clicked() {
                    self.capture = if waiting { None } else { Some(action) };
                    if !waiting {
                        button.request_focus();
                    }
                    self.status.clear();
                }
                if waiting {
                    ui.small("Esc cancels");
                } else if action == Action::Hide
                    && binding.is_some()
                    && ui.button("Clear").clicked()
                {
                    self.status = self
                        .save(Action::Hide, "")
                        .err()
                        .map(|err| format!("{err:#}"))
                        .unwrap_or_default();
                }
            });
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }
}

fn shortcut(key: egui::Key, modifiers: egui::Modifiers) -> String {
    let mut shortcut = String::new();
    for (pressed, modifier) in [
        (modifiers.shift, "shift+"),
        (modifiers.ctrl, "control+"),
        (modifiers.alt, "alt+"),
    ] {
        if pressed {
            shortcut.push_str(modifier);
        }
    }
    shortcut.push_str(match key {
        egui::Key::Backtick => "Backquote",
        egui::Key::OpenBracket => "BracketLeft",
        egui::Key::CloseBracket => "BracketRight",
        egui::Key::Equals | egui::Key::Plus => "Equal",
        _ => key.name(),
    });
    shortcut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_a_key_with_modifiers() -> Result<()> {
        let captured = shortcut(
            egui::Key::F9,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        );
        assert_eq!(
            captured.parse::<HotKey>()?,
            "Ctrl+Shift+F9".parse::<HotKey>()?
        );
        assert_eq!(shortcut(egui::Key::F8, egui::Modifiers::NONE), "F8");
        Ok(())
    }

    #[test]
    fn captures_in_the_picker_without_triggering_the_hide_action() -> Result<()> {
        let (send, presses) = mpsc::channel();
        let hide = Binding::register("Ctrl+Shift+F21")?;
        let hotkey_id = hide.key.id();
        let mut hotkeys = Hotkeys {
            presses,
            detect: None,
            hide: Some(hide),
            capture: Some(Action::Hide),
            status: String::new(),
        };
        let context = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::F21,
                physical_key: Some(egui::Key::F21),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            }],
            ..Default::default()
        };
        let _ = context.run(input, |ctx| assert_eq!(hotkeys.poll(ctx), (false, false)));
        assert!(hotkeys.capture.is_none());
        assert!(hotkeys.status.is_empty());
        send.send(hotkey_id)?;
        assert_eq!(hotkeys.poll(&context), (false, true));
        Ok(())
    }

    #[test]
    fn releases_the_old_registration_after_switching_hotkeys() -> Result<()> {
        let old = Binding::register("Ctrl+Shift+F23")?;
        let new = Binding::register("Ctrl+Shift+F24")?;
        assert!(Binding::register("Ctrl+Shift+F23").is_err());
        drop(old);
        let _reused = Binding::register("Ctrl+Shift+F23")?;
        assert!(Binding::register("Ctrl+Shift+F24").is_err());
        drop(new);
        let _reused = Binding::register("Ctrl+Shift+F24")?;
        Ok(())
    }
}
