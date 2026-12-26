// The tray icon, its menu and the Start with Windows setting.

use crate::{tell, RING_COLOR};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::{env, mem::size_of};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const QUIET: &str = "--quiet"; // skips the notice, for when Windows starts it
const WM_TRAY: u32 = WM_APP + 1;
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const SETTINGS: PCWSTR = w!(r"Software\XrayLens");
const NAME: PCWSTR = w!("XrayLens");
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(u32::MAX);

// A ring like the lens, drawn at whatever size the tray wants. Blue, green, red, opacity.
fn picture(size: i32) -> Vec<u8> {
    let [r, g, b, _] = RING_COLOR.0.to_le_bytes();
    let (middle, thick) = (size as f32 / 2.0, size as f32 / 7.0);
    (0..size * size).flat_map(|i| {
        let (x, y) = ((i % size) as f32 + 0.5 - middle, (i / size) as f32 + 0.5 - middle);
        let from_ring = ((x * x + y * y).sqrt() - (middle - thick / 2.0 - 0.5)).abs() - thick / 2.0;
        [b, g, r, ((0.5 - from_ring).clamp(0.0, 1.0) * 255.0) as u8]
    }).collect()
}

unsafe fn add(owner: HWND, notice: bool) {
    let size = GetSystemMetrics(SM_CXSMICON);
    let mask = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
    let mut t = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: owner, uID: 1, uCallbackMessage: WM_TRAY, ..Default::default() };
    t.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    let icon = CreateIcon(None, size, size, 1, 32, mask.as_ptr(), picture(size).as_ptr()).unwrap_or_default();
    t.hIcon = icon;
    let put = |to: &mut [u16], text: &str| to.iter_mut().zip(text.encode_utf16()).for_each(|(to, c)| *to = c);
    put(&mut t.szTip, "XrayLens: hold Ctrl + left Alt");
    if notice {
        t.uFlags |= NIF_INFO;
        put(&mut t.szInfoTitle, "XrayLens is running");
        put(&mut t.szInfo, "Hold Ctrl + left Alt to see through a window. Scroll to go deeper. Right-click the blue ring by the clock to quit or to choose whether it starts with Windows.");
    }
    _ = Shell_NotifyIconW(NIM_ADD, &t);
    _ = DestroyIcon(icon); // the tray keeps its own copy
}

pub unsafe fn start(owner: HWND, notice: bool) {
    TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
    if let Err(e) = set_up_startup() { tell(&format!("XrayLens won't start with Windows: {e}")) }
    add(owner, notice);
}

// Turns Start with Windows on the first time XrayLens runs. After that only an existing entry is touched,
// to follow the exe if it moved, so turning it off sticks.
unsafe fn set_up_startup() -> Result<()> {
    let first = text(SETTINGS, w!("StartupSet")).is_none();
    if first || text(RUN, NAME).is_some_and(|t| t != command()) { set_starts_with_windows(true)? }
    if first { set_text(SETTINGS, w!("StartupSet"), "1")? }
    Ok(())
}

// True if the message was for the tray.
pub unsafe fn handle(owner: HWND, message: u32, l: LPARAM) -> bool {
    match message {
        WM_TRAY => if matches!(l.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP) { menu(owner) },
        // Explorer restarted and forgot the icon. Every window here hears about it, but only one owns the icon.
        m if m == TASKBAR_CREATED.load(Relaxed) => {
            let mut class = [0; 16];
            let n = GetClassNameW(owner, &mut class) as usize;
            if String::from_utf16_lossy(&class[..n]) == "XrayLensTray" { add(owner, false) }
        }
        _ => return false,
    }
    true
}

fn command() -> String { format!("\"{}\" {QUIET}", env::current_exe().unwrap_or_default().display()) }

unsafe fn text(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr() as _), Some(&mut size)).ok().ok()?;
    Some(String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

unsafe fn set_text(key: PCWSTR, name: PCWSTR, text: &str) -> Result<()> {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(text.as_ptr() as _), text.len() as u32 * 2).ok()
}

unsafe fn set_starts_with_windows(on: bool) -> Result<()> {
    if on { set_text(RUN, NAME, &command()) } else { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME).ok() }
}

unsafe fn menu(owner: HWND) {
    const STARTUP: usize = 1;
    const QUIT: usize = 2;
    let starts = text(RUN, NAME).is_some();
    let Ok(menu) = CreatePopupMenu() else { return };
    _ = AppendMenuW(menu, if starts { MF_CHECKED } else { MF_STRING }, STARTUP, w!("Start with Windows"));
    _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
    let mut p = POINT::default();
    _ = GetCursorPos(&mut p);
    _ = SetForegroundWindow(owner); // or the menu stays open when you click elsewhere
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, owner, None).0 as usize;
    _ = DestroyMenu(menu);
    match picked {
        STARTUP => if let Err(e) = set_starts_with_windows(!starts) { tell(&format!("Couldn't change the startup setting: {e}")) },
        QUIT => {
            _ = Shell_NotifyIconW(NIM_DELETE, &NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: owner, uID: 1, ..Default::default() });
            PostQuitMessage(0);
        }
        _ => {}
    }
}
