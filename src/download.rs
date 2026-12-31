//! Runs yt-dlp and gallery-dl as child processes and turns their output into [`Event`]s.

use crate::login;
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The longest side of a preview, in pixels.
const PREVIEW_SIZE: u32 = 240;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Site {
    YouTube,
    Instagram,
    X,
    Facebook,
    Twitch,
}

/// What a post can hold, judged by its link alone.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds {
    Video,
    Pictures,
    Either,
    /// One Instagram story. Like all stories, it needs a login.
    Story,
    /// All current stories of someone, or a highlight, which is a collection of old ones.
    Stories,
    /// A short link, which has to be followed to find the post.
    Unknown,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Title(String),
    Progress {
        audio: bool,
        fraction: Option<f32>,
        bytes_per_sec: Option<f64>,
    },
    /// Merging or converting after the download itself.
    Processing,
    /// The videos are done, and the search for pictures starts.
    Pictures,
    Saved(PathBuf),
    /// Every quality the video offers, best first.
    Qualities(Vec<Quality>),
    /// One of the videos and pictures in a post.
    Item(Item),
    /// All items are known. `false` means that some may be missing.
    Listed(bool),
    /// A small image of the item with this id.
    Preview(String, Preview),
    Done(Result<(), String>),
}

/// A video or picture in a post.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The name that the tool which saves this item has for it.
    pub id: String,
    pub video: bool,
    preview_url: String,
}

#[derive(Debug, PartialEq)]
pub struct Preview {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// A frame size and frame rate that a video offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    width: u32,
    height: u32,
    pub fps: u32,
}

impl Quality {
    /// The number YouTube shows, such as 1080. It belongs to the 16:9 frame that the video
    /// fits in, so a 3840x1600 film is 2160p and a 1080x1920 Short is 1080p.
    pub fn lines(self) -> u32 {
        let long = self.width.max(self.height);
        let short = self.width.min(self.height);
        short.max((long as f32 * 9.0 / 16.0).round() as u32)
    }
}

/// Recognizes links to a single post. Channels, profiles, albums and playlists return
/// `None`, because the tools would download everything in them.
pub fn site_of(url: &str) -> Option<Site> {
    post_of(url).map(|(site, _)| site)
}

/// Whether there can be several items to choose from behind this link.
pub fn may_hold_several(url: &str) -> bool {
    post_of(url)
        .is_some_and(|(_, holds)| matches!(holds, Holds::Either | Holds::Stories | Holds::Unknown))
}

fn post_of(url: &str) -> Option<(Site, Holds)> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.split('#').next()?;
    let (location, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = location.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let has_post = |kinds: &[&str]| segments.windows(2).any(|w| kinds.contains(&w[0]));
    let is_number = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    let has_param = |name: &str| {
        query
            .split('&')
            .any(|q| q.split_once('=').is_some_and(|(n, _)| n == name))
    };

    match host.as_str() {
        "youtu.be" if !segments.is_empty() => Some((Site::YouTube, Holds::Video)),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
            if has_post(&["shorts", "live"]) || (segments == ["watch"] && has_param("v")) =>
        {
            Some((Site::YouTube, Holds::Video))
        }
        "instagram.com" | "www.instagram.com" => {
            match segments[..] {
                // "me" stands for the stories of everyone that the user follows.
                ["stories", "highlights" | "me"] => return None,
                ["stories", "highlights", id] if is_number(id) => {
                    return Some((Site::Instagram, Holds::Stories));
                }
                ["stories", _] => return Some((Site::Instagram, Holds::Stories)),
                ["stories", _, id] if is_number(id) => {
                    return Some((Site::Instagram, Holds::Story));
                }
                ["stories", ..] => return None,
                // The Share button makes this link to a highlight. The code is "highlight:"
                // and its number in Base64.
                ["s", code] if code.starts_with("aGlnaGxpZ2h0") => {
                    return Some((Site::Instagram, Holds::Stories));
                }
                _ => {}
            }
            if has_post(&["reel", "reels", "tv"]) {
                Some((Site::Instagram, Holds::Video))
            } else if has_post(&["p"]) {
                Some((Site::Instagram, Holds::Either))
            } else {
                None
            }
        }
        "x.com" | "www.x.com" | "mobile.x.com" | "twitter.com" | "www.twitter.com"
        | "mobile.twitter.com"
            if has_post(&["status"]) =>
        {
            Some((Site::X, Holds::Either))
        }
        "fb.watch" if !segments.is_empty() => Some((Site::Facebook, Holds::Unknown)),
        "facebook.com" | "www.facebook.com" | "m.facebook.com" | "web.facebook.com" => {
            let holds = match segments[..] {
                ["share", _, ..] => Holds::Unknown,
                ["reel", _, ..] | [_, "videos", _, ..] => Holds::Video,
                ["watch", ..] if has_param("v") => Holds::Video,
                ["photo" | "photo.php"] if has_param("fbid") => Holds::Pictures,
                [_, "photos", _, _, ..] => Holds::Pictures,
                [_, "posts", _, ..] | ["groups", _, "posts" | "permalink", _, ..] => Holds::Either,
                ["permalink.php" | "story.php"] if has_param("story_fbid") => Holds::Either,
                _ => return None,
            };
            Some((Site::Facebook, holds))
        }
        "twitch.tv" | "www.twitch.tv" | "m.twitch.tv" if has_post(&["clip"]) => {
            Some((Site::Twitch, Holds::Video))
        }
        "clips.twitch.tv" if matches!(segments[..], [id] if id != "embed") => {
            Some((Site::Twitch, Holds::Video))
        }
        _ => None,
    }
}

/// Work running in the background. Dropping it stops the work.
pub struct Task {
    running: Arc<Mutex<Running>>,
    pub events: Receiver<Event>,
}

#[derive(Default)]
struct Running {
    stopped: bool,
    pids: Vec<u32>,
}

impl Task {
    /// Saves the given items of the post, or everything in it. `quality` must be one that the
    /// video offers; `None` means the best. `wake` is called after every event so the UI can
    /// repaint.
    pub fn download(
        url: &str,
        folder: &Path,
        quality: Option<Quality>,
        items: Option<Vec<Item>>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (url, folder) = (url.to_owned(), folder.to_owned());
        Self::spawn(wake, move |worker| {
            worker.download(&url, &folder, quality, items.as_deref())
        })
    }

