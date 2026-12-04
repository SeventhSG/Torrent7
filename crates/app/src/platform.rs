//! The few things that differ between systems: file associations, notifications, free
//! space, the motion preference and putting the computer to sleep.

use std::path::{Path, PathBuf};

use t7_core::log;

/// The folder itself, or the closest parent that exists, so a folder not made yet still
/// reports its drive.
fn existing(dir: &Path) -> Option<&Path> {
    dir.ancestors().find(|p| p.is_dir())
}

#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = existing(dir)?.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` ends in a nul and outlives the call; the two unused outputs may be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
pub fn free_space(dir: &Path) -> Option<u64> {
    // POSIX output: one header line, then 1024 byte blocks in the fourth column.
    let out = std::process::Command::new("df").arg("-Pk").arg("--").arg(existing(dir)?).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let blocks: u64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
    Some(blocks * 1024)
}

/// False when the system asks for no animation.
#[cfg(windows)]
pub fn motion_allowed() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL into `on`.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0)
    };
    ok == 0 || on != 0
}

#[cfg(not(windows))]
pub fn motion_allowed() -> bool {
    true
}

#[cfg(windows)]
pub fn notify(title: &str, text: &str) {
    use tauri_winrt_notification::{Sound, Toast};
    // Shown under PowerShell's identity until the installer registers an AppUserModelID.
    let id = if registered_app_id() { "SeventhSG.Torrent7" } else { Toast::POWERSHELL_APP_ID };
    if let Err(e) = Toast::new(id).title(title).text1(text).sound(None::<Sound>).show() {
        log::warn(&format!("notification: {e}"));
    }
}

#[cfg(windows)]
fn registered_app_id() -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Classes\AppUserModelId\SeventhSG.Torrent7")
        .is_ok()
}

#[cfg(not(windows))]
pub fn notify(title: &str, text: &str) {
    if let Err(e) = notify_rust::Notification::new().appname("Torrent7").summary(title).body(text).show() {
        log::warn(&format!("notification: {e}"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Sleep,
    ShutDown,
}

/// Fixed programs with fixed arguments; nothing from a torrent reaches them.
pub fn power(action: Power) {
    let (program, args): (PathBuf, &[&str]) = if cfg!(windows) {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join("System32");
        match action {
            Power::Sleep => (system.join("rundll32.exe"), &["powrprof.dll,SetSuspendState", "0,1,0"]),
            Power::ShutDown => (system.join("shutdown.exe"), &["/s", "/t", "0"]),
        }
    } else {
        match action {
            Power::Sleep => ("systemctl".into(), &["suspend"]),
            Power::ShutDown => ("systemctl".into(), &["poweroff"]),
        }
    };
    if let Err(e) = std::process::Command::new(program).args(args).spawn() {
        log::error(&format!("power: {e}"));
    }
}

// ---------------------------------------------------------------- file associations
// The same keys and files 0.2.0 wrote, so registering and undoing stay compatible.

#[cfg(windows)]
mod associations {
    use std::{io, path::Path};

    use winreg::{
        RegKey, RegValue,
        enums::{HKEY_CURRENT_USER, REG_NONE},
    };

    fn command_of(classes: &RegKey, key: &str) -> Option<String> {
        classes.open_subkey(format!(r"{key}\shell\open\command")).ok()?.get_value("").ok()
    }

    fn ours(command: &str) -> bool {
        command.to_ascii_lowercase().contains("torrent7")
    }

    pub fn registered() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Classes")
            .ok()
            .and_then(|c| command_of(&c, "Torrent7.magnet"))
            .is_some()
    }

    pub fn register(exe: &Path) -> io::Result<()> {
        let exe = exe.to_string_lossy();
        let command = format!("\"{exe}\" \"%1\"");
        let icon = format!("\"{exe}\",0");
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (classes, _) = user.create_subkey(r"Software\Classes")?;

        let handler = |name: &str, title: &str, protocol: bool| -> io::Result<()> {
            let (key, _) = classes.create_subkey(name)?;
            key.set_value("", &title)?;
            if protocol {
                key.set_value("URL Protocol", &"")?;
            }
            key.create_subkey("DefaultIcon")?.0.set_value("", &icon)?;
            key.create_subkey(r"shell\open\command")?.0.set_value("", &command)
        };
        handler("Torrent7.magnet", "Magnet link", true)?;
        handler("Torrent7.torrent", "Torrent file", false)?;
        // The plain magnet: key is what browsers look up. Only claim it when nothing else has.
        if command_of(&classes, "magnet").is_none_or(|c| c.is_empty() || ours(&c)) {
            handler("magnet", "URL:Magnet link", true)?;
        }
        let (extension, _) = classes.create_subkey(".torrent")?;
        let (open_with, _) = extension.create_subkey("OpenWithProgids")?;
        open_with.set_raw_value(
            "Torrent7.torrent",
            &RegValue { bytes: Vec::new().into(), vtype: REG_NONE },
        )?;
        if extension.get_value::<String, _>("").map_or(true, |v| v.is_empty()) {
            extension.set_value("", &"Torrent7.torrent")?;
        }

        let (caps, _) = user.create_subkey(r"Software\Torrent7\Capabilities")?;
        caps.set_value("ApplicationName", &"Torrent7")?;
        caps.set_value("ApplicationDescription", &"A lightweight, fast torrent client.")?;
        caps.create_subkey("URLAssociations")?.0.set_value("magnet", &"Torrent7.magnet")?;
        caps.create_subkey("FileAssociations")?.0.set_value(".torrent", &"Torrent7.torrent")?;
        user.create_subkey(r"Software\RegisteredApplications")?
            .0
            .set_value("Torrent7", &r"Software\Torrent7\Capabilities")
    }

    /// Takes back everything `register` wrote, and nothing it did not.
    pub fn unregister() -> io::Result<()> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (classes, _) = user.create_subkey(r"Software\Classes")?;
        let _ = classes.delete_subkey_all("Torrent7.magnet");
        let _ = classes.delete_subkey_all("Torrent7.torrent");
        if command_of(&classes, "magnet").is_some_and(|c| ours(&c)) {
            let _ = classes.delete_subkey_all("magnet");
        }
        if let Ok((extension, _)) = classes.create_subkey(".torrent") {
            let mut leftovers = 0;
            if let Ok((open_with, _)) = extension.create_subkey("OpenWithProgids") {
                let _ = open_with.delete_value("Torrent7.torrent");
                leftovers += open_with.enum_values().count();
            }
            if extension.get_value::<String, _>("").is_ok_and(|v| v == "Torrent7.torrent") {
                let _ = extension.delete_value("");
            }
            leftovers += extension.enum_values().count();
            leftovers += extension.enum_keys().flatten().filter(|k| k != "OpenWithProgids").count();
            // Drop the key only when nothing but our own entries was ever in it.
            if leftovers == 0 {
                let _ = classes.delete_subkey_all(".torrent");
            }
        }
        let _ = user.delete_subkey_all(r"Software\Torrent7");
        if let Ok((apps, _)) = user.create_subkey(r"Software\RegisteredApplications") {
            let _ = apps.delete_value("Torrent7");
        }
        Ok(())
    }

    pub fn changed() {
        use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
        // SAFETY: the notification takes no items.
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null())
        };
    }
}

