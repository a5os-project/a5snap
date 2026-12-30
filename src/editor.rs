use super::*;
use gtk::gdk;
use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Arrow,
    Line,
    Pen,
    Highlight,
    Box,
    Oval,
    Number,
    Text,
    Redact,
    Crop,
}

const TOOLS: [(Tool, &str, char, &str); 10] = [
    (Tool::Arrow, "Arrow", 'A', "Drag to point at a detail"),
    (Tool::Line, "Line", 'L', "Drag to draw a line"),
    (Tool::Pen, "Pen", 'P', "Draw freehand"),
    (Tool::Highlight, "Highlight", 'H', "Drag over text"),
    (Tool::Box, "Rectangle", 'R', "Drag to outline an area"),
    (Tool::Oval, "Ellipse", 'E', "Drag to circle an area"),
    (Tool::Number, "Number", 'N', "Click to number steps"),
    (Tool::Text, "Text", 'T', "Type, then click to place"),
    (Tool::Redact, "Redact", 'X', "Drag to cover in solid black"),
    (Tool::Crop, "Crop", 'C', "Drag to keep an area"),
];

type Color = (f64, f64, f64);
const COLORS: [Color; 6] = [
    (1., 0.22, 0.22),
    (1., 0.76, 0.06),
    (0.12, 0.8, 0.52),
    (0.18, 0.55, 1.),
    (1., 1., 1.),
    (0.08, 0.09, 0.13),
];

struct Mark {
    tool: Tool,
    color: Color,
    points: Vec<Point>,
    label: String,
}

impl Mark {
    fn bounds(&self) -> Rect {
        Rect::between(self.points[0], *self.points.last().unwrap())
    }

    fn draw(&self, cr: &Paint, unit: f64) -> Result<()> {
        let (x, y) = self.points[0];
        let (u, v) = *self.points.last().unwrap();
        let r = self.bounds();
        let (red, green, blue) = self.color;
        cr.save()?;
        cr.set_source_rgb(red, green, blue);
        cr.set_line_width(unit * 3.);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        match self.tool {
            Tool::Line | Tool::Arrow => {
                cr.move_to(x, y);
                cr.line_to(u, v);
                if self.tool == Tool::Arrow {
                    let angle = (v - y).atan2(u - x);
                    let size = (unit * 15.).min((u - x).hypot(v - y) * 0.45);
                    for a in [angle - 0.47, angle + 0.47] {
                        cr.move_to(u, v);
                        cr.line_to(u - size * a.cos(), v - size * a.sin());
                    }
                }
            }
            Tool::Highlight | Tool::Pen => {
                if self.tool == Tool::Highlight {
                    cr.set_line_width(17. * unit);
                    cr.set_source_rgba(red, green, blue, 0.43);
                }
                cr.move_to(x, y);
                for &(px, py) in &self.points {
                    cr.line_to(px, py);
                }
            }
            Tool::Box => r.path(cr),
            Tool::Oval if r.width > 0. && r.height > 0. => {
                cr.save()?;
                cr.translate(r.x + r.width / 2., r.y + r.height / 2.);
                cr.scale(r.width / 2., r.height / 2.);
                cr.arc(0., 0., 1., 0., TAU);
                cr.restore()?;
            }
            Tool::Oval => {}
            Tool::Redact => {
                // Cover every intersecting pixel, including fractional edges.
                cr.set_source_rgb(0., 0., 0.);
                cr.rectangle(
                    r.x.floor(),
                    r.y.floor(),
                    (r.x + r.width).ceil() - r.x.floor(),
                    (r.y + r.height).ceil() - r.y.floor(),
                );
                cr.fill()?;
            }
            Tool::Text | Tool::Number => {
                cr.select_font_face("Geist", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
                if self.tool == Tool::Number {
                    cr.arc(x, y, 14. * unit, 0., TAU);
                    cr.fill()?;
                    let ink = if red * 0.3 + green * 0.6 + blue * 0.1 > 0.58 {
                        0.
                    } else {
                        1.
                    };
                    cr.set_source_rgb(ink, ink, ink);
                    cr.set_font_size(15. * unit);
                    let ext = cr.text_extents(&self.label)?;
                    cr.move_to(
                        x - ext.width() / 2. - ext.x_bearing(),
                        y - ext.height() / 2. - ext.y_bearing(),
                    );
                } else {
                    cr.set_font_size(23. * unit);
                    cr.move_to(x, y);
                }
                cr.show_text(&self.label)?;
            }
            Tool::Crop => {
                cr.set_source_rgb(1., 1., 1.);
                cr.set_line_width(unit);
                cr.set_dash(&[5. * unit, 4. * unit], 0.);
                r.path(cr);
            }
        }
        cr.stroke()?;
        cr.restore()?;
        Ok(())
    }
}

struct Document {
    image: ImageSurface,
    tool: Tool,
    color: Color,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
    draft: Option<Mark>,
}

impl Document {
    fn bounds(&self) -> Rect {
        self.marks
            .iter()
            .rev()
            .find(|m| m.tool == Tool::Crop)
            .map(|m| m.bounds().pixels(1., 1.))
            .unwrap_or(Rect {
                width: self.image.width().into(),
                height: self.image.height().into(),
                ..Rect::default()
            })
    }

