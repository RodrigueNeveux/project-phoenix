// Windows shows a toast under the AppUserModelID it is sent with. Without one, notify-rust sends it
// as Windows PowerShell, so the notification center labels Phoenix's toasts "Windows PowerShell".
// An unpackaged app names itself by registering its ID under HKCU\Software\Classes\AppUserModelId,
// but Windows 11 (checked on build 26300) still drops toasts from an ID that no Start menu shortcut
// carries: they reach the notification database and are never shown. So Phoenix also keeps a
// "Discord Phoenix" shortcut in the user's Start menu with System.AppUserModel.ID set to its ID.

pub const APP_USER_MODEL_ID: &str = "RoxasYTB.DiscordPhoenix";
pub const DISPLAY_NAME: &str = "Discord Phoenix";

const ICON: &[u8] = include_bytes!("../../../../packaging/icons/discord-phoenix.ico");

pub fn registry_key() -> String {
    format!("HKCU\\Software\\Classes\\AppUserModelId\\{APP_USER_MODEL_ID}")
}

pub fn registry_values(icon: &str) -> [(&'static str, &'static str, String); 2] {
    [("DisplayName", "REG_EXPAND_SZ", DISPLAY_NAME.to_owned()), ("IconUri", "REG_EXPAND_SZ", icon.to_owned())]
}

pub fn register() {
    if crate::paths::is_sandboxed() {
        return;
    }
    std::thread::spawn(|| {
        if let Err(e) = write_registration() {
            tracing::warn!(error = %e, "could not register the notification app id");
        }
        if let Err(e) = write_start_shortcut() {
            tracing::warn!(error = %e, "could not write the Start menu shortcut for notifications");
        }
    });
}

pub fn shortcut_path(appdata: &std::path::Path) -> std::path::PathBuf {
    appdata.join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{DISPLAY_NAME}.lnk"))
}

// System.AppUserModel.ID (propkey.h).
const PKEY_APP_USER_MODEL_ID: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

fn write_start_shortcut() -> Result<(), String> {
    use windows::{
        Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, StructuredStorage::PROPVARIANT},
        Win32::UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
        core::{HSTRING, Interface},
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let appdata = std::env::var_os("APPDATA").ok_or("no APPDATA")?;
    let path = shortcut_path(std::path::Path::new(&appdata));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // SAFETY: COM is initialised on this thread for the duration of the calls and released after.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe.as_os_str()))?;
            if let Some(dir) = exe.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            link.SetDescription(&HSTRING::from(DISPLAY_NAME))?;
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&PKEY_APP_USER_MODEL_ID, &PROPVARIANT::from(APP_USER_MODEL_ID))?;
            store.Commit()?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(path.as_os_str()), true)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result.map_err(|e| e.to_string())
    }
}

fn write_registration() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = crate::paths::cache_dir().ok_or("no cache dir")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let icon = dir.join("notification-icon.ico");
    if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
        std::fs::write(&icon, ICON).map_err(|e| e.to_string())?;
    }
    let key = registry_key();
    for (name, kind, data) in registry_values(&icon.to_string_lossy()) {
        let ok = std::process::Command::new("reg")
            .args(["add", &key, "/v", name, "/t", kind, "/d", &data, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?
            .success();
        if !ok {
            return Err(format!("reg add {key} /v {name} failed"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_register_a_named_app_id_under_the_user_classes() {
        assert_eq!(registry_key(), "HKCU\\Software\\Classes\\AppUserModelId\\RoxasYTB.DiscordPhoenix");
        let v = registry_values("C:\\cache\\notification-icon.ico");
        assert_eq!(v[0], ("DisplayName", "REG_EXPAND_SZ", "Discord Phoenix".to_owned()));
        assert_eq!(v[1], ("IconUri", "REG_EXPAND_SZ", "C:\\cache\\notification-icon.ico".to_owned()));
        assert_eq!(&ICON[..4], &[0, 0, 1, 0]);
    }

    #[test]
    fn start_shortcut_lives_in_the_user_start_menu() {
        let p = shortcut_path(std::path::Path::new(r"C:\Users\x\AppData\Roaming"));
        assert_eq!(p, std::path::Path::new(r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Discord Phoenix.lnk"));
        assert_eq!(PKEY_APP_USER_MODEL_ID.pid, 5);
    }
}
