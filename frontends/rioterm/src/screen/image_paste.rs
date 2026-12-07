//! Pasting a clipboard image into a terminal tab.
//!
//! A terminal only carries text, so an image paste becomes the path of a PNG
//! holding it: CLI tools that take image paths (Claude Code, `cat`-to-viewer
//! scripts…) then read the file. Where the file lives depends on the tab:
//! the local temp dir for a local shell, the same file seen through
//! `/mnt/<drive>` for a WSL distro started from Windows, and `/tmp` on the
//! remote for an SSH host (uploaded with the tab's own `ssh` command line).

use super::clipboard::read_clipboard_text;
use super::remote_upload::{paste_upload_result, quote_for_shell, upload_file};
use super::Screen;
use crate::crosswords::Mode;
use crate::hosts;
use crate::ssh_secrets::{private_temp_dir, write_private_file};
use rio_backend::clipboard::Clipboard;
use rio_window::keyboard::{Key, ModifiersState};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Local pasted images older than this are deleted on the next paste.
const KEEP_PASTES_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Prefix shared by every pasted image file, local or remote.
const PASTE_PREFIX: &str = "terminus-paste-";

/// An image read from the system clipboard, as straight RGBA rows.
pub(super) struct ClipboardImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Where the pasted file has to be for the tab's program to read it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PasteTarget {
    Local,
    Wsl,
    Ssh(String),
}

impl Screen<'_> {
    /// The clipboard paste binding (Ctrl+Shift+V, Cmd+V, palette).
    ///
    /// Text wins, so a normal copy behaves exactly as before. Only when the
    /// clipboard has no text and holds an image is the image saved and its
    /// path pasted instead.
    pub fn paste_clipboard_or_image(&mut self, clipboard: &mut Clipboard) {
        let content = read_clipboard_text(clipboard).unwrap_or_default();
        if !self.paste_image_unless_text(&content) {
            self.paste_from_clipboard(&content);
        }
    }

    /// Bare Ctrl+V: the key CLI tools (Claude Code…) listen to for an image
    /// paste, but they read the clipboard of the machine they run on, which
    /// over SSH is not ours. Returns whether the key was consumed.
    pub fn paste_clipboard_image(&mut self, clipboard: &mut Clipboard) -> bool {
        let content = read_clipboard_text(clipboard).unwrap_or_default();
        self.paste_image_unless_text(&content)
    }

    fn paste_image_unless_text(&mut self, clipboard_text: &str) -> bool {
        if !is_empty_or_image_markup(clipboard_text)
            || self.view_takes_keys()
            || self.search_active()
        {
            return false;
        }
        let Some(image) = read_clipboard_image() else {
            return false;
        };
        self.paste_image(image);
        true
    }

    pub(super) fn paste_target(&self) -> PasteTarget {
        let Some(id) = self.context_manager.current().host_id.as_deref() else {
            return PasteTarget::Local;
        };
        if id == hosts::LOCAL_ID {
            PasteTarget::Local
        } else if self.host_store.platform().distro_named(id).is_some() {
            PasteTarget::Wsl
        } else if self.host_store.hosts().iter().any(|host| host.id == id) {
            PasteTarget::Ssh(id.to_string())
        } else {
            PasteTarget::Local
        }
    }

    /// Encoding a large image takes long enough to freeze the window, so it
    /// happens on the thread that saves or uploads the file.
    fn paste_image(&mut self, image: ClipboardImage) {
        let name = paste_file_name(chrono::Local::now());
        let started = match self.paste_target() {
            PasteTarget::Ssh(id) => self.upload_pasted_image(&id, name, image),
            target => {
                let wsl = target == PasteTarget::Wsl;
                // As `Screen::paste` does, while we are still on the UI thread.
                if self.get_mode().contains(Mode::BRACKETED_PASTE) {
                    self.scroll_bottom_when_cursor_not_visible();
                    self.clear_selection();
                }
                self.paste_later("Image paste failed", move || {
                    local_paste(&image, &name, wsl)
                })
            }
        };
        if let Err(err) = started {
            self.report_paste_failure(&format!("Image paste failed: {err}"));
        }
    }

    /// Type into this tab the text `work` returns, once it is done.
    fn paste_later(
        &mut self,
        label: &'static str,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) -> Result<(), String> {
        let bracketed = self.get_mode().contains(Mode::BRACKETED_PASTE);
        let input = self.context_manager.current().messenger.channel.clone();
        let report = self.paste_errors.reporter();
        paste_upload_result(label, input, bracketed, report, work)
    }

    pub(crate) fn report_paste_failure(&mut self, message: &str) {
        tracing::warn!("{message}");
        self.chrome.panel.error = Some(message.to_string());
    }

    /// Copy the image to `/tmp/<name>` on the tab's host, then paste that
    /// path into the tab.
    fn upload_pasted_image(
        &mut self,
        id: &str,
        name: String,
        image: ClipboardImage,
    ) -> Result<(), String> {
        let ssh = self.ssh_upload_for(id)?;
        self.paste_later("Image upload failed", move || {
            let png = encode_png(&image)?;
            upload_file(&ssh, &name, std::io::Cursor::new(png))
        })
    }
}

