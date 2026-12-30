use super::*;
use gtk::{gdk, graphene, gsk, subclass::prelude::*};
use std::{cell::RefCell, rc::Rc, sync::Arc};

#[derive(Deserialize)]
pub struct Monitor {
    width: f64,
    height: f64,
    connector: Option<String>,
    pointer: Point,
    windows: Vec<Rect>,
    mode: String,
    action: String,
}

// GSK damages both full rectangles when bounds change. Split the shade
// into concentric bands so a pixel of motion only repaints narrow strips.
// Crossing a fine grid line need not invalidate the entire monitor either.
fn shade_regions(screen: Rect, selection: Rect) -> impl Iterator<Item = Rect> {
    let around = |step: f64| {
        let low = |v: f64| ((v / step).ceil() - 1.) * step;
        let high = |v: f64| ((v / step).floor() + 1.) * step;
        Rect::between(
            (low(selection.x), low(selection.y)),
            (
                high(selection.x + selection.width),
                high(selection.y + selection.height),
            ),
        )
        .clip(screen.width, screen.height)
    };
    let mut outer = screen;
    [around(512.), around(128.), around(16.), selection]
        .into_iter()
        .flat_map(move |inner| {
            let a = std::mem::replace(&mut outer, inner);
            let (right, bottom) = (a.x + a.width, a.y + a.height);
            let (x, y) = (inner.x + inner.width, inner.y + inner.height);
            [
                Rect::between((a.x, a.y), (right, inner.y)),
                Rect::between((a.x, y), (right, bottom)),
                Rect::between((a.x, inner.y), (inner.x, y)),
                Rect::between((x, inner.y), (right, y)),
            ]
        })
}

struct Picker {
    monitor: Monitor,
    dimensions: (i32, i32),
    start: Option<Point>,
    cursor: Point,
    keyboard: Option<usize>,
    selection: Option<Rect>,
    edit: bool,
}

impl Picker {
    fn target(&self) -> Option<Rect> {
        let m = &self.monitor;
        if let Some(start) = self.start {
            let r = Rect::between(start, self.cursor);
            if m.mode != "windows" && r.width >= 2. && r.height >= 2. && r.width * r.height >= 20. {
                return Some(r.clip(m.width, m.height));
            }
        }
        if m.mode == "region" || m.mode == "scroll" {
            return None;
        }
        let window = self
            .keyboard
            .and_then(|i| m.windows.get(i))
            .or_else(|| m.windows.iter().rev().find(|r| r.contains(self.cursor)));
        window.copied()
    }

    fn screen(&self) -> Rect {
        Rect {
            width: self.monitor.width,
            height: self.monitor.height,
            ..Rect::default()
        }
    }

    fn move_to(&mut self, cursor: Point) -> bool {
        if self.cursor == cursor && self.keyboard.is_none() {
            return false;
        }
        let previous = self.target();
        self.cursor = cursor;
        self.keyboard = None;
        // A window highlight and its label stay anchored to the window.
        // During a drag, subpixel motion can land on the same crop.
        match (previous, self.target()) {
            (Some(a), Some(b)) => a != b && self.preview(a) != self.preview(b),
            _ => true,
        }
    }

    fn choose(&mut self, shift: bool) -> bool {
        self.selection = self
            .target()
            .or_else(|| (self.monitor.mode == "smart").then(|| self.screen()));
        self.edit = shift;
        self.start = None;
        self.selection.is_some()
    }

    fn pixels(&self, rect: Rect) -> Rect {
        rect.pixels(
            self.dimensions.0 as f64 / self.monitor.width,
            self.dimensions.1 as f64 / self.monitor.height,
        )
    }