    fn transform(&self, width: i32, height: i32) -> (f64, f64, f64) {
        let r = self.bounds();
        let (w, h) = (width as f64, height as f64);
        let zoom = ((w - 48.) / r.width)
            .min((h - 48.) / r.height)
            .clamp(0.001, 2.);
        (
            (w - r.width * zoom) / 2. - r.x * zoom,
            (h - r.height * zoom) / 2. - r.y * zoom,
            zoom,
        )
    }

    fn map(&self, widget: &gtk::Widget, x: f64, y: f64) -> Point {
        let (ox, oy, z) = self.transform(widget.width(), widget.height());
        ((x - ox) / z, (y - oy) / z)
    }

    fn paint_image(&self, cr: &Paint) -> Result<()> {
        self.bounds().path(cr);
        cr.clip();
        cr.set_source_surface(&self.image, 0., 0.)?;
        cr.paint()?;
        Ok(())
    }

    fn paint_marks(&self, cr: &Paint) -> Result<()> {
        for mark in self.marks.iter().filter(|m| m.tool != Tool::Crop) {
            mark.draw(cr, 1.)?;
        }
        Ok(())
    }

    fn paint_draft(&self, cr: &Paint, w: i32, h: i32) -> Result<()> {
        if let Some(mark) = &self.draft {
            let (x, y, z) = self.transform(w, h);
            cr.translate(x, y);
            cr.scale(z, z);
            self.bounds().path(cr);
            cr.clip();
            if mark.tool == Tool::Crop {
                self.bounds().path(cr);
                mark.bounds().path(cr);
                cr.set_fill_rule(cairo::FillRule::EvenOdd);
                cr.set_source_rgba(0., 0., 0., 0.6);
                cr.fill()?;
            }
            mark.draw(cr, 1.)?;
        }
        Ok(())
    }

    fn flatten(&self) -> Result<ImageSurface> {
        if self.marks.is_empty() {
            return Ok(self.image.clone());
        }
        let r = self.bounds();
        let out = ImageSurface::create(Format::ARgb32, r.width as i32, r.height as i32)?;
        let cr = Paint::new(&out)?;
        cr.translate(-r.x, -r.y);
        self.paint_image(&cr)?;
        self.paint_marks(&cr)?;
        Ok(out)
    }

    fn update(&mut self, pos: Point, finish: bool) {
        let Some(mut mark) = self.draft.take() else {
            return;
        };
        let r = self.bounds();
        // Only freehand strokes need a sample for every motion event.
        if !matches!(mark.tool, Tool::Pen | Tool::Highlight) {
            mark.points.truncate(1);
        }
        mark.points.push((
            pos.0.clamp(r.x, r.x + r.width),
            pos.1.clamp(r.y, r.y + r.height),
        ));
        if !finish {
            self.draft = Some(mark);
        } else if mark.tool != Tool::Crop
            || (mark.bounds().width >= 2. && mark.bounds().height >= 2.)
        {
            self.marks.push(mark);
            self.redo.clear();
        }
    }