#[cfg(not(windows))]
mod associations {
    use std::{env, fs, io, path::Path, path::PathBuf, process::Command};

    const ICON: &[u8] = include_bytes!("../assets/Torrent7-256.png");

    fn data_home() -> PathBuf {
        env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share"))
    }

    fn desktop_file() -> PathBuf {
        data_home().join("applications/torrent7.desktop")
    }

    pub fn registered() -> bool {
        desktop_file().is_file()
    }

    pub fn register(exe: &Path) -> io::Result<()> {
        let apps = data_home().join("applications");
        let icons = data_home().join("icons/hicolor/256x256/apps");
        fs::create_dir_all(&apps)?;
        fs::create_dir_all(&icons)?;
        fs::write(icons.join("torrent7.png"), ICON)?;
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Torrent7\nComment=A lightweight, fast torrent client\n\
             Exec=\"{}\" %u\nIcon=torrent7\nTerminal=false\nCategories=Network;FileTransfer;P2P;\n\
             MimeType=application/x-bittorrent;x-scheme-handler/magnet;\nStartupWMClass=Torrent7\n",
            exe.display()
        );
        fs::write(desktop_file(), entry)?;
        let _ = Command::new("xdg-mime")
            .args(["default", "torrent7.desktop", "x-scheme-handler/magnet", "application/x-bittorrent"])
            .status();
        let _ = Command::new("update-desktop-database").arg(apps).status();
        Ok(())
    }

    pub fn unregister() -> io::Result<()> {
        let _ = fs::remove_file(desktop_file());
        let _ = fs::remove_file(data_home().join("icons/hicolor/256x256/apps/torrent7.png"));
        let _ = Command::new("update-desktop-database").arg(data_home().join("applications")).status();
        Ok(())
    }

    pub fn changed() {}
}

pub fn registered() -> bool {
    associations::registered()
}

/// Registers or removes the handlers and says what happened, in words for the user.
pub fn set_registered(on: bool) -> Result<&'static str, String> {
    let result = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        associations::register(&exe)
    } else {
        associations::unregister()
    };
    result.map_err(|e| e.to_string())?;
    associations::changed();
    log::info(if on { "registered magnet and .torrent handlers" } else { "removed handlers" });
    Ok(if on {
        "Done. If another app still opens them, choose Torrent7 in your system's default apps."
    } else {
        "Removed. Magnet links and .torrent files no longer open Torrent7."
    })
}
