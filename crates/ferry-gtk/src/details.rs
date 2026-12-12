//! Shared by the details pane and the classic progress window: the segment bar with the connections of the selected download, and its
//! address, location and other facts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gettextrs::{gettext, ngettext, pgettext};
use gtk::prelude::*;
use gtk::{glib, pango};

use crate::application::Ferry;
use crate::download_object::{DownloadObject, DownloadState};
use crate::format::{self, fill};
use crate::segment_bar::SegmentBar;
use crate::table;

/// Rows of the connections table: the label widgets of one line.
struct ConnectionRow([gtk::Label; 5]);

struct Parts {
    root: gtk::Box,
    pages: gtk::Stack,
    /// Parts / Info.
    tabs: gtk::Stack,
    bar: SegmentBar,
    summary: gtk::Label,
    grid: gtk::Grid,
    rows: RefCell<Vec<ConnectionRow>>,
    spin: gtk::SpinButton,
    spin_box: gtk::Box,
    info: Vec<(&'static str, gtk::Label, gtk::Label)>,
    nothing: adw::StatusPage,
    current: RefCell<Option<(DownloadObject, glib::SignalHandlerId)>>,
    updating: Cell<bool>,
    ferry: Ferry,
}

impl Drop for Parts {
    fn drop(&mut self) {
        if let Some((d, handler)) = self.current.get_mut().take() {
            d.disconnect(handler);
        }
    }
}

#[derive(Clone)]
pub struct Details(Rc<Parts>);

fn info_keys() -> [(&'static str, String); 10] {
    [
        ("url", gettext("Address")),
        ("path", gettext("Saved To")),
        ("size", gettext("Size")),
        ("status", gettext("Status")),
        ("host", gettext("Server")),
        ("resumable", gettext("Can Resume")),
        ("checksum", gettext("Checksum")),
        ("mirrors", gettext("Mirrors")),
        ("added", gettext("Added")),
        // Translators: the time a download finished
        ("finished", pgettext("time", "Finished")),
    ]
}

impl Details {
    pub fn new(ferry: &Ferry) -> Self {
        // Parts page.
        let bar = SegmentBar::new();
        let summary = gtk::Label::builder().xalign(0.0).wrap(true).build();
        summary.add_css_class("dimmed");
        summary.add_css_class("numeric");
        let grid = gtk::Grid::builder().column_spacing(18).row_spacing(4).build();
        let headers = [gettext("Connection"), gettext("Range"), gettext("Done"), gettext("Speed"), gettext("Server")];
        for (i, h) in headers.iter().enumerate() {
            let l = gtk::Label::builder().label(h).xalign(if i == 1 || i == 4 { 0.0 } else { 1.0 }).build();
            l.add_css_class("caption-heading");
            l.add_css_class("dimmed");
            grid.attach(&l, i as i32, 0, 1, 1);
        }
        let grid_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&grid)
            .build();
        let parts_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        parts_page.append(bar.widget());
        parts_page.append(&summary);
        parts_page.append(&grid_scroll);

        // Info page.
        let info_grid = gtk::Grid::builder().column_spacing(18).row_spacing(6).build();
        let mut info = Vec::new();
        for (i, (key, title)) in info_keys().into_iter().enumerate() {
            let k = gtk::Label::builder().label(&title).xalign(1.0).valign(gtk::Align::Start).build();
            k.add_css_class("dimmed");
            let v = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .selectable(true)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .build();
            info_grid.attach(&k, 0, i as i32, 1, 1);
            info_grid.attach(&v, 1, i as i32, 1, 1);
            info.push((key, k, v));
        }
        let info_page =
            gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&info_grid).build();
        info_grid.set_margin_top(10);
        info_grid.set_margin_bottom(10);
        info_grid.set_margin_start(12);
        info_grid.set_margin_end(12);

        let nothing = adw::StatusPage::builder()
            .icon_name("view-list-bullet-symbolic")
            .title(gettext("No Download Selected"))
            .description(gettext("Select a download to see its parts and connections"))
            .build();
        nothing.add_css_class("compact");

        let pages = gtk::Stack::new();
        pages.add_titled(&parts_page, Some("parts"), &gettext("Parts"));
        pages.add_titled(&info_page, Some("info"), &gettext("Info"));
        let switcher = gtk::StackSwitcher::builder().stack(&pages).build();

        // Connections of the selected download, changeable while it runs.
        let spin = gtk::SpinButton::with_range(1.0, 32.0, 1.0);
        spin.set_valign(gtk::Align::Center);
        let spin_label = gtk::Label::builder().label(gettext("Connections")).mnemonic_widget(&spin).build();
        spin.update_property(&[gtk::accessible::Property::Label(&gettext("Connections for this download"))]);
        let spin_box = gtk::Box::builder().spacing(8).build();
        spin_box.append(&spin_label);
        spin_box.append(&spin);

        let top = gtk::CenterBox::builder().margin_start(12).margin_end(12).margin_top(6).build();
        top.set_start_widget(Some(&switcher));
        top.set_end_widget(Some(&spin_box));

        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(&top);
        content.append(&pages);

        let outer = gtk::Stack::new();
        outer.add_named(&nothing, Some("nothing"));
        outer.add_named(&content, Some("content"));

        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        root.add_css_class("view");
        root.append(&outer);

        let this = Details(Rc::new(Parts {
            root,
            pages: outer,
            tabs: pages,
            bar,
            summary,
            grid,
            rows: RefCell::new(Vec::new()),
            spin,
            spin_box,
            info,
            nothing,
            current: RefCell::new(None),
            updating: Cell::new(false),
            ferry: ferry.clone(),
        }));
        let weak = Rc::downgrade(&this.0);
        this.0.spin.connect_value_changed(move |spin| {
            let Some(p) = weak.upgrade() else { return };
            if p.updating.get() {
                return;
            }
            if let Some((d, _)) = p.current.borrow().as_ref() {
                p.ferry.set_download_connections(d, spin.value() as u32);
            }
        });
        this.show(&[]);
        this
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    /// Follows the selection: one download is shown in full, none or several show a short message.
    pub fn show(&self, selected: &[DownloadObject]) {
        let p = &self.0;
        if let Some((d, handler)) = p.current.borrow_mut().take() {
            d.disconnect(handler);
        }
        match selected {
            [d] => {
                let weak = Rc::downgrade(&self.0);
                let handler = d.connect_updated(move |d| {
                    if let Some(p) = weak.upgrade() {
                        Details(p).update(d);
                    }
                });
                *p.current.borrow_mut() = Some((d.clone(), handler));
                p.pages.set_visible_child_name("content");
                self.update(d);
            }
            [] => {
                p.nothing.set_title(&gettext("No Download Selected"));
                p.nothing.set_description(Some(&gettext("Select a download to see its parts and connections")));
                p.pages.set_visible_child_name("nothing");
            }
            many => {
                p.nothing.set_title(&table::selection_summary(many.len()));
                p.nothing.set_description(None);
                p.pages.set_visible_child_name("nothing");
            }
        }
    }

    fn update(&self, d: &DownloadObject) {
        let p = &self.0;
        let state = d.state();
        let size = d.size();

        // Parts.
        let segments = d.segments();
        let mut busy: Vec<_> = segments.iter().filter(|s| s.busy && s.end > s.start).copied().collect();
        busy.sort_by_key(|s| s.start);
        let parts = segments.iter().filter(|s| s.end > s.start).count();
        let done = segments.iter().filter(|s| s.end > s.start && s.pos >= s.end).count();
        let summary = if state == DownloadState::Completed {
            gettext("Download complete")
        } else if segments.is_empty() {
            match state {
                DownloadState::Downloading | DownloadState::Queued => gettext("Waiting for the server"),
                _ => gettext("The parts show up while the download runs"),
            }
        } else {
            // Translators: parts of a file, for example "3 of 12 parts done"
            let parts_text = fill(
                &ngettext("{} of {} part done", "{} of {} parts done", parts as u32),
                &[&done.to_string(), &parts.to_string()],
            );
            // Translators: the number of connections working right now
            let conns = fill(
                &ngettext("{} connection active", "{} connections active", busy.len() as u32),
                &[&busy.len().to_string()],
            );
            format!("{parts_text} · {conns}")
        };
        p.summary.set_label(&summary);
        let full_segments = if state == DownloadState::Completed && size > 0 {
            vec![ferry_core::segments::SegmentView { start: 0, end: size, pos: size, busy: false, speed: 0, source: 0 }]
        } else {
            segments.clone()
        };
        p.bar.set(full_segments, size, &summary);

        let host = d.host();
        let mut rows = p.rows.borrow_mut();
        while rows.len() < busy.len() {
            let i = rows.len() as i32 + 1;
            let labels: [gtk::Label; 5] = std::array::from_fn(|c| {
                let l = gtk::Label::builder()
                    .xalign(if c == 1 || c == 4 { 0.0 } else { 1.0 })
                    .ellipsize(pango::EllipsizeMode::End)
                    .build();
                l.add_css_class("numeric");
                l
            });
            for (c, l) in labels.iter().enumerate() {
                p.grid.attach(l, c as i32, i, 1, 1);
            }
            rows.push(ConnectionRow(labels));
        }
        for (i, row) in rows.iter().enumerate() {
            let visible = i < busy.len();
            for l in &row.0 {
                l.set_visible(visible);
            }
            if let Some(s) = busy.get(i) {
                let range = if s.end == u64::MAX {
                    fill(&gettext("from {}"), &[&format::size(s.start)])
                } else {
                    format!("{} – {}", format::size(s.start), format::size(s.end))
                };
                let pct = if s.end == u64::MAX || s.end == s.start {
                    format::size(s.pos - s.start)
                } else {
                    format!("{:.0} %", ((s.pos - s.start) as f64 / (s.end - s.start) as f64 * 100.0).floor())
                };
                row.0[0].set_label(&format!("#{}", i + 1));
                row.0[1].set_label(&range);
                row.0[2].set_label(&pct);
                row.0[3].set_label(&format::speed(s.speed));
                row.0[4].set_label(&d.source_host(s.source));
            }
        }
        drop(rows);

        // Connections spin: only while there is something left to download and the server supports parts.
        let can_change = !state.is_over() && !(d.size() > 0 && !d.resumable() && !d.host().is_empty());
        p.spin_box.set_sensitive(can_change);
        let wanted = match d.wanted_connections() {
            0 => p.ferry.default_connections(),
            n => n,
        };
        p.updating.set(true);
        p.spin.set_value(wanted as f64);
        p.updating.set(false);

        // Info.
        for (key, label, value) in &p.info {
            let text = match *key {
                "url" => d.url(),
                "path" => d.path(),
                "size" => {
                    if size > 0 {
                        format!("{} ({} B)", format::size(size), size)
                    } else {
                        gettext("Unknown")
                    }
                }
                "status" => table::status_text(d),
                "host" => host.clone(),
                "resumable" => {
                    if d.host().is_empty() {
                        String::new()
                    } else if d.resumable() {
                        gettext("Yes")
                    } else {
                        gettext("No: the server sends the file in one piece")
                    }
                }
                "checksum" => checksum_text(d),
                "mirrors" => mirrors_text(d),
                "added" => full_time(d.added()),
                "finished" => full_time(d.finished()),
                _ => String::new(),
            };
            label.set_visible(!text.is_empty());
            value.set_visible(!text.is_empty());
            value.set_label(&text);
        }
    }

    pub fn show_parts(&self) {
        self.0.tabs.set_visible_child_name("parts");
    }

    /// Opens the info page (row menu: Properties).
    pub fn show_info(&self) {
        self.0.tabs.set_visible_child_name("info");
    }
}

/// The checksum and what is known about it: matched, not checked, or checked when the download finishes.
fn checksum_text(d: &DownloadObject) -> String {
    let Some(c) = ferry_core::Checksum::parse(&d.checksum()) else { return String::new() };
    let state = match d.state() {
        _ if d.verified() => gettext("the file matches"),
        DownloadState::Completed => gettext("not checked"),
        DownloadState::Cancelled => String::new(),
        _ => gettext("checked when the download finishes"),
    };
    let head = if state.is_empty() { c.algo.name().to_string() } else { format!("{} · {state}", c.algo.name()) };
    format!("{head}\n{}", c.hex)
}

/// The mirrors: what the engine found this session, or how many there are until it checked them.
fn mirrors_text(d: &DownloadObject) -> String {
    let status = d.mirror_status();
    if !status.is_empty() {
        return status;
    }
    let count = d.mirror_list().len();
    if count == 0 {
        return String::new();
    }
    // Translators: the placeholder is a number of mirrors
    fill(
        &ngettext(
            "{} mirror, checked when the download starts",
            "{} mirrors, checked when the download starts",
            count as u32,
        ),
        &[&count.to_string()],
    )
}

/// What the engine said about the mirrors of a download, ready to show.
pub fn mirror_status(used: usize, dropped: &[(String, ferry_core::MirrorIssue)]) -> String {
    use ferry_core::MirrorIssue as M;
    // Translators: the placeholder is a number of mirrors
    let mut text = fill(&ngettext("{} mirror in use", "{} mirrors in use", used as u32), &[&used.to_string()]);
    for (link, issue) in dropped {
        let host = ferry_core::parse_link(link).map_or_else(|| link.clone(), |l| l.host);
        let why = match issue {
            M::BadLink => gettext("not a download link"),
            // Translators: the placeholder is a technical error message
            M::Unreachable(e) => fill(&gettext("could not be reached ({})"), &[e]),
            M::NoRanges => gettext("its server does not send parts of files"),
            M::OtherSize => gettext("a file of another size"),
            M::OtherContent => gettext("a different file"),
            // Translators: the placeholder is a technical error message
            M::Failed(e) => fill(&gettext("stopped working ({})"), &[e]),
        };
        // Translators: a mirror left out; the placeholders are its server and why
        text.push('\n');
        text.push_str(&fill(&gettext("Not used: {}, {}"), &[&host, &why]));
    }
    text
}

fn full_time(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    glib::DateTime::from_unix_local(unix).and_then(|t| t.format("%c")).map(|s| s.to_string()).unwrap_or_default()
}
