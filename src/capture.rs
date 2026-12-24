use std::{ffi::c_void, ptr::null_mut};

use anyhow::{Result, bail, ensure};
use image::RgbImage;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
    },
    UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow, GetWindowTextW},
};

pub fn game_title() -> bool {
    is_game(unsafe { GetForegroundWindow() })
}

fn is_game(window: HWND) -> bool {
    let mut title = [0; 256];
    // The buffer is valid for the given count and the window handle is borrowed.
    let count = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    let title = String::from_utf16_lossy(&title[..count.max(0) as usize]).to_ascii_lowercase();
    title.contains("dead by daylight") || title.contains("deadbydaylight")
}

pub fn map_title() -> Result<RgbImage> {
    let game = unsafe { GetForegroundWindow() };
    ensure!(
        is_game(game),
        "Focus Dead by Daylight before using the detection hotkey."
    );
    // Copy only the visible map-title rectangle from the composited desktop.
    unsafe {
        let mut bounds: RECT = std::mem::zeroed();
        let mut origin = POINT { x: 0, y: 0 };
        ensure!(
            GetClientRect(game, &mut bounds) != 0 && ClientToScreen(game, &mut origin) != 0,
            "The game window is unavailable."
        );
        let frame_width = bounds.right - bounds.left;
        let frame_height = bounds.bottom - bounds.top;
        ensure!(
            (1..=16384).contains(&frame_width) && (1..=16384).contains(&frame_height),
            "The game window size is unsupported."
        );
        let width = frame_width * 85 / 100;
        let height = frame_height * 30 / 100;
        ensure!(width > 0 && height > 0, "The game window is too small.");
        let screen = GetDC(null_mut());
        ensure!(!screen.is_null(), "Could not open the screen for capture.");
        let memory = CreateCompatibleDC(screen);
        if memory.is_null() {
            ReleaseDC(null_mut(), screen);
            bail!("Could not create a capture surface.");
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of_val(&info.bmiHeader) as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut pixels: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if bitmap.is_null() || pixels.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            bail!("Could not allocate the capture image.");
        }
        let old = SelectObject(memory, bitmap);
        let copied = !old.is_null()
            && GetForegroundWindow() == game
            && BitBlt(
                memory,
                0,
                0,
                width,
                height,
                screen,
                origin.x,
                origin.y + frame_height * 65 / 100,
                SRCCOPY,
            ) != 0;
        let rgb = if copied && GdiFlush() != 0 {
            let bgra =
                std::slice::from_raw_parts(pixels.cast::<u8>(), (width * height * 4) as usize);
            Some(
                bgra.chunks_exact(4)
                    .flat_map(|px| [px[2], px[1], px[0]])
                    .collect(),
            )
        } else {
            None
        };
        if !old.is_null() {
            SelectObject(memory, old);
        }
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(null_mut(), screen);
        rgb.and_then(|pixels| RgbImage::from_raw(width as u32, height as u32, pixels))
            .ok_or_else(|| {
                anyhow::anyhow!("Could not capture the game. Try borderless windowed mode.")
            })
    }
}
