//! Keeps the user's Instagram login, which stories need.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn default_path() -> PathBuf {
    let app_data = std::env::var_os("APPDATA").unwrap_or_default();
    Path::new(&app_data)
        .join("vid-downloader")
        .join("instagram-cookies.txt")
}

/// Finds the value of Instagram's `sessionid` cookie in what the user pasted, which may be the
/// whole row from the browser. It starts with the number of the account.
pub fn session_id(pasted: &str) -> Option<&str> {
    pasted
        .split(|c: char| c.is_whitespace() || c == ';' || c == '=')
        .find(|word| {
            word.split_once("%3A").is_some_and(|(account, rest)| {
                let number = !account.is_empty() && account.chars().all(|c| c.is_ascii_digit());
                number && !rest.is_empty()
            })
        })
}

/// Writes the login as a cookie file, which is what gallery-dl reads.
pub fn save(path: &Path, session_id: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let cookie = format!(".instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\t{session_id}\n");
    fs::write(path, format!("# Netscape HTTP Cookie File\n{cookie}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_session_id() {
        let id = "14313336321%3AsabDFvuA-_%3A31%3AAYc";
        for pasted in [
            id.to_owned(),
            format!("  {id}\n"),
            format!("sessionid={id}; mid=a"),
            format!("sessionid\t{id}\t.instagram.com\t/\t2027-12-31T08:00:00.000Z\t80\t✓"),
        ] {
            assert_eq!(session_id(&pasted), Some(id), "{pasted}");
        }
        for other in ["", "sessionid", "abc%3Adef", "%3Adef", "123%3A", "123456"] {
            assert_eq!(session_id(other), None, "{other}");
        }
    }

    #[test]
    fn saves_a_cookie_file() {
        let folder = std::env::temp_dir().join(format!("vid-dl-login-{}", std::process::id()));
        let path = folder.join("new").join("login.txt");
        save(&path, "1%3Aa").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\t1%3Aa\n"
        );
        fs::remove_dir_all(folder).unwrap();
    }
}
