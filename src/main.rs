mod editor;
mod picker;
mod protocol;
mod scroll;

use anyhow::{Context, Result, bail};
use cairo::{Context as Paint, Format, ImageSurface};
use gtk::{gio, glib, prelude::*};
use serde::Deserialize;
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, serde::Serialize)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

type Point = (f64, f64);

impl Rect {
    fn between(a: Point, b: Point) -> Self {
        Self {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            width: (a.0 - b.0).abs(),
            height: (a.1 - b.1).abs(),
        }
    }

    fn contains(self, (x, y): Point) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    fn clip(self, width: f64, height: f64) -> Self {
        let clamp = |x: f64, y: f64| (x.clamp(0., width), y.clamp(0., height));
        Self::between(
            clamp(self.x, self.y),
            clamp(self.x + self.width, self.y + self.height),
        )
    }

    fn pixels(self, sx: f64, sy: f64) -> Self {
        let round = |x: f64, y: f64| ((x * sx).round(), (y * sy).round());
        Self::between(
            round(self.x, self.y),
            round(self.x + self.width, self.y + self.height),
        )
    }

    fn path(self, cr: &Paint) {
        cr.rectangle(self.x, self.y, self.width, self.height);
    }

    fn crop(self, source: &ImageSurface) -> Result<ImageSurface> {
        let rect = self
            .clip(source.width().into(), source.height().into())
            .pixels(1., 1.);
        if rect.width < 1. || rect.height < 1. {
            bail!("Empty selection");
        }
        // The picker and editor only read the source. Share the Cairo surface
        // when the rounded selection covers the entire frame.
        if rect.width == f64::from(source.width()) && rect.height == f64::from(source.height()) {
            return Ok(source.clone());
        }
        let image = ImageSurface::create(Format::ARgb32, rect.width as i32, rect.height as i32)?;
        let cr = Paint::new(&image)?;
        cr.set_source_surface(source, -rect.x, -rect.y)?;
        cr.paint()?;
        Ok(image)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Both,
    Copy,
    Save,
    Edit,
}

fn save(folder: &Path, name: &str, png: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(folder)?;
    for index in 0..10000 {
        let suffix = if index == 0 {
            String::new()
        } else {
            format!("-{index}")
        };
        let path = folder.join(format!("{name}{suffix}.png"));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        };
        if let Err(e) = file.write_all(png) {
            let _ = fs::remove_file(&path);
            return Err(e.into());
        }
        return Ok(path);
    }
    bail!("Too many screenshots with the same timestamp")
}

// A private pipe to the parent Shell extension keeps clipboard ownership
// alive after the picker exits. PNG bytes follow a little-endian JSON length
// and its UTF-8 header. Cancellation sends nothing.
fn reply(header: serde_json::Value, payload: &[u8]) -> Result<()> {
    let json = serde_json::to_vec(&header)?;
    let mut pipe = io::stdout().lock();
    pipe.write_all(&(json.len() as u32).to_le_bytes())?;
    pipe.write_all(&json)?;
    pipe.write_all(payload)?;
    Ok(())
}

// The packaged Shell bridge sends native Cairo pixels. Accept PNGs from
// older running extensions until the session restarts after an upgrade.
fn read_frame(mut input: impl BufRead) -> Result<ImageSurface> {
    let mut tag = [0; 4];
    input.read_exact(&mut tag)?;
    if tag != *protocol::TAG {
        return Ok(ImageSurface::create_from_png(
            &mut tag.as_slice().chain(input),
        )?);
    }
    let mut dimension = || -> Result<i32> {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        Ok(i32::from_le_bytes(bytes))
    };
    let (w, h) = (dimension()?, dimension()?);
    if !protocol::valid_size(w, h) {
        bail!("Invalid capture size");
    }
    let mut image = ImageSurface::create(Format::ARgb32, w, h)?;
    input.read_exact(&mut image.data()?)?;
    Ok(image)
}

fn encode(image: &ImageSurface) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    let (w, h) = (image.width() as u32, image.height() as u32);
    // Screen pixels are opaque. Preserve Cairo's alpha conversion for
    // transparent images opened from an earlier notification.
    // Bound the extra RGB scratch space on long scrolling captures.
    if w * h > 16 * 1024 * 1024 {
        image.write_to_png(&mut png)?;
        return Ok(png);
    }
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    let alpha = image.format() == Format::ARgb32;
    image.with_data(|bytes| {
        for pixel in bytes.chunks_exact(4) {
            let [a, r, g, b] = u32::from_ne_bytes(pixel.try_into().unwrap()).to_be_bytes();
            if alpha && a != 255 {
                return;
            }
            rgb.extend_from_slice(&[r, g, b]);
        }
    })?;
    if rgb.len() == w as usize * h as usize * 3 {
        let mut encoder = png::Encoder::new(&mut png, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fastest);
        encoder.write_header()?.write_image_data(&rgb)?;
    } else {
        image.write_to_png(&mut png)?;
    }
    Ok(png)
}

fn export(image: &ImageSurface, action: Action) -> Result<()> {
    let png = encode(image)?;
    let mut path = None;
    let mut error = None;
    if action != Action::Copy {
        let folder = env::var_os("A5OS_SCREENSHOT_DIR")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                glib::user_special_dir(glib::UserDirectory::Pictures)
                    .unwrap_or_else(|| glib::home_dir().join("Pictures"))
                    .join("Screenshots")
            });
        let name = glib::DateTime::now_local()?.format("screenshot-%Y-%m-%d_%H-%M-%S")?;
        match save(&folder, &name, &png) {
            Ok(file) => path = Some(file),
            Err(e) => error = Some(format!("{}: {e}", folder.display())),
        }
    }
    reply(
        serde_json::json!({"path": path, "error": error}),
        if action == Action::Save { &[] } else { &png },
    )
}

