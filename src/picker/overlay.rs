//! Small GSK nodes for the live readout and the static keyboard guide.
use super::*;
use gtk::{gsk, pango};
use std::fmt::Write;

const TEXT: gdk::RGBA = gdk::RGBA::new(0.97, 0.97, 0.98, 1.);
const PANEL: gdk::RGBA = gdk::RGBA::new(0.09, 0.09, 0.12, 0.96);
const HEIGHT: f64 = 30.;

fn panel(snapshot: &gtk::Snapshot, r: Rect, radius: f32, color: gdk::RGBA) {
    let bounds = graphene::Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32);
    let shape = gsk::RoundedRect::from_rect(bounds, radius);
    snapshot.push_rounded_clip(&shape);
    snapshot.append_color(&color, &bounds);
    snapshot.pop();
    snapshot.append_border(&shape, &[1.; 4], &[gdk::RGBA::new(1., 1., 1., 0.13); 4]);
}

fn text(snapshot: &gtk::Snapshot, layout: &pango::Layout, x: f64, center: f64, color: gdk::RGBA) {
    let y = center - f64::from(layout.pixel_size().1) / 2.;
    snapshot.save();
    snapshot.translate(&graphene::Point::new(x.round() as f32, y.round() as f32));
    snapshot.append_layout(layout, &color);
    snapshot.restore();
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn badge(screen: Rect, target: Rect, anchor: Point, width: f64) -> Rect {
    let (x, y) = anchor;
    let (right, bottom) = (target.x + target.width, target.y + target.height);
    let gap = 12.;
    let left = |x: f64| x.round().clamp(4., (screen.width - width - 4.).max(4.));
    let top = |y: f64| y.round().clamp(4., (screen.height - HEIGHT - 4.).max(4.));
    let place = |x, y| Rect {
        x: left(x),
        y: top(y),
        width,
        height: HEIGHT,
    };
    // Prefer the active corner. At a screen edge, try the other axis,
    // then the far sides. A full-screen target leaves no outside margin.
    let mut xs = [right + gap, target.x - width - gap];
    let mut ys = [bottom + gap, target.y - HEIGHT - gap];
    if x < target.x + target.width / 2. {
        xs.reverse();
    }
    if y < target.y + target.height / 2. {
        ys.reverse();
    }
    let near_x = if x + gap + width <= screen.width - 4. {
        x + gap
    } else {
        x - gap - width
    };
    let near_y = if y + gap + HEIGHT <= screen.height - 4. {
        y + gap
    } else {
        y - gap - HEIGHT
    };
    for side in 0..2 {
        for r in [place(near_x, ys[side]), place(xs[side], near_y)] {
            if !overlaps(r, target) {
                return r;
            }
        }
    }
    // When the crop fills the display, dock against the edge furthest
    // from the active corner so the pointer stays clear.
    let y = if y > screen.height / 2. {
        4.
    } else {
        screen.height - HEIGHT - 4.
    };
    place(near_x, y)
}

pub(super) struct Overlay {
    layout: pango::Layout,
    label: String,
    plate: Option<gsk::RenderNode>,
    hints: Option<Hints>,
}

impl Overlay {
    pub(super) fn new(view: &View) -> Self {
        let layout = view.create_pango_layout(None);
        layout.set_font_description(Some(&pango::FontDescription::from_string(
            "Geist Semi-Bold 13px",
        )));
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontFeatures::new("tnum"));
        layout.set_attributes(Some(&attrs));
        Self {
            layout,
            label: String::with_capacity(48),
            plate: None,
            hints: None,
        }
    }

    pub(super) fn paint(
        &mut self,
        snapshot: &gtk::Snapshot,
        p: &Picker,
        selection: Option<(Rect, Rect)>,
    ) {
        let m = &p.monitor;
        let (x, y) = p.cursor;
        self.label.clear();
        if m.mode == "scroll" {
            self.label.push_str("Scroll  ·  ");
        } else if p.edit || m.action == "edit" {
            self.label.push_str("Edit  ·  ");
        }
        let mut anchor = p.cursor;
        let target = if let Some((r, px)) = selection {
            write!(self.label, "{} × {} px", px.width as i32, px.height as i32).unwrap();
            if p.start.is_none() {
                anchor = (r.x + r.width, r.y + r.height);
            }
            r
        } else {
            write!(self.label, "{x:.0}, {y:.0}").unwrap();
            Rect::between(anchor, anchor)
        };
        self.layout.set_text(&self.label);
        let width = f64::from(self.layout.pixel_size().0) + 22.;
        let bounds = badge(p.screen(), target, anchor, width);
        // With tabular digits, only a change in digit count or mode
        // normally requires a new rounded background.
        if self
            .plate
            .as_ref()
            .is_none_or(|node| node.bounds().width() != width as f32)
        {
            let plate = gtk::Snapshot::new();
            panel(
                &plate,
                Rect {
                    width,
                    height: HEIGHT,
                    ..Rect::default()
                },
                8.,
                PANEL,
            );
            self.plate = plate.to_node();
        }
        snapshot.save();
        snapshot.translate(&graphene::Point::new(bounds.x as f32, bounds.y as f32));
        snapshot.append_node(self.plate.as_ref().unwrap());
        text(snapshot, &self.layout, 11., HEIGHT / 2., TEXT);
        snapshot.restore();

        if p.start.is_some() {
            return;
        }
        if self.hints.as_ref().is_none_or(|h| h.mode != m.mode) {
            self.hints = Some(Hints::new(m, &self.layout.context()));
        }
        let hints = self.hints.as_ref().unwrap();
        for y in [m.height - hints.height - 20., 20.] {
            let strip = Rect {
                x: 0.,
                y,
                width: m.width,
                height: hints.height,
            };
            if !overlaps(strip, bounds) && !overlaps(strip, target) {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(0., y as f32));
                snapshot.append_node(&hints.node);
                snapshot.restore();
                break;
            }
        }
    }
}

