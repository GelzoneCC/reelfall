//! Gives the .exe file its icon, made from `ref/app.png`.

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, imageops::FilterType};
use std::{env, error::Error, fs::File, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=ref/app.png");
    let png = image::open("ref/app.png")?;
    let frames = [16, 24, 32, 48, 64, 128, 256]
        .map(|size| {
            let small = png.resize_exact(size, size, FilterType::Lanczos3).to_rgba8();
            IcoFrame::as_png(&small, size, size, ExtendedColorType::Rgba8)
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let ico = Path::new(&env::var("OUT_DIR")?).join("app.ico");
    IcoEncoder::new(File::create(&ico)?).encode_images(&frames)?;
    winresource::WindowsResource::new()
        .set_icon(ico.to_str().ok_or("build path is not valid Unicode")?)
        .compile()?;
    Ok(())
}