    /// Lists what is in a post, with previews.
    pub fn items(url: &str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let url = url.to_owned();
        Self::spawn(wake, move |worker| worker.list(&url))
    }

    /// Looks up which qualities a video offers.
    pub fn qualities(url: &str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let mut command = yt_dlp();
        command
            .args(["--print", "%(formats.:.{width,height,fps,vcodec})j"])
            .args(["--", url]);
        Self::spawn(wake, move |worker| {
            worker.run(&mut command, |line| {
                if let Some(qualities) = parse_qualities(line) {
                    worker.send(Event::Qualities(qualities));
                }
            })
        })
    }

    fn spawn(
        wake: impl Fn() + Send + Sync + 'static,
        work: impl FnOnce(&Worker) -> Result<(), String> + Send + 'static,
    ) -> Self {
        let running = Arc::new(Mutex::new(Running::default()));
        let (tx, events) = mpsc::channel();
        let worker = Worker {
            running: running.clone(),
            saved: AtomicUsize::new(0),
            // Send errors only mean the UI has dropped this task.
            send: Box::new(move |event| {
                let _ = tx.send(event);
                wake();
            }),
        };
        thread::spawn(move || {
            let result = work(&worker);
            worker.send(Event::Done(result));
        });
        Self { running, events }
    }
}

impl Task {
    /// Stops the work. [`Event::Done`] still follows, after everything that came before it.
    pub fn stop(&self) {
        let mut running = self.running.lock().unwrap();
        running.stopped = true;
        if !running.pids.is_empty() {
            // The tools do their real work in a child process, so stop the whole tree.
            let pids = running.pids.iter().map(u32::to_string);
            let _ = Command::new("taskkill")
                .args(["/T", "/F"])
                .args(pids.flat_map(|pid| ["/PID".to_owned(), pid]))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    running: Arc<Mutex<Running>>,
    saved: AtomicUsize,
    send: Box<dyn Fn(Event) + Send + Sync>,
}

impl Worker {
    fn send(&self, event: Event) {
        (self.send)(event);
    }

    fn download(
        &self,
        url: &str,
        folder: &Path,
        quality: Option<Quality>,
        items: Option<&[Item]>,
    ) -> Result<(), String> {
        let (url, site, holds) = self.find_post(url)?;
        if matches!(holds, Holds::Story | Holds::Stories) {
            return self.download_stories(&url, folder, items);
        }
        let ids = |video| {
            items.map(|items| {
                let of_kind = items.iter().filter(|item| item.video == video);
                of_kind.map(|item| item.id.as_str()).collect::<Vec<_>>()
            })
        };
        let (video_ids, picture_ids) = (ids(true), ids(false));

        let mut errors = Vec::new();
        if holds != Holds::Pictures && video_ids.as_ref().is_none_or(|ids| !ids.is_empty()) {
            let optional = holds == Holds::Either;
            let mut command = videos(&url, folder, quality, optional, video_ids.as_deref());
            errors.extend(self.save(&mut command).err());
        }
        if holds != Holds::Video && picture_ids.as_ref().is_none_or(|ids| !ids.is_empty()) {
            self.send(Event::Pictures);
            let mut command = pictures(site, &url, folder, picture_ids.as_deref());
            errors.extend(self.save(&mut command).err());
        }

        if self.saved.load(Ordering::Relaxed) > 0 {
            // One half of the post was found, so the other half may simply not exist.
            errors.retain(|e| !found_nothing(e));
        } else if errors.is_empty() {
            return Err("There is no video or picture in this post.".into());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(explain(&errors.join("\n\n")))
        }
    }

    fn download_stories(
        &self,
        url: &str,
        folder: &Path,
        items: Option<&[Item]>,
    ) -> Result<(), String> {
        require_login()?;
        let ids = items.map(|items| items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>());
        let result = self.save(&mut stories(url, folder, ids.as_deref()));
        if self.saved.load(Ordering::Relaxed) > 0 {
            return result;
        }
        Err(explain_story(&result.err().unwrap_or_default()))
    }

    fn list(&self, url: &str) -> Result<(), String> {
        let (url, site, holds) = self.find_post(url)?;
        if !matches!(holds, Holds::Either | Holds::Stories) {
            // There is only one item, so there is nothing to choose.
            self.send(Event::Listed(true));
            return Ok(());
        }
        if holds == Holds::Stories {
            require_login()?;
        }
        let (queue, waiting) = mpsc::channel::<Item>();
        let waiting = Mutex::new(waiting);
        thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    loop {
                        let next = waiting.lock().unwrap().recv();
                        let Ok(item) = next else { break };
                        if let Some(preview) = self.preview(&item.preview_url) {
                            self.send(Event::Preview(item.id, preview));
                        }
                    }
                });
            }
            let commands = if holds == Holds::Stories {
                vec![list_stories(&url)]
            } else {
                list_commands(site, &url)
            };
            let listers: Vec<_> = commands
                .into_iter()
                .map(|mut command| {
                    let queue = queue.clone();
                    scope.spawn(move || {
                        self.run(&mut command, |line| {
                            if let Some(item) = parse_item(line) {
                                self.send(Event::Item(item.clone()));
                                let _ = queue.send(item);
                            }
                        })
                    })
                })
                .collect();
            // The preview threads end once all listers have dropped their copy, too.
            drop(queue);
            let results: Vec<_> = listers.into_iter().map(|l| l.join().unwrap()).collect();
            let complete = results.iter().all(|r| match r {
                Ok(()) => true,
                Err(e) => found_nothing(e),
            });
            self.send(Event::Listed(complete));
        });
        Ok(())
    }

    fn preview(&self, url: &str) -> Option<Preview> {
        let mut command = Command::new("curl");
        command
            .args(["--silent", "--fail", "--location", "--max-time", "30"])
            .args(["--", url]);
        let child = self.start(&mut command).ok()?;
        let pid = child.id();
        let output = child.wait_with_output();
        self.ended(pid);
        let small = image::load_from_memory(&output.ok()?.stdout)
            .ok()?
            .thumbnail(PREVIEW_SIZE, PREVIEW_SIZE)
            .to_rgba8();
        Some(Preview {
            size: [small.width() as usize, small.height() as usize],
            rgba: small.into_raw(),
        })
    }

    fn find_post(&self, url: &str) -> Result<(String, Site, Holds), String> {
        let url = match post_of(url) {
            Some((_, Holds::Unknown)) => self.follow(url)?,
            _ => url.to_owned(),
        };
        match post_of(&url) {
            Some((site, holds)) if holds != Holds::Unknown => Ok((url, site, holds)),
            _ => Err(
                "This link does not lead to a single post. The post may be private or deleted."
                    .into(),
            ),
        }
    }

    /// Finds the post behind a short link. Facebook refuses this to anything that claims to
    /// be a browser, so keep curl's own name. Windows includes curl.
    fn follow(&self, url: &str) -> Result<String, String> {
        let mut target = String::new();
        let mut command = Command::new("curl");
        command
            .args(["--silent", "--show-error", "--location", "--max-time", "30"])
            .args(["--output", "NUL", "--write-out", "%{url_effective}"])
            .args(["--", url]);
        self.run(&mut command, |line| target = line.to_owned())?;
        Ok(target)
    }

    fn save(&self, command: &mut Command) -> Result<(), String> {
        self.run(command, |line| {
            if let Some(mut event) = parse_line(line) {
                if let Event::Saved(path) = &mut event {
                    name_jpeg_correctly(path);
                    self.saved.fetch_add(1, Ordering::Relaxed);
                }
                self.send(event);
            }
        })
    }

    /// Starts one program, so that dropping the task stops it.
    fn start(&self, command: &mut Command) -> Result<Child, String> {
        let mut running = self.running.lock().unwrap();
        if running.stopped {
            return Err("Stopped.".into());
        }
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| {
                let program = command.get_program().to_string_lossy();
                match (e.kind(), &*program) {
                    (io::ErrorKind::NotFound, "yt-dlp") => not_installed(&program, "yt-dlp.yt-dlp"),
                    (io::ErrorKind::NotFound, "gallery-dl") => {
                        not_installed(&program, "mikf.gallery-dl")
                    }
                    _ => format!("Could not start {program}: {e}"),
                }
            })?;
        running.pids.push(child.id());
        Ok(child)
    }

    fn ended(&self, pid: u32) {
        self.running.lock().unwrap().pids.retain(|p| *p != pid);
    }

    /// Runs one program to its end. Fails with the last error it printed.
    fn run(&self, command: &mut Command, mut on_line: impl FnMut(&str)) -> Result<(), String> {
        let mut child = self.start(command)?;
        let program = command.get_program().to_string_lossy();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let errors = thread::spawn(move || {
            lines(stderr)
                .filter(|l| {
                    l.starts_with("ERROR:") || l.starts_with("curl:") || l.contains("[error]")
                })
                .last()
                .unwrap_or_default()
        });
        lines(stdout).for_each(|line| on_line(&line));
        let error = errors.join().unwrap_or_default();
        let status = child.wait();
        self.ended(child.id());
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) if error.is_empty() => Err(format!("{program} failed ({status}).")),
            Ok(_) => Err(error.trim_start_matches("ERROR:").trim().to_owned()),
            Err(e) => Err(format!("Lost track of {program}: {e}")),
        }
    }
}

