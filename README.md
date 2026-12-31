# Reelfall

A Windows app that saves the videos and pictures from a YouTube, Instagram, X or Facebook post, and Twitch clips. Paste the link and press Download. Public posts need no login; Instagram stories do.

- [For users](#for-users): setting up, saving a post, and what to do when it fails
- [For developers](#for-developers): building, testing, and how the code is laid out

## For users

### Set up

The app uses four free tools: yt-dlp, ffmpeg, Deno and gallery-dl. Install them once with these commands in a terminal. The first one installs three of them:

```powershell
winget install yt-dlp.yt-dlp
winget install mikf.gallery-dl
```

gallery-dl is only for pictures from X and Facebook, and for Instagram stories. Everything else works without it.

Then download the zip from the [releases](https://github.com/GelzoneCC/reelfall/releases), unpack it, and double-click `reelfall.exe`. Windows may warn you, because the app is not signed: choose **More info**, then **Run anyway**. The app itself needs no installation.

It is made for 64-bit Windows 11. If it does not start on another PC, install Microsoft's [Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe).

### Set up Instagram stories

Instagram shows stories only to people who are logged in, so the app needs your login. Chrome does not let other programs read it, but you can copy it yourself:

1. In Chrome, open [instagram.com](https://www.instagram.com/) and log in.
2. Press F12 and choose **Application** at the top. It may be behind **»**.
3. On the left, open **Cookies** and click **https://www.instagram.com**.
4. Double-click the value next to **sessionid** and copy it.
5. In the app, open the Instagram tab, paste it into **Login for stories**, and press **Save**.

**Keep this value to yourself.** Whoever has it can use your account without your password. The app sends it only to Instagram, and only for stories. It keeps the value in `%APPDATA%\reelfall\instagram-cookies.txt` until you press **Remove**.

The login ends when you log out of Instagram in Chrome. Then log in again and paste the new value. If anyone else ever gets the value, log out in Chrome to make it useless.

Instagram may flag an account that it takes for a robot, so save a few stories at a time. You can use a second account instead, but you then get only the stories which that account may see.

### Save a post

1. Open the tab of the site and paste the link to a post. **×** clears it again, and removes finished downloads from the list.
2. For YouTube, choose a **Quality**. The list shows what this video offers, and the best one is chosen already.
3. When a post on another site holds several videos or pictures, they appear with previews. Untick what you do not want, or press **None** and tick what you want. A large Facebook post takes a while to list.
4. To save somewhere other than your Downloads folder, press **Save to…**. The choice lasts until you close the app.
5. Press **Download**, or Enter. The link field is empty again, so you can start the next one right away, in this tab or another. Each download shows its own progress.
6. When it is done, **Show in folder** opens the folder with the file selected.

**Cancel** stops a download, and **Try again** restarts it. A cancelled download can leave an unfinished file: one ending in `.part`, or an empty picture. You can delete it.

Several downloads share your internet connection, so each one gets slower. A few at a time is a good number.

The **Log** tab lists everything you have saved, newest first. It is kept in `%APPDATA%\reelfall\log.jsonl`; delete that file to empty it.

### Which links work

| Site | Works | Saves | Does not work |
|---|---|---|---|
| YouTube | Videos, Shorts and live links | Video | Channels and playlists |
| Instagram | Posts, reels, stories and highlights | Videos and pictures | Profiles |
| X | Posts, also with old `twitter.com` links | Videos and pictures | Profiles |
| Facebook | Posts, reels, videos, photos and share links | Videos and pictures | Profiles, albums and stories |
| Twitch | Clips | Video | Channels, live streams and full recordings |

Facebook gives some pictures only in a smaller size to visitors without a login. Private posts and copy-protected videos do not work on any site.

A link to a story, such as `instagram.com/stories/name/123…`, saves that one story. Remove the number at the end to see all current stories of that person and choose. Reading stories takes a while, because the app pauses between its requests to Instagram.

### When it fails

| What you see | What to do |
|---|---|
| "yt-dlp was not found" or "gallery-dl was not found" | Install the tools as above, then start the app again. If you start it from a terminal, open a new terminal first. |
| "The site wants a login" | The post may be private or age-restricted, or the site may be limiting visitors without a login. For a public post, try again later. |
| "Instagram did not show this story" | [Set up Instagram stories](#set-up-instagram-stories). If you did, your login may have expired: paste a new one. |
| "Instagram shows stories only to people who are logged in" | [Set up Instagram stories](#set-up-instagram-stories). |
| "There is no story here now" | The story is over. Stories disappear after 24 hours, unless they are in a highlight. |
| A saved Twitch clip has sound but no picture, or does not open | Twitch offers some clips only in the HEVC format. Install Microsoft's HEVC Video Extensions from the Microsoft Store, or use a player that has HEVC built in, such as [VLC](https://www.videolan.org/vlc/). |
| Another error, on a link that should work | The site may have changed. Run `winget upgrade yt-dlp.yt-dlp` and `winget upgrade mikf.gallery-dl`, and try again. |

### Good to know

Copyright applies to what you save, and the sites' own terms restrict downloading. Save only what you have the right to, and ask the owner before you share it.

## For developers

The app is written in Rust with [eframe](https://github.com/emilk/egui). It runs [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [gallery-dl](https://github.com/mikf/gallery-dl) in the background and reads their output, so it does not read any site itself ([DOWNLOADER-001](.ai/decisions/DOWNLOADER-001-run-yt-dlp-as-a-child-process.md), [DOWNLOADER-003](.ai/decisions/DOWNLOADER-003-save-pictures-with-gallery-dl.md), [DOWNLOADER-004](.ai/decisions/DOWNLOADER-004-read-stories-with-a-pasted-login.md)).

### Build

You need Windows 11, [Rust](https://rustup.rs) 1.96 or newer, and the [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with "Desktop development with C++". The first build takes a few minutes.

| Task | Command |
|---|---|
| Run | `cargo run` |
| Build the finished app | `cargo build --release` |
| Test, without the network | `cargo test` |
| Test with real downloads | `cargo test -- --ignored` |
| Lint | `cargo clippy --all-targets` |

The finished app is `target\release\reelfall.exe`.

The tests with real downloads need the four tools and use public posts. If one fails, first check that its post still exists. Stories have no such test, because they need an account. The window has no automated tests, so try a change there by hand.

### Layout

| Path | What is in it |
|---|---|
| `src/download.rs` | Checks links, runs the tools and reads their output. Most tests are here too. |
| `src/log.rs` | Keeps the list of finished downloads |
| `src/login.rs` | Keeps the Instagram login for stories |
| `src/main.rs` | The window |
| `build.rs` | Makes the icon of the `.exe` from `ref/app.png` |
| `ref/` | The icons. The PNGs are built into the app, so keep their names. They are copies of the SVGs, and `app.svg` combines `video.svg` and `download-cloud.svg`. |
| `.ai/` | Project records: spec, decisions, and a record of each piece of work |

### Before you change something

Read the [spec](.ai/specs/downloader.md) first. [AGENTS.md](AGENTS.md) says which records to update afterwards, and the [changelog](CHANGELOG.md) tells users what changed.

### Licences

The code is under the [MIT licence](LICENSE). The other parts have licences of their own:

- **Icons in `ref/`:** from [Feather](https://feathericons.com/), under the MIT licence; the app icon combines two of them. Keep [the licence text](ref/feather-LICENSE.txt) with every copy of the project or the app. It covers the drawings only: the logos of the sites are trademarks of their owners, and this app has no connection to them.
- Rust libraries from crates.io, listed in `Cargo.lock`
