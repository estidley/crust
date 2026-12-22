//! Saves files. Each has another name until it is complete, so that nobody opens half a file.

use crate::dialogs;
use crate::net::{Failure, Net, describe, is_html};
use crate::settings::{DownloadRecord, Store, default_download_dir};
use blitz_traits::net::Url;
use percent_encoding::percent_decode_str;
use reqwest::Response;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, HeaderMap};
use std::fs::{self, File};
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OPENFILENAMEW,
};

const PART: &str = "crust-part";
/// How often the window hears how far a download is.
const PACE: Duration = Duration::from_millis(250);
/// More at once are most likely a page that misbehaves.
const AT_ONCE: usize = 10;
const LONGEST_NAME: usize = 180;

pub struct Downloads {
    store: Arc<Store>,
    /// Windows opened as incognito leave no list behind.
    remembers: bool,
    list: Mutex<Vec<Download>>,
}

#[derive(Clone)]
pub struct Download {
    pub id: usize,
    pub path: PathBuf,
    pub got: u64,
    pub total: Option<u64>,
    pub state: State,
}

#[derive(Clone, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Stopped,
    Failed(String),
}

impl Download {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// What is written under its name.
    pub fn news(&self) -> String {
        let mb = |bytes: u64| {
            if bytes < 1_000_000 {
                format!("{} KB", bytes.div_ceil(1000))
            } else {
                format!("{:.1} MB", bytes as f64 / 1e6)
            }
        };
        match (&self.state, self.total) {
            (State::Running, Some(total)) => format!("{} of {}", mb(self.got), mb(total)),
            (State::Running, None) => mb(self.got),
            (State::Done, _) => format!("{}, done", mb(self.got)),
            (State::Stopped, _) => "Canceled".to_owned(),
            (State::Failed(reason), _) => format!("Failed: {reason}"),
        }
    }

    /// In percent, if the site said how large it is.
    pub fn progress(&self) -> Option<u64> {
        let total = self.total.filter(|total| *total > 0)?;
        Some((self.got * 100 / total).min(100))
    }
}

impl Downloads {
    pub fn new(store: Arc<Store>, remembers: bool) -> Self {
        Self {
            store,
            remembers,
            list: Mutex::default(),
        }
    }

    fn list(&self) -> MutexGuard<'_, Vec<Download>> {
        self.list.lock().expect("no panics while held")
    }

    /// The downloads since Crust started.
    pub fn all(&self) -> Vec<Download> {
        self.list().clone()
    }

    pub fn stop(&self, id: usize) {
        if let Some(one) = self.list().get_mut(id)
            && one.state == State::Running
        {
            one.state = State::Stopped;
        }
    }

    /// Finds a name that nothing has yet, and takes it.
    async fn place(&self, name: String, asks: bool) -> Result<PathBuf, Failure> {
        let settings = self.store.settings().downloads;
        let mut folder = PathBuf::from(&settings.location);
        if !folder.is_absolute() || fs::create_dir_all(&folder).is_err() {
            folder = PathBuf::from(default_download_dir());
        }
        let path = free_path(&folder, &name);
        if !asks && !settings.ask_where_to_save {
            return Ok(path);
        }
        let asked = tokio::task::spawn_blocking(move || ask_where(&path));
        asked.await.map_err(Failure::other)?.ok_or(Failure::Saving)
    }

    /// Saves what a site sends, until it's complete, canceled or broken.
    async fn save(
        &self,
        net: &Net,
        mut reply: Response,
        name: String,
        asks: bool,
    ) -> Result<(), Failure> {
        let (url, total) = (reply.url().clone(), reply.content_length());
        let path = self.place(name, asks).await?;
        let part = path.with_added_extension(PART);
        let mut file = File::create(&part).map_err(Failure::other)?;
        // Windows checks programs from the internet before it opens them.
        let _ = fs::write(zone_of(&part), "[ZoneTransfer]\r\nZoneId=3\r\n");
        let id = {
            let mut list = self.list();
            let id = list.len();
            list.push(Download {
                id,
                path: path.clone(),
                got: 0,
                total,
                state: State::Running,
            });
            id
        };
        net.refresh();
        let mut told = Instant::now();
        let end = loop {
            let piece = match reply.chunk().await {
                Ok(Some(piece)) => piece,
                Ok(None) => break Ok(()),
                Err(error) => break Err(describe(&error)),
            };
            if let Err(error) = file.write_all(&piece) {
                break Err(Failure::other(error));
            }
            {
                let one = &mut self.list()[id];
                one.got += piece.len() as u64;
                if one.state == State::Stopped {
                    break Err(Failure::Saving);
                }
            }
            if told.elapsed() > PACE {
                told = Instant::now();
                net.refresh();
            }
        };
        drop(file);
        let end = end.and_then(|()| {
            // Another program may have taken the name meanwhile.
            fs::rename(&part, &path).map_err(Failure::other)
        });
        match end {
            Ok(()) => {
                self.list()[id].state = State::Done;
                if self.remembers {
                    let record = DownloadRecord {
                        filename: self.list()[id].name(),
                        url: url.to_string(),
                        saved_path: path.to_string_lossy().into_owned(),
                    };
                    self.store.update_settings(|s| s.downloads_log.push(record));
                }
            }
            Err(error) => {
                let _ = fs::remove_file(&part);
                let one = &mut self.list()[id];
                if one.state != State::Stopped {
                    one.state = State::Failed(error.to_string());
                }
            }
        }
        net.refresh();
        Ok(())
    }

    /// Starts to save an answer. `name` is what the page calls it, if it does. `asks` lets people
    /// choose the place, even if the settings say that they usually don't want to.
    pub fn start(
        self: &Arc<Self>,
        net: &Arc<Net>,
        reply: Response,
        name: Option<String>,
        asks: bool,
    ) {
        let running = self.list();
        if running
            .iter()
            .filter(|one| one.state == State::Running)
            .count()
            >= AT_ONCE
        {
            return;
        }
        drop(running);
        let name = name.map_or_else(|| name_of(reply.headers(), reply.url()), |name| tidy(&name));
        let (own, net) = (Arc::clone(self), Arc::clone(net));
        Arc::clone(&net).start(async move {
            if let Err(error) = own.save(&net, reply, name, asks).await {
                // Not even the file could be made, or nobody wanted it after all.
                if !matches!(error, Failure::Saving) {
                    eprintln!("Couldn't save a file: {error}");
                }
            }
        });
    }
}

