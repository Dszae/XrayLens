// Hold Ctrl + left Alt to see through the window under the cursor. Scroll to go deeper.
//
// The lens is a click-through window over the whole screen. It holds a live DWM thumbnail of every window
// that should show, each in its real place, and a round clip that follows the cursor. Ordinary thumbnails
// can't be clipped to a circle (SetWindowRgn doesn't touch them), so these go through DirectComposition.

#![windows_subsystem = "windows"]

mod tray;

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::{env, ffi::c_void, mem::{size_of, transmute}, thread, time::Duration};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::{DirectComposition::*, Dwm::*, Gdi::*};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const DIAMETER: i32 = 320; // at 100% scaling
const RING: i32 = 3;
const RING_COLOR: COLORREF = COLORREF(0x00FFC840); // 0x00BBGGRR

static HELD: AtomicBool = AtomicBool::new(false);
static DEPTH: AtomicI32 = AtomicI32::new(1);

#[derive(Clone, Copy)]
struct Window { hwnd: HWND, rect: RECT }

fn contains(r: &RECT, p: POINT) -> bool { p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom }

// How many windows to peel off the front so that the one `depth` places below the cursor's top window shows.
// Also gives the depth it settled on, or None if there's nothing underneath.
fn peel(rects: &[RECT], cursor: POINT, depth: i32) -> Option<(usize, i32)> {
    let under: Vec<usize> = (0..rects.len()).filter(|&i| contains(&rects[i], cursor)).collect();
    let deepest = under.len() as i32 - 1;
    if deepest < 1 { return None }
    let depth = depth.clamp(1, deepest);
    Some((under[depth as usize], depth))
}

fn attribute<T: Default>(hwnd: HWND, which: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    unsafe { DwmGetWindowAttribute(hwnd, which, &mut value as *mut T as *mut c_void, size_of::<T>() as u32).ok()? };
    Some(value)
}

unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
    let list = &mut *(list.0 as *mut Vec<Window>);
    let mut class = [0; 16];
    let n = GetClassNameW(hwnd, &mut class) as usize;
    let desktop = String::from_utf16_lossy(&class[..n]) == "Progman";
    // Tool windows are the taskbar, popups, other overlays and our own two windows.
    let skip = WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0;
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() { return true.into() }
    if !desktop && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & skip != 0 { return true.into() }
    if attribute::<u32>(hwnd, DWMWA_CLOAKED).unwrap_or(0) != 0 { return true.into() } // on another virtual desktop, or suspended
    // Not GetWindowRect: that counts the invisible resize border, which thumbnails leave out.
    let Some(rect) = attribute::<RECT>(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS) else { return true.into() };
    if rect.right > rect.left && rect.bottom > rect.top { list.push(Window { hwnd, rect }) }
    true.into()
}

// Front to back.
fn windows() -> Vec<Window> {
    let mut list = vec![];
    unsafe { _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize)) };
    list
}

// Takes the wheel while the lens is up, so the app underneath doesn't scroll or zoom.
unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && message.0 as u32 == WM_MOUSEWHEEL && HELD.load(Relaxed) {
        let delta = ((*(data.0 as *const MSLLHOOKSTRUCT)).mouseData >> 16) as i16;
        DEPTH.fetch_sub(delta.signum() as i32, Relaxed); // scroll down to go deeper
        return LRESULT(1);
    }
    CallNextHookEx(None, code, message, data)
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if tray::handle(hwnd, message, l) { return LRESULT(0) }
    DefWindowProcW(hwnd, message, w, l)
}

unsafe fn overlay(class: PCWSTR, color: COLORREF, extra: WINDOW_EX_STYLE) -> Result<HWND> {
    let instance = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class, hbrBackground: CreateSolidBrush(color), ..Default::default() });
    let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | extra;
    let hwnd = CreateWindowExW(style, class, w!("XrayLens"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
    SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
    Ok(hwnd)
}

// DwmpCreateSharedThumbnailVisual, export 147 of dwmapi.dll. Undocumented, so a Windows update could break it.
type CreateThumbnailVisual = unsafe extern "system" fn(HWND, HWND, u32, *const DWM_THUMBNAIL_PROPERTIES, *mut c_void, *mut *mut c_void, *mut isize) -> HRESULT;

struct Thumbnail { source: HWND, id: isize, visual: IDCompositionVisual2 }

impl Drop for Thumbnail {
    fn drop(&mut self) { unsafe { _ = DwmUnregisterThumbnail(self.id) } }
}

struct Lens {
    glass: HWND, ring: HWND, size: i32, visible: bool, thumbnails: Vec<Thumbnail>, sources: Vec<HWND>,
    device: IDCompositionDesktopDevice, root: IDCompositionVisual2, clip: IDCompositionRectangleClip,
    _target: IDCompositionTarget, create: CreateThumbnailVisual,
}

// Sized to the window, at the visual's own corner. The visual's offset puts it in place.
fn properties(r: &RECT) -> DWM_THUMBNAIL_PROPERTIES {
    DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
        rcDestination: RECT { left: 0, top: 0, right: r.right - r.left, bottom: r.bottom - r.top },
        fVisible: true.into(),
        ..Default::default()
    }
}

