//! Runs yt-dlp as a child process and turns its output into [`Event`]s.

use std::io::{self, BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Site {
    YouTube,
    Instagram,
    X,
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
    Saved(PathBuf),
    Done(Result<(), String>),
}

/// Recognizes links to a single post. Channels, profiles and playlists return
/// `None`, because yt-dlp would download everything in them.
pub fn site_of(url: &str) -> Option<Site> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.split('#').next()?;
    let (location, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = location.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let has_post = |kinds: &[&str]| segments.windows(2).any(|w| kinds.contains(&w[0]));

    match host.as_str() {
        "youtu.be" if !segments.is_empty() => Some(Site::YouTube),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
            if has_post(&["shorts", "live"])
                || (segments == ["watch"] && query.split('&').any(|q| q.starts_with("v="))) =>
        {
            Some(Site::YouTube)
        }
        "instagram.com" | "www.instagram.com" if has_post(&["p", "reel", "reels", "tv"]) => {
            Some(Site::Instagram)
        }
        "x.com" | "www.x.com" | "mobile.x.com" | "twitter.com" | "www.twitter.com"
        | "mobile.twitter.com"
            if has_post(&["status"]) =>
        {
            Some(Site::X)
        }
        _ => None,
    }
}

/// A running download. Dropping it stops yt-dlp.
pub struct Download {
    pid: u32,
    worker: JoinHandle<()>,
    pub events: Receiver<Event>,
}

impl Download {
    /// `wake` is called after every event so the UI can repaint.
    pub fn start(
        url: &str,
        folder: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let mut child = Command::new("yt-dlp")
            .args(["--ignore-config", "--encoding", "utf-8", "--no-playlist"])
            // Best video; AAC audio when offered, because Opus in MP4 plays in fewer apps.
            .args(["--format", "bv*+ba[ext=m4a]/bv*+ba/b"])
            .args(["--merge-output-format", "mp4", "--remux-video", "mp4"])
            .args(["--output", "%(title).150B [%(id)s].%(ext)s"])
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
            .args(["--", url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => "yt-dlp was not found. Install it by running \
                     \"winget install yt-dlp.yt-dlp\" in a terminal, then restart this app."
                    .to_owned(),
                _ => format!("Could not start yt-dlp: {e}"),
            })?;

        let pid = child.id();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let (tx, events) = mpsc::channel();

        let worker = thread::spawn(move || {
            let errors = thread::spawn(move || {
                lines(stderr)
                    .filter(|l| l.starts_with("ERROR:"))
                    .last()
                    .unwrap_or_default()
            });
            // Send errors only mean the UI has dropped this download.
            for event in lines(stdout).filter_map(|l| parse_line(&l)) {
                let _ = tx.send(event);
                wake();
            }
            let error = errors.join().unwrap_or_default();
            let result = match child.wait() {
                Ok(status) if status.success() => Ok(()),
                Ok(status) if error.is_empty() => Err(format!("yt-dlp failed ({status}).")),
                Ok(_) => Err(explain(&error)),
                Err(e) => Err(format!("Lost track of yt-dlp: {e}")),
            };
            let _ = tx.send(Event::Done(result));
            wake();
        });

        Ok(Self {
            pid,
            worker,
            events,
        })
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if !self.worker.is_finished() {
            // yt-dlp.exe runs its real work in a child process, so stop the whole tree.
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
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
        "FILE" => Some(Event::Saved(rest.into())),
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
        for (url, site) in [
            ("https://www.youtube.com/watch?v=jNQXAC9IVRw", Site::YouTube),
            ("https://www.youtube.com/watch?list=PL1&v=jNQXAC9IVRw", Site::YouTube),
            ("https://youtu.be/jNQXAC9IVRw?si=abc", Site::YouTube),
            ("https://youtube.com/shorts/abc123", Site::YouTube),
            ("https://www.instagram.com/reel/Chunk8-jurw/", Site::Instagram),
            ("https://www.instagram.com/someone/p/BQ0eAlwhDrw/?img_index=1", Site::Instagram),
            ("https://x.com/oshtru/status/1577855540407197696", Site::X),
            ("https://twitter.com/i/status/1577855540407197696#m", Site::X),
        ] {
            assert_eq!(site_of(url), Some(site), "{url}");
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
            "https://x.com/someone",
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
        assert_eq!(parse_line("[youtube] Extracting URL"), None);
    }

    #[test]
    fn explains_login_errors() {
        assert!(explain("ERROR: [Instagram] x: login required").starts_with("The site wants"));
        assert_eq!(explain("ERROR: [X] No video found"), "[X] No video found");
    }

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("vid-dl-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn download_for_real(name: &str, url: &str) {
        let folder = temp_folder(name);
        let download = Download::start(url, &folder, || {}).unwrap();
        let mut saved = Vec::new();
        let mut progressed = false;
        loop {
            match download.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                Event::Saved(path) => saved.push(path),
                Event::Progress { .. } => progressed = true,
                Event::Done(result) => break result.unwrap(),
                _ => {}
            }
        }
        assert!(progressed);
        assert!(!saved.is_empty());
        for path in &saved {
            println!("{}", path.display());
            assert_eq!(path.extension().unwrap(), "mp4");
            assert!(path.metadata().unwrap().len() > 10_000);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    // These need the network and yt-dlp: cargo test -- --ignored
    #[test]
    #[ignore]
    fn downloads_youtube() {
        download_for_real("yt", "https://www.youtube.com/watch?v=jNQXAC9IVRw");
    }

    #[test]
    #[ignore]
    fn downloads_instagram() {
        download_for_real("ig", "https://www.instagram.com/reel/Chunk8-jurw/");
    }

    #[test]
    #[ignore]
    fn downloads_x() {
        download_for_real("x", "https://x.com/oshtru/status/1577855540407197696");
    }

    #[test]
    #[ignore]
    fn dropping_stops_the_download() {
        let folder = temp_folder("drop");
        let url = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
        let download = Download::start(url, &folder, || {}).unwrap();
        let start = Instant::now();
        while !matches!(
            download.events.recv_timeout(Duration::from_secs(60)).unwrap(),
            Event::Progress { .. }
        ) {}
        println!("progress after {:?}", start.elapsed());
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
