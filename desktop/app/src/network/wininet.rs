use std::{ffi::c_void, io, ptr};

use anyhow::{Context as _, Result, ensure};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, GlobalFree},
    Networking::WinInet::{
        INTERNET_OPTION_PER_CONNECTION_OPTION, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
        INTERNET_PER_CONN_AUTOCONFIG_URL, INTERNET_PER_CONN_FLAGS, INTERNET_PER_CONN_FLAGS_UI,
        INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_OPTIONW, INTERNET_PER_CONN_OPTIONW_0,
        INTERNET_PER_CONN_PROXY_BYPASS, INTERNET_PER_CONN_PROXY_SERVER, InternetQueryOptionW, InternetSetOptionW,
        PROXY_TYPE_PROXY,
    },
};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

use super::proxy::{ProxyIo, Settings};

pub(super) struct WinInet;

fn user_settings() -> Result<()> {
    const POLICY: &str = r"Software\Policies\Microsoft\Windows\CurrentVersion\Internet Settings";
    let per_user = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(POLICY)
        .and_then(|key| key.get_value::<u32, _>("ProxySettingsPerUser"));
    match per_user {
        Ok(0) => anyhow::bail!("Windows 策略要求使用整机代理，未更改设置"),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn options(flags: u32) -> [INTERNET_PER_CONN_OPTIONW; 4] {
    [
        flags,
        INTERNET_PER_CONN_PROXY_SERVER,
        INTERNET_PER_CONN_PROXY_BYPASS,
        INTERNET_PER_CONN_AUTOCONFIG_URL,
    ]
    .map(|dw_option| INTERNET_PER_CONN_OPTIONW {
        dwOption: dw_option,
        Value: INTERNET_PER_CONN_OPTIONW_0::default(),
    })
}

const fn list(items: &mut [INTERNET_PER_CONN_OPTIONW; 4]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: ptr::null_mut(),
        dwOptionCount: items.len() as u32,
        dwOptionError: 0,
        pOptions: items.as_mut_ptr(),
    }
}

fn read(handle: *const c_void, flags: u32) -> Result<Settings> {
    let mut items = options(flags);
    let mut request = list(&mut items);
    let mut size = request.dwSize;
    // SAFETY: The handle is null or a live InternetOpen session. All four entries remain live.
    // WinINet supplies three NUL-terminated strings. Each non-null allocation is freed once.
    unsafe {
        let success = InternetQueryOptionW(
            handle,
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            ptr::from_mut(&mut request).cast(),
            &mut size,
        );
        let error = (success == 0).then(io::Error::last_os_error);
        let [server, bypass, url] = [1, 2, 3].map(|index| {
            let value = items[index].Value.pszValue;
            if value.is_null() {
                return Ok(String::new());
            }
            let text = if error.is_none() {
                let mut end = 0;
                while *value.add(end) != 0 {
                    end += 1;
                }
                String::from_utf16(std::slice::from_raw_parts(value, end))
            } else {
                Ok(String::new())
            };
            GlobalFree(value.cast());
            text
        });
        if let Some(error) = error {
            return Err(error.into());
        }
        Ok(Settings {
            flags: items[0].Value.dwValue,
            server: server?,
            bypass: bypass?,
            url: url?,
        })
    }
}

fn write_options(handle: *const c_void, settings: &Settings) -> Result<()> {
    let fields = [&settings.server, &settings.bypass, &settings.url];
    ensure!(
        fields.iter().all(|text| !text.contains('\0')),
        "Windows 代理设置包含无效字符"
    );
    let mut values = fields.map(|text| text.encode_utf16().chain([0]).collect::<Vec<_>>());
    let mut items = options(INTERNET_PER_CONN_FLAGS);
    items[0].Value.dwValue = settings.flags;
    for (entry, value) in items[1..].iter_mut().zip(&mut values) {
        entry.Value.pszValue = value.as_mut_ptr();
    }
    let mut request = list(&mut items);
    // SAFETY: The handle selects either the current user's LAN settings or a live InternetOpen
    // session. The writable request, options and NUL-terminated buffers outlive this synchronous call.
    let success = unsafe {
        InternetSetOptionW(
            handle,
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            ptr::from_mut(&mut request).cast(),
            request.dwSize,
        )
    };
    if success == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) && settings.flags & PROXY_TYPE_PROXY != 0 {
            return Err(error).context("Windows 拒绝了手动代理参数，请检查附加绕过地址的格式");
        }
        return Err(error).context("无法写入 Windows 代理设置");
    }
    Ok(())
}

impl ProxyIo for WinInet {
    fn read(&self) -> Result<Settings> {
        user_settings()?;
        read(ptr::null(), INTERNET_PER_CONN_FLAGS_UI)
            .or_else(|_| read(ptr::null(), INTERNET_PER_CONN_FLAGS))
            .context("无法读取 Windows 代理设置")
    }

    fn write(&self, settings: &Settings) -> Result<()> {
        user_settings()?;
        write_options(ptr::null(), settings)?;
        // SAFETY: Both notifications take a null handle, a null buffer and zero length.
        unsafe {
            for notification in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
                if InternetSetOptionW(ptr::null(), notification, ptr::null(), 0) == 0 {
                    return Err(io::Error::last_os_error()).context("无法通知 Windows 刷新代理设置");
                }
            }
        }
        Ok(())
    }
}

#[test]
fn manual_proxy_round_trips_in_a_private_wininet_session() -> Result<()> {
    use windows_sys::Win32::Networking::WinInet::{
        INTERNET_OPEN_TYPE_DIRECT, InternetCloseHandle, InternetOpenW, PROXY_TYPE_DIRECT,
    };

    for custom in ["", "2001:db8::7;[fd00::2];*.example.test;localhost:8080"] {
        let settings = Settings {
            flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
            server: "127.0.0.1:17897".into(),
            bypass: super::proxy::bypass_list(custom)?,
            url: String::new(),
        };
        // SAFETY: DIRECT takes no proxy arguments. A non-null session limits the options to
        // this process. No global refresh is sent and the session is closed exactly once.
        let session = unsafe {
            InternetOpenW(
                windows_sys::w!("GPUI test"),
                INTERNET_OPEN_TYPE_DIRECT,
                ptr::null(),
                ptr::null(),
                0,
            )
        };
        let session = ptr::NonNull::new(session).ok_or_else(io::Error::last_os_error)?;
        let actual = write_options(session.as_ptr(), &settings)
            .and_then(|()| read(session.as_ptr(), INTERNET_PER_CONN_FLAGS_UI));
        // SAFETY: Both synchronous calls have returned and this test owns the live session.
        unsafe { InternetCloseHandle(session.as_ptr()) };
        assert!(actual? == settings);
    }
    Ok(())
}