/// Whether an answer is a file to keep, and nothing that Crust can show.
pub fn is_file(reply: &Response) -> bool {
    let header = |name| {
        let text = reply.headers().get(name)?.to_str().ok()?;
        Some(text.trim().to_ascii_lowercase())
    };
    if !reply.status().is_success() {
        return false;
    }
    if header(CONTENT_DISPOSITION).is_some_and(|text| text.starts_with("attachment")) {
        return true;
    }
    let kind = header(CONTENT_TYPE);
    let shown = ["text/", "image/", "json", "xml", "javascript"];
    kind.is_some_and(|kind| {
        !is_html(Some(&kind)) && !shown.iter().any(|shown| kind.contains(shown))
    })
}

/// Shows a file in its folder.
pub fn show(path: &Path) {
    let place = format!("/select,\"{}\"", path.display());
    let _ = Command::new("explorer.exe").raw_arg(place).spawn();
}

fn zone_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

fn free_path(folder: &Path, name: &str) -> PathBuf {
    let whole = Path::new(name);
    let stem = whole.file_stem().unwrap_or_default().to_string_lossy();
    let ending = whole.extension().map(|ending| ending.to_string_lossy());
    let ending = ending.map_or_else(String::new, |ending| format!(".{ending}"));
    let names = (1..).map(|at| format!("{stem} ({at}){ending}"));
    let mut paths = std::iter::once(name.to_owned())
        .chain(names)
        .map(|name| folder.join(name));
    let is_free = |path: &PathBuf| !path.exists() && !path.with_added_extension(PART).exists();
    paths.find(is_free).expect("numbers don't run out")
}

