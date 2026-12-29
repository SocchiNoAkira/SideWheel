use crate::win::to_wide;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "SideWheel";

pub fn is_enabled() -> bool {
    let key = to_wide(RUN_KEY);
    let value = to_wide(VALUE_NAME);
    let mut size: u32 = 0;

    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        );
        status == ERROR_SUCCESS && size > 0
    }
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
        let command = format!("\"{}\" --autostart", exe.display());
        let command_w = to_wide(&command);
        let key_w = to_wide(RUN_KEY);
        let value_w = to_wide(VALUE_NAME);
        let mut key = HKEY::default();

        unsafe {
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_w.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            );
            if status != ERROR_SUCCESS {
                return Err(format!("打开开机启动注册表项失败（错误码 {}）", status.0));
            }

            let bytes = std::slice::from_raw_parts(
                command_w.as_ptr().cast::<u8>(),
                command_w.len() * std::mem::size_of::<u16>(),
            );
            let status = RegSetValueExW(key, PCWSTR(value_w.as_ptr()), Some(0), REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
            if status != ERROR_SUCCESS {
                return Err(format!("写入开机启动项失败（错误码 {}）", status.0));
            }
        }
        Ok(())
    } else {
        let key_w = to_wide(RUN_KEY);
        let value_w = to_wide(VALUE_NAME);
        let mut key = HKEY::default();

        unsafe {
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_w.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut key,
            );
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if status != ERROR_SUCCESS {
                return Err(format!("打开开机启动注册表项失败（错误码 {}）", status.0));
            }
            let status = RegDeleteValueW(key, PCWSTR(value_w.as_ptr()));
            let _ = RegCloseKey(key);
            if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
                return Err(format!("删除开机启动项失败（错误码 {}）", status.0));
            }
        }
        Ok(())
    }
}
