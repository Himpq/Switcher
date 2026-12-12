//! 开机自启配置（Windows 写入 HKCU\...\Run）。

use std::path::Path;

#[cfg(windows)]
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "Switcher";

pub fn format_run_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.to_string_lossy())
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
mod win_reg {
    use std::ffi::c_void;

    pub type HKEY = isize;
    pub const HKEY_CURRENT_USER: HKEY = -2147483647_i32 as isize;
    pub const KEY_READ: u32 = 0x0002_0019;
    pub const KEY_WRITE: u32 = 0x0002_0006;
    pub const REG_SZ: u32 = 1;
    pub const ERROR_SUCCESS: i32 = 0;
    pub const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        pub fn RegOpenKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKEY,
        ) -> i32;
        pub fn RegCreateKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut u32,
        ) -> i32;
        pub fn RegQueryValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *const u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        pub fn RegSetValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        pub fn RegDeleteValueW(hkey: HKEY, lp_value_name: *const u16) -> i32;
        pub fn RegCloseKey(hkey: HKEY) -> i32;
    }
}

pub fn is_enabled() -> bool {
    #[cfg(windows)]
    {
        use win_reg::*;
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        let mut hkey: HKEY = 0;
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc != ERROR_SUCCESS {
            return false;
        }
        let mut data_type: u32 = 0;
        let mut data_len: u32 = 0;
        let q = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null(),
                &mut data_type,
                std::ptr::null_mut(),
                &mut data_len,
            )
        };
        unsafe { RegCloseKey(hkey) };
        q == ERROR_SUCCESS && data_type == REG_SZ && data_len > 2
    }

    #[cfg(not(windows))]
    {
        false
    }
}

pub fn sync(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use win_reg::*;
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("获取当前可执行文件路径失败: {e}"))?;
            let cmd = format_run_command(&exe);
            let wide_cmd = to_wide(&cmd);
            let byte_len = (wide_cmd.len() * std::mem::size_of::<u16>()) as u32;

            let mut hkey: HKEY = 0;
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey.as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    KEY_READ | KEY_WRITE,
                    std::ptr::null(),
                    &mut hkey,
                    std::ptr::null_mut(),
                )
            };
            if rc != ERROR_SUCCESS {
                return Err(format!("打开开机自启注册表项失败（错误码 {rc}）"));
            }

            let set_rc = unsafe {
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    wide_cmd.as_ptr().cast::<u8>(),
                    byte_len,
                )
            };
            unsafe { RegCloseKey(hkey) };
            if set_rc != ERROR_SUCCESS {
                return Err(format!("写入开机自启配置失败（错误码 {set_rc}）"));
            }
            Ok(())
        } else {
            let mut hkey: HKEY = 0;
            let rc = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey)
            };
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if rc != ERROR_SUCCESS {
                return Err(format!("打开开机自启注册表项失败（错误码 {rc}）"));
            }
            let del_rc = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
            unsafe { RegCloseKey(hkey) };
            if del_rc != ERROR_SUCCESS && del_rc != ERROR_FILE_NOT_FOUND {
                return Err(format!("移除开机自启配置失败（错误码 {del_rc}）"));
            }
            Ok(())
        }
    }

    #[cfg(not(windows))]
    {
        let _ = enabled;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_quoted_exe_command_cleanly() {
        let p = Path::new(r"C:\Program Files\Switcher App\switcher.exe");
        assert_eq!(
            format_run_command(p),
            r#""C:\Program Files\Switcher App\switcher.exe""#
        );
    }
}
