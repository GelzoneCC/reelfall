#![windows_subsystem = "windows"]

mod download;
mod log;
mod login;

use download::{Event, Item, Quality, Site, Task, may_hold_several, site_of};
use eframe::egui;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SITES: [(Site, &str, &[u8]); 5] = [
    (
        Site::YouTube,
        "YouTube",
        include_bytes!("../ref/youtube.png"),
    ),
    (
        Site::Instagram,
        "Instagram",
        include_bytes!("../ref/instagram.png"),
    ),
    (Site::X, "X", include_bytes!("../ref/twitter.png")),
    (
        Site::Facebook,
        "Facebook",
        include_bytes!("../ref/facebook.png"),
    ),
    (Site::Twitch, "Twitch", include_bytes!("../ref/twitch.png")),
];

/// The width and height of an item in the list of a post's items.
const PREVIEW_SIZE: f32 = 120.0;

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../ref/app.png"))
        .expect("bundled icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size([660.0, 600.0])
            .with_min_inner_size([580.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Video Downloader",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
}

/// The icons are solid black, so keep only their shape: white can be tinted to any color.
fn load_icon(ctx: &egui::Context, name: &str, png: &[u8]) -> egui::TextureHandle {
    let mut icon = eframe::icon_data::from_png_bytes(png).expect("bundled icon is a valid PNG");
    for pixel in icon.rgba.as_chunks_mut::<4>().0 {
        pixel[..3].fill(255);
    }
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

fn show_in_folder(path: &Path) {
    // explorer needs the quotes around the path only, not the whole argument.
    let _ = Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn describe(files: &[PathBuf]) -> String {
    let videos = files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "mp4"))
        .count();
    match (videos, files.len() - videos) {
        (videos, 0) => count(videos, "video"),
        (0, pictures) => count(pictures, "picture"),
        (videos, pictures) => {
            format!(
                "{} and {}",
                count(videos, "video"),
                count(pictures, "picture")
            )
        }
    }
}

fn quality_name(quality: Quality) -> String {
    let lines = quality.lines();
    let alias = match lines {
        4320 => " (8K)",
        2160 => " (4K)",
        1440 => " (2K)",
        _ => "",
    };
    format!("{lines}p{alias}, {} fps", quality.fps)
}

enum Status {
    /// The fraction is missing while there is no way to tell how much is left.
    Running {
        text: String,
        fraction: Option<f32>,
    },
    Done,
    Failed(String),
}

/// A download, running or finished.
struct Job {
    /// The name of the site.
    site: &'static str,
    url: String,
    folder: PathBuf,
    quality: Option<Quality>,
    items: Option<Vec<Item>>,
    title: String,
    saved: Vec<PathBuf>,
    status: Status,
    /// Missing once the download is finished.
    task: Option<Task>,
}

impl Job {
    fn start(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.title.clear();
        self.saved.clear();
        self.status = Status::Running {
            text: "Looking up the post…".into(),
            fraction: None,
        };
        self.task = Some(Task::download(
            &self.url,
            &self.folder,
            self.quality,
            self.items.clone(),
            move || ctx.request_repaint(),
        ));
    }

    /// Ends the download and returns what to log, if anything was saved.
    fn finish(&mut self, status: Status) -> Option<log::Entry> {
        self.task = None;
        self.status = status;
        (!self.saved.is_empty()).then(|| log::Entry {
            time: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            site: self.site.to_owned(),
            title: self.title.clone(),
            url: self.url.clone(),
            files: self.saved.clone(),
        })
    }

    /// Stops the download. Returns what to log, because what it saved until now still counts.
    fn stop(&mut self) -> Option<log::Entry> {
        let task = self.task.take()?;
        task.stop();
        let mut status = Status::Failed("Cancelled.".into());
        while let Ok(event) = task.events.recv_timeout(Duration::from_secs(2)) {
            match event {
                Event::Title(title) => self.title = title,
                Event::Saved(path) => self.saved.push(path),
                Event::Done(result) => {
                    if result.is_ok() {
                        status = Status::Done;
                    }
                    break;
                }
                _ => {}
            }
        }
        self.finish(status)
    }

    /// Takes in what the background work reported. Returns what to log.
    fn update(&mut self) -> Option<log::Entry> {
        while let Some(event) = self.task.as_ref().and_then(|t| t.events.try_recv().ok()) {
            match event {
                Event::Title(title) => self.title = title,
                Event::Progress {
                    audio,
                    fraction,
                    bytes_per_sec,
                } => {
                    let what = if audio { "audio" } else { "video" };
                    let speed = bytes_per_sec
                        .map(|b| format!(" at {:.1} MB/s", b / 1e6))
                        .unwrap_or_default();
                    self.status = Status::Running {
                        text: format!("Downloading {what}{speed}"),
                        fraction: Some(fraction.unwrap_or(0.0)),
                    };
                }
                Event::Processing => {
                    self.status = Status::Running {
                        text: "Finishing up…".into(),
                        fraction: Some(1.0),
                    }
                }
                Event::Pictures => {
                    self.status = Status::Running {
                        text: "Looking for pictures…".into(),
                        fraction: None,
                    }
                }
                Event::Saved(path) => self.saved.push(path),
                Event::Qualities(_) | Event::Item(_) | Event::Listed(_) | Event::Preview(..) => {}
                Event::Done(result) => {
                    return self.finish(match result {
                        Ok(()) => Status::Done,
                        Err(e) => Status::Failed(e),
                    });
                }
            }
        }
        None
    }

    /// Returns what to log, which happens here only when the download is cancelled.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<log::Entry> {
        let mut name = if self.title.is_empty() {
            self.url.clone()
        } else {
            self.title.clone()
        };
        if let Some(quality) = self.quality {
            name += &format!(" ({})", quality_name(quality));
        }
        ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate());

        if let Status::Running { text, fraction } = &self.status {
            let mut cancelled = false;
            ui.horizontal(|ui| {
                cancelled = ui.button("Cancel").clicked();
                if fraction.is_none() {
                    ui.spinner();
                }
                ui.label(text);
                if fraction.is_none() && !self.saved.is_empty() {
                    ui.label(format!("Saved so far: {}.", describe(&self.saved)));
                }
            });
            if let Some(fraction) = fraction {
                ui.add(egui::ProgressBar::new(*fraction).show_percentage());
            }
            if cancelled {
                return self.stop();
            }
            return None;
        }

        let mut again = false;
        ui.horizontal(|ui| {
            if let Some(path) = self.saved.last() {
                ui.label(format!("Saved {}.", describe(&self.saved)));
                if ui.button("Show in folder").clicked() {
                    show_in_folder(path);
                }
            }
            if matches!(self.status, Status::Failed(_)) {
                again = ui.button("Try again").clicked();
            }
        });
        if let Status::Failed(error) = &self.status {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if again {
            self.start(ui.ctx());
        }
        None
    }
}

/// An item of a post, and whether to download it.
struct Choice {
    item: Item,
    picked: bool,
    preview: Option<egui::TextureHandle>,
}

/// The tab of one site.
struct Panel {
    site: Site,
    name: &'static str,
    icon: egui::TextureHandle,
    url: String,
    lookup: Option<Task>,
    qualities: Vec<Quality>,
    /// Lines and frame rate. Kept for the next link, which may not offer it.
    wanted: Option<(u32, u32)>,
    choices: Vec<Choice>,
    /// Whether more choices may still come in.
    listing: bool,
    /// Whether the choices are known to be everything in the post.
    complete: bool,
    /// Oldest first.
    jobs: Vec<Job>,
    /// What the user pastes to log in, until it is saved.
    login: String,
    login_error: String,
}

impl Panel {
    /// The wanted quality, if this video offers it. `None` means the best.
    fn quality(&self) -> Option<Quality> {
        let mut offered = self.qualities.iter().copied();
        offered.find(|q| Some((q.lines(), q.fps)) == self.wanted)
    }

    fn picked(&self) -> usize {
        self.choices.iter().filter(|c| c.picked).count()
    }

    /// The items to download. `None` means everything in the post, known or not.
    fn items(&self) -> Option<Vec<Item>> {
        let all = self.picked() == self.choices.len();
        if all && (self.choices.is_empty() || !self.complete) {
            return None;
        }
        let picked = self.choices.iter().filter(|c| c.picked);
        Some(picked.map(|c| c.item.clone()).collect())
    }

    fn link_changed(&mut self, ctx: &egui::Context) {
        self.qualities.clear();
        self.choices.clear();
        self.listing = false;
        self.complete = false;
        self.lookup = None;
        let url = self.url.trim();
        if site_of(url) != Some(self.site) {
            return;
        }
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint();
        if self.site == Site::YouTube {
            self.lookup = Some(Task::qualities(url, wake));
        } else if may_hold_several(url) {
            self.listing = true;
            self.lookup = Some(Task::items(url, wake));
        }
    }

    /// Starts the download and makes room for the next link.
    fn start(&mut self, folder: &Path, ctx: &egui::Context) {
        let mut job = Job {
            site: self.name,
            url: self.url.trim().to_owned(),
            folder: folder.to_owned(),
            quality: self.quality(),
            items: self.items(),
            title: String::new(),
            saved: Vec::new(),
            status: Status::Done,
            task: None,
        };
        job.start(ctx);
        self.jobs.push(job);
        self.url.clear();
        self.link_changed(ctx);
    }

    /// Whether a running download already writes the files that this link would.
    fn already_running(&self) -> bool {
        let (url, quality) = (self.url.trim(), self.quality());
        let mut running = self.jobs.iter().filter(|j| j.task.is_some());
        running.any(|j| j.url == url && j.quality == quality)
    }

    /// Takes in what the background work reported. Returns what to log.
    fn update(&mut self, ctx: &egui::Context) -> Vec<log::Entry> {
        while let Some(event) = self.lookup.as_ref().and_then(|t| t.events.try_recv().ok()) {
            match event {
                Event::Qualities(qualities) => self.qualities = qualities,
                Event::Item(item) => {
                    // Instagram items come in the order of the post. On the other sites, two
                    // programs list videos and pictures at the same time.
                    let at = if item.video && self.site != Site::Instagram {
                        self.choices.iter().filter(|c| c.item.video).count()
                    } else {
                        self.choices.len()
                    };
                    let choice = Choice {
                        item,
                        picked: true,
                        preview: None,
                    };
                    self.choices.insert(at, choice);
                }
                Event::Listed(complete) => {
                    self.listing = false;
                    self.complete = complete;
                }
                Event::Preview(id, preview) => {
                    let image =
                        egui::ColorImage::from_rgba_unmultiplied(preview.size, &preview.rgba);
                    let texture = ctx.load_texture(&id, image, egui::TextureOptions::LINEAR);
                    if let Some(choice) = self.choices.iter_mut().find(|c| c.item.id == id) {
                        choice.preview = Some(texture);
                    }
                }
                Event::Done(_) => {
                    self.lookup = None;
                    self.listing = false;
                }
                _ => {}
            }
        }
        self.jobs.iter_mut().filter_map(Job::update).collect()
    }

    /// Returns what to log, which happens here only when a download is cancelled.
    fn ui(&mut self, ui: &mut egui::Ui, folder: &mut PathBuf) -> Option<log::Entry> {
        let mut entered = false;
        let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        // From the right, so that the link field gets the width that the button leaves.
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            let something = !self.url.is_empty() || self.jobs.iter().any(|j| j.task.is_none());
            if ui
                .add_enabled(something, egui::Button::new("×"))
                .on_hover_text("Clear the link and the finished downloads")
                .clicked()
            {
                self.url.clear();
                self.link_changed(ui.ctx());
                self.jobs.retain(|j| j.task.is_some());
            }
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.url)
                    // Without this, all tabs would share one undo history.
                    .id_salt(self.name)
                    .hint_text(format!("Paste a link from {}", self.name))
                    .desired_width(f32::INFINITY),
            );
            entered = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if input.changed() {
                self.link_changed(ui.ctx());
            }
        });

        let site = site_of(self.url.trim());
        let valid = site == Some(self.site);
        if !valid && !self.url.trim().is_empty() {
            ui.label(match SITES.iter().find(|(s, ..)| Some(*s) == site) {
                Some((_, other, _)) => format!("This link is from {other}. Use the {other} tab."),
                None if self.site == Site::Twitch => {
                    "That isn't a link to a single Twitch clip.".to_owned()
                }
                None => format!("That isn't a link to a single {} post.", self.name),
            });
        }

        if self.site == Site::YouTube && valid {
            self.quality_ui(ui);
        }

        ui.horizontal(|ui| {
            if ui.button("Save to…").clicked()
                && let Some(chosen) = rfd::FileDialog::new().set_directory(&folder).pick_folder()
            {
                *folder = chosen;
            }
            ui.add(egui::Label::new(folder.display().to_string()).truncate());
        });

        if self.site == Site::Instagram {
            self.login_ui(ui);
        }

        let (picked, all) = (self.picked(), self.choices.len());
        // Until the lookup is done, it is unknown whether the wanted quality exists, and
        // which items are left besides the ones that are not picked.
        let unknown = if self.site == Site::YouTube {
            self.lookup.is_some() && self.wanted.is_some()
        } else {
            self.listing && picked < all
        };
        let doubled = self.already_running();
        let ready = valid && !unknown && !doubled && (picked > 0 || all == 0);
        let mut clicked = false;
        ui.horizontal(|ui| {
            let text = if all > 1 && !(self.listing && picked == all) {
                format!("Download {picked} of {all}")
            } else {
                "Download".to_owned()
            };
            clicked = ui.add_enabled(ready, egui::Button::new(text)).clicked();
            if doubled {
                ui.label("This is downloading already.");
            }
            self.choice_buttons_ui(ui);
        });
        if ready && (clicked || entered) {
            self.start(folder, ui.ctx());
        }

        ui.separator();
        let entry = self.jobs_ui(ui);
        self.choices_ui(ui);
        entry
    }

    fn login_ui(&mut self, ui: &mut egui::Ui) {
        let path = login::default_path();
        let saved = path.exists();
        ui.horizontal(|ui| {
            ui.label("Login for stories");
            let hint = if saved {
                "Saved. Paste a new sessionid to replace it"
            } else {
                "Paste your sessionid from Chrome"
            };
            ui.add(
                egui::TextEdit::singleline(&mut self.login)
                    .id_salt("login")
                    .password(true)
                    .hint_text(hint)
                    .desired_width(280.0),
            );
            let entered = !self.login.trim().is_empty();
            if ui.add_enabled(entered, egui::Button::new("Save")).clicked() {
                self.save_login(&path, ui.ctx());
            }
            if saved && ui.button("Remove").clicked() {
                self.login_error = std::fs::remove_file(&path)
                    .err()
                    .map_or(String::new(), |e| {
                        format!("Could not remove the login: {e}")
                    });
            }
        });
        if !self.login_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.login_error);
        }
    }

    fn save_login(&mut self, path: &Path, ctx: &egui::Context) {
        let Some(id) = login::session_id(&self.login) else {
            self.login_error = "This is not a sessionid. It starts with a number, followed by \
                                \"%3A\" and more."
                .into();
            return;
        };
        if let Err(e) = login::save(path, id) {
            self.login_error = format!("Could not save the login: {e}");
            return;
        }
        self.login.clear();
        self.login_error.clear();
        // The stories behind the link may be visible now.
        if self.choices.is_empty() {
            self.link_changed(ctx);
        }
    }

    /// Shows the downloads, newest first. Returns what to log.
    fn jobs_ui(&mut self, ui: &mut egui::Ui) -> Option<log::Entry> {
        let mut entry = None;
        // Leave room for the previews of the next post.
        let share = if self.choices.len() > 1 { 0.4 } else { 1.0 };
        egui::ScrollArea::vertical()
            .id_salt("jobs")
            .auto_shrink([false, true])
            .max_height(ui.available_height() * share)
            .show(ui, |ui| {
                for job in self.jobs.iter_mut().rev() {
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        entry = entry.take().or(job.ui(ui));
                    });
                }
            });
        entry
    }

    fn choice_buttons_ui(&mut self, ui: &mut egui::Ui) {
        if self.choices.len() > 1 {
            for (text, picked) in [("All", true), ("None", false)] {
                if ui.button(text).clicked() {
                    self.choices.iter_mut().for_each(|c| c.picked = picked);
                }
            }
        }
        if self.listing {
            ui.spinner();
            ui.label(match self.choices.len() {
                0 => "Looking what is in this post…".to_owned(),
                n => format!("Looking what is in this post… {n} found"),
            });
        } else if self.lookup.is_none()
            && !self.complete
            && self.choices.is_empty()
            && site_of(self.url.trim()) == Some(self.site)
            && may_hold_several(self.url.trim())
        {
            ui.label("Could not look into this post. Download tries to save everything in it.");
        }
    }

    /// Shows what is in the post, if there is something to choose.
    fn choices_ui(&mut self, ui: &mut egui::Ui) {
        if self.choices.len() < 2 {
            return;
        }
        let loading = self.lookup.is_some();
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (PREVIEW_SIZE + gap)).floor() as usize;
        let size = egui::Vec2::splat(PREVIEW_SIZE);
        let grid = egui::ScrollArea::vertical()
            .id_salt("choices")
            .auto_shrink(false);
        grid.show(ui, |ui| {
            for (row, choices) in self.choices.chunks_mut(columns.max(1)).enumerate() {
                ui.horizontal(|ui| {
                    for (column, choice) in choices.iter_mut().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(PREVIEW_SIZE);
                            if let Some(preview) = &choice.preview {
                                let alpha = if choice.picked { 255 } else { 60 };
                                let image = egui::Image::from_texture(preview)
                                    .fit_to_exact_size(size)
                                    .tint(egui::Color32::from_white_alpha(alpha))
                                    .sense(egui::Sense::click());
                                // The box keeps the checkboxes of a row on one line.
                                let place = ui.allocate_space(size).1;
                                if ui.put(place, image).clicked() {
                                    choice.picked = !choice.picked;
                                }
                            } else if loading {
                                ui.add_sized(size, egui::Spinner::new());
                            } else {
                                ui.add_sized(size, egui::Label::new("No preview"));
                            }
                            let number = row * columns.max(1) + column + 1;
                            let kind = if choice.item.video {
                                "Video"
                            } else {
                                "Picture"
                            };
                            ui.checkbox(&mut choice.picked, format!("{number}. {kind}"));
                        });
                    }
                });
            }
        });
    }

    fn quality_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Quality");
            if self.lookup.is_some() {
                ui.spinner();
                ui.label("Looking up what this video offers…");
                return;
            }
            if self.qualities.is_empty() {
                ui.label("Could not look up the choices. You get the best one.");
                return;
            }
            let best = format!("Best: {}", quality_name(self.qualities[0]));
            let mut choice = self.quality().map(|q| (q.lines(), q.fps));
            let before = choice;
            egui::ComboBox::from_id_salt("quality")
                .width(200.0)
                .selected_text(self.quality().map_or(best.clone(), quality_name))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, None, best);
                    for q in &self.qualities {
                        let value = Some((q.lines(), q.fps));
                        ui.selectable_value(&mut choice, value, quality_name(*q));
                    }
                });
            if choice != before {
                self.wanted = choice;
            }
        });
    }
}