    fn history(&mut self, redo: bool) {
        let (src, dst) = if redo {
            (&mut self.redo, &mut self.marks)
        } else {
            (&mut self.marks, &mut self.redo)
        };
        if let Some(m) = src.pop() {
            dst.push(m);
        }
    }
}

// GTK can replay Cairo drawing commands on every frame. Keep one raster of
// the immutable source at the canvas resolution, never the editable marks.
#[derive(PartialEq)]
struct View {
    width: i32,
    height: i32,
    scale: f64,
    bounds: Rect,
}

#[derive(Default)]
struct Preview {
    cached: Option<(View, ImageSurface)>,
}

impl Preview {
    fn draw(&mut self, doc: &Document, cr: &Paint, w: i32, h: i32, scale: f64) -> Result<()> {
        let (x, y, z) = doc.transform(w, h);
        let key = View {
            width: w,
            height: h,
            scale,
            bounds: doc.bounds(),
        };
        if self.cached.as_ref().is_some_and(|(old, _)| *old != key) {
            self.cached = None;
        }
        // Only cache downscaling. Use direct rendering for fractional pixel
        // grids and for canvases that would need more than 16 MiB.
        if self.cached.is_none()
            && z * scale < 1.
            && scale.fract() == 0.
            && f64::from(w) * f64::from(h) * scale * scale <= 4. * 1024. * 1024.
            && let Ok(frame) =
                ImageSurface::create(Format::ARgb32, w * scale as i32, h * scale as i32)
        {
            frame.set_device_scale(scale, scale);
            let target = Paint::new(&frame)?;
            target.translate(x, y);
            target.scale(z, z);
            doc.paint_image(&target)?;
            self.cached = Some((key, frame));
        }
        if let Some((_, frame)) = &self.cached {
            cr.set_source_surface(frame, 0., 0.)?;
            cr.paint()?;
            cr.translate(x, y);
            cr.scale(z, z);
            doc.bounds().path(cr);
            cr.clip();
        } else {
            cr.translate(x, y);
            cr.scale(z, z);
            doc.paint_image(cr)?;
        }
        doc.paint_marks(cr)
    }
}

fn icon(tool: Tool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(24)
        .content_height(24)
        .build();
    area.set_draw_func(move |_, cr, _, _| {
        if tool == Tool::Crop {
            cr.set_line_width(2.);
            cr.set_source_rgb(0.96, 0.96, 0.99);
            cr.move_to(6., 2.);
            cr.line_to(6., 18.);
            cr.line_to(22., 18.);
            cr.move_to(2., 6.);
            cr.line_to(18., 6.);
            cr.line_to(18., 22.);
            let _ = cr.stroke();
            return;
        }
        let points = match tool {
            Tool::Number => vec![(12., 12.)],
            Tool::Text => vec![(5., 20.)],
            Tool::Pen => vec![
                (3., 19.),
                (11., 5.),
                (8., 17.),
                (17., 8.),
                (15., 17.),
                (21., 13.),
            ],
            Tool::Highlight => vec![(7., 17.), (17., 7.)],
            Tool::Redact => vec![(2., 7.), (22., 17.)],
            _ => vec![(3., 20.), (21., 4.)],
        };
        let mark = Mark {
            tool,
            points,
            color: (0.96, 0.96, 0.99),
            label: if tool == Tool::Text { "T" } else { "1" }.into(),
        };
        if tool == Tool::Redact {
            cr.set_source_rgb(0.96, 0.96, 0.99);
            cr.rectangle(1., 5., 22., 14.);
            let _ = cr.fill();
        }
        let _ = mark.draw(cr, 0.67);
    });
    area
}

fn toolbar(
    doc: &Rc<RefCell<Document>>,
    entry: &gtk::Entry,
    active: &gtk::Label,
    hint: &gtk::Label,
) -> (gtk::FlowBox, Vec<(char, gtk::ToggleButton)>) {
    let toolbar = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .column_spacing(12)
        .row_spacing(6)
        .halign(gtk::Align::Center)
        .build();
    toolbar.add_css_class("toolbar-groups");
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let colors = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    for group in [&tools, &colors] {
        group.add_css_class("tools");
        group.set_halign(gtk::Align::Center);
        let child = gtk::FlowBoxChild::builder()
            .child(group)
            .focusable(false)
            .build();
        toolbar.append(&child);
    }
    let mut shortcuts = Vec::new();
    let mut group = None;
    for (tool, name, key, instruction) in TOOLS {
        let b = gtk::ToggleButton::new();
        b.set_child(Some(&icon(tool)));
        b.set_tooltip_text(Some(&format!("{name}  ·  {key}")));
        b.update_property(&[gtk::accessible::Property::Label(name)]);
        let (state, input) = (doc.clone(), entry.clone());
        let (active, hint, colors) = (active.clone(), hint.clone(), colors.clone());
        b.connect_toggled(move |b| {
            if b.is_active() {
                state.borrow_mut().tool = tool;
                active.set_text(&format!("{name}  ·  {key}"));
                hint.set_text(instruction);
                colors.set_sensitive(!matches!(tool, Tool::Redact | Tool::Crop));
                input.set_visible(tool == Tool::Text);
                if tool == Tool::Text {
                    input.grab_focus();
                }
            }
        });
        if group.is_none() {
            group = Some(b.clone());
            b.set_active(true);
        } else {
            b.set_group(group.as_ref());
        }
        tools.append(&b);
        shortcuts.push((key, b));
    }
    let mut group = None;
    for (key, (color, name)) in ('1'..='6').zip(
        COLORS
            .into_iter()
            .zip(["Red", "Yellow", "Green", "Blue", "White", "Black"]),
    ) {
        let b = gtk::ToggleButton::new();
        let dot = gtk::DrawingArea::builder()
            .content_width(22)
            .content_height(22)
            .build();
        dot.set_draw_func(move |_, cr, w, h| {
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.arc(w as f64 / 2., h as f64 / 2., 9., 0., TAU);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1., 1., 1., 0.35);
            cr.set_line_width(1.);
            let _ = cr.stroke();
        });
        b.set_child(Some(&dot));
        b.add_css_class("swatch");
        b.set_tooltip_text(Some(&format!("{name}  ·  {key}")));
        b.update_property(&[gtk::accessible::Property::Label(name)]);
        if group.is_none() {
            group = Some(b.clone());
            b.set_active(true);
        } else {
            b.set_group(group.as_ref());
        }
        let state = doc.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                state.borrow_mut().color = color;
            }
        });
        colors.append(&b);
        shortcuts.push((key, b));
    }
    (toolbar, shortcuts)
}