/// The clipboard's image, if it holds one. `arboard` is opened per paste:
/// it is only read here, and copypasta keeps owning the text clipboard.
fn read_clipboard_image() -> Option<ClipboardImage> {
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|err| tracing::debug!("image clipboard unavailable: {err}"))
        .ok()?;
    let image = clipboard.get_image().ok()?;
    Some(ClipboardImage {
        width: image.width,
        height: image.height,
        rgba: image.bytes.into_owned(),
    })
}

pub(super) fn encode_png(image: &ClipboardImage) -> Result<Vec<u8>, String> {
    let width = u32::try_from(image.width).map_err(|_| "image too wide")?;
    let height = u32::try_from(image.height).map_err(|_| "image too tall")?;
    let buffer = image_rs::RgbaImage::from_raw(width, height, image.rgba.clone())
        .ok_or("clipboard image size does not match its pixels")?;
    let mut png = Vec::new();
    buffer
        .write_to(
            &mut std::io::Cursor::new(&mut png),
            image_rs::ImageFormat::Png,
        )
        .map_err(|err| format!("could not encode the image: {err}"))?;
    Ok(png)
}

/// `terminus-paste-20261008-200600-123.png`: sortable, and unique enough
/// for pastes made by hand.
pub(super) fn paste_file_name<Tz: chrono::TimeZone>(now: chrono::DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    format!("{PASTE_PREFIX}{}.png", now.format("%Y%m%d-%H%M%S-%3f"))
}

fn save_local_paste(png: &[u8], name: &str) -> Result<PathBuf, String> {
    let dir = private_temp_dir("paste")?;
    sweep_old_pastes(&dir, KEEP_PASTES_FOR);
    let path = dir.join(name);
    write_private_file(&path, png)?;
    Ok(path)
}

/// Encode and save the image; returns the text to type into the tab.
fn local_paste(image: &ClipboardImage, name: &str, wsl: bool) -> Result<String, String> {
    let path = save_local_paste(&encode_png(image)?, name)?;
    Ok(local_path_text(&path, wsl))
}

/// Delete pasted images in `dir` last written more than `max_age` ago.
pub(super) fn sweep_old_pastes(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_paste = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PASTE_PREFIX));
        let expired = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if is_paste && expired {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The text typed into a local or WSL tab for the saved file at `path`.
fn local_path_text(path: &Path, wsl: bool) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        if wsl {
            if let Some(unix) = wsl_mount_path(&path) {
                return quote_for_shell(&unix, false);
            }
        }
        return quote_for_shell(&path, true);
    }
    quote_for_shell(&path, false)
}

/// Where the upload thread reports a failure: the UI drains it into the
/// panel's error line, since a silent failure looks like "nothing pasted".
pub struct PasteErrors {
    sender: Sender<String>,
    receiver: Receiver<String>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl PasteErrors {
    pub fn new(wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            wake,
        }
    }

    pub(super) fn reporter(&self) -> impl Fn(String) + Send + 'static {
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        move |message| {
            let _ = sender.send(message);
            if let Some(wake) = &wake {
                wake();
            }
        }
    }

    pub fn take(&self) -> Option<String> {
        self.receiver.try_iter().last()
    }
}

/// "Copy image" in a browser or chat app puts the image's `<img>` markup on
/// the text clipboard next to the bitmap; that text is no real text.
fn is_empty_or_image_markup(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || (text.starts_with('<') && text.contains("<img"))
}

/// Bare Ctrl+V, the chord CLI tools listen to for an image paste.
pub(super) fn is_image_paste_chord(key: &Key, mods: ModifiersState) -> bool {
    mods == ModifiersState::CONTROL
        && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("v"))
}

