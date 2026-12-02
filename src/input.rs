//! Win32 Raw Input (mouse deltas), keyboard state and window events.

use std::cell::RefCell;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, GetClientRect, ShowCursor, WM_LBUTTONDOWN, WM_LBUTTONUP,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTDEVICE_FLAGS, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SIZE_MINIMIZED, WM_ACTIVATE, WM_INPUT, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP,
};


pub const VK_MENU: usize = 0x12;
pub const VK_ESCAPE: usize = 0x1B;
pub const VK_SPACE: usize = 0x20;
pub const VK_RETURN: usize = 0x0D;
pub const VK_F4: usize = 0x73;
/// Development builds: F7 pause, F8 debug views (src/dev.rs)
#[cfg(dev_tools)]
pub const VK_F7: usize = 0x76;
#[cfg(dev_tools)]
pub const VK_F8: usize = 0x77;
pub const VK_F11: usize = 0x7A;
pub const VK_LBUTTON: usize = 0x01;
pub const VK_RBUTTON: usize = 0x02;

struct RawState {
    keys: [bool; 256],
    pressed: [bool; 256],
    released: [bool; 256],
    mouse_dx: i32,
    mouse_dy: i32,
    /// Cursor locked to the window (click to lock, Alt / focus loss to unlock)
    locked: bool,
    /// Another key was pressed while Alt was held (Alt+Enter etc.): don't unlock on Alt release
    alt_combo: bool,
    /// Window is the active window (WM_ACTIVATE)
    focused: bool,
    /// Latest client size from WM_SIZE (w, h); (0, 0) while minimized.
    pending_resize: Option<(u32, u32)>,
}

thread_local! {
    static STATE: RefCell<RawState> = const {
        RefCell::new(RawState {
            keys: [false; 256],
            pressed: [false; 256],
            released: [false; 256],
            mouse_dx: 0,
            mouse_dy: 0,
            locked: false,
            alt_combo: false,
            focused: true,
            pending_resize: None,
        })
    };
}

/// Confine the cursor to the client area (call every frame while locked).
pub fn clip_cursor_to_client(hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_err() {
            return;
        }
        let mut tl = POINT { x: rc.left, y: rc.top };
        let mut br = POINT { x: rc.right, y: rc.bottom };
        let _ = ClientToScreen(hwnd, &mut tl);
        let _ = ClientToScreen(hwnd, &mut br);
        let _ = ClipCursor(Some(&RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y }));
    }
}

fn set_locked(hwnd: HWND, lock: bool) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.locked != lock;
        s.locked = lock;
        changed
    });
    if !changed {
        return;
    }
    unsafe {
        if lock {
            clip_cursor_to_client(hwnd);
            ShowCursor(false);
        } else {
            let _ = ClipCursor(None);
            ShowCursor(true);
        }
    }
}

pub fn is_focused() -> bool {
    STATE.with(|s| s.borrow().focused)
}

pub fn is_locked() -> bool {
    STATE.with(|s| s.borrow().locked)
}

/// Snapshot of input for one frame.
pub struct FrameInput {
    pub keys: [bool; 256],
    pub pressed: [bool; 256],
    pub released: [bool; 256],
    pub mouse_dx: i32,
    pub mouse_dy: i32,
    /// Mouse deltas drive the camera (cursor locked)
    pub look_active: bool,
}

impl FrameInput {
    pub fn down(&self, vk: usize) -> bool {
        self.keys[vk]
    }
    pub fn pressed(&self, vk: usize) -> bool {
        self.pressed[vk]
    }
    pub fn released(&self, vk: usize) -> bool {
        self.released[vk]
    }
}

pub fn register_raw_mouse(hwnd: HWND) -> windows::core::Result<()> {
    let dev = RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
        dwFlags: RAWINPUTDEVICE_FLAGS(0),
        hwndTarget: hwnd,
    };
    unsafe { RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32) }
}

/// Feed a window message. Returns true if it was consumed.
pub fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    match msg {
        WM_INPUT => {
            let mut raw = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            let n = unsafe {
                GetRawInputData(
                    HRAWINPUT(lparam.0 as _),
                    RID_INPUT,
                    Some(&mut raw as *mut _ as *mut _),
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            // Ignore absolute-position packets (RDP, tablets, SetCursorPos): only relative deltas
            let is_absolute = unsafe { raw.data.mouse.usFlags.0 & 0x01 != 0 };
            if n != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 && !is_absolute {
                let (dx, dy) = unsafe { (raw.data.mouse.lLastX, raw.data.mouse.lLastY) };
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.mouse_dx += dx;
                    s.mouse_dy += dy;
                });
            }
            false // let DefWindowProc clean up
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            // Mouse buttons live in the key arrays as VK_LBUTTON / VK_RBUTTON
            let vk = if msg == WM_LBUTTONDOWN { VK_LBUTTON } else { VK_RBUTTON };
            if vk == VK_LBUTTON {
                set_locked(hwnd, true);
            }
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.pressed[vk] = true;
                s.keys[vk] = true;
            });
            unsafe { SetCapture(hwnd) };
            true
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let vk = if msg == WM_LBUTTONUP { VK_LBUTTON } else { VK_RBUTTON };
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                if s.keys[vk] {
                    s.released[vk] = true;
                }
                s.keys[vk] = false;
            });
            let _ = unsafe { ReleaseCapture() };
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 & 0xFF;
            let repeat = (lparam.0 >> 30) & 1 != 0;
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                if vk == VK_MENU && !repeat {
                    s.alt_combo = false;
                } else if vk != VK_MENU && s.keys[VK_MENU] {
                    s.alt_combo = true;
                }
                if !repeat {
                    s.pressed[vk] = true;
                }
                s.keys[vk] = true;
            });
            // consume Alt / Alt+key (no window menu, no beep) but keep Alt+F4 working
            msg == WM_KEYDOWN || vk != VK_F4
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let vk = wparam.0 & 0xFF;
            let unlock = STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.keys[vk] = false;
                s.released[vk] = true;
                vk == VK_MENU && !s.alt_combo
            });
            // A plain Alt tap releases the cursor lock
            if unlock {
                set_locked(hwnd, false);
            }
            msg == WM_KEYUP || vk != VK_F4
        }
        WM_ACTIVATE => {
            // low word: WA_INACTIVE (0) / WA_ACTIVE / WA_CLICKACTIVE
            let active = (wparam.0 & 0xFFFF) != 0;
            STATE.with(|s| s.borrow_mut().focused = active);
            false
        }
        WM_KILLFOCUS => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.keys = [false; 256];
            });
            set_locked(hwnd, false);
            false
        }
        WM_SIZE => {
            let (w, h) = if wparam.0 as u32 == SIZE_MINIMIZED {
                (0, 0)
            } else {
                ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32)
            };
            STATE.with(|s| s.borrow_mut().pending_resize = Some((w, h)));
            true
        }
        _ => false,
    }
}

/// Take this frame's input; clears edge flags and mouse deltas.
pub fn take_frame_input() -> FrameInput {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let out = FrameInput {
            keys: s.keys,
            pressed: s.pressed,
            released: s.released,
            mouse_dx: s.mouse_dx,
            mouse_dy: s.mouse_dy,
            look_active: s.locked,
        };
        s.pressed = [false; 256];
        s.released = [false; 256];
        s.mouse_dx = 0;
        s.mouse_dy = 0;
        out
    })
}

pub fn take_pending_resize() -> Option<(u32, u32)> {
    STATE.with(|s| s.borrow_mut().pending_resize.take())
}
