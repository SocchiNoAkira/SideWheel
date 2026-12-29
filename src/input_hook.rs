use crate::chord_fsm::{BIT_L, BIT_M, BIT_R, ChordFsm, Effects, SelectionLayout};
use crate::inject;
use crate::input_shared::{
    self, HELD_L, HELD_M, HELD_R, HELD_X1, HELD_X2, WM_APP_HOOK_CANCEL,
    WM_APP_HOOK_REPLAY_CLICK, WM_APP_HOOK_SET_CHORD_MS, WM_APP_HOOK_SHUTDOWN,
    WM_APP_HOOK_WHEEL_READY, WM_APP_WHEEL_FINISH, WM_APP_WHEEL_OPEN, WM_APP_WHEEL_SELECT,
    hook_held_clear, hook_held_set, now_ms, publish_hook_held, read_hook_held, read_layout,
};
use crate::logging;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::Graphics::Gdi::MonitorFromPoint;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetForegroundWindow, GetMessageW, KillTimer, LLMHF_INJECTED,
    LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PostQuitMessage, PeekMessageW,
    SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER,
    WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

const TIMER_CHORD: usize = 1;
const TIMER_HEARTBEAT: usize = 10;

thread_local! {
    static FSM: RefCell<ChordFsm> = RefCell::new(ChordFsm::new(150));
}

static HOOK_THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static ALLOW_INJECTED_TEST: AtomicBool = AtomicBool::new(false);

fn is_injected(info: &MSLLHOOKSTRUCT) -> bool {
    if info.dwExtraInfo == inject::INJECT_MAGIC {
        return true;
    }
    if ALLOW_INJECTED_TEST.load(Ordering::Relaxed) {
        return false;
    }
    info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0
}

fn physical_mask() -> u8 {
    read_hook_held()
}

fn x_held_bit(xbutton: u16) -> u8 {
    match xbutton {
        1 => HELD_X1,
        2 => HELD_X2,
        _ => 0,
    }
}

fn update_held_state(message: u32, xbutton: u16) {
    let down = matches!(
        message,
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN
    );
    let up = matches!(
        message,
        WM_XBUTTONUP | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP
    );
    let bit = match message {
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_XBUTTONUP => x_held_bit(xbutton),
        WM_LBUTTONDOWN | WM_LBUTTONUP => HELD_L,
        WM_RBUTTONDOWN | WM_RBUTTONUP => HELD_R,
        WM_MBUTTONDOWN | WM_MBUTTONUP => HELD_M,
        _ => 0,
    };
    if bit == 0 {
        return;
    }
    if down {
        hook_held_set(bit);
    } else if up {
        hook_held_clear(bit);
    }
}

fn current_layout() -> Option<SelectionLayout> {
    read_layout().map(|l| SelectionLayout {
        top_left_x: l.top_left_x as f32,
        top_left_y: l.top_left_y as f32,
        size_px: l.size_px as f32,
        scale: l.scale,
        count: l.count as usize,
    })
}

fn should_pass(cursor: POINT) -> bool {
    if !input_shared::is_enabled() {
        return true;
    }
    let snapshot = input_shared::read_block_snapshot();
    if snapshot.updated_ms == 0 || now_ms().saturating_sub(snapshot.updated_ms) > 1000 {
        return true;
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0 as isize != snapshot.foreground_hwnd {
        return true;
    }
    if snapshot.blocked_app {
        return true;
    }
    if snapshot.fullscreen && snapshot.fullscreen_monitor != 0 {
        let monitor = unsafe {
            MonitorFromPoint(
                cursor,
                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
            )
        };
        if monitor.0 as isize == snapshot.fullscreen_monitor {
            return true;
        }
    }
    false
}

unsafe extern "system" fn mouse_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code < 0 || lparam.0 == 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
    if is_injected(info) {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let message = wparam.0 as u32;
    let point = info.pt;
    let xy = (point.x as f32, point.y as f32);
    let xbutton = ((info.mouseData >> 16) & 0xFFFF) as u16;
    update_held_state(message, xbutton);
    let layout = current_layout();

    let effects = FSM.with(|cell| {
        let Ok(mut fsm) = cell.try_borrow_mut() else {
            return Effects {
                pass: true,
                ..Default::default()
            };
        };
        match message {
            WM_MOUSEMOVE => fsm.on_move(xy, layout),
            WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
                let blocked = should_pass(point);
                fsm.on_x_down(xbutton, blocked, xy)
            }
            WM_XBUTTONUP => fsm.on_x_up(xbutton, xy, layout),
            WM_LBUTTONDOWN => fsm.on_other_button(BIT_L, true),
            WM_LBUTTONUP => fsm.on_other_button(BIT_L, false),
            WM_RBUTTONDOWN => fsm.on_other_button(BIT_R, true),
            WM_RBUTTONUP => fsm.on_other_button(BIT_R, false),
            WM_MBUTTONDOWN => fsm.on_other_button(BIT_M, true),
            WM_MBUTTONUP => fsm.on_other_button(BIT_M, false),
            _ => Effects {
                pass: true,
                ..Default::default()
            },
        }
    });

    apply_effects(&effects);

    if effects.pass {
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    } else {
        LRESULT(1)
    }
}

