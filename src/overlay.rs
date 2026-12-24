use std::{
    ffi::c_void,
    io,
    ptr::{null, null_mut},
};

use image::{Rgba, RgbaImage, imageops::FilterType};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT, SIZE},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DT_CENTER,
            DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GdiFlush, SelectObject,
            SetBkMode, SetTextColor, TRANSPARENT,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_TOPMOST, KillTimer, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowPos, ULW_ALPHA,
            UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::w,
};

const TOPMOST_TIMER: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub opacity: u8,
}

pub struct Overlay {
    window: HWND,
    placement: Option<(Placement, bool)>,
}

impl Overlay {
    pub fn new() -> io::Result<Self> {
        // This independent popup is owned by the picker thread and never activates.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("DBD Map"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let overlay = Self {
            window,
            placement: None,
        };
        // Restore the popup's Z order even when the picker is inactive.
        if unsafe { SetTimer(window, TOPMOST_TIMER, 700, Some(keep_on_top)) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(overlay)
    }

    pub fn invalidate(&mut self) {
        self.placement = None;
    }

    pub fn update(&mut self, image: &RgbaImage, placement: Placement) -> io::Result<()> {
        if self.placement == Some((placement, false)) {
            return Ok(());
        }

        let height = ((u64::from(placement.width) * u64::from(image.height()))
            / u64::from(image.width()))
        .clamp(1, 4096) as u32;
        let image = image::imageops::resize(image, placement.width, height, FilterType::Triangle);
        present(self.window, &image, placement, false)?;
        unsafe { raise(self.window, SWP_SHOWWINDOW) };
        self.placement = Some((placement, false));
        Ok(())
    }

    pub fn show_detection_notice(&mut self, x: i32, y: i32, scale: f32) -> io::Result<()> {
        let width = (200.0 * scale).round().clamp(100.0, 800.0) as u32;
        let placement = Placement {
            x,
            y,
            width,
            opacity: 255,
        };
        if self.placement == Some((placement, true)) {
            return Ok(());
        }
        let image = RgbaImage::from_pixel(width, width / 5, Rgba([26, 30, 36, 255]));
        present(self.window, &image, placement, true)?;
        unsafe { raise(self.window, SWP_SHOWWINDOW) };
        self.placement = Some((placement, true));
        Ok(())
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.window, TOPMOST_TIMER);
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn keep_on_top(window: HWND, _: u32, _: usize, _: u32) {
    unsafe { raise(window, 0) };
}

unsafe fn raise(window: HWND, flags: u32) {
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | flags,
        );
    }
}

fn present(window: HWND, image: &RgbaImage, placement: Placement, notice: bool) -> io::Result<()> {
    let width = image.width() as i32;
    let height = image.height() as i32;
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = std::mem::size_of_val(&info.bmiHeader) as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let position = POINT {
        x: placement.x,
        y: placement.y,
    };
    let origin = POINT { x: 0, y: 0 };
    let size = SIZE {
        cx: width,
        cy: height,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: placement.opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut pixels: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        let result = if bitmap.is_null() || pixels.is_null() {
            Err(io::Error::last_os_error())
        } else {
            let bgra = std::slice::from_raw_parts_mut(pixels.cast::<u8>(), image.as_raw().len());
            for (source, target) in image.as_raw().chunks_exact(4).zip(bgra.chunks_exact_mut(4)) {
                let alpha = u16::from(source[3]);
                let premultiply = |color: u8| ((u16::from(color) * alpha + 127) / 255) as u8;
                target.copy_from_slice(&[
                    premultiply(source[2]),
                    premultiply(source[1]),
                    premultiply(source[0]),
                    source[3],
                ]);
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                Err(io::Error::last_os_error())
            } else {
                if notice {
                    let font = CreateFontW(
                        -(height * 45 / 100),
                        0,
                        0,
                        0,
                        400,
                        0,
                        0,
                        0,
                        1,
                        0,
                        0,
                        ANTIALIASED_QUALITY.into(),
                        0,
                        w!("Segoe UI"),
                    );
                    let previous_font = if font.is_null() {
                        null_mut()
                    } else {
                        SelectObject(dc, font)
                    };
                    SetBkMode(dc, TRANSPARENT as i32);
                    SetTextColor(dc, 0x00ff_ffff);
                    let mut rect = RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                    DrawTextW(
                        dc,
                        w!("Detecting map…"),
                        -1,
                        &mut rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    GdiFlush();
                    if !previous_font.is_null() {
                        SelectObject(dc, previous_font);
                    }
                    if !font.is_null() {
                        DeleteObject(font);
                    }
                    // GDI updates RGB but does not preserve DIB alpha for text.
                    let painted =
                        std::slice::from_raw_parts_mut(pixels.cast::<u8>(), image.as_raw().len());
                    for pixel in painted.chunks_exact_mut(4) {
                        pixel[3] = 255;
                    }
                }
                let updated = UpdateLayeredWindow(
                    window,
                    null_mut(),
                    &position,
                    &size,
                    dc,
                    &origin,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                let result = if updated == 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                };
                SelectObject(dc, previous);
                result
            }
        };
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    #[test]
    fn displays_the_detection_notice_in_the_native_overlay() -> io::Result<()> {
        let mut overlay = Overlay::new()?;
        overlay.show_detection_notice(-10000, -10000, 1.0)?;
        assert_ne!(unsafe { IsWindowVisible(overlay.window) }, 0);
        let placement = overlay.placement.unwrap().0;
        let map = RgbaImage::from_pixel(200, 40, Rgba([100, 200, 50, 255]));
        overlay.update(&map, placement)?;
        assert_eq!(overlay.placement.map(|(_, notice)| notice), Some(false));
        Ok(())
    }
}
