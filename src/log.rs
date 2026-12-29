//! Keeps a record of finished downloads, one JSON object per line.

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub time: String,
    pub site: String,
    pub title: String,
    pub url: String,
    pub files: Vec<PathBuf>,
}

pub fn default_path() -> PathBuf {
    let app_data = std::env::var_os("APPDATA").unwrap_or_default();
    Path::new(&app_data)
        .join("vid-downloader")
        .join("log.jsonl")
}

/// Oldest first. A missing file is an empty log, and a damaged line is left out.
pub fn load(path: &Path) -> Vec<Entry> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub fn append(path: &Path, entry: &Entry) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let line = serde_json::to_string(entry)? + "\n";
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_added() {
        let folder = std::env::temp_dir().join(format!("vid-dl-log-{}", std::process::id()));
        let path = folder.join("new").join("log.jsonl");
        assert_eq!(load(&path), []);

        let entry = Entry {
            time: "2026-12-29 21:00".into(),
            site: "Facebook".into(),
            title: "貓 \"quoted\"\nsecond line".into(),
            url: "https://www.facebook.com/reel/1".into(),
            files: vec![r"C:\v\貓.mp4".into()],
        };
        append(&path, &entry).unwrap();
        fs::write(&path, fs::read_to_string(&path).unwrap() + "damaged\n").unwrap();
        append(&path, &entry).unwrap();
        assert_eq!(load(&path), [entry.clone(), entry]);
        fs::remove_dir_all(folder).unwrap();
    }
}