fn not_installed(program: &str, package: &str) -> String {
    format!(
        "{program} was not found. Install it by running \"winget install {package}\" in a \
         terminal, then restart this app."
    )
}

fn yt_dlp() -> Command {
    let mut command = Command::new("yt-dlp");
    command.args(["--ignore-config", "--encoding", "utf-8", "--no-playlist"]);
    command
}

/// Limits yt-dlp to the videos or the pictures of a post, and to the given ids.
fn only(video: bool, ids: Option<&[&str]>) -> [String; 3] {
    // Only an item that has a video has a format.
    let mut filter = if video { "format_id" } else { "!format_id" }.to_owned();
    if let Some(ids) = ids {
        filter += &format!(" & id ~= '^({})$'", ids.join("|"));
    }
    let ignore = "--ignore-no-formats-error".to_owned();
    [ignore, "--match-filters".to_owned(), filter]
}

/// Saves the videos in a post. With `optional`, a post without any is not an error.
fn videos(
    url: &str,
    folder: &Path,
    quality: Option<Quality>,
    optional: bool,
    ids: Option<&[&str]>,
) -> Command {
    let mut command = yt_dlp();
    if optional {
        command.args(only(true, ids));
    }
    // yt-dlp skips a file that exists, so each chosen quality needs a name of its own.
    let suffix = quality.map_or(String::new(), |q| format!(" {}p{}", q.lines(), q.fps));
    command
        .args(["--format", &format_selector(quality)])
        .args(["--merge-output-format", "mp4", "--remux-video", "mp4"])
        .args(["--output", &format!("%(title).150B [%(id)s]{suffix}.%(ext)s")])
        .arg("--paths")
        .arg(folder)
        .args(["--progress", "--newline"])
        .args([
            "--progress-template",
            "download:PROG|%(info.vcodec)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s",
        ])
        .args(["--progress-template", "postprocess:POST|"])
        .args(["--print", "before_dl:TITLE|%(title)s"])
        .args(["--print", "after_move:FILE|%(filepath)s"])
        .args(["--", url]);
    command
}

/// AAC audio when offered, because Opus in MP4 plays in fewer apps.
fn format_selector(quality: Option<Quality>) -> String {
    let Some(Quality { height, fps, .. }) = quality else {
        return "bv*+ba[ext=m4a]/bv*+ba/b".to_owned();
    };
    // Frame rates such as 59.94 are shown rounded.
    let (low, high) = (fps as f32 - 0.5, fps as f32 + 0.5);
    let video = format!("[height={height}][fps>={low}][fps<{high}]");
    format!("bv*{video}+ba[ext=m4a]/bv*{video}+ba/b{video}")
}

