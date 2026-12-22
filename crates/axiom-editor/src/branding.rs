//! The logo on the editor's windows, in the Dock and on its shortcuts. The
//! images are made from `Logo.png` at the repository root by `build.rs`,
//! which also puts the icon into the Windows executable.
use axiom_core::{Error, Result};
use std::path::{Path, PathBuf};
use winit::window::{Icon, WindowAttributes};

/// The name desktops match a window to its shortcut by (Wayland app id,
/// X11 class), and the shortcut's file name on Linux.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const APP_ID: &str = "axiom-editor";

#[cfg(target_os = "windows")]
pub const SHORTCUT_HINT: &str = "Ярлык с логотипом на рабочем столе и в меню «Пуск»";
#[cfg(target_os = "macos")]
pub const SHORTCUT_HINT: &str = "Приложение AXIOM с логотипом в ~/Applications (Launchpad)";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const SHORTCUT_HINT: &str = "AXIOM с логотипом в меню приложений";

macro_rules! image {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name))
    };
}

fn icon(rgba: &[u8], size: u32) -> Option<Icon> {
    Icon::from_rgba(rgba.to_vec(), size, size).ok()
}

/// Window attributes with the logo: title bar and taskbar on Windows, the
/// window icon on X11, and the shortcut's icon on Wayland (which gives
/// windows none of their own). macOS windows have no icon: see [`dock`].
pub(crate) fn window(attributes: WindowAttributes) -> WindowAttributes {
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::WindowAttributesExtWindows;
        attributes
            .with_window_icon(icon(image!("icon-32.rgba"), 32))
            .with_taskbar_icon(icon(image!("icon-256.rgba"), 256))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let attributes = attributes.with_window_icon(icon(image!("icon-128.rgba"), 128));
        #[cfg(not(target_os = "macos"))]
        let attributes = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attributes.with_name(APP_ID, APP_ID)
        };
        attributes
    }
}

/// The logo in the macOS Dock; other systems take it from the windows.
pub(crate) fn dock() {
    axiom_dock_icon::set(image!("icon-512.png"));
}

/// What a shortcut starts.
struct Target {
    executable: PathBuf,
    /// The editor finds `assets/` and `plugins/` in its working folder.
    folder: PathBuf,
}

impl Target {
    fn text(path: &Path) -> Result<&str> {
        path.to_str()
            .filter(|text| !text.chars().any(char::is_control))
            .ok_or_else(|| Error(format!("unsupported path {}", path.display())))
    }
}

/// Create (or update) the user's shortcut to this editor, started in the
/// current folder. Returns where it is.
pub fn create_shortcut() -> Result<Vec<String>> {
    let io = |error: std::io::Error| Error(error.to_string());
    let target = Target {
        executable: std::env::current_exe().map_err(io)?,
        folder: std::env::current_dir().map_err(io)?,
    };
    let created = platform::create(&target, &platform::places()?)?;
    Ok(created
        .iter()
        .map(|path| path.display().to_string())
        .collect())
}