    // Scrolling hands a logical rectangle to Mutter. For a normal capture,
    // map both edges of the actual pixel crop back onto the frozen texture.
    fn preview(&self, rect: Rect) -> (Rect, Rect) {
        let m = &self.monitor;
        if m.mode == "scroll" {
            let region = rect.pixels(1., 1.);
            return (region, self.pixels(region));
        }
        let px = self.pixels(rect);
        let sx = m.width / f64::from(self.dimensions.0);
        let sy = m.height / f64::from(self.dimensions.1);
        let bounds = Rect::between(
            (px.x * sx, px.y * sy),
            ((px.x + px.width) * sx, (px.y + px.height) * sy),
        );
        (bounds, px)
    }

    fn paint(&self, snapshot: &gtk::Snapshot, overlay: &mut overlay::Overlay, scale: f64) {
        let m = &self.monitor;
        let dot = 1. / scale;
        let snap = |value: f64| (value * scale).round() * dot;
        let fill = |x: f64, y: f64, w: f64, h: f64, color: gdk::RGBA| {
            let (left, top, right, bottom) = (snap(x), snap(y), snap(x + w), snap(y + h));
            if right > left && bottom > top {
                snapshot.append_color(
                    &color,
                    &graphene::Rect::new(
                        left as f32,
                        top as f32,
                        (right - left) as f32,
                        (bottom - top) as f32,
                    ),
                );
            }
        };
        let selection = self.target().map(|rect| self.preview(rect));
        if let Some((r, _)) = selection {
            let shade = gdk::RGBA::new(0.035, 0.035, 0.075, 0.54);
            let edge = gdk::RGBA::new(1., 149. / 255., 102. / 255., 1.);
            for tile in shade_regions(self.screen(), r) {
                fill(tile.x, tile.y, tile.width, tile.height, shade);
            }
            // Keep the entire stroke outside the crop, including all four corners.
            let stroke = snap(1.5);
            let right = r.x + r.width;
            let bottom = r.y + r.height;
            fill(
                r.x - stroke,
                r.y - stroke,
                r.width + 2. * stroke,
                stroke,
                edge,
            );
            fill(r.x - stroke, bottom, r.width + 2. * stroke, stroke, edge);
            fill(r.x - stroke, r.y, stroke, r.height, edge);
            fill(right, r.y, stroke, r.height, edge);
        } else {
            let (x, y) = self.cursor;
            let line = gdk::RGBA::new(1., 1., 1., 0.42);
            fill(x, 0., dot, m.height, line);
            fill(0., y, m.width, dot, line);
        }
        overlay.paint(snapshot, self, selection);
    }
}

mod overlay;

mod view {
    use super::*;
    use std::cell::OnceCell;