fn window(title: &str) -> (gtk::Window, glib::MainLoop) {
    let window = gtk::Window::builder().title(title).build();
    let main_loop = glib::MainLoop::new(None, false);
    let running = main_loop.clone();
    window.connect_close_request(move |_| {
        running.quit();
        glib::Propagation::Proceed
    });
    (window, main_loop)
}

fn init_gtk() -> Result<()> {
    gtk::init()?;
    gtk::Window::set_default_icon_name("a5snap");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--version") {
        println!("a5snap {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        println!("Usage: a5snap [smart|region|windows|scroll] [--copy|--save|--edit]");
        return Ok(());
    }
    if args
        .first()
        .is_none_or(|a| a != "--picker" && a != "--editor" && a != "--stitch")
    {
        let (mut mode, mut action) = ("smart", "both");
        for arg in &args {
            match arg.as_str() {
                "smart" | "region" | "windows" | "scroll" => mode = arg,
                "--copy" | "--save" | "--edit" => action = &arg[2..],
                _ => bail!("Unknown option {arg}. See a5snap --help."),
            }
        }
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
        bus.call_sync(
            Some("org.gnome.Shell"),
            "/org/a5os/ScreenCapture",
            "org.a5os.ScreenCapture",
            "Select",
            Some(&(mode, action).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
        .context("Enable the screen-capture@a5os GNOME extension to capture screenshots")?;
        return Ok(());
    }
    glib::set_prgname(Some("a5snap"));
    glib::set_application_name("a5snap");
    let result = if args[0] == "--picker" {
        let info = serde_json::from_str(&env::var("A5OS_CAPTURE_CONTEXT")?)?;
        match picker::run(info)? {
            Some((image, Action::Edit)) => editor::run(image)?,
            other => other,
        }
    } else {
        init_gtk()?;
        let image = if args[0] == "--stitch" {
            scroll::stitch(io::stdin().lock())?
        } else {
            ImageSurface::create_from_png(&mut io::stdin().lock())?
        };
        editor::run(image)?
    };
    if let Some((image, action)) = result {
        // Send the unmap before encoding or waiting for the destination.
        if let Some(display) = gtk::gdk::Display::default() {
            display.flush();
        }
        export(&image, action)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_keep_channel_order_and_stop_at_the_next_header() {
        let mut bytes = Vec::new();
        for pixel in [0xff123456u32, 0xffc80a00] {
            bytes.extend_from_slice(b"A5FR");
            bytes.extend_from_slice(&1i32.to_le_bytes());
            bytes.extend_from_slice(&1i32.to_le_bytes());
            bytes.extend_from_slice(&pixel.to_ne_bytes());
        }
        let mut input = bytes.as_slice();
        for pixel in [0xff123456u32, 0xffc80a00] {
            let frame = read_frame(&mut input).unwrap();
            let png = encode(&frame).unwrap();
            let decoded = read_frame(png.as_slice()).unwrap();
            decoded
                .with_data(|data| assert_eq!(data, pixel.to_ne_bytes()))
                .unwrap();
        }
        assert!(input.is_empty());
    }

    #[test]
    fn malformed_or_incomplete_frames_are_rejected() {
        for (w, h) in [(0i32, 1i32), (-1, 1), (32768, 1), (10000, 10000), (1, 1)] {
            let mut input = b"A5FR".to_vec();
            input.extend_from_slice(&w.to_le_bytes());
            input.extend_from_slice(&h.to_le_bytes());
            assert!(read_frame(input.as_slice()).is_err());
        }
    }

    #[test]
    fn transparent_png_preserves_alpha() {
        let source = ImageSurface::create(Format::ARgb32, 2, 1).unwrap();
        let cr = Paint::new(&source).unwrap();
        cr.set_source_rgba(1., 0., 0., 0.5);
        cr.paint().unwrap();
        let png = encode(&source).unwrap();
        let decoded = read_frame(png.as_slice()).unwrap();
        decoded
            .with_data(|data| assert_eq!(&data[..4], &0x80800000u32.to_ne_bytes()))
            .unwrap();
    }

    #[test]
    fn only_a_full_frame_shares_the_capture() {
        let source = ImageSurface::create(Format::Rgb24, 80, 48).unwrap();
        let full = Rect::between((-1., 0.), (79.8, 48.)).crop(&source).unwrap();
        assert_eq!(source.to_raw_none(), full.to_raw_none());
        let part = Rect::between((1., 0.), (80., 48.)).crop(&source).unwrap();
        assert_ne!(source.to_raw_none(), part.to_raw_none());
        assert_eq!((part.width(), part.height()), (79, 48));
    }

    #[test]
    fn reversed_drag_rounds_edges_at_fractional_scale() {
        let rect = Rect::between((24., 13.), (1., 2.)).pixels(1.5, 1.5);
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (2., 3., 34., 17.)
        );
    }

    #[test]
    fn clips_spanning_windows() {
        let rect = Rect::between((-30., -9.), (80., 140.)).clip(100., 90.);
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (0., 0., 80., 90.)
        );
        assert!(!rect.contains((80., 5.)));
    }

    #[test]
    fn captures_never_overwrite_an_existing_file() {
        let folder = env::temp_dir().join(format!("a5snap-test-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let first = save(&folder, "a", b"first").unwrap();
        let next = save(&folder, "a", b"second").unwrap();
        assert_ne!(first, next);
        assert_eq!(fs::read(first).unwrap(), b"first");
        fs::remove_dir_all(folder).unwrap();
    }
}