impl Lens {
    unsafe fn new() -> Result<Lens> {
        // shortcut: sized for the main screen's scaling, look it up per monitor if mixed scaling matters
        let scale = |n: i32| n * GetDpiForSystem() as i32 / 96;
        let (size, edge) = (scale(DIAMETER), scale(RING));
        // This has to be the class name of the taskbar's preview window. Chromium stops drawing a covered window,
        // except while a window of this class is showing, so the name is what keeps covered browsers live.
        let glass = overlay(w!("TaskListThumbnailWnd"), COLORREF(0), WS_EX_NOREDIRECTIONBITMAP)?;
        let ring = overlay(w!("XrayLensRing"), RING_COLOR, WINDOW_EX_STYLE(0))?;
        let (shape, hole) = (CreateEllipticRgn(0, 0, size, size), CreateEllipticRgn(edge, edge, size - edge, size - edge));
        CombineRgn(Some(shape), Some(shape), Some(hole), RGN_DIFF);
        _ = DeleteObject(hole.into());
        SetWindowRgn(ring, Some(shape), false); // Windows owns the region from here

        let create = GetProcAddress(GetModuleHandleW(w!("dwmapi.dll"))?, PCSTR(147 as *const u8)).ok_or_else(Error::from_win32)?;
        let device: IDCompositionDesktopDevice = DCompositionCreateDevice3(None::<&IUnknown>)?;
        let target = device.CreateTargetForHwnd(glass, true)?;
        let (root, clip) = (device.CreateVisual()?, device.CreateRectangleClip()?);
        // Corners as round as they go turn the square into a circle.
        let r = size as f32 / 2.0;
        clip.SetTopLeftRadiusX2(r)?; clip.SetTopLeftRadiusY2(r)?;
        clip.SetTopRightRadiusX2(r)?; clip.SetTopRightRadiusY2(r)?;
        clip.SetBottomLeftRadiusX2(r)?; clip.SetBottomLeftRadiusY2(r)?;
        clip.SetBottomRightRadiusX2(r)?; clip.SetBottomRightRadiusY2(r)?;
        root.SetClip(&clip)?;
        target.SetRoot(&root)?;
        Ok(Lens { glass, ring, size, visible: false, thumbnails: vec![], sources: vec![], device, root, clip, _target: target, create: transmute(create) })
    }

    unsafe fn hide(&mut self) {
        if !self.visible { return }
        _ = ShowWindow(self.ring, SW_HIDE);
        _ = ShowWindow(self.glass, SW_HIDE);
        _ = self.root.RemoveAllVisuals();
        _ = self.device.Commit();
        self.thumbnails.clear();
        self.sources.clear();
        self.visible = false;
    }

    unsafe fn thumbnail(&self, w: &Window) -> Result<Thumbnail> {
        let (mut visual, mut id) = (std::ptr::null_mut(), 0);
        (self.create)(self.glass, w.hwnd, 2, &properties(&w.rect), self.device.as_raw(), &mut visual, &mut id).ok()?;
        Ok(Thumbnail { source: w.hwnd, id, visual: IDCompositionVisual2::from_raw(visual) })
    }

    unsafe fn update(&mut self) -> Result<()> {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor)?;
        let all = windows();
        let rects: Vec<RECT> = all.iter().map(|w| w.rect).collect();
        let Some((front, depth)) = peel(&rects, cursor, DEPTH.load(Relaxed)) else { self.hide(); return Ok(()) };
        DEPTH.store(depth, Relaxed);