    #[derive(Default)]
    pub struct View {
        pub(super) state: OnceCell<Rc<RefCell<Picker>>>,
        pub(super) background: OnceCell<gsk::RenderNode>,
        pub(super) overlay: OnceCell<RefCell<overlay::Overlay>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for View {
        const NAME: &'static str = "A5CaptureView";
        type Type = super::View;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for View {}
    impl WidgetImpl for View {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let picker = self.state.get().unwrap().borrow();
            snapshot.append_node(self.background.get().unwrap());
            let view = self.obj();
            let scale = view
                .native()
                .and_then(|n| n.surface())
                .map_or(1., |s| s.scale());
            let overlay = self
                .overlay
                .get_or_init(|| RefCell::new(overlay::Overlay::new(&view)));
            picker.paint(snapshot, &mut overlay.borrow_mut(), scale);
        }
    }
}

glib::wrapper! {
    pub struct View(ObjectSubclass<view::View>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

// Share the read-only capture with GTK until the picker closes.
struct Frozen(Arc<cairo::ImageSurfaceDataOwned>);

impl AsRef<[u8]> for Frozen {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

enum Frame {
    Surface(ImageSurface),
    Texture {
        pixels: Arc<cairo::ImageSurfaceDataOwned>,
        format: Format,
        dimensions: (i32, i32),
        stride: i32,
    },
}

impl Frame {
    fn freeze(
        source: ImageSurface,
        monitor: &Monitor,
        software: bool,
    ) -> Result<(gsk::RenderNode, Self)> {
        // Retain one node for the frozen image. The software renderer can
        // replay the source surface directly inside the damaged region, avoiding
        // a full texture download on every frame. GPU renderers upload it once.
        let dimensions = (source.width(), source.height());
        let bounds = graphene::Rect::new(0., 0., monitor.width as f32, monitor.height as f32);
        let stride = source.stride();
        let format = source.format();
        if software {
            let node = gsk::CairoNode::new(&bounds);
            let cr = node.draw_context();
            cr.scale(
                monitor.width / f64::from(dimensions.0),
                monitor.height / f64::from(dimensions.1),
            );
            cr.set_source_surface(&source, 0., 0.)?;
            cr.paint()?;
            Ok((node.upcast(), Frame::Surface(source)))
        } else {
            let layout = match (cfg!(target_endian = "little"), format) {
                (true, Format::Rgb24) => gdk::MemoryFormat::B8g8r8x8,
                (false, Format::Rgb24) => gdk::MemoryFormat::X8r8g8b8,
                (true, _) => gdk::MemoryFormat::B8g8r8a8Premultiplied,
                (false, _) => gdk::MemoryFormat::A8r8g8b8Premultiplied,
            };
            let pixels = Arc::new(source.take_data()?);
            let texture = gdk::MemoryTexture::new(
                dimensions.0,
                dimensions.1,
                layout,
                &glib::Bytes::from_owned(Frozen(pixels.clone())),
                stride as usize,
            );
            Ok((
                gsk::TextureNode::new(&texture, &bounds).upcast(),
                Frame::Texture {
                    pixels,
                    format,
                    dimensions,
                    stride,
                },
            ))
        }
    }

    fn into_surface(self) -> Result<ImageSurface> {
        Ok(match self {
            Frame::Surface(source) => source,
            // A renderer may still hold the texture until the last frame retires.
            Frame::Texture {
                pixels,
                format,
                dimensions,
                stride,
            } => match Arc::try_unwrap(pixels) {
                Ok(data) => data.into_inner(),
                Err(data) => ImageSurface::create_for_data(
                    data.to_vec(),
                    format,
                    dimensions.0,
                    dimensions.1,
                    stride,
                )?,
            },
        })
    }
}

pub fn run(mut monitor: Monitor) -> Result<Option<(ImageSurface, Action)>> {
    // Drain the private pipe while GTK connects to Wayland and creates
    // the renderer. Only the owned Cairo pixels cross threads.
    let reader =
        std::thread::spawn(|| -> Result<_> { Ok(read_frame(io::stdin().lock())?.take_data()?) });
    init_gtk()?;
    let (window, main_loop) = window("a5snap");
    window.set_decorated(false);
    let area: View = glib::Object::new();
    area.set_cursor_from_name(Some("crosshair"));
    window.set_child(Some(&area));
    let display = gtk::prelude::WidgetExt::display(&window);
    let output = display
        .monitors()
        .iter::<gdk::Monitor>()
        .flatten()
        .find(|m| m.connector().as_deref() == monitor.connector.as_deref());
    if let Some(m) = output {
        window.fullscreen_on_monitor(&m);
    } else {
        window.fullscreen();
    }
    gtk::prelude::WidgetExt::realize(&window);
    let software = window
        .renderer()
        .is_some_and(|r| r.is::<gsk::CairoRenderer>());
    let source = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Capture reader failed"))??
        .into_inner();
    let dimensions = (source.width(), source.height());
    let (background, frame) = Frame::freeze(source, &monitor, software)?;
    area.imp().background.set(background).unwrap();
    monitor.windows = monitor
        .windows
        .iter()
        .map(|r| r.clip(monitor.width, monitor.height))
        .filter(|r| r.width > 0. && r.height > 0.)
        .collect();
    let state = Rc::new(RefCell::new(Picker {
        cursor: monitor.pointer,
        monitor,
        dimensions,
        start: None,
        selection: None,
        keyboard: None,
        edit: false,
    }));
    area.imp().state.get_or_init(|| state.clone());
    let motion = gtk::EventControllerMotion::new();
    let picker = state.clone();
    motion.connect_motion(move |motion, x, y| {
        let mut p = picker.borrow_mut();
        if p.move_to((x, y)) {
            motion.widget().unwrap().queue_draw();
        }
    });
    area.add_controller(motion);
    // A drag gesture also receives the release for clicks and long drags.
    let drag = gtk::GestureDrag::new();
    let picker = state.clone();
    drag.connect_drag_begin(move |drag, x, y| {
        let mut p = picker.borrow_mut();
        p.keyboard = None;
        p.start = Some((x, y));
        p.cursor = (x, y);
        drag.widget().unwrap().queue_draw();
    });
    let picker = state.clone();
    let done = main_loop.clone();
    drag.connect_drag_end(move |drag, dx, dy| {
        let mut p = picker.borrow_mut();
        if let Some((x, y)) = p.start {
            p.cursor = (x + dx, y + dy);
            if p.choose(
                drag.current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK),
            ) {
                done.quit();
            } else {
                drag.widget().unwrap().queue_draw();
            }
        }
    });
    area.add_controller(drag);
    let keys = gtk::EventControllerKey::new();
    let picker = state.clone();
    let view = area.clone();
    keys.connect_key_released(move |_, key, _, _| {
        let mut p = picker.borrow_mut();
        if p.selection.is_none() && matches!(key, gdk::Key::Shift_L | gdk::Key::Shift_R) {
            p.edit = false;
            view.queue_draw();
        }
    });
    let picker = state.clone();
    let done = main_loop.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let mut p = picker.borrow_mut();
        match key {
            gdk::Key::Escape | gdk::Key::Print => done.quit(),
            gdk::Key::Shift_L | gdk::Key::Shift_R => p.edit = true,
            gdk::Key::s => {
                p.monitor.mode = if p.monitor.mode == "scroll" {
                    "smart"
                } else {
                    "scroll"
                }
                .into();
                p.keyboard = None;
            }
            gdk::Key::a | gdk::Key::A if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                p.edit = mods.contains(gdk::ModifierType::SHIFT_MASK);
                p.monitor.mode = "smart".into();
                p.selection = Some(p.screen());
                done.quit();
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if p.choose(mods.contains(gdk::ModifierType::SHIFT_MASK)) {
                    done.quit();
                }
            }
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab if !p.monitor.windows.is_empty() => {
                let n = p.monitor.windows.len();
                p.monitor.mode = "windows".into();
                p.keyboard = Some(if key == gdk::Key::Tab {
                    (p.keyboard.unwrap_or(0) + n - 1) % n
                } else {
                    (p.keyboard.unwrap_or(n - 1) + 1) % n
                });
            }
            _ => return glib::Propagation::Proceed,
        }
        area.queue_draw();
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    window.present();
    main_loop.run();
    window.destroy();
    drop(window);
    let p = state.borrow();
    let Some(rect) = p.selection else {
        return Ok(None);
    };
    if p.monitor.mode == "scroll" {
        reply(serde_json::json!({"scroll":rect.pixels(1.,1.)}), &[])?;
        return Ok(None);
    }
    let action = match p.monitor.action.as_str() {
        _ if p.edit => Action::Edit,
        "edit" => Action::Edit,
        "copy" => Action::Copy,
        "save" => Action::Save,
        _ => Action::Both,
    };
    let source = frame.into_surface()?;
    Ok(Some((p.pixels(rect).crop(&source)?, action)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shade_covers_only_the_outside_once_even_on_grid_edges() {
        let screen = Rect::between((0., 0.), (3840., 2160.));
        for selection in [
            screen,
            Rect::between((0., 0.), (32., 512.)),
            Rect::between((512., 384.), (3840., 2160.)),
            Rect::between((31.5, 23.25), (544.75, 491.5)),
        ] {
            let tiles: Vec<_> = shade_regions(screen, selection).collect();
            let area = |r: Rect| r.width * r.height;
            assert_eq!(
                tiles.iter().copied().map(area).sum::<f64>() + area(selection),
                area(screen)
            );
            let overlaps = |a: Rect, b: Rect| {
                a.x.max(b.x) < (a.x + a.width).min(b.x + b.width)
                    && a.y.max(b.y) < (a.y + a.height).min(b.y + b.height)
            };
            for (i, &tile) in tiles.iter().enumerate() {
                assert_eq!(tile.clip(screen.width, screen.height), tile);
                assert!(!overlaps(tile, selection));
                assert!(tiles[..i].iter().all(|other| !overlaps(tile, *other)));
            }
        }
    }

    #[test]
    fn small_drag_preserves_large_shaded_regions() {
        let screen = Rect::between((0., 0.), (3840., 2160.));
        let tiles = |x| shade_regions(screen, Rect::between((100., 100.), (x, 900.)));
        let changed: f64 = tiles(1320.)
            .zip(tiles(1321.))
            .filter(|(old, new)| old != new)
            .map(|(_, r)| r.width * r.height)
            .sum();
        assert!(changed > 0. && changed < 32. * screen.height);
    }

    fn sample_picker() -> Picker {
        let front = Rect::between((8., 4.), (20., 15.));
        Picker {
            monitor: Monitor {
                width: 40.,
                height: 24.,
                connector: None,
                pointer: (10., 8.),
                windows: vec![Rect::between((0., 0.), (25., 20.)), front],
                mode: "smart".into(),
                action: "both".into(),
            },
            dimensions: (80, 48),
            cursor: (10., 8.),
            start: Some((9., 7.)),
            keyboard: None,
            selection: None,
            edit: false,
        }
    }

    #[test]
    fn fractional_preview_rounds_the_same_two_edges_as_the_png() {
        let mut picker = sample_picker();
        for dimensions in [(50, 30), (60, 36), (70, 42), (73, 43)] {
            picker.dimensions = dimensions;
            let drag = Rect::between((33., 19.), (1.25, 2.5));
            let (preview, badge) = picker.preview(drag);
            assert_eq!(picker.pixels(preview), picker.pixels(drag));
            assert_eq!(badge, picker.pixels(drag));
            assert_eq!(preview.x, badge.x * (40. / f64::from(dimensions.0)));
        }
        picker.monitor.mode = "scroll".into();
        let drag = Rect::between((27.6, 18.5), (1.25, 2.5));
        assert_eq!(picker.preview(drag).0, drag.pixels(1., 1.));
    }

    #[test]
    fn only_a_changed_highlight_or_pixel_crop_needs_a_redraw() {
        let mut picker = sample_picker();
        picker.start = None;
        assert!(!picker.move_to((11., 9.)));
        assert!(picker.move_to((21., 9.)));
        assert!(picker.move_to((34., 22.)));
        picker.start = Some((10., 4.));
        assert!(!picker.move_to((34.1, 22.1)));
        assert!(picker.move_to((34.3, 22.1)));
        assert_eq!(picker.cursor, (34.3, 22.1));
    }

    #[test]
    fn smart_picker_uses_topmost_window_or_desktop_unless_dragging() {
        let mut picker = sample_picker();
        let front = picker.monitor.windows[1];
        assert!(picker.choose(false));
        assert_eq!(picker.selection, Some(front));
        picker.cursor = (39., 22.);
        assert!(picker.choose(false));
        assert_eq!(picker.selection, Some(picker.screen()));
        picker.start = Some((11., 9.));
        assert!(picker.choose(true));
        assert!(picker.edit);
        assert_eq!(
            picker.pixels(picker.selection.unwrap()),
            Rect::between((22., 18.), (78., 44.))
        );
    }
}