struct App {
    panels: [Panel; 5],
    /// The open tab: a panel, or the log when `None`.
    open: Option<usize>,
    folder: PathBuf,
    log_path: PathBuf,
    /// Oldest first, like the file.
    log: Vec<log::Entry>,
    log_error: Option<String>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let home = std::env::var_os("USERPROFILE").unwrap_or_default();
        let log_path = log::default_path();
        Self {
            panels: SITES.map(|(site, name, png)| Panel {
                site,
                name,
                icon: load_icon(ctx, name, png),
                url: String::new(),
                lookup: None,
                qualities: Vec::new(),
                wanted: None,
                choices: Vec::new(),
                listing: false,
                complete: false,
                jobs: Vec::new(),
                login: String::new(),
                login_error: String::new(),
            }),
            open: Some(0),
            folder: Path::new(&home).join("Downloads"),
            log: log::load(&log_path),
            log_path,
            log_error: None,
        }
    }

    fn record(&mut self, entry: log::Entry) {
        if let Err(e) = log::append(&self.log_path, &entry) {
            self.log_error = Some(format!(
                "Could not write to {}: {e}",
                self.log_path.display()
            ));
        }
        self.log.push(entry);
    }

    fn tabs_ui(&mut self, ui: &mut egui::Ui) {
        let tab = |ui: &mut egui::Ui, icon: Option<&egui::TextureHandle>, name, selected| {
            let color = if selected {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            let text = egui::RichText::new(name).size(16.0).color(color);
            let button = match icon {
                Some(icon) => {
                    let image = egui::Image::from_texture(icon)
                        .fit_to_exact_size(egui::Vec2::splat(20.0))
                        .tint(color);
                    egui::Button::image_and_text(image, text)
                }
                None => egui::Button::new(text),
            };
            ui.add(button.selected(selected).frame_when_inactive(false))
                .clicked()
        };
        ui.horizontal(|ui| {
            for (i, panel) in self.panels.iter().enumerate() {
                if tab(ui, Some(&panel.icon), panel.name, self.open == Some(i)) {
                    self.open = Some(i);
                }
            }
            if tab(ui, None, "Log", self.open.is_none()) {
                self.open = None;
            }
        });
    }

    fn log_ui(&self, ui: &mut egui::Ui) {
        if self.log.is_empty() {
            ui.label("Nothing downloaded yet.");
            return;
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            self.log.len(),
            |ui, rows| {
                for entry in self.log.iter().rev().skip(rows.start).take(rows.len()) {
                    ui.horizontal(|ui| {
                        if let Some(path) = entry.files.last()
                            && ui.button("Show in folder").clicked()
                        {
                            show_in_folder(path);
                        }
                        if ui.button("Copy link").clicked() {
                            ui.ctx().copy_text(entry.url.clone());
                        }
                        ui.weak(&entry.time);
                        ui.label(&entry.site);
                        ui.weak(describe(&entry.files));
                        ui.add(egui::Label::new(&entry.title).truncate());
                    });
                }
            },
        );
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for i in 0..self.panels.len() {
            for entry in self.panels[i].update(ctx) {
                self.record(entry);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            self.tabs_ui(ui);
            ui.separator();
            if let Some(error) = &self.log_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            match self.open {
                Some(i) => {
                    if let Some(entry) = self.panels[i].ui(ui, &mut self.folder) {
                        self.record(entry);
                    }
                }
                None => self.log_ui(ui),
            }
        });
    }

    /// Closing the window stops the downloads. What they saved until then still counts.
    fn on_exit(&mut self) {
        let jobs = self.panels.iter_mut().flat_map(|p| &mut p.jobs);
        let entries: Vec<_> = jobs.filter_map(Job::stop).collect();
        entries.into_iter().for_each(|entry| self.record(entry));
    }
}