/// Saves the pictures in a post, but not the cover images of its videos.
fn pictures(site: Site, url: &str, folder: &Path, ids: Option<&[&str]>) -> Command {
    if site == Site::Instagram {
        // gallery-dl needs a login here. To yt-dlp, a picture is a video without formats,
        // and the picture itself is the thumbnail.
        let mut command = yt_dlp();
        command
            .args(only(false, ids))
            .args(["--skip-download", "--write-thumbnail", "--no-simulate"])
            .args(["--output", "%(channel)s [%(id)s].%(ext)s"])
            .arg("--paths")
            .arg(folder)
            .args(["--print", "video:TITLE|Picture by %(channel)s"])
            .args(["--print", "after_video:FILE|%(thumbnails.-1.filepath)s"])
            .args(["--", url]);
        return command;
    }

    let (name, title) = match site {
        Site::X => ("{author[name]} [{tweet_id}_{num}].{extension}", "content"),
        _ => ("{username} [{id}].{extension}", "caption|title"),
    };
    let mut command = gallery_dl();
    if let Some(ids) = ids {
        let filter = match site {
            Site::X => format!("num in ({},)", ids.join(",")),
            _ => format!("id in ('{}',)", ids.join("','")),
        };
        command.args(["--filter", &filter]);
    }
    command
        .arg("--no-mtime")
        .arg("--directory")
        .arg(folder)
        .args(["--filename", name])
        // Titles can have several lines; the replacement keeps them on one.
        .args(["--Print", &format!("prepare:TITLE|{{{title}:R\n/ /}}")])
        .args(["--Print", "after:FILE|{_path}"])
        .args(["--Print", "skip:FILE|{_path}"])
        .arg(gallery_dl_url(url));
    command
}

fn gallery_dl() -> Command {
    let mut command = Command::new("gallery-dl");
    command
        .args(["--config-ignore", "--option", "videos=false"])
        .args(["--option", "output.stdout.encoding=utf-8"])
        // Otherwise all lines arrive together at the end.
        .args(["--option", "output.stdout.line_buffering=true"]);
    command
}

/// Saves the pictures and videos of Instagram stories.
fn stories(url: &str, folder: &Path, ids: Option<&[&str]>) -> Command {
    let mut command = gallery_dl_stories();
    if let Some(ids) = ids {
        let filter = format!("shortcode in ('{}',)", ids.join("','"));
        command.args(["--filter", &filter]);
    }
    command
        .arg("--no-mtime")
        .arg("--directory")
        .arg(folder)
        .args(["--filename", "{username} [{shortcode}].{extension}"])
        .args(["--Print", "prepare:TITLE|{type!c} by {username}"])
        .args(["--Print", "after:FILE|{_path}"])
        .args(["--Print", "skip:FILE|{_path}"])
        .arg(url);
    command
}

/// Lists the items of Instagram stories, for [`parse_item`].
fn list_stories(url: &str) -> Command {
    let mut command = gallery_dl_stories();
    command
        .args(["--print", "STORY|{extension}|{shortcode}|{display_url}"])
        .arg(url);
    command
}

/// Instagram shows stories only to people who are logged in.
fn gallery_dl_stories() -> Command {
    let mut command = gallery_dl();
    command
        .args(["--option", "videos=true"])
        .arg("--cookies")
        .arg(login::default_path())
        // Otherwise every run writes to that file, also two at the same time.
        .args(["--option", "cookies-update=false"]);
    command
}

fn require_login() -> Result<(), String> {
    if login::default_path().exists() {
        return Ok(());
    }
    Err(format!(
        "Instagram shows stories only to people who are logged in.\n{HOW_TO_LOG_IN}"
    ))
}

const HOW_TO_LOG_IN: &str = "\
    1. In Chrome, open instagram.com and log in.\n\
    2. Press F12 and choose \"Application\" at the top. It may be behind \"»\".\n\
    3. On the left, open \"Cookies\" and click \"https://www.instagram.com\".\n\
    4. Double-click the value next to \"sessionid\" and copy it.\n\
    5. Paste it into \"Login for stories\" above and press Save.\n\
    Keep this value to yourself: it opens your account like a password.";

/// gallery-dl knows one kind of Facebook link only by its other name.
fn gallery_dl_url(url: &str) -> String {
    url.replace("/story.php?", "/permalink.php?")
}

/// The programs that list the items of a post, for [`parse_item`].
fn list_commands(site: Site, url: &str) -> Vec<Command> {
    let mut first = yt_dlp();
    if site == Site::Instagram {
        first.arg("--ignore-no-formats-error");
    } else {
        first.args(only(true, None));
    }
    first
        .args(["--print", "video:ITEM|%(.{id,format_id,thumbnails})j"])
        .args(["--", url]);
    if site == Site::Instagram {
        return vec![first];
    }
    let mut second = gallery_dl();
    second
        .arg("--print")
        .arg(match site {
            Site::X => "PICTURE|{num}|https://pbs.twimg.com/media/{filename}?format=jpg&name=small",
            _ => "PICTURE|{id}|{url}",
        })
        .arg(gallery_dl_url(url));
    vec![first, second]
}

/// Instagram gives many JPEG pictures a name that ends in .png, and yt-dlp keeps it.
fn name_jpeg_correctly(path: &mut PathBuf) {
    let mut start = [0; 3];
    let is_jpeg = File::open(&path)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok()
        && start == [0xFF, 0xD8, 0xFF];
    let name = path.with_extension("jpg");
    if is_jpeg && *path != name && fs::rename(&path, &name).is_ok() {
        *path = name;
    }
}

fn lines(pipe: impl Read) -> impl Iterator<Item = String> {
    BufReader::new(pipe)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|l| String::from_utf8_lossy(&l).trim_end().to_owned())
}

