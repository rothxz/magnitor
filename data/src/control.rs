//! What Magnitor Remote may do to this Mac once Settings › iPhone › Allow Control is on
//! (share.rs's `/v1/controls`, `/v1/volume`, `/v1/mute`, `/v1/open`, `/v1/display-off` and
//! `/v1/lock`): set the sound's volume or mute it, open an app, turn the display off, and lock
//! the screen.
//!
//! The volume is AppleScript's (`osascript`'s Standard Additions, which ask no permission). An
//! app is opened only when it is one `apps` lists, the `.app` bundles directly in the
//! Applications folders, so the phone can't have any other path opened (`open` would run a
//! `.command` file). The display sleeps by `pmset`; the screen locks by `SACLockScreenImmediate`,
//! private to macOS's `login.framework`, looked up when asked, so a macOS without it only says so.
use std::path::{Path, PathBuf};

/// The sound's output volume (0 to 100) and whether it is muted, or `None` when the output
/// has no volume of its own (an HDMI display sets its own).
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Volume {
    pub level: u8,
    pub muted: bool,
}

/// An app the phone can open: its name as Finder shows it without `.app`, and its bundle's path.
#[derive(Debug, PartialEq, Clone)]
pub struct App {
    pub name: String,
    pub path: String,
}

/// `get volume settings` as AppleScript prints it:
/// `output volume:40, input volume:75, alert volume:100, output muted:false`, where an output
/// with no volume says `missing value`.
pub fn parse_volume(text: &str) -> Option<Volume> {
    let field = |name: &str| {
        text.split(',').filter_map(|p| p.split_once(':')).find(|(k, _)| k.trim() == name).map(|(_, v)| v.trim())
    };
    let level = field("output volume")?.parse::<f64>().ok()?;
    let muted = field("output muted") == Some("true");
    Some(Volume { level: level.clamp(0.0, 100.0).round() as u8, muted })
}

/// The `.app` bundles directly in each of `roots`, by name; a name found twice is the first
/// root's (`/Applications` before the system's own).
pub fn apps_in(roots: &[PathBuf]) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".app")) else { continue };
            if name.starts_with('.') || !path.is_dir() || apps.iter().any(|a| a.name.eq_ignore_ascii_case(name)) {
                continue;
            }
            apps.push(App { name: name.to_owned(), path: path.to_string_lossy().into_owned() });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// The Applications folders, the person's own last.
#[cfg(not(target_os = "linux"))]
fn roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> =
        ["/Applications", "/Applications/Utilities", "/System/Applications", "/System/Applications/Utilities"].iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join("Applications"));
    }
    roots
}

#[cfg(not(target_os = "linux"))]
pub fn apps() -> Vec<App> {
    apps_in(&roots())
}

/// The apps a Linux desktop's launcher shows: each `.desktop` entry in the XDG data folders'
/// `applications`, the person's own first, as the launcher picks one id found twice.
#[cfg(target_os = "linux")]
pub fn apps() -> Vec<App> {
    desktop_apps_in(&linux::application_dirs())
}

/// The `.desktop` entries directly in each of `roots` that a launcher lists (an application,
/// neither hidden nor `NoDisplay`), by their `Name`; an entry's file name found twice is the
/// first root's, and so is a name.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn desktop_apps_in(roots: &[PathBuf]) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Some(id) = path.file_name().and_then(|n| n.to_str()).filter(|n| n.ends_with(".desktop")).map(str::to_owned) else { continue };
            if ids.contains(&id) {
                continue;
            }
            ids.push(id);
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Some(entry) = DesktopEntry::parse(&text) else { continue };
            if !entry.listed() || apps.iter().any(|a| a.name.eq_ignore_ascii_case(&entry.name)) {
                continue;
            }
            apps.push(App { name: entry.name, path: path.to_string_lossy().into_owned() });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// A `.desktop` file's `[Desktop Entry]` group, as much of it as the phone needs.
#[derive(Debug, Default, PartialEq)]
pub struct DesktopEntry {
    pub name: String,
    pub icon: String,
    kind: String,
    hidden: bool,
    no_display: bool,
    exec: bool,
}