pub fn run(image: ImageSurface) -> Result<Option<(ImageSurface, Action)>> {
    let (window, main_loop) = window("a5snap · Annotate");
    window.set_default_size(1024, 680);
    window.add_css_class("snap");
    a5os_accent::install();
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("editor.css"));
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&window),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let doc = Rc::new(RefCell::new(Document {
        image,
        tool: Tool::Arrow,
        color: COLORS[0],
        marks: vec![],
        redo: vec![],
        draft: None,
    }));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.set_child(Some(&body));
    let bar = gtk::HeaderBar::new();
    let title = gtk::Label::new(Some("a5snap"));
    title.add_css_class("title");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    bar.set_title_widget(Some(&title));
    window.set_titlebar(Some(&bar));
    // Retain the image and committed marks while the pointer moves. Only
    // the in-progress stroke changes until release, undo or redo.
    let layers = gtk::Overlay::new();
    let base = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .build();
    layers.set_child(Some(&base));
    let canvas = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .focusable(true)
        .build();
    layers.add_overlay(&canvas);
    canvas.set_cursor_from_name(Some("crosshair"));
    canvas.connect_resize(move |_, _, _| {
        // Leave the header actions intact when there is no room for the title.
        title.set_opacity(if title.layout().is_ellipsized() {
            0.
        } else {
            1.
        });
    });
    let status = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    status.add_css_class("status");
    let active = gtk::Label::new(None);
    active.add_css_class("active-tool");
    let hint = gtk::Label::builder()
        .xalign(0.)
        .hexpand(true)
        .wrap(true)
        .build();
    let size = gtk::Label::new(None);
    size.add_css_class("dimensions");
    status.append(&active);
    status.append(&hint);
    status.append(&size);

    let undo = gtk::Button::from_icon_name("edit-undo-symbolic");
    let redo = gtk::Button::from_icon_name("edit-redo-symbolic");
    undo.set_tooltip_text(Some("Undo  ·  Ctrl+Z"));
    redo.set_tooltip_text(Some("Redo  ·  Ctrl+Shift+Z"));
    let refresh = Rc::new(glib::clone!(
        #[weak]
        undo,
        #[weak]
        redo,
        #[weak]
        base,
        move |doc: &Document| {
            base.queue_draw();
            undo.set_sensitive(!doc.marks.is_empty());
            redo.set_sensitive(!doc.redo.is_empty());
            let r = doc.bounds();
            size.set_text(&format!("{} × {} px", r.width, r.height));
        }
    ));
    refresh(&doc.borrow());
    for (btn, forward) in [(&undo, false), (&redo, true)] {
        let state = doc.clone();
        let area = canvas.clone();
        let refresh = refresh.clone();
        btn.connect_clicked(move |_| {
            let mut d = state.borrow_mut();
            d.history(forward);
            refresh(&d);
            area.queue_draw();
        });
        bar.pack_start(btn);
    }
    let result = Rc::new(Cell::new(None));
    for (name, action, tip) in [
        ("Save & Copy", Action::Both, "Save and copy  ·  Enter"),
        ("document-save-symbolic", Action::Save, "Save  ·  Ctrl+S"),
        ("edit-copy-symbolic", Action::Copy, "Copy  ·  Ctrl+C"),
    ] {
        let button = if action == Action::Both {
            let b = gtk::Button::with_label(name);
            b.add_css_class("suggested-action");
            b
        } else {
            gtk::Button::from_icon_name(name)
        };
        button.set_tooltip_text(Some(tip));
        let (answer, done) = (result.clone(), main_loop.clone());
        button.connect_clicked(move |_| {
            answer.set(Some(action));
            done.quit();
        });
        bar.pack_end(&button);
    }

    let entry = gtk::Entry::builder()
        .placeholder_text("Type a label, then click the image")
        .visible(false)
        .build();
    entry.add_css_class("caption");
    entry.connect_activate(glib::clone!(
        #[weak]
        canvas,
        move |_| {
            canvas.grab_focus();
        }
    ));
    let (toolbar, shortcuts) = toolbar(&doc, &entry, &active, &hint);
    body.append(&toolbar);
    body.append(&entry);
    body.append(&layers);
    body.append(&status);

    let state = doc.clone();
    let preview = RefCell::new(Preview::default());
    base.set_draw_func(move |canvas, cr, w, h| {
        let scale = canvas
            .native()
            .and_then(|n| n.surface())
            .map_or(1., |s| s.scale());
        if let Err(e) = preview.borrow_mut().draw(&state.borrow(), cr, w, h, scale) {
            eprintln!("{e}");
        }
    });

    let state = doc.clone();
    canvas.set_draw_func(move |_, cr, w, h| {
        if let Err(e) = state.borrow().paint_draft(cr, w, h) {
            eprintln!("{e}");
        }
    });
    let drag = gtk::GestureDrag::new();
    let state = doc.clone();
    let input = entry.clone();
    drag.connect_drag_begin(move |gesture, x, y| {
        let widget = gesture.widget().unwrap();
        let mut d = state.borrow_mut();
        let pos = d.map(&widget, x, y);
        if !d.bounds().contains(pos) {
            return;
        }
        let label = if d.tool == Tool::Number {
            (1 + d.marks.iter().filter(|m| m.tool == Tool::Number).count()).to_string()
        } else if d.tool == Tool::Text {
            input.text().to_string()
        } else {
            String::new()
        };
        if d.tool == Tool::Text && label.is_empty() {
            input.grab_focus();
            return;
        }
        widget.grab_focus();
        d.draft = Some(Mark {
            tool: d.tool,
            color: d.color,
            points: vec![pos],
            label,
        });
        widget.queue_draw();
    });
    for finish in [false, true] {
        let state = doc.clone();
        let refresh = refresh.clone();
        let update = move |gesture: &gtk::GestureDrag, dx: f64, dy: f64| {
            let Some((x, y)) = gesture.start_point() else {
                return;
            };
            let widget = gesture.widget().unwrap();
            let mut d = state.borrow_mut();
            let pos = d.map(&widget, x + dx, y + dy);
            d.update(pos, finish);
            if finish {
                refresh(&d);
            }
            widget.queue_draw();
        };
        if finish {
            drag.connect_drag_end(update);
        } else {
            drag.connect_drag_update(update);
        }
    }
    canvas.add_controller(drag);
    let keys = gtk::EventControllerKey::new();
    let (state, answer, done) = (doc.clone(), result.clone(), main_loop.clone());
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(&canvas));
    keys.connect_key_pressed(move |_, key, _, mods| {
        if state.borrow().draft.is_some() {
            if key == gdk::Key::Escape {
                state.borrow_mut().draft = None;
                canvas.queue_draw();
            }
            return glib::Propagation::Stop;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        match key {
            gdk::Key::Escape => done.quit(),
            gdk::Key::Return | gdk::Key::KP_Enter => {
                answer.set(Some(Action::Both));
                done.quit();
            }
            gdk::Key::s if ctrl => {
                answer.set(Some(Action::Save));
                done.quit();
            }
            gdk::Key::c if ctrl => {
                answer.set(Some(Action::Copy));
                done.quit();
            }
            gdk::Key::z | gdk::Key::Z if ctrl => {
                let btn = if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                    &redo
                } else {
                    &undo
                };
                btn.emit_clicked();
            }
            _ if !mods.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            ) && !entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) =>
            {
                let pressed = key.to_upper().to_unicode();
                let Some((shortcut, button)) = shortcuts.iter().find(|(c, _)| Some(*c) == pressed)
                else {
                    return glib::Propagation::Proceed;
                };
                if button.is_sensitive() {
                    button.set_active(true);
                    if *shortcut == 'T' {
                        entry.grab_focus();
                    } else {
                        canvas.grab_focus();
                    }
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    window.present();
    main_loop.run();
    window.destroy();
    result
        .get()
        .map(|action| doc.borrow().flatten().map(|img| (img, action)))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_matches_direct_paint_after_crop_undo_and_scale_changes() {
        let image = ImageSurface::create(Format::Rgb24, 640, 480).unwrap();
        let cr = Paint::new(&image).unwrap();
        for x in 0..640 {
            cr.set_source_rgb((x % 31) as f64 / 31., 0.3, 0.8);
            cr.rectangle(x as f64, 0., 1., 480.);
            cr.fill().unwrap();
        }
        let mut doc = Document {
            image,
            tool: Tool::Crop,
            color: COLORS[0],
            marks: vec![],
            redo: vec![],
            draft: None,
        };
        assert_eq!(
            doc.flatten().unwrap().to_raw_none(),
            doc.image.to_raw_none()
        );
        let mut preview = Preview::default();
        let mut check = |doc: &Document, scale: f64| {
            let (w, h) = (173, 120);
            let render = |cached: bool, preview: &mut Preview| {
                let out = ImageSurface::create(
                    Format::ARgb32,
                    (w as f64 * scale) as i32,
                    (h as f64 * scale) as i32,
                )
                .unwrap();
                out.set_device_scale(scale, scale);
                let cr = Paint::new(&out).unwrap();
                if cached {
                    preview.draw(doc, &cr, w, h, scale).unwrap();
                } else {
                    let (x, y, z) = doc.transform(w, h);
                    cr.translate(x, y);
                    cr.scale(z, z);
                    doc.paint_image(&cr).unwrap();
                    doc.paint_marks(&cr).unwrap();
                }
                drop(cr);
                out.take_data().unwrap().to_vec()
            };
            let expected = render(false, &mut preview);
            assert!(render(true, &mut preview) == expected);
            assert_eq!(preview.cached.is_some(), scale.fract() == 0.);
            if let Some((_, frame)) = &preview.cached {
                let first = frame.clone();
                assert!(render(true, &mut preview) == expected);
                assert_eq!(
                    preview.cached.as_ref().unwrap().1.to_raw_none(),
                    first.to_raw_none()
                );
            }
        };
        check(&doc, 1.);
        doc.marks.push(Mark {
            tool: Tool::Crop,
            color: COLORS[0],
            points: vec![(22., 30.), (420., 355.)],
            label: String::new(),
        });
        check(&doc, 1.);
        doc.history(false);
        check(&doc, 1.);
        check(&doc, 2.);
        check(&doc, 1.5);
    }

    #[test]
    fn draft_and_committed_mark_align_after_crop() {
        let mark = |tool, points| Mark {
            tool,
            points,
            color: COLORS[0],
            label: String::new(),
        };
        let mut doc = Document {
            image: ImageSurface::create(Format::Rgb24, 800, 600).unwrap(),
            tool: Tool::Redact,
            color: COLORS[0],
            marks: vec![mark(Tool::Crop, vec![(90., 40.), (690., 440.)])],
            redo: vec![],
            draft: Some(mark(Tool::Redact, vec![(102., 112.), (335., 300.)])),
        };
        let draw = |doc: &Document| {
            let out = ImageSurface::create(Format::ARgb32, 348, 248).unwrap();
            let cr = Paint::new(&out).unwrap();
            if doc.draft.is_some() {
                doc.paint_draft(&cr, 348, 248).unwrap();
            } else {
                let (x, y, z) = doc.transform(348, 248);
                cr.translate(x, y);
                cr.scale(z, z);
                doc.paint_marks(&cr).unwrap();
            }
            drop(cr);
            out.take_data().unwrap().to_vec()
        };
        let draft = draw(&doc);
        assert!(draft.iter().any(|b| *b != 0));
        doc.marks.push(doc.draft.take().unwrap());
        assert!(draw(&doc) == draft);
    }

    #[test]
    fn drag_samples_are_retained_only_for_freehand_strokes() {
        for (tool, _, _, _) in TOOLS {
            let mut doc = Document {
                image: ImageSurface::create(Format::ARgb32, 16, 16).unwrap(),
                tool,
                color: COLORS[0],
                marks: vec![],
                redo: vec![],
                draft: Some(Mark {
                    tool,
                    color: COLORS[0],
                    points: vec![(3., 1.)],
                    label: String::new(),
                }),
            };
            doc.update((7., 8.), false);
            doc.update((25., 10.), true);
            let points = &doc.marks[0].points;
            if matches!(tool, Tool::Pen | Tool::Highlight) {
                assert_eq!(points, &[(3., 1.), (7., 8.), (16., 10.)]);
            } else {
                assert_eq!(points, &[(3., 1.), (16., 10.)]);
            }
        }
    }

    #[test]
    fn crop_history_preserves_opaque_redaction_in_export() {
        let image = ImageSurface::create(Format::ARgb32, 8, 8).unwrap();
        let cr = Paint::new(&image).unwrap();
        cr.set_source_rgb(1., 1., 1.);
        cr.paint().unwrap();
        let mark = |tool, points| Mark {
            tool,
            points,
            color: COLORS[0],
            label: String::new(),
        };
        let mut doc = Document {
            image,
            tool: Tool::Crop,
            color: COLORS[0],
            marks: vec![
                mark(Tool::Redact, vec![(3.8, 3.2), (4.1, 4.9)]),
                mark(Tool::Crop, vec![(2., 2.), (6., 6.)]),
            ],
            redo: vec![],
            draft: None,
        };
        doc.history(false);
        assert_eq!(doc.bounds().width, 8.);
        doc.history(true);
        let output = doc.flatten().unwrap();
        assert_eq!((output.width(), output.height()), (4, 4));
        output
            .with_data(|bytes| {
                for (i, pixel) in bytes.chunks_exact(4).enumerate() {
                    let covered = matches!(i, 5 | 6 | 9 | 10);
                    let expected: u32 = if covered { 0xff000000 } else { 0xffffffff };
                    assert_eq!(pixel, expected.to_ne_bytes());
                }
            })
            .unwrap();
    }
}