fn parse_line(line: &str) -> Option<Event> {
    let (kind, rest) = line.split_once('|')?;
    match kind {
        "TITLE" => Some(Event::Title(rest.to_owned())),
        // yt-dlp prints "NA" for an item it skipped.
        "FILE" if rest != "NA" => Some(Event::Saved(rest.into())),
        "POST" => Some(Event::Processing),
        "PROG" => {
            let fields: Vec<&str> = rest.split('|').collect();
            let [vcodec, done, total, estimate, speed] = fields[..] else {
                return None;
            };
            // Unknown values are printed as "NA", which does not parse.
            let number = |s: &str| s.parse::<f64>().ok();
            let total = number(total).or_else(|| number(estimate));
            Some(Event::Progress {
                audio: vcodec == "none",
                fraction: number(done)
                    .zip(total)
                    .filter(|(_, total)| *total > 0.0)
                    .map(|(done, total)| (done / total).min(1.0) as f32),
                bytes_per_sec: number(speed),
            })
        }
        _ => None,
    }
}

fn parse_item(line: &str) -> Option<Item> {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        format_id: Option<String>,
        #[serde(default)]
        thumbnails: Vec<Thumbnail>,
    }
    #[derive(Deserialize)]
    struct Thumbnail {
        url: String,
    }
    let (kind, rest) = line.split_once('|')?;
    let item = match kind {
        "ITEM" => {
            let entry: Entry = serde_json::from_str(rest).ok()?;
            // Instagram and X name the size in the link. Others may offer only a large one.
            let small =
                |t: &&Thumbnail| t.url.contains("_p320x320") || t.url.contains("name=small");
            let thumbnails = &entry.thumbnails;
            let thumbnail = thumbnails.iter().find(small).or(thumbnails.last());
            Item {
                id: entry.id,
                video: entry.format_id.is_some(),
                preview_url: thumbnail.map_or(String::new(), |t| t.url.clone()),
            }
        }
        "PICTURE" => {
            let (id, url) = rest.split_once('|')?;
            Item {
                id: id.to_owned(),
                video: false,
                preview_url: url.to_owned(),
            }
        }
        "STORY" => {
            let (extension, rest) = rest.split_once('|')?;
            let (id, url) = rest.split_once('|')?;
            Item {
                id: id.to_owned(),
                video: extension == "mp4",
                preview_url: url.to_owned(),
            }
        }
        _ => return None,
    };
    // Ids come from the site and end up in filter expressions, so accept only harmless ones.
    let harmless = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (!item.id.is_empty() && item.id.chars().all(harmless)).then_some(item)
}

/// Reads yt-dlp's list of formats. The same quality appears once per codec there.
fn parse_qualities(json: &str) -> Option<Vec<Quality>> {
    #[derive(Deserialize)]
    struct Format {
        width: Option<u32>,
        height: Option<u32>,
        fps: Option<f32>,
        vcodec: Option<String>,
    }
    let formats: Vec<Format> = serde_json::from_str(json).ok()?;
    let mut qualities: Vec<Quality> = formats
        .iter()
        .filter(|f| f.vcodec.as_deref() != Some("none"))
        .filter_map(|f| {
            Some(Quality {
                width: f.width?,
                height: f.height?,
                fps: f.fps?.round() as u32,
            })
        })
        .collect();
    qualities.sort_by_key(|q| std::cmp::Reverse((q.lines(), q.fps)));
    qualities.dedup_by_key(|q| (q.lines(), q.fps));
    Some(qualities)
}

/// Tells "there is nothing of this kind in the post" from a real failure.
fn found_nothing(error: &str) -> bool {
    let error = error.to_lowercase();
    ["no video found", "404: not found", "404 not found"]
        .iter()
        .any(|w| error.contains(w))
}

/// An empty error means that nothing was found. Without a login, Instagram says different
/// things, also that the user does not exist.
fn explain_story(error: &str) -> String {
    let lower = error.to_lowercase();
    if error.is_empty() || lower.contains("requested story could not be found") {
        return "There is no story here now. Stories disappear after 24 hours.".into();
    }
    let signs = [
        "not be found",
        "unauthorized",
        "401",
        "403",
        "redirect",
        "login",
        "cookies",
    ];
    if !signs.iter().any(|w| lower.contains(w)) {
        return error.to_owned();
    }
    format!(
        "Instagram did not show this story. Your login may have expired, or your account may not \
         see this story. To renew the login:\n{HOW_TO_LOG_IN}\n\n{error}"
    )
}