        let [x, y, w, h] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m));

        let shown = &all[front..];
        // Compares what was asked for, so a window that can't be shown isn't retried every frame.
        let sources: Vec<HWND> = shown.iter().map(|w| w.hwnd).collect();
        if sources != self.sources {
            self.root.RemoveAllVisuals()?;
            let old = std::mem::take(&mut self.thumbnails);
            for w in shown.iter().rev() {
                let Ok(t) = self.thumbnail(w) else { continue };
                self.root.AddVisual(&t.visual, true, self.thumbnails.last().map(|t| &*t.visual))?;
                self.thumbnails.push(t);
            }
            self.sources = sources;
            self.device.Commit()?;
            drop(old);
        }
        for t in &self.thumbnails {
            let Some(r) = shown.iter().find(|w| w.hwnd == t.source).map(|w| w.rect) else { continue };
            _ = DwmUpdateThumbnailProperties(t.id, &properties(&r));
            t.visual.SetOffsetX2((r.left - x) as f32)?;
            t.visual.SetOffsetY2((r.top - y) as f32)?;
        }
        let (left, top) = (cursor.x - self.size / 2, cursor.y - self.size / 2);
        self.clip.SetLeft2((left - x) as f32)?;
        self.clip.SetTop2((top - y) as f32)?;
        self.clip.SetRight2((left - x + self.size) as f32)?;
        self.clip.SetBottom2((top - y + self.size) as f32)?;
        self.device.Commit()?;
        SetWindowPos(self.ring, Some(HWND_TOPMOST), left, top, self.size, self.size, SWP_NOACTIVATE)?;
        SetWindowPos(self.glass, Some(self.ring), x, y, w, h, SWP_NOACTIVATE)?; // right below the ring, so it never flashes over it
        if !self.visible {
            _ = ShowWindow(self.ring, SW_SHOWNOACTIVATE);
            _ = ShowWindow(self.glass, SW_SHOWNOACTIVATE);
            self.visible = true;
        }
        Ok(())
    }
}

// There's no console, so anything worth saying needs a box.
fn tell(text: &str) { unsafe { MessageBoxW(None, &HSTRING::from(text), w!("XrayLens"), MB_OK | MB_SETFOREGROUND) }; }

fn main() {
    if let Err(e) = unsafe { run() } { tell(&format!("XrayLens had to stop: {e}")) }
}

unsafe fn run() -> Result<()> {
    let _single = CreateMutexW(None, true, w!("XrayLens"))?; // held until the process ends
    if GetLastError() == ERROR_ALREADY_EXISTS {
        tell("XrayLens is already running. Look for the blue ring next to the clock.\n\nHold Ctrl + left Alt to use it.");
        return Ok(());
    }
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
    // On its own thread, because Windows holds up the real cursor until the hook answers.
    thread::spawn(|| {
        if let Err(e) = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), GetModuleHandleW(None).ok().map(Into::into), 0) {
            tell(&format!("Scrolling won't work: {e}"));
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
    });
    let mut lens = Lens::new()?;
    let owner = overlay(w!("XrayLensTray"), COLORREF(0), WINDOW_EX_STYLE(0))?; // never shown, it only receives the icon's clicks
    tray::start(owner, !env::args().any(|a| a == tray::QUIET));

    let down = |key: VIRTUAL_KEY| GetAsyncKeyState(key.0 as i32) < 0;
    loop {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT { return Ok(()) }
            DispatchMessageW(&message);
        }
        let held = down(VK_CONTROL) && down(VK_LMENU);
        if held && !HELD.swap(held, Relaxed) { DEPTH.store(1, Relaxed) }
        if !held {
            HELD.store(false, Relaxed);
            lens.hide();
            thread::sleep(Duration::from_millis(30));
            continue;
        }
        // Fails for a moment when the screen locks or a display changes. Try again next frame.
        if lens.update().is_err() { lens.hide() }
        if DwmFlush().is_err() { thread::sleep(Duration::from_millis(16)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peels_to_the_window_under_the_cursor() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        // Front to back: a small window, one off to the side, a big one, the desktop.
        let rects = [r(0, 0, 100, 100), r(500, 0, 600, 100), r(0, 0, 400, 400), r(0, 0, 1000, 1000)];
        let at = |x, y, depth| peel(&rects, POINT { x, y }, depth);
        assert_eq!(at(50, 50, 1), Some((2, 1))); // skips the one to the side
        assert_eq!(at(50, 50, 2), Some((3, 2)));
        assert_eq!(at(50, 50, 9), Some((3, 2))); // stops at the desktop
        assert_eq!(at(50, 50, -3), Some((2, 1)));
        assert_eq!(at(100, 50, 1), Some((3, 1))); // the right edge is outside
        assert_eq!(at(900, 900, 1), None); // only the desktop
    }
}
