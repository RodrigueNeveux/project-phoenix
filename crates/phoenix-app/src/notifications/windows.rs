// Windows shows a toast under the AppUserModelID it is sent with. Without one, notify-rust sends it
// as Windows PowerShell, so the notification center labels Phoenix's toasts "Windows PowerShell".
// An unpackaged app can name itself by registering its ID under
// HKCU\Software\Classes\AppUserModelId, which needs no Start menu shortcut.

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
    });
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
}