#[cfg(not(target_os = "windows"))]
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let error = |error: std::io::Error| Error(format!("{}: {error}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(error)?;
    }
    std::fs::write(path, bytes).map_err(error)
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;

    /// An empty shortcut file, filled in by the script: `[MS-SHLLINK]`'s
    /// header alone (size, class id, no parts, a normal window).
    fn empty_link() -> Vec<u8> {
        let mut link = vec![0u8; 0x4c + 4];
        link[0] = 0x4c;
        link[4..20].copy_from_slice(&[
            0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
        ]);
        link[60] = 1;
        link
    }

    /// Opens a shortcut through the shell's Unicode interface
    /// (`WScript.Shell` fails on characters outside the system code page).
    /// Paths come through the environment, never as script text.
    pub const OPEN: &str = "$ErrorActionPreference = 'Stop'; \
        [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; \
        $folder = (New-Object -ComObject Shell.Application).NameSpace(\
            [string][IO.Path]::GetDirectoryName($env:AXIOM_LINK)); \
        $link = $folder.ParseName([IO.Path]::GetFileName($env:AXIOM_LINK)).GetLink; ";
    const FILL: &str = "$link.Path = $env:AXIOM_EXE; \
        $link.WorkingDirectory = $env:AXIOM_FOLDER; \
        $link.SetIconLocation($env:AXIOM_EXE, 0); \
        $link.Description = 'AXIOM Engine'; \
        $link.Save()";
    const FOLDERS: &str = "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; \
        [Environment]::GetFolderPath('Desktop'); [Environment]::GetFolderPath('Programs')";

    pub fn powershell(script: &str) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = std::process::Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW);
        command
    }

    fn run(mut command: std::process::Command) -> Result<String> {
        let output = command.output().map_err(|error| Error(error.to_string()))?;
        if !output.status.success() {
            return Err(Error(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The desktop and the Start menu, wherever the user has them.
    pub fn places() -> Result<Vec<PathBuf>> {
        let places: Vec<PathBuf> = run(powershell(FOLDERS))?
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        if places.is_empty() {
            return Err(Error("no desktop folder".into()));
        }
        Ok(places)
    }

    pub fn create(target: &Target, places: &[PathBuf]) -> Result<Vec<PathBuf>> {
        // PowerShell and Explorer do not take \\?\ paths.
        let plain = |path: &Path| -> Result<String> {
            let text = Target::text(path)?;
            Ok(text.strip_prefix(r"\\?\").unwrap_or(text).to_owned())
        };
        places
            .iter()
            .map(|place| {
                let link = place.join("AXIOM Engine.lnk");
                std::fs::write(&link, empty_link())
                    .map_err(|error| Error(format!("{}: {error}", link.display())))?;
                let mut command = powershell(&format!("{OPEN}{FILL}"));
                command
                    .env("AXIOM_LINK", plain(&link)?)
                    .env("AXIOM_EXE", plain(&target.executable)?)
                    .env("AXIOM_FOLDER", plain(&target.folder)?);
                run(command).inspect_err(|_| {
                    // Not an empty shortcut that starts nothing.
                    let _ = std::fs::remove_file(&link);
                })?;
                Ok(link)
            })
            .collect()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn places() -> Result<Vec<PathBuf>> {
        let home = std::env::var_os("HOME").ok_or_else(|| Error("no home folder".into()))?;
        Ok(vec![PathBuf::from(home).join("Applications")])
    }

    const PLIST: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>AXIOM Engine</string>
  <key>CFBundleIdentifier</key><string>io.github.icerain3.axiom.editor</string>
  <key>CFBundleExecutable</key><string>axiom-editor</string>
  <key>CFBundleIconFile</key><string>axiom</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>"#,
        env!("CARGO_PKG_VERSION"),
        r#"</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
    );

    /// A small bundle that starts the editor where it was built, so a new
    /// build does not need a new shortcut.
    pub fn create(target: &Target, places: &[PathBuf]) -> Result<Vec<PathBuf>> {
        use std::os::unix::fs::PermissionsExt;
        let quoted = |path: &Path| -> Result<String> {
            Ok(format!("'{}'", Target::text(path)?.replace('\'', r"'\''")))
        };
        let script = format!(
            "#!/bin/sh\ncd {} && exec {} \"$@\"\n",
            quoted(&target.folder)?,
            quoted(&target.executable)?
        );
        places
            .iter()
            .map(|place| {
                let bundle = place.join("AXIOM Engine.app");
                let contents = bundle.join("Contents");
                write(&contents.join("Info.plist"), PLIST.as_bytes())?;
                write(&contents.join("Resources/axiom.icns"), image!("icon.icns"))?;
                let launcher = contents.join("MacOS/axiom-editor");
                write(&launcher, script.as_bytes())?;
                std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))
                    .map_err(|error| Error(error.to_string()))?;
                Ok(bundle)
            })
            .collect()
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::*;

    /// The user's data folder (`$XDG_DATA_HOME`, `~/.local/share`).
    pub fn places() -> Result<Vec<PathBuf>> {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
            .map(|path| vec![path])
            .ok_or_else(|| Error("no home folder".into()))
    }

    /// A string value of a desktop file.
    fn value(text: &str) -> String {
        text.replace('\\', r"\\")
    }

    /// A quoted argument of `Exec`: its own escapes, then the value's.
    pub fn argument(text: &str) -> String {
        let mut quoted = String::from("\"");
        for c in text.chars() {
            match c {
                '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        value(&quoted)
    }

    pub fn create(target: &Target, places: &[PathBuf]) -> Result<Vec<PathBuf>> {
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=AXIOM Engine\n\
             Comment=Agent-native game engine\nExec={}\nPath={}\nIcon={APP_ID}\n\
             Terminal=false\nCategories=Development;Game;\nStartupWMClass={APP_ID}\n",
            argument(Target::text(&target.executable)?),
            value(Target::text(&target.folder)?),
        );
        let icons: [(u32, &[u8]); 7] = [
            (16, image!("icon-16.png")),
            (32, image!("icon-32.png")),
            (48, image!("icon-48.png")),
            (64, image!("icon-64.png")),
            (128, image!("icon-128.png")),
            (256, image!("icon-256.png")),
            (512, image!("icon-512.png")),
        ];
        places
            .iter()
            .map(|place| {
                for (size, png) in icons {
                    let folder = format!("icons/hicolor/{size}x{size}/apps/{APP_ID}.png");
                    write(&place.join(folder), png)?;
                }
                let file = place.join(format!("applications/{APP_ID}.desktop"));
                write(&file, entry.as_bytes())?;
                Ok(file)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_square_with_a_transparent_background() {
        for (rgba, size) in [
            (&image!("icon-32.rgba")[..], 32u32),
            (&image!("icon-128.rgba")[..], 128),
            (&image!("icon-256.rgba")[..], 256),
        ] {
            assert!(icon(rgba, size).is_some());
            assert_eq!(rgba[3], 0, "a transparent corner");
            let center = ((size / 2 * size + size / 2) * 4) as usize;
            assert_eq!(rgba[center + 3], 255, "a solid logo");
        }
        let decoded = image::load_from_memory(image!("icon-512.png")).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (512, 512));
        // Both containers state their own length and images.
        let ico = image!("icon.ico");
        assert_eq!(ico[..6], [0, 0, 1, 0, 6, 0]);
        let icns = image!("icon.icns");
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
    }

    /// Made for real on each system, in a folder with a difficult name.
    #[test]
    fn a_shortcut_starts_the_editor_in_its_folder() {
        let root =
            std::env::temp_dir().join(format!("axiom ярлык 100% $HOME 'q' {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let target = Target {
            executable: std::env::current_exe().unwrap(),
            folder: root.clone(),
        };
        let place = [root.join("place")];
        std::fs::create_dir_all(&place[0]).unwrap();
        // Twice: a new shortcut replaces the old one.
        platform::create(&target, &place).unwrap();
        let created = platform::create(&target, &place).unwrap();
        assert_eq!(created.len(), 1);
        #[cfg(target_os = "windows")]
        {
            let show = "$link.Path; $link.WorkingDirectory; \
                $icon = ''; [void]$link.GetIconLocation([ref]$icon); $icon";
            let output = platform::powershell(&format!("{}{show}", platform::OPEN))
                .env("AXIOM_LINK", &created[0])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            let name = |path: &str| Path::new(path).file_name().unwrap().to_owned();
            let executable = target.executable.to_str().unwrap();
            assert_eq!(name(lines[0]), name(executable), "{text}");
            assert_eq!(name(lines[1]), name(root.to_str().unwrap()), "{text}");
            assert_eq!(name(lines[2]), name(executable), "{text}");
        }
        #[cfg(target_os = "macos")]
        {
            let contents = created[0].join("Contents");
            let lint = std::process::Command::new("plutil")
                .arg("-lint")
                .arg(contents.join("Info.plist"))
                .status()
                .unwrap();
            assert!(lint.success());
            assert!(contents.join("Resources/axiom.icns").is_file());
            // The launcher starts this test program, which lists its tests.
            let output = std::process::Command::new(contents.join("MacOS/axiom-editor"))
                .arg("--list")
                .output()
                .unwrap();
            assert!(output.status.success());
            assert!(String::from_utf8_lossy(&output.stdout).contains("a_shortcut_starts"));
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let entry = std::fs::read_to_string(&created[0]).unwrap();
            let line = |key: &str| {
                entry
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .unwrap_or_else(|| panic!("{key} in {entry}"))
                    .to_owned()
            };
            assert_eq!(line("Path="), root.to_str().unwrap());
            assert_eq!(line("Icon="), APP_ID);
            assert_eq!(
                line("Exec="),
                format!("\"{}\"", target.executable.display())
            );
            let icon = place[0].join("icons/hicolor/256x256/apps/axiom-editor.png");
            assert_eq!(std::fs::read(icon).unwrap(), image!("icon-256.png"));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn exec_paths_are_escaped_twice() {
        assert_eq!(platform::argument("/opt/my app"), r#""/opt/my app""#);
        assert_eq!(
            platform::argument(r#"/a"b$c`d\e%f"#),
            r#""/a\\"b\\$c\\`d\\\\e%%f""#
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_path_that_would_add_lines_is_refused() {
        let target = Target {
            executable: PathBuf::from("/opt/a\nExec=evil"),
            folder: PathBuf::from("/opt"),
        };
        assert!(platform::create(&target, &[std::env::temp_dir()]).is_err());
    }
}
