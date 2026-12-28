#![windows_subsystem = "windows"]

mod download;

use download::{Download, Event, Site, site_of};
use eframe::egui;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const SITES: [(Site, &str, &[u8]); 3] = [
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
    (
        Site::X,
        "X",
        include_bytes!("../ref/twitter.png"),
    ),
];

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../ref/app.png"))
        .expect("bundled icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size([560.0, 320.0])
            .with_min_inner_size([420.0, 280.0]),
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

enum Status {
    Idle,
    Running { text: String, fraction: f32 },
    Done,
    Failed(String),
}

struct App {
    icons: [egui::TextureHandle; 3],
    url: String,
    folder: PathBuf,
    title: String,
    saved: Vec<PathBuf>,
    status: Status,
    download: Option<Download>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let home = std::env::var_os("USERPROFILE").unwrap_or_default();
        Self {
            icons: SITES.map(|(_, name, png)| load_icon(ctx, name, png)),
            url: String::new(),
            folder: Path::new(&home).join("Downloads"),
            title: String::new(),
            saved: Vec::new(),
            status: Status::Idle,
            download: None,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.title.clear();
        self.saved.clear();
        let ctx = ctx.clone();
        match Download::start(self.url.trim(), &self.folder, move || ctx.request_repaint()) {
            Ok(download) => {
                self.download = Some(download);
                self.status = Status::Running {
                    text: "Looking up the video…".into(),
                    fraction: 0.0,
                };
            }
            Err(e) => self.status = Status::Failed(e),
        }
    }

    fn handle(&mut self, event: Event) {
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
                    fraction: fraction.unwrap_or(0.0),
                };
            }
            Event::Processing => {
                self.status = Status::Running {
                    text: "Finishing up…".into(),
                    fraction: 1.0,
                }
            }
            Event::Saved(path) => self.saved.push(path),
            Event::Done(result) => {
                self.download = None;
                self.status = match result {
                    Ok(()) => Status::Done,
                    Err(e) => Status::Failed(e),
                };
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Some(event) = self.download.as_ref().and_then(|d| d.events.try_recv().ok()) {
            self.handle(event);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            let site = site_of(self.url.trim());
            let running = self.download.is_some();
            ui.spacing_mut().item_spacing.y = 10.0;

            ui.horizontal(|ui| {
                for ((s, name, _), icon) in SITES.iter().zip(&self.icons) {
                    let color = if site == Some(*s) {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    ui.add(
                        egui::Image::from_texture(icon)
                            .fit_to_exact_size(egui::vec2(24.0, 24.0))
                            .tint(color),
                    );
                    ui.label(egui::RichText::new(*name).size(18.0).color(color));
                    ui.add_space(8.0);
                }
            });

            let input = ui.add_enabled(
                !running,
                egui::TextEdit::singleline(&mut self.url)
                    .hint_text("Paste a YouTube, Instagram or X link")
                    .desired_width(f32::INFINITY),
            );
            let entered = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if site.is_none() && !self.url.trim().is_empty() {
                ui.label("That isn't a link to a single YouTube, Instagram or X post.");
            }

            ui.horizontal(|ui| {
                if ui.add_enabled(!running, egui::Button::new("Save to…")).clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_directory(&self.folder)
                        .pick_folder()
                {
                    self.folder = folder;
                }
                ui.add(egui::Label::new(self.folder.display().to_string()).truncate());
            });

            if running {
                if ui.button("Cancel").clicked() {
                    self.download = None;
                    self.status = Status::Idle;
                }
            } else {
                let clicked = ui
                    .add_enabled(site.is_some(), egui::Button::new("Download"))
                    .clicked();
                if clicked || (entered && site.is_some()) {
                    self.start(ui.ctx());
                }
            }

            ui.separator();
            if !self.title.is_empty() && !matches!(self.status, Status::Idle) {
                ui.add(egui::Label::new(egui::RichText::new(&self.title).strong()).truncate());
            }
            match &self.status {
                Status::Idle => {}
                Status::Running { text, fraction } => {
                    ui.label(text);
                    ui.add(egui::ProgressBar::new(*fraction).show_percentage());
                }
                Status::Done => {
                    ui.label(match self.saved.len() {
                        1 => "Saved.".to_owned(),
                        n => format!("Saved {n} videos."),
                    });
                    if let Some(path) = self.saved.last()
                        && ui.button("Show in folder").clicked()
                    {
                        // explorer needs the quotes around the path only, not the whole argument.
                        let _ = Command::new("explorer")
                            .raw_arg(format!("/select,\"{}\"", path.display()))
                            .spawn();
                    }
                }
                Status::Failed(error) => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    });
                }
            }
        });
    }
}
