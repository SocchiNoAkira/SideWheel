/// Extra-info marker placed on every input event SideWheel injects. The mouse
/// hook ignores events carrying it, so replayed clicks never re-enter our state
/// machine even if the injected flag is stripped by a third-party tool.
pub const INJECT_MAGIC: usize = 0x5357_484C; // "SWHL"

#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};

#[cfg(windows)]
fn send(inputs: &[INPUT]) -> bool {
    if inputs.is_empty() {
        return true;
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

#[cfg(windows)]
fn mouse_x(button: u16, down: bool) -> INPUT {
    let mut input: INPUT = unsafe { std::mem::zeroed() };
    input.r#type = INPUT_MOUSE;
    input.Anonymous = INPUT_0 {
        mi: MOUSEINPUT {
            dx: 0,
            dy: 0,
            mouseData: if button == 1 { 0x0001 } else { 0x0002 },
            dwFlags: if down {
                MOUSEEVENTF_XDOWN
            } else {
                MOUSEEVENTF_XUP
            },
            time: 0,
            dwExtraInfo: INJECT_MAGIC,
        },
    };
    input
}

/// Replay one side-button click. `down` then optional `up` in one SendInput
/// batch so the pair is not interleaved with unrelated input.
#[cfg(windows)]
pub fn replay_x_click(button: u16, with_up: bool) {
    let mut inputs = vec![mouse_x(button, true)];
    if with_up {
        inputs.push(mouse_x(button, false));
    }
    let _ = send(&inputs);
}

#[cfg(windows)]
fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    let mut input: INPUT = unsafe { std::mem::zeroed() };
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous = INPUT_0 {
        ki: KEYBDINPUT {
            wVk: VIRTUAL_KEY(vk),
            wScan: scan,
            dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(flags),
            time: 0,
            dwExtraInfo: INJECT_MAGIC,
        },
    };
    input
}

#[cfg(windows)]
fn vk_input(vk: u16, up: bool) -> INPUT {
    key_input(vk, 0, if up { KEYEVENTF_KEYUP.0 } else { 0 })
}

/// Press a chord of virtual keys in order, hold briefly, release in reverse.
/// The caller passes modifier keys first and the primary key last.
#[cfg(windows)]
pub fn send_hotkey(vks: &[u16], hold_ms: u64) -> bool {
    if vks.is_empty() {
        return false;
    }
    let mut downs = Vec::with_capacity(vks.len());
    let mut ups = Vec::with_capacity(vks.len());
    for &vk in vks {
        downs.push(vk_input(vk, false));
        ups.push(vk_input(vk, true));
    }
    ups.reverse();
    let mut ok = send(&downs);
    if hold_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(hold_ms));
    }
    ok &= send(&ups);
    ok
}

#[cfg(windows)]
#[allow(dead_code)]
pub fn send_key(vk: u16) -> bool {
    send(&[vk_input(vk, false), vk_input(vk, true)])
}

/// Send arbitrary Unicode text as UTF-16 code units, with a short pause every
/// 32 units so target applications keep up.
#[cfg(windows)]
pub fn send_text(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return true;
    }
    let mut ok = true;
    for chunk in units.chunks(32) {
        let mut inputs = Vec::with_capacity(chunk.len() * 2);
        for &unit in chunk {
            inputs.push(key_input(0, unit, KEYEVENTF_UNICODE.0));
            inputs.push(key_input(0, unit, (KEYEVENTF_UNICODE | KEYEVENTF_KEYUP).0));
        }
        ok &= send(&inputs);
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    ok
}