/// The name that the site gives a file, or else the end of its address.
fn name_of(headers: &HeaderMap, url: &Url) -> String {
    let line = headers.get(CONTENT_DISPOSITION);
    let line = line.map(|line| String::from_utf8_lossy(line.as_bytes()).into_owned());
    let named = line.and_then(|line| {
        let parts = || {
            line.split(';')
                .filter_map(|part| part.trim().split_once('='))
        };
        let find = |name: &str| {
            let mut parts = parts();
            let part = parts.find(|(key, _)| key.trim().eq_ignore_ascii_case(name));
            part.map(|(_, value)| value.trim().trim_matches('"').to_owned())
        };
        let coded = find("filename*").and_then(|text| {
            let text = text.rsplit("''").next()?;
            Some(percent_decode_str(text).decode_utf8_lossy().into_owned())
        });
        coded.or_else(|| find("filename"))
    });
    let last = url.path().rsplit('/').next().unwrap_or_default();
    let mut name = named.unwrap_or_else(|| percent_decode_str(last).decode_utf8_lossy().into());
    if !name.contains('.') {
        let kind = headers
            .get(CONTENT_TYPE)
            .and_then(|kind| kind.to_str().ok());
        let kind = kind
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default();
        let ending = match kind.trim() {
            "application/pdf" => ".pdf",
            "application/zip" => ".zip",
            "image/png" => ".png",
            "image/jpeg" => ".jpg",
            "image/webp" => ".webp",
            "image/gif" => ".gif",
            "text/html" => ".html",
            "video/mp4" => ".mp4",
            "audio/mpeg" => ".mp3",
            _ => "",
        };
        name = if name.is_empty() {
            "download".to_owned()
        } else {
            name
        };
        name.push_str(ending);
    }
    tidy(&name)
}

/// Makes a name safe. Sites choose names, but may not choose folders or devices.
fn tidy(name: &str) -> String {
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    let name = name.replace(bad, "_");
    let name = name.trim().trim_matches('.').trim();
    let mut name: String = if name.chars().count() > LONGEST_NAME {
        // The end says what kind of file it is.
        let skipped = name.chars().count() - LONGEST_NAME;
        name.chars().skip(skipped).collect()
    } else {
        name.to_owned()
    };
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |start: &str| {
        let rest = stem.strip_prefix(start);
        rest.is_some_and(|rest| rest.chars().count() == 1)
    };
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str());
    if name.is_empty() || device || numbered("COM") || numbered("LPT") {
        name.insert(0, '_');
    }
    name
}

/// Asks where a file should go. Nothing if it was canceled.
fn ask_where(start: &Path) -> Option<PathBuf> {
    let wide = |path: &std::ffi::OsStr| path.encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let mut chosen = vec![0u16; 4096];
    let name = wide(start.file_name()?);
    chosen[..name.len()].copy_from_slice(&name);
    let folder = wide(start.parent()?.as_os_str());
    let kinds: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    // SAFETY: zeros mean that nothing is set.
    let mut ask: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ask.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ask.hwndOwner = dialogs::owner().cast();
    ask.lpstrFilter = kinds.as_ptr();
    ask.lpstrFile = chosen.as_mut_ptr();
    ask.nMaxFile = chosen.len() as u32;
    ask.lpstrInitialDir = folder.as_ptr();
    ask.Flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT;
    // SAFETY: all texts live until it returns, and end with a zero.
    if unsafe { GetSaveFileNameW(&raw mut ask) } == 0 {
        return None;
    }
    let end = chosen.iter().position(|unit| *unit == 0)?;
    Some(PathBuf::from(String::from_utf16_lossy(&chosen[..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_have_a_size_too() {
        let mut one = Download {
            id: 0,
            path: "a.txt".into(),
            got: 19,
            total: Some(38),
            state: State::Running,
        };
        assert_eq!(one.news(), "1 KB of 1 KB");
        assert_eq!(one.progress(), Some(50));
        (one.got, one.state) = (2_340_000, State::Done);
        assert_eq!(one.news(), "2.3 MB, done");
    }

    #[test]
    fn sites_cannot_choose_folders_or_devices() {
        assert_eq!(tidy(r"..\..\Windows\evil.exe"), "_.._Windows_evil.exe");
        assert_eq!(tidy("con.txt"), "_con.txt");
        assert_eq!(tidy("LPT1"), "_LPT1");
        assert_eq!(tidy("a:stream"), "a_stream");
        assert_eq!(tidy(" . "), "_");
        assert_eq!(tidy("Übung 1.pdf"), "Übung 1.pdf");
    }

    #[test]
    fn files_have_the_name_that_the_site_says() {
        let url = Url::parse("https://a.test/some/file%20one.zip?x=1").unwrap();
        let named = |line: Option<&str>| {
            let mut headers = HeaderMap::new();
            if let Some(line) = line {
                headers.insert(CONTENT_DISPOSITION, line.parse().unwrap());
            }
            name_of(&headers, &url)
        };
        assert_eq!(named(None), "file one.zip");
        assert_eq!(named(Some("attachment; filename=\"b.zip\"")), "b.zip");
        let both = "attachment; filename=b.zip; filename*=UTF-8''%E2%82%AC.zip";
        assert_eq!(named(Some(both)), "€.zip");
    }
}
