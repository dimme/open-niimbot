//! Puts the app in the applications menu, for the current user.
//!
//! On Linux that is a desktop entry and an icon in the places that all desktops
//! look in. On Windows it is a shortcut in the Start menu. On a Mac the app is
//! dragged to the Applications folder instead.

use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// The program that opens the app without a terminal.
pub const PROGRAM: &str = if cfg!(windows) { "open-niimbot-gui.exe" } else { "open-niimbot-gui" };

pub const SUPPORTED: bool = cfg!(any(target_os = "linux", windows));

/// Find the app, which comes in the same folder as the command.
pub fn program() -> Result<PathBuf> {
    let current = std::env::current_exe().and_then(std::fs::canonicalize);
    let current = current.map_err(|error| Error::other(error.to_string()))?;
    let mut path = current.with_file_name(PROGRAM);
    if cfg!(target_os = "macos") && !path.exists() {
        let inside = Path::new("OpenNiimbot.app/Contents/MacOS").join(PROGRAM);
        path = current.with_file_name(&inside);
        if !path.exists() {
            path = Path::new("/Applications").join(inside);
        }
    }
    // Windows writes full paths in a way that shortcuts do not understand.
    if let Some(short) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        && !short.starts_with("UNC")
    {
        path = PathBuf::from(short);
    }
    if !path.exists() {
        return Err(Error::other(format!(
            "Could not find {PROGRAM} next to {}. Keep both in one folder.",
            current.display()
        )));
    }
    Ok(path)
}

/// Add the menu entry, or bring an existing one up to date.
pub fn add(program: &Path) -> Result<PathBuf> {
    system::add(program)
}

/// Remove the menu entry. Returns false if there was none.
pub fn remove() -> Result<bool> {
    system::remove()
}

fn delete(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::file(path, error)),
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::delete;
    use crate::store::{env_dir, home_dir};
    use crate::{Error, Result};

    const ICON: &str = include_str!("../assets/icon.svg");

    fn data_dir() -> PathBuf {
        env_dir("XDG_DATA_HOME").unwrap_or_else(|| home_dir().join(".local/share"))
    }

    fn entry_path() -> PathBuf {
        data_dir().join("applications/open-niimbot.desktop")
    }

    fn icon_path() -> PathBuf {
        data_dir().join("icons/hicolor/scalable/apps/open-niimbot.svg")
    }

    pub fn add(program: &Path) -> Result<PathBuf> {
        let entry = entry_path();
        for (path, text) in [(icon_path(), ICON.into()), (entry.clone(), desktop_entry(program))] {
            let folder = path.parent().unwrap_or(&path);
            std::fs::create_dir_all(folder)
                .and_then(|()| std::fs::write(&path, text))
                .map_err(|error| Error::file(&path, error))?;
        }
        refresh();
        show_icon(program, true);
        Ok(entry)
    }

    pub fn remove() -> Result<bool> {
        let found = delete(&entry_path())?;
        delete(&icon_path())?;
        refresh();
        if let Ok(program) = super::program() {
            show_icon(&program, false);
        }
        Ok(found)
    }

    pub fn desktop_entry(program: &Path) -> String {
        // Quoted as the desktop entry specification asks for.
        let mut command = program.display().to_string();
        for character in ['\\', '"', '`', '$'] {
            command = command.replace(character, &format!("\\{character}"));
        }
        let command = command.replace('\\', "\\\\").replace('%', "%%");
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=OpenNiimbot\n\
             GenericName=Label designer\n\
             Comment=Design and print labels\n\
             Exec=\"{command}\"\n\
             Icon=open-niimbot\n\
             Terminal=false\n\
             Categories=Office;\n\
             Keywords=label;niimbot;barcode;qr;printer;\n\
             StartupWMClass=open-niimbot\n"
        )
    }

    /// Show the icon on the programs themselves in the file manager.
    ///
    /// Programs cannot hold an icon on Linux, but GNOME and some others remember one.
    fn show_icon(program: &Path, show: bool) {
        const NAME: &str = "metadata::custom-icon-name";
        for file in [program.to_owned(), program.with_file_name("open-niimbot")] {
            let mut command = Command::new("gio");
            command.arg("set").stdout(Stdio::null()).stderr(Stdio::null());
            if show {
                command.arg(file).args([NAME, "open-niimbot"]);
            } else {
                command.args(["-t", "unset"]).arg(file).arg(NAME);
            }
            // It is fine if the desktop has nothing like this.
            let _ = command.status();
        }
    }

    /// Tell desktops that keep an index. Most notice changes by themselves.
    fn refresh() {
        let run = |program: &str, options: &[&str], folder: PathBuf| {
            let mut command = Command::new(program);
            command.args(options).arg(folder).stdout(Stdio::null()).stderr(Stdio::null());
            // It is fine if the desktop has no such program.
            let _ = command.status();
        };
        run("update-desktop-database", &["-q"], data_dir().join("applications"));
        let icons = data_dir().join("icons/hicolor");
        // Only if there is one: a new index would hide icons that are added without it.
        if icons.join("icon-theme.cache").exists() {
            run("gtk-update-icon-cache", &["-q", "-t", "-f"], icons);
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn paths_in_a_desktop_entry_are_quoted() {
            let text = super::desktop_entry(r#"/a b/100%/$x"/open-niimbot-gui"#.as_ref());
            let expected = r#"Exec="/a b/100%%/\\$x\\"/open-niimbot-gui""#;
            assert!(text.contains(&format!("{expected}\n")), "{text}");
        }
    }
}

#[cfg(windows)]
mod system {
    use std::path::{Path, PathBuf};

    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface, w};

    use super::delete;
    use crate::store::{env_dir, home_dir};
    use crate::{Error, Result};

    fn entry_path() -> PathBuf {
        env_dir("APPDATA")
            .unwrap_or_else(|| home_dir().join("AppData/Roaming"))
            .join(r"Microsoft\Windows\Start Menu\Programs\OpenNiimbot.lnk")
    }

    pub fn add(program: &Path) -> Result<PathBuf> {
        let entry = entry_path();
        std::fs::create_dir_all(entry.parent().unwrap_or(&entry))
            .map_err(|error| Error::file(&entry, error))?;
        create_shortcut(&entry, program)
            .map_err(|error| Error::other(format!("{}: {error}", entry.display())))?;
        Ok(entry)
    }

    pub fn remove() -> Result<bool> {
        delete(&entry_path())
    }

    /// Write a .lnk file with the Windows shell. The icon is inside the program.
    fn create_shortcut(entry: &Path, program: &Path) -> windows::core::Result<()> {
        let text = |path: &Path| HSTRING::from(path.as_os_str());
        // SAFETY: plain calls of a system interface with arguments that outlive them.
        // The result of the first is ignored: it fails if the thread is set up already.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&text(program))?;
            link.SetWorkingDirectory(&text(&home_dir()))?;
            link.SetDescription(w!("Design and print labels"))?;
            link.SetIconLocation(&text(program), 0)?;
            link.cast::<IPersistFile>()?.Save(&text(entry), true)
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use std::path::{Path, PathBuf};

    use crate::{Error, Result};

    fn unsupported() -> Error {
        Error::other("Drag OpenNiimbot to the Applications folder instead.")
    }

    pub fn add(_program: &Path) -> Result<PathBuf> {
        Err(unsupported())
    }

    pub fn remove() -> Result<bool> {
        let _ = super::delete;
        Err(unsupported())
    }
}
