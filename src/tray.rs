use std::{
    cell::Cell,
    ptr::null_mut,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::preferences;
use anyhow::{Result, bail, ensure};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
                NIM_SETFOCUS, NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                NOTIFYICONIDENTIFIER, RemoveWindowSubclass, SetWindowSubclass,
                Shell_NotifyIconGetRect, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, IsIconic,
                LoadIconW, MF_STRING, PostMessageW, RegisterWindowMessageW, SW_HIDE, SW_RESTORE,
                SW_SHOW, SetForegroundWindow, ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD,
                TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_LBUTTONUP,
                WM_NCDESTROY, WM_NULL, WM_PAINT,
            },
        },
    },
    w,
};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const EXIT_MESSAGE: u32 = WM_APP + 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const ICON_ID: u32 = 1;
const OPEN: usize = 1;
const QUIT: usize = 2;
const CLOSE_TO_TRAY_PREF: &str = "close-to-tray.txt";

pub struct Tray(Rc<State>);

#[derive(Clone)]
pub struct Wake {
    ctx: egui::Context,
    hidden_window: Arc<AtomicUsize>,
}

impl Wake {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            ctx,
            hidden_window: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn request_repaint(&self) {
        let window = self.hidden_window.load(Ordering::Relaxed) as HWND;
        if window.is_null() {
            self.ctx.request_repaint();
        } else {
            // Winit's normal redraw request does not paint a hidden Win32 window.
            // Wake its event processing directly when background work arrives.
            unsafe { PostMessageW(window, WM_PAINT, 0, 0) };
        }
    }

    pub fn request_exit(&self) {
        let window = self.hidden_window.load(Ordering::Relaxed) as HWND;
        if window.is_null() {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            unsafe { PostMessageW(window, EXIT_MESSAGE, 0, 0) };
        }
    }
}

struct State {
    window: Cell<HWND>,
    icon: HICON,
    hidden: Cell<bool>,
    close_to_tray: Cell<bool>,
    taskbar_created: u32,
    wake: Wake,
}

impl Tray {
    pub fn attach(creation: &eframe::CreationContext<'_>, wake: Wake) -> Result<Self> {
        let RawWindowHandle::Win32(handle) = creation.window_handle()?.as_raw() else {
            bail!("The picker did not supply a Windows window handle");
        };
        let window = handle.hwnd.get() as HWND;
        // Resource 1 is the shared application icon embedded by app.rc.
        let icon = unsafe { LoadIconW(GetModuleHandleW(std::ptr::null()), 1_usize as *const u16) };
        ensure!(!icon.is_null(), "Could not load the tray icon");
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        ensure!(
            taskbar_created != 0,
            "Could not register for taskbar changes"
        );
        let state = Rc::new(State {
            window: Cell::new(window),
            icon,
            hidden: Cell::new(false),
            close_to_tray: Cell::new(
                preferences::read(CLOSE_TO_TRAY_PREF)?.is_some_and(|value| value.trim() == "true"),
            ),
            taskbar_created,
            wake,
        });
        ensure!(
            unsafe { SetWindowSubclass(window, Some(window_proc), 0, Rc::as_ptr(&state) as usize) }
                != 0,
            "Could not attach the tray to the picker"
        );
        Ok(Self(state))
    }

    pub fn close_to_tray(&self) -> bool {
        self.0.close_to_tray.get()
    }

    pub fn set_close_to_tray(&self, enabled: bool) -> Result<()> {
        preferences::save(CLOSE_TO_TRAY_PREF, if enabled { "true" } else { "false" })?;
        self.0.close_to_tray.set(enabled);
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.0.detach();
    }
}

impl State {
    fn icon_data(&self) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.window.get();
        data.uID = ICON_ID;
        data
    }

    fn add_icon(&self) -> bool {
        let mut data = self.icon_data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = TRAY_MESSAGE;
        data.hIcon = self.icon;
        for (slot, ch) in data.szTip.iter_mut().zip("DBD Map Overlay".encode_utf16()) {
            *slot = ch;
        }
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                return false;
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
                Shell_NotifyIconW(NIM_DELETE, &data);
                return false;
            }
        }
        true
    }

    fn hide(&self) -> bool {
        if !self.hidden.get() {
            if !self.add_icon() {
                return false;
            }
            self.hidden.set(true);
            self.wake
                .hidden_window
                .store(self.window.get() as usize, Ordering::Relaxed);
            unsafe { ShowWindow(self.window.get(), SW_HIDE) };
            self.wake.request_repaint();
        }
        true
    }

    fn open(&self) {
        let window = self.window.get();
        if !window.is_null() && self.hidden.replace(false) {
            self.wake.hidden_window.store(0, Ordering::Relaxed);
            unsafe {
                let show = if IsIconic(window) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                };
                ShowWindow(window, show);
                SetForegroundWindow(window);
                Shell_NotifyIconW(NIM_DELETE, &self.icon_data());
            }
            self.wake.request_repaint();
        }
    }

    fn menu(&self) {
        let window = self.window.get();
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        let choice = unsafe {
            let mut icon: NOTIFYICONIDENTIFIER = std::mem::zeroed();
            icon.cbSize = std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
            icon.hWnd = window;
            icon.uID = ICON_ID;
            let mut bounds: RECT = std::mem::zeroed();
            let mut position = POINT { x: 0, y: 0 };
            if Shell_NotifyIconGetRect(&icon, &mut bounds) >= 0 {
                position.x = bounds.left;
                position.y = bounds.bottom;
            } else {
                GetCursorPos(&mut position);
            }
            AppendMenuW(menu, MF_STRING, OPEN, w!("Open"));
            AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
            SetForegroundWindow(window);
            let choice = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
                position.x,
                position.y,
                0,
                window,
                std::ptr::null(),
            ) as usize;
            DestroyMenu(menu);
            choice
        };
        if self.window.get().is_null() {
            return;
        }
        unsafe { PostMessageW(window, WM_NULL, 0, 0) };
        match choice {
            OPEN => self.open(),
            QUIT => self.wake.request_exit(),
            _ => {
                unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &self.icon_data()) };
            }
        }
    }

    fn detach(&self) {
        let data = self.icon_data();
        self.wake.hidden_window.store(0, Ordering::Relaxed);
        let window = self.window.replace(null_mut());
        if !window.is_null() {
            unsafe {
                RemoveWindowSubclass(window, Some(window_proc), 0);
                if self.hidden.replace(false) {
                    Shell_NotifyIconW(NIM_DELETE, &data);
                }
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    state: usize,
) -> LRESULT {
    // The subclass is removed before its owner's reference is released. Keep the
    // state alive across nested window messages, including while the menu is open.
    let state = unsafe {
        let state = state as *const State;
        Rc::increment_strong_count(state);
        Rc::from_raw(state)
    };
    match message {
        WM_CLOSE if state.close_to_tray.get() && state.hide() => return 0,
        EXIT_MESSAGE => {
            // Route intentional exit directly to winit's close handler.
            state.wake.request_repaint();
            return unsafe { DefSubclassProc(window, WM_CLOSE, 0, 0) };
        }
        TRAY_MESSAGE if state.hidden.get() => {
            // Version 4 puts the event in the low word and the icon ID in the high word.
            if (lparam as u32 >> 16) == ICON_ID {
                match lparam as u32 & 0xffff {
                    WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => state.open(),
                    WM_CONTEXTMENU => state.menu(),
                    _ => {}
                }
            }
            return 0;
        }
        WM_NCDESTROY => state.detach(),
        msg if msg == state.taskbar_created && state.hidden.get() => {
            if !state.add_icon() {
                state.open();
            }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