impl DesktopEntry {
    /// The main group's keys; `None` when it has no `Name`. Localized keys (`Name[fr]`) and
    /// the other groups (an entry's actions) are passed over.
    pub fn parse(text: &str) -> Option<DesktopEntry> {
        let mut entry = DesktopEntry::default();
        let mut main = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                main = line == "[Desktop Entry]";
                continue;
            }
            let Some((key, value)) = line.split_once('=').filter(|_| main) else { continue };
            let value = value.trim();
            match key.trim() {
                "Name" => entry.name = value.to_owned(),
                "Icon" => entry.icon = value.to_owned(),
                "Type" => entry.kind = value.to_owned(),
                "Hidden" => entry.hidden = value == "true",
                "NoDisplay" => entry.no_display = value == "true",
                "Exec" => entry.exec = !value.is_empty(),
                _ => {}
            }
        }
        (!entry.name.is_empty()).then_some(entry)
    }

    /// An application the launcher shows.
    pub fn listed(&self) -> bool {
        self.kind == "Application" && self.exec && !self.hidden && !self.no_display
    }
}

/// `wpctl get-volume`'s line, `Volume: 0.40` or `Volume: 0.40 [MUTED]` (1.00 is 100%, and a
/// boosted output can read past it).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_wpctl(text: &str) -> Option<Volume> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let level = rest.split_whitespace().next()?.parse::<f64>().ok()?;
    Some(Volume { level: (level * 100.0).clamp(0.0, 100.0).round() as u8, muted: rest.contains("[MUTED]") })
}

/// `pactl get-sink-volume`'s first channel's percentage
/// (`Volume: front-left: 26214 /  40% / -23.88 dB, …`) and `pactl get-sink-mute`'s `Mute: yes`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_pactl(volume: &str, mute: &str) -> Option<Volume> {
    let percent = volume.split('/').find_map(|p| p.trim().strip_suffix('%'))?.trim().parse::<f64>().ok()?;
    Some(Volume { level: percent.clamp(0.0, 100.0).round() as u8, muted: mute.trim() == "Mute: yes" })
}