/// `C:\Users\me\x.png` → `/mnt/c/Users/me/x.png`: the same file as a WSL
/// distro sees it through its default automount.
pub(super) fn wsl_mount_path(windows_path: &str) -> Option<String> {
    let mut chars = windows_path.chars();
    let drive = chars.next().filter(|c| c.is_ascii_alphabetic())?;
    if chars.next() != Some(':') {
        return None;
    }
    let rest = chars.as_str().replace('\\', "/");
    if !rest.starts_with('/') {
        return None;
    }
    Some(format!("/mnt/{}{rest}", drive.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_failure_reaches_the_ui_and_wakes_it() {
        let woken = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = woken.clone();
        let errors = PasteErrors::new(Some(Arc::new(move || {
            flag.store(true, std::sync::atomic::Ordering::SeqCst)
        })));
        assert_eq!(errors.take(), None);
        let report = errors.reporter();
        std::thread::spawn(move || report("boom".into()))
            .join()
            .unwrap();
        assert_eq!(errors.take().as_deref(), Some("boom"));
        assert!(woken.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn browser_image_copies_count_as_no_text() {
        let copied = r#"<meta http-equiv="content-type" content="text/html"><img src="https://x/y.png">"#;
        assert!(is_empty_or_image_markup(copied));
        assert!(is_empty_or_image_markup("  \n"));
        assert!(!is_empty_or_image_markup("hello <img> world"));
        assert!(!is_empty_or_image_markup("<div>real html</div>"));
    }

    #[test]
    fn only_bare_ctrl_v_is_the_image_paste_chord() {
        let v = Key::Character("v".into());
        assert!(is_image_paste_chord(&v, ModifiersState::CONTROL));
        assert!(is_image_paste_chord(
            &Key::Character("V".into()),
            ModifiersState::CONTROL
        ));
        assert!(!is_image_paste_chord(&v, ModifiersState::empty()));
        assert!(!is_image_paste_chord(
            &v,
            ModifiersState::CONTROL | ModifiersState::SHIFT
        ));
        assert!(!is_image_paste_chord(
            &Key::Character("c".into()),
            ModifiersState::CONTROL
        ));
    }

    #[test]
    fn encodes_clipboard_rgba_as_png() {
        let image = ClipboardImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 128],
        };
        let png = encode_png(&image).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image_rs::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
        assert_eq!(decoded.into_raw(), image.rgba);
    }

    /// Everything slow about a local image paste, runnable off the UI thread.
    #[test]
    fn a_local_paste_saves_the_png_and_returns_its_path() {
        let image = ClipboardImage {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        };
        let name = format!("{PASTE_PREFIX}test-{}.png", std::process::id());
        let work = move || local_paste(&image, &name, false);
        let text = std::thread::spawn(work).join().unwrap().unwrap();
        let path = text.trim().trim_matches(['\'', '"']);
        let decoded = image_rs::open(path).unwrap().to_rgba8();
        assert_eq!(decoded.into_raw(), [1, 2, 3, 255]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_rgba_that_does_not_match_the_size() {
        let image = ClipboardImage {
            width: 3,
            height: 3,
            rgba: vec![0; 4],
        };
        assert!(encode_png(&image).is_err());
    }

    #[test]
    fn file_name_is_timestamped_png() {
        use chrono::TimeZone;
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 10, 8, 20, 6, 0)
            .unwrap()
            .checked_add_signed(chrono::TimeDelta::milliseconds(42))
            .unwrap();
        assert_eq!(
            paste_file_name(now),
            "terminus-paste-20261008-200600-042.png"
        );
    }

    #[test]
    fn maps_windows_paths_into_wsl_mounts() {
        assert_eq!(
            wsl_mount_path(r"C:\Users\Jo\AppData\Local\Temp\terminus-paste\a.png"),
            Some("/mnt/c/Users/Jo/AppData/Local/Temp/terminus-paste/a.png".into())
        );
        assert_eq!(wsl_mount_path(r"D:\x.png"), Some("/mnt/d/x.png".into()));
        assert_eq!(wsl_mount_path(r"\\server\share\x.png"), None);
        assert_eq!(wsl_mount_path("/tmp/x.png"), None);
        assert_eq!(wsl_mount_path("C:x.png"), None);
    }

    #[test]
    fn sweep_removes_only_old_pastes() {
        let dir = std::env::temp_dir()
            .join(format!("terminus-paste-sweep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("terminus-paste-old.png");
        let other = dir.join("notes.txt");
        std::fs::write(&old, b"x").unwrap();
        std::fs::write(&other, b"x").unwrap();

        sweep_old_pastes(&dir, Duration::from_secs(3600));
        assert!(old.exists(), "a fresh paste is kept");

        sweep_old_pastes(&dir, Duration::ZERO);
        assert!(!old.exists(), "an expired paste is removed");
        assert!(other.exists(), "files that are not pastes are left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
