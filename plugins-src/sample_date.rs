//! Sample native plugin for SideWheel (C ABI, apiVersion 1).
//! Compiled as a cdylib; loaded on demand and unloaded after execution.

#![allow(non_snake_case)]
#![allow(dead_code)]

use std::ffi::c_void;

#[repr(C)]
pub struct SwHostApi {
    pub struct_size: u32,
    pub api_version: u32,
    pub set_clipboard_text: Option<unsafe extern "system" fn(*const u16) -> i32>,
    pub log: Option<unsafe extern "system" fn(i32, *const u16)>,
}

#[repr(C)]
struct SystemTime {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

unsafe extern "system" {
    fn GetLocalTime(lp_system_time: *mut SystemTime);
}

fn wide_equals(ptr: *const u16, expected: &str) -> bool {
    if ptr.is_null() {
        return false;
    }
    let expected: Vec<u16> = expected.encode_utf16().chain(std::iter::once(0)).collect();
    let mut len = 0usize;
    unsafe {
        while len < 1024 && *ptr.add(len) != 0 {
            len += 1;
        }
        let actual = std::slice::from_raw_parts(ptr, len);
        actual == &expected[..expected.len() - 1]
    }
}

fn write_error(buf: *mut u16, cap: usize, message: &str) {
    if buf.is_null() || cap == 0 {
        return;
    }
    let units: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let count = units.len().min(cap);
    unsafe {
        std::ptr::copy_nonoverlapping(units.as_ptr(), buf, count);
        *buf.add(count - 1) = 0;
    }
}

#[no_mangle]
pub extern "system" fn sw_plugin_api_version() -> u32 {
    1
}

#[no_mangle]
pub unsafe extern "system" fn sw_plugin_execute(
    action_id: *const u16,
    _params_json: *const u16,
    host: *const SwHostApi,
    error_buf: *mut u16,
    error_buf_len: usize,
) -> i32 {
    if host.is_null() {
        write_error(error_buf, error_buf_len, "宿主 API 指针为空");
        return 0;
    }
    let api = unsafe { &*host };
    let set_clipboard = match api.set_clipboard_text {
        Some(f) => f,
        None => {
            write_error(error_buf, error_buf_len, "宿主未提供剪贴板接口");
            return 0;
        }
    };
    if wide_equals(action_id, "ping") {
        let msg: Vec<u16> = "sample.date: ping ok\0".encode_utf16().collect();
        if let Some(log) = api.log {
            unsafe { log(2, msg.as_ptr()) };
        }
        return 1;
    }
    if wide_equals(action_id, "copy-date") {
        let mut st = SystemTime {
            w_year: 0,
            w_month: 0,
            w_day_of_week: 0,
            w_day: 0,
            w_hour: 0,
            w_minute: 0,
            w_second: 0,
            w_milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        let date = format!("{:04}-{:02}-{:02}", st.w_year, st.w_month, st.w_day);
        let text: Vec<u16> = date.encode_utf16().chain(std::iter::once(0)).collect();
        let ok = unsafe { set_clipboard(text.as_ptr()) };
        if ok != 0 {
            return 1;
        }
        write_error(error_buf, error_buf_len, "写入剪贴板失败");
        return 0;
    }
    write_error(error_buf, error_buf_len, "未知动作");
    0
}

#[no_mangle]
pub extern "C" fn _marker(_: *mut c_void) {}
