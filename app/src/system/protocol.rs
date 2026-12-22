use heronite_data::DataPaths;

/// Registers `heronite://` for this executable (Windows; nothing elsewhere, nor for a copy of the data folder).
pub fn sync(data_paths: &DataPaths) {
    #[cfg(windows)]
    if data_paths.is_default() && heronite_platform::dirs::portable_root().is_none() {
        let exe = super::shortcuts::own_exe();
        let key = format!(r"Software\Classes\{}", fork_brand::SCHEME);
        if let Err(e) = windows::register(&key, &exe) {
            log::warn!("registering {}:// links: {e}", fork_brand::SCHEME);
        }
    }
    #[cfg(not(windows))]
    let _ = data_paths;
}

#[cfg(windows)]
mod windows {
    use std::path::Path;

    use heronite_platform::registry::{set_string, string, Hive};

    /// Writes the scheme under `key` (`HKEY_CURRENT_USER`), only what differs.
    pub(super) fn register(key: &str, exe: &Path) -> std::io::Result<()> {
        let exe = exe.display();
        let open = format!(r"{key}\shell\open\command");
        let url = format!("URL:{}", fork_brand::NAME);
        let values = [
            (key.to_string(), "", url),
            (key.to_string(), "URL Protocol", String::new()),
            (format!(r"{key}\DefaultIcon"), "", format!("\"{exe}\",0")),
            (open, "", format!("\"{exe}\" \"%1\"")),
        ];
        for (key, name, value) in values {
            if string(Hive::CurrentUser, &key, name).as_deref() != Some(value.as_str()) {
                set_string(Hive::CurrentUser, &key, name, &value)?;
            }
        }
        Ok(())
    }
}