// Build and shape the shortcuts just once per mode. Each key and its
// description wrap as a unit on narrower displays.
struct Hints {
    mode: String,
    node: gsk::RenderNode,
    height: f64,
}

impl Hints {
    fn new(m: &Monitor, context: &pango::Context) -> Self {
        let edit = if m.action == "edit" {
            ("", "Edit before export")
        } else {
            ("Shift", "Edit first")
        };
        let cancel = ("Esc", "Cancel");
        let display = ("Ctrl+A", "Full display");
        let hints: &[(&str, &str)] = match m.mode.as_str() {
            "scroll" => &[
                ("", "Drag a scrolling area"),
                ("S", "Normal capture"),
                cancel,
            ],
            "region" => &[("", "Drag an area"), edit, cancel],
            "windows" => &[
                ("Tab", "Switch window"),
                ("Enter", "Capture"),
                display,
                edit,
                cancel,
            ],
            _ => &[
                ("", "Drag an area or click a window"),
                ("Tab", "Windows"),
                display,
                edit,
                ("S", "Scroll"),
                cancel,
            ],
        };

        let layout = |label: &str, font: &str| {
            let layout = pango::Layout::new(context);
            layout.set_font_description(Some(&pango::FontDescription::from_string(font)));
            layout.set_text(label);
            layout
        };
        let snapshot = gtk::Snapshot::new();
        let mut rows = vec![(Vec::new(), 0.)];
        for &(key, description) in hints {
            let key_label = layout(key, "Geist Semi-Bold 12px");
            let description = layout(description, "Geist 13px");
            let key_width = if key.is_empty() {
                0.
            } else {
                f64::from(key_label.pixel_size().0) + 18.
            };
            let item = key_width + f64::from(description.pixel_size().0);
            let (_, width) = rows.last().unwrap();
            if *width > 0. && width + 18. + item > m.width - 44. {
                rows.push((Vec::new(), 0.));
            }
            let (row, width) = rows.last_mut().unwrap();
            *width += item + if row.is_empty() { 0. } else { 18. };
            row.push((key_label, description, key_width, item));
        }
        let mut y = 0.;
        for (row, width) in rows {
            let mut x = ((m.width - width) / 2.).round();
            panel(
                &snapshot,
                Rect {
                    x: x - 14.,
                    y,
                    width: width + 28.,
                    height: 38.,
                },
                12.,
                PANEL,
            );
            for (key, description, key_width, item) in row {
                if key_width > 0. {
                    panel(
                        &snapshot,
                        Rect {
                            x,
                            y: y + 8.,
                            width: key_width - 6.,
                            height: 22.,
                        },
                        5.,
                        gdk::RGBA::new(1., 1., 1., 0.08),
                    );
                    text(&snapshot, &key, x + 6., y + 19., TEXT);
                }
                text(
                    &snapshot,
                    &description,
                    x + key_width,
                    y + 19.,
                    gdk::RGBA::new(0.83, 0.83, 0.88, 1.),
                );
                x += item + 18.;
            }
            y += 44.;
        }
        Self {
            mode: m.mode.clone(),
            node: snapshot.to_node().unwrap(),
            height: y - 6.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readout_stays_outside_in_all_drag_directions_and_at_edges() {
        let screen = Rect::between((0., 0.), (1280., 720.));
        for start in [(180., 120.), (1100., 590.)] {
            for cursor in [
                (0., 0.),
                (1280., 0.),
                (0., 720.),
                (1280., 720.),
                (600., 350.),
            ] {
                let target = Rect::between(start, cursor);
                let r = badge(screen, target, cursor, 136.);
                assert_eq!(r, r.clip(screen.width, screen.height));
                assert!(!overlaps(r, target), "{target:?} covered by {r:?}");
            }
        }
        // Only one axis offers any room.
        for target in [
            Rect::between((0., 0.), (1100., 720.)),
            Rect::between((200., 0.), (1280., 720.)),
            Rect::between((0., 80.), (1280., 720.)),
            Rect::between((0., 0.), (1280., 640.)),
        ] {
            assert!(!overlaps(
                badge(screen, target, (1279., 719.), 136.),
                target
            ));
        }
    }

    #[test]
    fn full_display_keeps_the_active_corner_clear() {
        let screen = Rect::between((0., 0.), (1280., 720.));
        let r = badge(screen, screen, (1279., 719.), 140.);
        assert_eq!(r.y, 4.);
        assert_eq!(r, r.clip(screen.width, screen.height));
    }
}
