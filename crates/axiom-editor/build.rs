//! Makes the editor's icons from `Logo.png` at the repository root: the
//! window icon, the Windows executable's icon and the shortcut images. The
//! logo is recognized by its content (PNG, WebP or JPEG) and centered on a
//! transparent square, so replacing the file is all it takes to change it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "desktop")]
    icons::build();
}

#[cfg(feature = "desktop")]
mod icons {
    use image::imageops::{resize, FilterType};
    use image::{Rgba32FImage, RgbaImage};
    use std::path::{Path, PathBuf};

    /// Largest first: each size is made from the one before it.
    const SIZES: [u32; 7] = [512, 256, 128, 64, 48, 32, 16];

    pub fn build() {
        let logo = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"))
            .join("../../Logo.png");
        println!("cargo:rerun-if-changed={}", logo.display());
        let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets it"));
        let mut pngs = Vec::new();
        let mut image = square(&logo);
        for size in SIZES {
            image = resize(&image, size, size, FilterType::CatmullRom);
            let icon = straight(&image);
            let mut png = Vec::new();
            icon.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .expect("encode icon");
            write(&out.join(format!("icon-{size}.png")), &png);
            write(&out.join(format!("icon-{size}.rgba")), icon.as_raw());
            pngs.push((size, png, icon));
        }
        let png = |size: u32| -> &[u8] {
            &pngs
                .iter()
                .find(|(known, _, _)| *known == size)
                .expect("listed")
                .1
        };
        write(&out.join("icon.icns"), &icns(&png));
        let ico = out.join("icon.ico");
        let frames: Vec<(u32, Vec<u8>)> = pngs
            .iter()
            .rev()
            .filter(|(size, _, _)| *size <= 256)
            .map(|(size, png, icon)| {
                // Parts of Windows read PNG only at the full 256 pixels.
                let data = if *size == 256 { png.clone() } else { dib(icon) };
                (*size, data)
            })
            .collect();
        write(&ico, &icon_file(&frames));
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            embed(&ico);
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }

    /// The logo centered on a transparent square, colours multiplied by
    /// alpha so that scaling does not bleed the transparent ones in.
    fn square(path: &Path) -> Rgba32FImage {
        let logo = image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .map_err(image::ImageError::from)
            .and_then(|reader| reader.decode())
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
            .to_rgba32f();
        let side = logo.width().max(logo.height());
        let (left, top) = ((side - logo.width()) / 2, (side - logo.height()) / 2);
        let mut out = Rgba32FImage::new(side, side);
        for (x, y, pixel) in logo.enumerate_pixels() {
            let [r, g, b, a] = pixel.0;
            out.put_pixel(x + left, y + top, image::Rgba([r * a, g * a, b * a, a]));
        }
        out
    }

    fn straight(image: &Rgba32FImage) -> RgbaImage {
        RgbaImage::from_fn(image.width(), image.height(), |x, y| {
            let [r, g, b, a] = image.get_pixel(x, y).0;
            let a = a.clamp(0.0, 1.0);
            let color = |v: f32| (v / a.max(1e-6)).clamp(0.0, 1.0);
            let byte = |v: f32| (v * 255.0).round() as u8;
            image::Rgba(if byte(a) == 0 {
                [0; 4]
            } else {
                [byte(color(r)), byte(color(g)), byte(color(b)), byte(a)]
            })
        })
    }

    /// A Windows icon file of images under their sizes.
    fn icon_file(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0];
        out.extend_from_slice(&(frames.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * frames.len() as u32;
        for (size, data) in frames {
            // 256 is written as 0.
            let side = (size % 256) as u8;
            out.extend_from_slice(&[side, side, 0, 0, 1, 0, 32, 0]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += data.len() as u32;
        }
        for (_, data) in frames {
            out.extend_from_slice(data);
        }
        out
    }

    /// An icon image as a 32-bit bitmap: header, colours from the bottom
    /// row up, and the mask of transparent pixels for old software.
    fn dib(icon: &RgbaImage) -> Vec<u8> {
        let size = icon.width();
        let stride = size.div_ceil(32) * 4;
        let mut out = Vec::new();
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(size * 2).to_le_bytes());
        out.extend_from_slice(&[1, 0, 32, 0]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(size * size * 4 + stride * size).to_le_bytes());
        out.extend_from_slice(&[0; 16]);
        for y in (0..size).rev() {
            for x in 0..size {
                let [r, g, b, a] = icon.get_pixel(x, y).0;
                out.extend_from_slice(&[b, g, r, a]);
            }
        }
        for y in (0..size).rev() {
            let mut row = vec![0u8; stride as usize];
            for x in 0..size {
                if icon.get_pixel(x, y).0[3] == 0 {
                    row[(x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
            out.extend(row);
        }
        out
    }

    /// Apple's icon file: PNG images under their size codes (@2x included).
    fn icns<'a>(png: &impl Fn(u32) -> &'a [u8]) -> Vec<u8> {
        let mut body = Vec::new();
        for (code, size) in [
            (b"ic11", 32),
            (b"ic12", 64),
            (b"ic07", 128),
            (b"ic13", 256),
            (b"ic08", 256),
            (b"ic14", 512),
            (b"ic09", 512),
        ] {
            let data = png(size);
            body.extend_from_slice(code);
            body.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
            body.extend_from_slice(data);
        }
        let mut out = b"icns".to_vec();
        out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
        out.extend(body);
        out
    }

    /// The executable's icon, name and version in Explorer. Without the
    /// Windows SDK's resource compiler the editor still builds, unadorned.
    fn embed(ico: &Path) {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon(&ico.to_string_lossy())
            .set("ProductName", "AXIOM Engine")
            .set("FileDescription", "AXIOM Engine");
        if let Err(error) = resource.compile_for("axiom-editor") {
            println!("cargo:warning=no icon in axiom-editor.exe: {error}");
        }
    }
}
