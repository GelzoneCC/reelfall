# Video Downloader

A Windows app that saves the videos and pictures from a YouTube, Instagram, X or Facebook post. Paste the link and press Download. Public posts need no login.

- [For users](#for-users): setting up, saving a post, and what to do when it fails
- [For developers](#for-developers): building, testing, and how the code is laid out

## For users

### Set up

The app uses four free tools: yt-dlp, ffmpeg, Deno and gallery-dl. Install them once with these commands in a terminal. The first one installs three of them:

```powershell
winget install yt-dlp.yt-dlp
winget install mikf.gallery-dl
```

gallery-dl is only for pictures from X and Facebook. Everything else works without it.

Then double-click `vid-downloader.exe`. The app itself needs no installation.

It is made for 64-bit Windows 11. If it does not start on another PC, install Microsoft's [Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe).

### Save a post

1. Open the tab of the site and paste the link to a post. **×** clears it again, and removes finished downloads from the list.
2. For YouTube, choose a **Quality**. The list shows what this video offers, and the best one is chosen already.
3. When a post on another site holds several videos or pictures, they appear with previews. Untick what you do not want, or press **None** and tick what you want. A large Facebook post takes a while to list.
4. To save somewhere other than your Downloads folder, press **Save to…**. The choice lasts until you close the app.
5. Press **Download**, or Enter. The link field is empty again, so you can start the next one right away, in this tab or another. Each download shows its own progress.
6. When it is done, **Show in folder** opens the folder with the file selected.

**Cancel** stops a download, and **Try again** restarts it. A cancelled download can leave an unfinished file: one ending in `.part`, or an empty picture. You can delete it.

Several downloads share your internet connection, so each one gets slower. A few at a time is a good number.

The **Log** tab lists everything you have saved, newest first. It is kept in `%APPDATA%\vid-downloader\log.jsonl`; delete that file to empty it.

### Which links work

| Site | Works | Saves | Does not work |
|---|---|---|---|
| YouTube | Videos, Shorts and live links | Video | Channels and playlists |
| Instagram | Posts and reels | Videos and pictures | Profiles and stories |
| X | Posts, also with old `twitter.com` links | Videos and pictures | Profiles |
| Facebook | Posts, reels, videos, photos and share links | Videos and pictures | Profiles, albums and stories |

Facebook gives some pictures only in a smaller size to visitors without a login. Private posts and copy-protected videos do not work on any site.

### When it fails

| What you see | What to do |
|---|---|
| "yt-dlp was not found" or "gallery-dl was not found" | Install the tools as above, then start the app again. If you start it from a terminal, open a new terminal first. |
| "The site wants a login" | The post may be private or age-restricted, or the site may be limiting visitors without a login. For a public post, try again later. |
| Another error, on a link that should work | The site may have changed. Run `winget upgrade yt-dlp.yt-dlp` and `winget upgrade mikf.gallery-dl`, and try again. |

### Good to know

Copyright applies to what you save, and the sites' own terms restrict downloading. Save only what you have the right to, and ask the owner before you share it.

## For developers

The app is written in Rust with [eframe](https://github.com/emilk/egui). It runs [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [gallery-dl](https://github.com/mikf/gallery-dl) in the background and reads their output, so it does not read any site itself ([DOWNLOADER-001](.ai/decisions/DOWNLOADER-001-run-yt-dlp-as-a-child-process.md), [DOWNLOADER-003](.ai/decisions/DOWNLOADER-003-save-pictures-with-gallery-dl.md)).

### Build

You need Windows 11, [Rust](https://rustup.rs) 1.96 or newer, and the [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with "Desktop development with C++". The first build takes a few minutes.

| Task | Command |
|---|---|
| Run | `cargo run` |
| Build the finished app | `cargo build --release` |
| Test, without the network | `cargo test` |
| Test with real downloads | `cargo test -- --ignored` |
| Lint | `cargo clippy --all-targets` |

The finished app is `target\release\vid-downloader.exe`.

The tests with real downloads need the four tools and use public posts. If one fails, first check that its post still exists. The window has no automated tests, so try a change there by hand.

### Layout

| Path | What is in it |
|---|---|
| `src/download.rs` | Checks links, runs the tools and reads their output. Most tests are here too. |
| `src/log.rs` | Keeps the list of finished downloads |
| `src/main.rs` | The window |
| `build.rs` | Makes the icon of the `.exe` from `ref/app.png` |
| `ref/` | The icons. They are built into the app, so keep their names. |
| `.ai/` | Project records: spec, decisions, and a record of each piece of work |

### Before you change something

Read the [spec](.ai/specs/downloader.md) first. [AGENTS.md](AGENTS.md) says which records to update afterwards, and the [changelog](CHANGELOG.md) tells users what changed.

### Licences

The code is under the [MIT licence](LICENSE). The icons in `ref/` are not: they keep the terms of the sites they come from.

- **App icon:** designed by [Magnific](https://www.magnific.com/icons)
- **YouTube, Instagram, Twitter and Facebook icons:** from [Flaticon](https://www.flaticon.com/). The logos are trademarks of their owners, and this app has no connection to them.
- Rust libraries from crates.io, listed in `Cargo.lock`