/// When an app's bundle last changed (its `Info.plist`, else the bundle), in seconds since 1970,
/// or 0 when unknown: the phone keeps an app's icon until this changes.
pub fn stamp(path: &str) -> u64 {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let bundle = Path::new(path);
    modified(&bundle.join("Contents/Info.plist"))
        .or_else(|| modified(bundle))
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// The side, in pixels, of the icons `icons` draws: sharp at the phone's 60-point tile on a 2×
/// screen, and small enough to send a dozen at once.
pub const ICON_SIZE: u32 = 144;

/// What a control did: whether it worked, and what to tell the phone when it didn't.
pub type Done = Result<String, String>;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::process::Command;

    fn osascript(script: &str) -> Result<String, String> {
        let out = Command::new("/usr/bin/osascript").args(["-e", script]).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    pub fn volume() -> Option<Volume> {
        osascript("get volume settings").ok().as_deref().and_then(parse_volume)
    }

    pub fn set_volume(level: u8) -> Done {
        if volume().is_none() {
            return Err("This Mac’s sound output sets its own volume.".into());
        }
        osascript(&format!("set volume output volume {}", level.min(100)))
            .map(|_| format!("Volume {level}%."))
            .map_err(|_| "Couldn’t change the volume.".into())
    }

    pub fn set_muted(on: bool) -> Done {
        osascript(&format!("set volume output muted {on}"))
            .map(|_| (if on { "Muted." } else { "Unmuted." }).into())
            .map_err(|_| "Couldn’t change the sound.".into())
    }

    /// Opens `path` when it is one of `apps`, or brings it to the front when it is running.
    pub fn open(path: &str, apps: &[App]) -> Done {
        let Some(app) = apps.iter().find(|a| a.path == path) else {
            return Err("Only apps in the Applications folders open from your iPhone.".into());
        };
        match Command::new("/usr/bin/open").args(["-a", &app.path]).status() {
            Ok(s) if s.success() => Ok(format!("Opened {}.", app.name)),
            _ => Err(format!("{} didn’t open.", app.name)),
        }
    }

    /// Draws each bundle's icon as Finder does (`NSWorkspace`'s `iconForFile:`, by JavaScript for
    /// Automation, so no AppKit is linked here) into an `ICON_SIZE` square PNG: one base64 line
    /// per path, in order, "" for one it couldn't draw.
    const ICON_SCRIPT: &str = r#"ObjC.import('AppKit');
function run(argv) {
  const size = Number(argv[0]);
  return argv.slice(1).map((p) => {
    try {
      const img = $.NSWorkspace.sharedWorkspace.iconForFile(p);
      const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(null, size, size, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0);
      $.NSGraphicsContext.saveGraphicsState;
      $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep));
      img.drawInRectFromRectOperationFraction($.NSMakeRect(0, 0, size, size), $.NSZeroRect, $.NSCompositingOperationSourceOver, 1);
      $.NSGraphicsContext.restoreGraphicsState;
      return rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $()).base64EncodedStringWithOptions(0).js;
    } catch (e) {
      return '';
    }
  }).join('\n');
}"#;

    pub fn icons(paths: &[&str]) -> Vec<String> {
        let mut drawn = vec![String::new(); paths.len()];
        if paths.is_empty() {
            return drawn;
        }
        let size = ICON_SIZE.to_string();
        // A bundle that is a link (Safari's, into the system's cryptex) is drawn as its target,
        // without Finder's alias arrow, as Launchpad draws it.
        let targets: Vec<String> = paths
            .iter()
            .map(|p| std::fs::canonicalize(p).map_or_else(|_| (*p).to_owned(), |t| t.to_string_lossy().into_owned()))
            .collect();
        let out = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", ICON_SCRIPT, &size]).args(&targets).output();
        if let Some(out) = out.ok().filter(|o| o.status.success()) {
            for (slot, line) in drawn.iter_mut().zip(String::from_utf8_lossy(&out.stdout).split('\n')) {
                *slot = line.trim().to_owned();
            }
        }
        drawn
    }

    pub fn display_off() -> Done {
        match Command::new("/usr/bin/pmset").arg("displaysleepnow").status() {
            Ok(s) if s.success() => Ok("The display is off.".into()),
            _ => Err("Couldn’t turn the display off.".into()),
        }
    }

    extern "C" {
        // <dlfcn.h>, in libSystem.
        fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut std::ffi::c_void;
        fn dlsym(handle: *mut std::ffi::c_void, symbol: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    }
    const RTLD_LAZY: i32 = 1;

    /// The screen locked as the Apple menu's Lock Screen does.
    pub fn lock() -> Done {
        let failed = || Err("This version of macOS can’t be locked from your iPhone.".into());
        // SAFETY: both strings are NUL-terminated; the framework stays loaded (never `dlclose`d),
        // and the symbol, when found, is `int SACLockScreenImmediate(void)`.
        unsafe {
            let handle = dlopen(c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login".as_ptr(), RTLD_LAZY);
            if handle.is_null() {
                return failed();
            }
            let symbol = dlsym(handle, c"SACLockScreenImmediate".as_ptr());
            if symbol.is_null() {
                return failed();
            }
            let lock: extern "C" fn() -> i32 = std::mem::transmute(symbol);
            lock();
        }
        Ok("Locked.".into())
    }
}

#[cfg(target_os = "macos")]
pub use mac::{display_off, icons, lock, open, set_muted, set_volume, volume};

/// Linux: the sound through PipeWire's `wpctl` (else PulseAudio's `pactl`), an app by GIO's
/// launcher (`gio launch`, which runs the entry as the desktop's launcher does), the display
/// off by Mutter's power saving (GNOME), KDE's `kscreen-doctor` or X11's DPMS, and the
/// session locked by logind, which the desktop's lock screen answers.
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::process::{Command, Stdio};

    /// The XDG data folders' `applications`, the person's own first.
    pub fn application_dirs() -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(d) => dirs.push(PathBuf::from(d)),
            None => dirs.extend(home.iter().map(|h| h.join(".local/share"))),
        }
        let shared = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(shared.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
        for extra in ["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"] {
            dirs.push(PathBuf::from(extra));
        }
        if let Some(h) = &home {
            dirs.push(h.join(".local/share/flatpak/exports/share"));
        }
        let mut seen: Vec<PathBuf> = Vec::new();
        for d in dirs.into_iter().map(|d| d.join("applications")) {
            if !seen.contains(&d) {
                seen.push(d);
            }
        }
        seen
    }

    /// A command's standard output when it ran and succeeded.
    fn run(program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn ran(program: &str, args: &[&str]) -> bool {
        run(program, args).is_some()
    }

    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    const PULSE_SINK: &str = "@DEFAULT_SINK@";

    pub fn volume() -> Option<Volume> {
        run("wpctl", &["get-volume", SINK]).as_deref().and_then(parse_wpctl).or_else(|| {
            let level = run("pactl", &["get-sink-volume", PULSE_SINK])?;
            let mute = run("pactl", &["get-sink-mute", PULSE_SINK]).unwrap_or_default();
            parse_pactl(&level, &mute)
        })
    }

    pub fn set_volume(level: u8) -> Done {
        let level = level.min(100);
        let percent = format!("{level}%");
        if ran("wpctl", &["set-volume", SINK, &percent]) || ran("pactl", &["set-sink-volume", PULSE_SINK, &percent]) {
            Ok(format!("Volume {level}%."))
        } else {
            Err("Couldn’t change the volume.".into())
        }
    }

    pub fn set_muted(on: bool) -> Done {
        let flag = if on { "1" } else { "0" };
        if ran("wpctl", &["set-mute", SINK, flag]) || ran("pactl", &["set-sink-mute", PULSE_SINK, flag]) {
            Ok((if on { "Muted." } else { "Unmuted." }).into())
        } else {
            Err("Couldn’t change the sound.".into())
        }
    }

    /// Opens `path` when it is one of `apps`: the desktop's own launcher entries, so the phone
    /// can't have any other file run.
    pub fn open(path: &str, apps: &[App]) -> Done {
        let Some(app) = apps.iter().find(|a| a.path == path) else {
            return Err("Only the apps your launcher lists open from your iPhone.".into());
        };
        let started = Command::new("gio").args(["launch", &app.path]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        match started {
            // `gio launch` returns once the app is started; reaped on a thread of its own.
            Ok(mut child) => {
                let _ = std::thread::Builder::new().name("magnitor-launch".into()).spawn(move || child.wait());
                Ok(format!("Opened {}.", app.name))
            }
            Err(_) => Err(format!("{} didn’t open.", app.name)),
        }
    }

    /// The icon an entry names: a file it names outright, else the theme's (hicolor's) PNG
    /// nearest 128 pixels, else `/usr/share/pixmaps`'; `None` for an SVG alone, which the phone
    /// can't draw.
    pub fn icon_file(entry: &str) -> Option<PathBuf> {
        let parsed = DesktopEntry::parse(&std::fs::read_to_string(entry).ok()?)?;
        let icon = parsed.icon;
        if icon.is_empty() {
            return None;
        }
        let named = Path::new(&icon);
        if named.is_absolute() {
            return (named.extension().is_some_and(|e| e == "png") && named.is_file()).then(|| named.to_path_buf());
        }
        let mut bases: Vec<PathBuf> = application_dirs().iter().filter_map(|d| d.parent().map(|p| p.join("icons/hicolor"))).collect();
        bases.dedup();
        for size in ["128x128", "256x256", "96x96", "64x64", "512x512", "48x48"] {
            for base in &bases {
                let file = base.join(size).join("apps").join(format!("{icon}.png"));
                if file.is_file() {
                    return Some(file);
                }
            }
        }
        let pixmap = PathBuf::from("/usr/share/pixmaps").join(format!("{icon}.png"));
        pixmap.is_file().then_some(pixmap)
    }

    /// Each entry's icon file as base64, "" for one with no PNG.
    pub fn icons(paths: &[&str]) -> Vec<String> {
        paths
            .iter()
            .map(|p| icon_file(p).and_then(|f| std::fs::read(f).ok()).filter(|b| b.len() <= 512 * 1024).map(|b| base64(&b)).unwrap_or_default())
            .collect()
    }

    pub fn display_off() -> Done {
        let mutter = ran(
            "busctl",
            &["--user", "set-property", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "PowerSaveMode", "i", "1"],
        );
        if mutter || ran("kscreen-doctor", &["--dpms", "off"]) || ran("xset", &["dpms", "force", "off"]) {
            Ok("The display is off.".into())
        } else {
            Err("Couldn’t turn the display off.".into())
        }
    }

    pub fn lock() -> Done {
        let gnome = || ran("busctl", &["--user", "call", "org.gnome.ScreenSaver", "/org/gnome/ScreenSaver", "org.gnome.ScreenSaver", "Lock"]);
        if ran("loginctl", &["lock-session"]) || gnome() || ran("xdg-screensaver", &["lock"]) {
            Ok("Locked.".into())
        } else {
            Err("Couldn’t lock the screen.".into())
        }
    }
}

/// Standard base64 with padding, as the phone decodes an icon.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
pub use linux::{display_off, icons, lock, open, set_muted, set_volume, volume};

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod other {
    use super::*;
    const ONLY: &str = "Only a Mac can be controlled from your iPhone.";
    pub fn icons(paths: &[&str]) -> Vec<String> {
        vec![String::new(); paths.len()]
    }
    pub fn volume() -> Option<Volume> {
        None
    }
    pub fn set_volume(_: u8) -> Done {
        Err(ONLY.into())
    }
    pub fn set_muted(_: bool) -> Done {
        Err(ONLY.into())
    }
    pub fn open(_: &str, _: &[App]) -> Done {
        Err(ONLY.into())
    }
    pub fn display_off() -> Done {
        Err(ONLY.into())
    }
    pub fn lock() -> Done {
        Err(ONLY.into())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use other::{display_off, icons, lock, open, set_muted, set_volume, volume};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_applescripts_volume() {
        assert_eq!(parse_volume("output volume:40, input volume:75, alert volume:100, output muted:false"), Some(Volume { level: 40, muted: false }));
        assert_eq!(parse_volume("output volume:6, input volume:missing value, alert volume:100, output muted:true"), Some(Volume { level: 6, muted: true }));
        assert_eq!(parse_volume("output volume:missing value, input volume:75, alert volume:100, output muted:missing value"), None);
        assert_eq!(parse_volume(""), None);
    }

    #[test]
    fn lists_the_app_bundles_in_each_folder_once() {
        let base = std::env::temp_dir().join(format!("magnitor-apps-{}", std::process::id()));
        let (first, second) = (base.join("Applications"), base.join("System"));
        for dir in [first.join("Zed.app"), first.join("notes.app"), first.join("Folder"), second.join("Notes.app"), second.join("Calculator.app")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(first.join("Fake.app"), "a file, not a bundle").unwrap();
        let apps = apps_in(&[first.clone(), second.clone(), base.join("missing")]);
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Calculator", "notes", "Zed"]);
        assert_eq!(apps[1].path, first.join("notes.app").to_string_lossy());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn reads_wpctl_and_pactl_volumes() {
        assert_eq!(parse_wpctl("Volume: 0.40\n"), Some(Volume { level: 40, muted: false }));
        assert_eq!(parse_wpctl("Volume: 0.07 [MUTED]"), Some(Volume { level: 7, muted: true }));
        assert_eq!(parse_wpctl("Volume: 1.50"), Some(Volume { level: 100, muted: false }));
        assert_eq!(parse_wpctl("Error"), None);
        let level = "Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 26214 /  40% / -23.88 dB\n        balance 0.00";
        assert_eq!(parse_pactl(level, "Mute: yes\n"), Some(Volume { level: 40, muted: true }));
        assert_eq!(parse_pactl(level, "Mute: no"), Some(Volume { level: 40, muted: false }));
        assert_eq!(parse_pactl("", "Mute: no"), None);
    }

    #[test]
    fn lists_the_launchers_desktop_entries_once() {
        let base = std::env::temp_dir().join(format!("magnitor-desktop-{}", std::process::id()));
        let (own, shared) = (base.join("own"), base.join("shared"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let entry = |name: &str, extra: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nName[fr]=Autre\nExec=run\nIcon=icon\n{extra}\n[Desktop Action new]\nName=New Window\n");
        std::fs::write(own.join("files.desktop"), entry("My Files", "")).unwrap();
        std::fs::write(shared.join("files.desktop"), entry("Files", "")).unwrap();
        std::fs::write(shared.join("calc.desktop"), entry("Calculator", "")).unwrap();
        std::fs::write(shared.join("hidden.desktop"), entry("Helper", "NoDisplay=true")).unwrap();
        std::fs::write(shared.join("link.desktop"), "[Desktop Entry]\nType=Link\nName=Site\nURL=x\n").unwrap();
        std::fs::write(shared.join("notes.txt"), entry("Notes", "")).unwrap();
        let apps = desktop_apps_in(&[own.clone(), shared.clone(), base.join("missing")]);
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Calculator", "My Files"]);
        assert_eq!(apps[1].path, own.join("files.desktop").to_string_lossy());
        assert_eq!(DesktopEntry::parse(&entry("Zed", "")).map(|e| e.icon), Some("icon".into()));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn encodes_base64_as_the_phone_decodes_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), "iVBORw0KGgo=");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opens_only_a_listed_entry() {
        let apps = [App { name: "Calculator".into(), path: "/usr/share/applications/calc.desktop".into() }];
        assert!(open("/tmp/run-me.desktop", &apps).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn opens_only_a_listed_app() {
        let apps = [App { name: "Notes".into(), path: "/System/Applications/Notes.app".into() }];
        assert!(open("/tmp/run-me.command", &apps).is_err());
        assert!(open("/System/Applications/Calculator.app", &apps).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn draws_an_apps_icon_as_a_png() {
        let drawn = icons(&["/System/Applications/Calculator.app", "/no/such.app"]);
        assert_eq!(drawn.len(), 2);
        // A PNG's signature, base64: 89 50 4E 47 0D 0A 1A 0A.
        assert!(drawn[0].starts_with("iVBORw0KGgo"), "{}", &drawn[0][..drawn[0].len().min(40)]);
        assert!(stamp("/System/Applications/Calculator.app") > 0);
        assert_eq!(stamp("/no/such.app"), 0);
    }
}