fn explain(error: &str) -> String {
    let detail = error.trim_start_matches("ERROR:").trim();
    let lower = detail.to_lowercase();
    if ["cookies", "login", "log in", "sign in"]
        .iter()
        .any(|w| lower.contains(w))
    {
        format!(
            "The site wants a login for this one. It may be private or age-restricted, or the \
             site may be limiting logged-out visitors for now.\n\n{detail}"
        )
    } else {
        detail.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn recognizes_single_posts() {
        for (url, site, holds) in [
            (
                "https://www.youtube.com/watch?v=jNQXAC9IVRw",
                Site::YouTube,
                Holds::Video,
            ),
            (
                "https://www.youtube.com/watch?list=PL1&v=jNQXAC9IVRw",
                Site::YouTube,
                Holds::Video,
            ),
            (
                "https://youtu.be/jNQXAC9IVRw?si=abc",
                Site::YouTube,
                Holds::Video,
            ),
            (
                "https://youtube.com/shorts/abc123",
                Site::YouTube,
                Holds::Video,
            ),
            (
                "https://www.instagram.com/reel/Chunk8-jurw/",
                Site::Instagram,
                Holds::Video,
            ),
            (
                "https://www.instagram.com/someone/p/BQ0eAlwhDrw/?img_index=1",
                Site::Instagram,
                Holds::Either,
            ),
            (
                "https://www.instagram.com/stories/some.one/",
                Site::Instagram,
                Holds::Stories,
            ),
            (
                "https://www.instagram.com/stories/some.one/3570766765028588805/?igsh=a",
                Site::Instagram,
                Holds::Story,
            ),
            (
                "https://www.instagram.com/stories/highlights/18090946048123978/",
                Site::Instagram,
                Holds::Stories,
            ),
            (
                "https://www.instagram.com/s/aGlnaGxpZ2h0OjE4MDkw?story_media_id=21_4&igsh=a",
                Site::Instagram,
                Holds::Stories,
            ),
            (
                "https://x.com/oshtru/status/1577855540407197696",
                Site::X,
                Holds::Either,
            ),
            (
                "https://twitter.com/i/status/1577855540407197696#m",
                Site::X,
                Holds::Either,
            ),
            (
                "https://www.facebook.com/reel/1195289147628387",
                Site::Facebook,
                Holds::Video,
            ),
            (
                "https://www.facebook.com/watch/?v=647537299265662",
                Site::Facebook,
                Holds::Video,
            ),
            (
                "https://www.facebook.com/someone/videos/a-title/6668898/",
                Site::Facebook,
                Holds::Video,
            ),
            (
                "https://www.facebook.com/photo/?fbid=1015&set=a.1",
                Site::Facebook,
                Holds::Pictures,
            ),
            (
                "https://m.facebook.com/photo.php?fbid=1015",
                Site::Facebook,
                Holds::Pictures,
            ),
            (
                "https://www.facebook.com/someone/photos/a.1/1015",
                Site::Facebook,
                Holds::Pictures,
            ),
            (
                "https://www.facebook.com/someone/posts/pfbid02mf",
                Site::Facebook,
                Holds::Either,
            ),
            (
                "https://www.facebook.com/groups/167/permalink/255/",
                Site::Facebook,
                Holds::Either,
            ),
            (
                "https://m.facebook.com/story.php?story_fbid=101&id=722",
                Site::Facebook,
                Holds::Either,
            ),
            (
                "https://www.facebook.com/share/p/19zLsGZiE7/",
                Site::Facebook,
                Holds::Unknown,
            ),
            (
                "https://www.facebook.com/share/1YTNsCNR47/",
                Site::Facebook,
                Holds::Unknown,
            ),
            ("https://fb.watch/abc123/", Site::Facebook, Holds::Unknown),
            (
                "https://www.twitch.tv/someone/clip/SomeNiceClip-a_B1?tt_medium=clips_api",
                Site::Twitch,
                Holds::Video,
            ),
            (
                "https://m.twitch.tv/clip/SomeNiceClip",
                Site::Twitch,
                Holds::Video,
            ),
            (
                "https://clips.twitch.tv/SomeNiceClip-a_B1",
                Site::Twitch,
                Holds::Video,
            ),
        ] {
            assert_eq!(post_of(url), Some((site, holds)), "{url}");
        }
    }

    #[test]
    fn rejects_everything_else() {
        for url in [
            "",
            "hello",
            "https://www.youtube.com/",
            "https://www.youtube.com/@channel",
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/watch?list=PL1",
            "https://www.instagram.com/someone/",
            "https://www.instagram.com/reel/",
            "https://www.instagram.com/stories/",
            "https://www.instagram.com/stories/me/",
            "https://www.instagram.com/stories/highlights/",
            "https://www.instagram.com/stories/someone/abc/",
            "https://www.instagram.com/someone/highlights/",
            "https://www.instagram.com/s/abc",
            "https://x.com/someone",
            "https://www.facebook.com/someone",
            "https://www.facebook.com/someone/photos/",
            "https://www.facebook.com/someone/videos/",
            "https://www.facebook.com/media/set/?set=a.1015",
            "https://www.facebook.com/people/Someone/6157/",
            "https://www.facebook.com/groups/167/",
            "https://www.twitch.tv/someone",
            "https://www.twitch.tv/someone/clips",
            "https://www.twitch.tv/someone/clip/",
            "https://www.twitch.tv/videos/123456",
            "https://clips.twitch.tv/",
            "https://clips.twitch.tv/embed?clip=SomeNiceClip",
            "https://example.com/watch?v=1",
            "https://youtube.com.example.com/watch?v=1",
            "--exec=calc",
        ] {
            assert_eq!(site_of(url), None, "{url}");
        }
    }

    #[test]
    fn parses_output() {
        assert_eq!(
            parse_line("PROG|avc1|50|200|NA|1024.5"),
            Some(Event::Progress {
                audio: false,
                fraction: Some(0.25),
                bytes_per_sec: Some(1024.5),
            })
        );
        assert_eq!(
            parse_line("PROG|none|50|NA|100.0|NA"),
            Some(Event::Progress {
                audio: true,
                fraction: Some(0.5),
                bytes_per_sec: None,
            })
        );
        assert_eq!(
            parse_line("TITLE|貓 | cat"),
            Some(Event::Title("貓 | cat".into()))
        );
        assert_eq!(
            parse_line(r"FILE|C:\v\貓.mp4"),
            Some(Event::Saved(r"C:\v\貓.mp4".into()))
        );
        assert_eq!(parse_line("FILE|NA"), None);
        assert_eq!(parse_line("[youtube] Extracting URL"), None);
    }

    #[test]
    fn lists_each_quality_once_and_best_first() {
        let json = r#"[
            {"width": 48, "height": 27, "fps": 0.2, "vcodec": "none"},
            {"vcodec": "none"},
            {"width": 1280, "height": 720, "fps": 30, "vcodec": "avc1"},
            {"width": 1280, "height": 720, "fps": 59.94, "vcodec": "avc1"},
            {"width": 3840, "height": 1600, "fps": 60, "vcodec": "vp9"},
            {"width": 1280, "height": 720, "fps": 60.0, "vcodec": "vp9"}
        ]"#;
        let found: Vec<_> = parse_qualities(json)
            .unwrap()
            .iter()
            .map(|q| (q.lines(), q.fps))
            .collect();
        assert_eq!(found, [(2160, 60), (720, 60), (720, 30)]);
        let short = Quality {
            width: 1080,
            height: 1920,
            fps: 30,
        };
        assert_eq!(short.lines(), 1080);
    }

    #[test]
    fn selects_the_chosen_quality() {
        let quality = Quality {
            width: 1920,
            height: 1080,
            fps: 60,
        };
        assert!(
            format_selector(Some(quality))
                .starts_with("bv*[height=1080][fps>=59.5][fps<60.5]+ba[ext=m4a]/")
        );
    }

    #[test]
    fn names_only_jpeg_files_jpg() {
        let folder = temp_folder("names");
        for (name, start, expected) in [
            ("a [1].png", b"\xFF\xD8\xFF\xE0", "a [1].jpg"),
            ("b [2].png", b"\x89PNG", "b [2].png"),
            ("c [3].jpg", b"\xFF\xD8\xFF\xE0", "c [3].jpg"),
        ] {
            let mut path = folder.join(name);
            fs::write(&path, start).unwrap();
            name_jpeg_correctly(&mut path);
            assert_eq!(path, folder.join(expected));
            assert!(path.exists());
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_the_items_of_a_post() {
        let item = |id: &str, video, preview_url: &str| {
            Some(Item {
                id: id.into(),
                video,
                preview_url: preview_url.into(),
            })
        };
        assert_eq!(
            parse_item(
                r#"ITEM|{"id": "a-1_", "format_id": "hd", "thumbnails": [{"url": "u?stp=x_s150x150"}, {"url": "u?stp=x_p320x320_y"}, {"url": "u"}]}"#
            ),
            item("a-1_", true, "u?stp=x_p320x320_y")
        );
        assert_eq!(
            parse_item(r#"ITEM|{"id": "b", "thumbnails": [{"url": "s"}, {"url": "l"}]}"#),
            item("b", false, "l")
        );
        assert_eq!(
            parse_item("PICTURE|2|https://p/m?a|b"),
            item("2", false, "https://p/m?a|b")
        );
        assert_eq!(
            parse_item("STORY|mp4|B5-v_|https://p/a|b"),
            item("B5-v_", true, "https://p/a|b")
        );
        assert_eq!(
            parse_item("STORY|jpg|c|https://p"),
            item("c", false, "https://p")
        );
        assert_eq!(parse_item("PICTURE|') or exit('|https://p"), None);
        assert_eq!(parse_item("[info] something"), None);
    }

    #[test]
    fn asks_for_the_chosen_items_only() {
        assert_eq!(only(true, None)[2], "format_id");
        assert_eq!(
            only(false, Some(&["a-1", "b"]))[2],
            "!format_id & id ~= '^(a-1|b)$'"
        );
        let filter = |command: Command| {
            let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
            args[args.iter().position(|a| *a == "--filter").unwrap() + 1].to_owned()
        };
        let (url, folder) = ("https://e", Path::new("f"));
        assert_eq!(
            filter(pictures(Site::X, url, folder, Some(&["2", "4"]))),
            "num in (2,4,)"
        );
        assert_eq!(
            filter(pictures(Site::Facebook, url, folder, Some(&["12", "34"]))),
            "id in ('12','34',)"
        );
        assert_eq!(
            filter(stories(url, folder, Some(&["a-1", "b"]))),
            "shortcode in ('a-1','b',)"
        );
    }

    #[test]
    fn uses_the_login_only_for_stories() {
        let logs_in = |c: &Command| c.get_args().any(|a| a == "--cookies");
        let (url, folder) = ("https://e", Path::new("f"));
        assert!(logs_in(&stories(url, folder, None)));
        assert!(logs_in(&list_stories(url)));
        assert!(!logs_in(&videos(url, folder, None, true, None)));
        for site in [Site::Instagram, Site::X, Site::Facebook] {
            assert!(!logs_in(&pictures(site, url, folder, None)));
            assert!(!list_commands(site, url).iter().any(logs_in));
        }
    }

    #[test]
    fn explains_login_errors() {
        assert!(explain("ERROR: [Instagram] x: login required").starts_with("The site wants"));
        assert_eq!(explain("ERROR: [X] No video found"), "[X] No video found");
        let missing = "[instagram][error] NotFoundError: Requested user could not be found";
        assert!(explain_story(missing).contains("renew the login"));
        let over = "[instagram][error] NotFoundError: Requested story could not be found";
        assert!(explain_story(over).starts_with("There is no story"));
        assert!(explain_story("").starts_with("There is no story"));
        let program = not_installed("gallery-dl", "mikf.gallery-dl");
        assert_eq!(explain_story(&program), program);
    }

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("vid-dl-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Waits for the end and returns the saved files, the title and the result.
    fn finish(task: &Task) -> (Vec<PathBuf>, String, Result<(), String>) {
        let (mut saved, mut title) = (Vec::new(), String::new());
        loop {
            match task.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                Event::Saved(path) => saved.push(path),
                Event::Title(text) => title = text,
                Event::Done(result) => return (saved, title, result),
                _ => {}
            }
        }
    }

    /// Downloads twice, because the tools report files that exist already in another way.
    fn download_for_real(name: &str, url: &str, videos: usize, pictures: usize) {
        let folder = temp_folder(name);
        for _ in 0..2 {
            let (saved, title, result) = finish(&Task::download(url, &folder, None, None, || {}));
            println!("{title}\n{saved:#?}");
            result.unwrap();
            assert!(!title.is_empty());
            let mp4s = saved
                .iter()
                .filter(|p| p.extension().unwrap() == "mp4")
                .count();
            assert_eq!((mp4s, saved.len() - mp4s), (videos, pictures));
            for path in &saved {
                assert!(path.metadata().unwrap().len() > 10_000);
            }
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), saved.len());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Lists a post, saves only the items at the given positions, and checks their ids.
    fn choose_for_real(name: &str, url: &str, videos: usize, pictures: usize, choice: &[usize]) {
        let lister = Task::items(url, || {});
        let (mut items, mut previews, mut complete) = (Vec::new(), 0, false);
        loop {
            match lister.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                Event::Item(item) => items.push(item),
                Event::Preview(_, preview) => {
                    let [width, height] = preview.size;
                    assert_eq!(preview.rgba.len(), width * height * 4);
                    previews += 1;
                }
                Event::Listed(all) => complete = all,
                Event::Done(result) => break result.unwrap(),
                _ => {}
            }
        }
        items.sort_by_key(|item| !item.video);
        println!("{items:#?}");
        assert!(complete);
        assert_eq!(items.iter().filter(|item| item.video).count(), videos);
        assert_eq!(
            (items.len(), previews),
            (videos + pictures, videos + pictures)
        );

        let folder = temp_folder(name);
        let chosen: Vec<_> = choice.iter().map(|i| items[*i].clone()).collect();
        let task = Task::download(url, &folder, None, Some(chosen.clone()), || {});
        let (saved, _, result) = finish(&task);
        result.unwrap();
        assert_eq!(saved.len(), chosen.len());
        for item in chosen {
            // The file name ends in the id, in brackets. X counts the pictures of a post.
            let is_it = |path: &&PathBuf| {
                let name = path.file_stem().unwrap().to_str().unwrap();
                name.ends_with(&format!("[{}]", item.id))
                    || name.ends_with(&format!("_{}]", item.id))
            };
            let path = saved.iter().find(is_it).unwrap();
            assert_eq!(path.extension().unwrap() == "mp4", item.video);
        }
        fs::remove_dir_all(folder).unwrap();
    }

    // These need the network, yt-dlp and gallery-dl: cargo test -- --ignored
    #[test]
    #[ignore]
    fn chooses_instagram_pictures() {
        let url = "https://www.instagram.com/p/BoHk1haB5tM/";
        choose_for_real("pick-ig-pics", url, 0, 5, &[1, 4]);
    }

    #[test]
    #[ignore]
    fn chooses_an_instagram_video() {
        let url = "https://www.instagram.com/p/BQ0eAlwhDrw/";
        choose_for_real("pick-ig-video", url, 3, 0, &[1]);
    }

    #[test]
    #[ignore]
    fn chooses_the_picture_beside_an_x_video() {
        let url = "https://x.com/oshtru/status/1577855540407197696";
        choose_for_real("pick-x", url, 1, 1, &[1]);
    }

    #[test]
    #[ignore]
    fn chooses_facebook_pictures() {
        let url = "https://www.facebook.com/permalink.php?story_fbid=pfbid02P6zhg3UN71iAM1kiprstNfZuArXc83n5n1X842kPbsyQU6BdAUacgNsHw3LkmKasl&id=61558212601742";
        choose_for_real("pick-fb", url, 0, 18, &[2, 9]);
    }

    #[test]
    #[ignore]
    fn downloads_youtube() {
        download_for_real("yt", "https://www.youtube.com/watch?v=jNQXAC9IVRw", 1, 0);
    }

    #[test]
    #[ignore]
    fn downloads_youtube_in_the_chosen_quality() {
        let url = "https://www.youtube.com/watch?v=jNQXAC9IVRw";
        let lookup = Task::qualities(url, || {});
        let Event::Qualities(qualities) =
            lookup.events.recv_timeout(Duration::from_secs(60)).unwrap()
        else {
            panic!("no qualities");
        };
        let worst = *qualities.last().unwrap();
        assert!(worst.lines() < qualities[0].lines());

        // One after the other into the same folder: the second must not count as saved already.
        let folder = temp_folder("quality");
        for (choice, expected) in [(None, qualities[0]), (Some(worst), worst)] {
            let (saved, _, result) = finish(&Task::download(url, &folder, choice, None, || {}));
            result.unwrap();
            let probe = Command::new("ffprobe")
                .args(["-v", "error", "-select_streams", "v:0"])
                .args(["-show_entries", "stream=height", "-of", "csv=p=0"])
                .arg(&saved[0])
                .output()
                .unwrap();
            let height = String::from_utf8(probe.stdout).unwrap();
            assert_eq!(height.trim(), expected.height.to_string());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore]
    fn downloads_instagram_reel() {
        download_for_real("ig", "https://www.instagram.com/reel/Chunk8-jurw/", 1, 0);
    }

    #[test]
    #[ignore]
    fn downloads_instagram_pictures() {
        download_for_real("ig-pics", "https://www.instagram.com/p/BoHk1haB5tM/", 0, 5);
    }

    #[test]
    #[ignore]
    fn downloads_x_video_and_picture() {
        download_for_real("x", "https://x.com/oshtru/status/1577855540407197696", 1, 1);
    }

    #[test]
    #[ignore]
    fn downloads_x_pictures() {
        download_for_real(
            "x-pics",
            "https://x.com/perrypumas/status/894001459754180609",
            0,
            4,
        );
    }

    #[test]
    #[ignore]
    fn reports_a_post_without_media() {
        let folder = temp_folder("x-text");
        let task = Task::download("https://x.com/jack/status/20", &folder, None, None, || {});
        let (saved, _, result) = finish(&task);
        assert!(saved.is_empty());
        assert_eq!(
            result.unwrap_err(),
            "There is no video or picture in this post."
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore]
    fn downloads_facebook_reel() {
        download_for_real("fb", "https://www.facebook.com/reel/1195289147628387", 1, 0);
    }

    #[test]
    #[ignore]
    fn downloads_facebook_photo() {
        let url = "https://www.facebook.com/photo/?fbid=10160743390456729";
        download_for_real("fb-photo", url, 0, 1);
    }

    #[test]
    #[ignore]
    fn downloads_facebook_post_with_video() {
        let url = "https://www.facebook.com/groups/1024490957622648/permalink/1396382447100162/";
        download_for_real("fb-post", url, 1, 0);
    }

    #[test]
    #[ignore]
    fn downloads_twitch_clip() {
        let url = "https://clips.twitch.tv/FaintLightGullWholeWheat";
        download_for_real("twitch", url, 1, 0);
    }

    #[test]
    #[ignore]
    fn downloads_facebook_share_link() {
        download_for_real(
            "fb-share",
            "https://www.facebook.com/share/p/19zLsGZiE7/",
            0,
            1,
        );
    }

    #[test]
    #[ignore]
    fn dropping_stops_the_download() {
        let folder = temp_folder("drop");
        let url = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
        let download = Task::download(url, &folder, None, None, || {});
        let start = Instant::now();
        while !matches!(
            download
                .events
                .recv_timeout(Duration::from_secs(60))
                .unwrap(),
            Event::Progress { .. }
        ) {}
        println!("progress after {:?}", start.elapsed());
        download.stop();
        assert!(finish(&download).2.is_err());
        drop(download);
        let size = || -> u64 {
            std::fs::read_dir(&folder)
                .unwrap()
                .map(|f| f.unwrap().metadata().unwrap().len())
                .sum()
        };
        thread::sleep(Duration::from_secs(1));
        let before = size();
        thread::sleep(Duration::from_secs(3));
        assert_eq!(before, size(), "still downloading after drop");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
