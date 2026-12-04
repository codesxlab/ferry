//! A bar that shows which parts of a file are downloaded and where the connections are working right now.

use std::cell::RefCell;
use std::rc::Rc;

use ferry_core::segments::SegmentView;
use gtk::prelude::*;

#[derive(Default)]
struct Data {
    segments: Vec<SegmentView>,
    size: u64,
}

#[derive(Clone)]
pub struct SegmentBar {
    area: gtk::DrawingArea,
    data: Rc<RefCell<Data>>,
}

impl SegmentBar {
    pub fn new() -> Self {
        let area = gtk::DrawingArea::builder()
            .accessible_role(gtk::AccessibleRole::Img)
            .content_height(18)
            .hexpand(true)
            .build();
        area.add_css_class("segment-bar");
        let data: Rc<RefCell<Data>> = Rc::default();
        let d = data.clone();
        area.set_draw_func(move |area, cr, width, height| {
            draw(area, cr, width as f64, height as f64, &d.borrow());
        });
        Self { area, data }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// `description` is what screen readers say about the bar (it has no text of its own).
    pub fn set(&self, segments: Vec<SegmentView>, size: u64, description: &str) {
        *self.data.borrow_mut() = Data { segments, size };
        self.area.update_property(&[gtk::accessible::Property::Label(description)]);
        self.area.queue_draw();
    }
}

/// The accent blue of GNOME, light or dark. GTK 4.14 has no API to read the user's accent colour.
fn accent(dark: bool) -> gtk::gdk::RGBA {
    if dark { gtk::gdk::RGBA::new(0.471, 0.682, 0.929, 1.0) } else { gtk::gdk::RGBA::new(0.208, 0.518, 0.894, 1.0) }
}

fn set_color(cr: &gtk::cairo::Context, c: &gtk::gdk::RGBA, alpha: f32) {
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, (c.alpha() * alpha) as f64);
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(h / 2.0).min(w / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
    cr.close_path();
}

fn draw(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, data: &Data) {
    let fg = area.color();
    let blue = accent(adw::StyleManager::default().is_dark());
    let radius = 4.0;

    // Track.
    rounded(cr, 0.0, 0.0, w, h, radius);
    set_color(cr, &fg, 0.1);
    let _ = cr.fill_preserve();
    cr.save().ok();
    cr.clip();

    if data.size > 0 {
        let x = |byte: u64| (byte.min(data.size) as f64 / data.size as f64) * w;
        for s in &data.segments {
            if s.end <= s.start {
                continue;
            }
            // Downloaded part.
            set_color(cr, &blue, 1.0);
            cr.rectangle(x(s.start), 0.0, (x(s.pos) - x(s.start)).max(0.0), h);
            let _ = cr.fill();
            if s.busy && s.pos < s.end {
                // What this connection still has to fetch, and where it is now.
                set_color(cr, &blue, 0.28);
                cr.rectangle(x(s.pos), 0.0, x(s.end) - x(s.pos), h);
                let _ = cr.fill();
                set_color(cr, &fg, 0.85);
                cr.rectangle(x(s.pos) - 1.0, 0.0, 2.0, h);
                let _ = cr.fill();
            }
            // Thin border at the start of each part, so the parts read as blocks.
            if s.start > 0 {
                set_color(cr, &fg, 0.25);
                cr.rectangle(x(s.start) - 0.5, 0.0, 1.0, h);
                let _ = cr.fill();
            }
        }
    }
    cr.restore().ok();
}