fn apply_effects(fx: &Effects) {
    if fx.kill_chord_timer {
        unsafe {
            let _ = KillTimer(None, TIMER_CHORD);
        }
    }
    if fx.arm_chord_timer_ms > 0 {
        unsafe {
            let _ = SetTimer(None, TIMER_CHORD, fx.arm_chord_timer_ms, None);
        }
    }
    if let Some((button, with_up)) = fx.replay_click {
        let arg = button as usize | ((with_up as usize) << 8);
        let _ = input_shared::post_hook_message(WM_APP_HOOK_REPLAY_CLICK, arg, 0);
    }
    if fx.open_wheel {
        let _ = input_shared::post_to_wheel(WM_APP_WHEEL_OPEN, 0, 0);
    }
    if let Some(selected) = fx.select {
        let wparam = match selected {
            Some(index) => index + 1,
            None => 0,
        };
        let _ = input_shared::post_to_wheel(WM_APP_WHEEL_SELECT, wparam, 0);
    }
    if let Some(selected) = fx.finish {
        let wparam = match selected {
            Some(index) => index + 1,
            None => 0,
        };
        let _ = input_shared::post_to_wheel(WM_APP_WHEEL_FINISH, wparam, 0);
    }
}

pub fn start() -> Result<(), String> {
    let mut guard = HOOK_THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return Ok(());
    }
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    let handle = std::thread::Builder::new()
        .name("SideWheel.InputHook".into())
        .spawn(move || hook_thread_main(tx))
        .map_err(|e| format!("启动输入钩子线程失败：{e}"))?;
    match rx.recv() {
        Ok(Ok(())) => {
            *guard = Some(handle);
            Ok(())
        }
        Ok(Err(error)) => {
            let _ = handle.join();
            Err(error)
        }
        Err(_) => {
            let _ = handle.join();
            Err("输入钩子线程意外退出".into())
        }
    }
}

pub fn stop() {
    let handle = {
        let mut guard = HOOK_THREAD.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    if let Some(handle) = handle {
        let _ = input_shared::post_hook_message(WM_APP_HOOK_SHUTDOWN, 0, 0);
        let _ = handle.join();
    }
    input_shared::set_hook_thread_id(0);
    input_shared::publish_layout(None);
    publish_hook_held(0);
}

pub fn set_chord_window_ms(ms: u16) {
    let _ = input_shared::post_hook_message(WM_APP_HOOK_SET_CHORD_MS, ms as usize, 0);
}

fn hook_thread_main(ready: mpsc::Sender<Result<(), String>>) {
    ALLOW_INJECTED_TEST.store(
        std::env::var_os("SIDEWHEEL_TEST_INPUT").is_some(),
        Ordering::Relaxed,
    );
    FSM.with(|cell| {
        if let Ok(mut fsm) = cell.try_borrow_mut() {
            fsm.set_chord_window_ms(input_shared::chord_window_ms());
        }
    });

    let mut msg = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    let thread_id = unsafe { GetCurrentThreadId() };
    input_shared::set_hook_thread_id(thread_id);
    publish_hook_held(0);

    let hinstance = unsafe { GetModuleHandleW(None) }
        .map(|m| HINSTANCE(m.0))
        .unwrap_or_default();
    let hook = match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), Some(hinstance), 0) } {
        Ok(hook) => hook,
        Err(error) => {
            let text = format!("安装鼠标钩子失败：{error}");
            logging::error(&text);
            let _ = ready.send(Err(text));
            return;
        }
    };

    unsafe {
        let _ = SetTimer(None, TIMER_HEARTBEAT, 500, None);
    }
    input_shared::beat_hook_heartbeat();
    logging::info("mouse hook installed");
    let _ = ready.send(Ok(()));

    loop {
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
        match msg.message {
            WM_QUIT => break,
            WM_TIMER if msg.wParam.0 == TIMER_CHORD => {
                let fx = FSM.with(|cell| {
                    cell.try_borrow_mut()
                        .map(|mut fsm| fsm.on_chord_timeout())
                        .unwrap_or_default()
                });
                apply_effects(&fx);
            }
            WM_TIMER if msg.wParam.0 == TIMER_HEARTBEAT => {
                input_shared::beat_hook_heartbeat();
                let mask = physical_mask();
                let fx = FSM.with(|cell| {
                    cell.try_borrow_mut()
                        .map(|mut fsm| fsm.on_heartbeat(mask))
                        .unwrap_or_default()
                });
                apply_effects(&fx);
            }
            WM_APP_HOOK_REPLAY_CLICK => {
                let arg = msg.wParam.0;
                inject::replay_x_click((arg & 0xFF) as u16, (arg >> 8) & 1 != 0);
            }
            WM_APP_HOOK_WHEEL_READY => {
                let mut cursor = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut cursor);
                }
                let xy = (cursor.x as f32, cursor.y as f32);
                let fx = FSM.with(|cell| {
                    cell.try_borrow_mut()
                        .map(|mut fsm| fsm.on_wheel_ready(xy, current_layout()))
                        .unwrap_or_default()
                });
                apply_effects(&fx);
            }
            WM_APP_HOOK_SET_CHORD_MS => {
                FSM.with(|cell| {
                    if let Ok(mut fsm) = cell.try_borrow_mut() {
                        fsm.set_chord_window_ms(msg.wParam.0 as u32);
                    }
                });
            }
            WM_APP_HOOK_CANCEL => {
                let fx = FSM.with(|cell| {
                    cell.try_borrow_mut()
                        .map(|mut fsm| fsm.on_cancel())
                        .unwrap_or_default()
                });
                apply_effects(&fx);
            }
            WM_APP_HOOK_SHUTDOWN => unsafe {
                PostQuitMessage(0);
            },
            _ => {}
        }
    }

    unsafe {
        let _ = KillTimer(None, TIMER_CHORD);
        let _ = KillTimer(None, TIMER_HEARTBEAT);
        let _ = UnhookWindowsHookEx(hook);
    }
    logging::info("mouse hook removed");
}
