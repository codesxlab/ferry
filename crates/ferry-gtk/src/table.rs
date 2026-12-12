//! The download table: sortable columns, several rows can be selected, right click opens the row menu.

use std::cmp::Ordering;
use std::rc::Rc;

use gettextrs::{gettext, pgettext};
use gtk::prelude::*;
use gtk::{gio, glib, pango};

use crate::download_object::{DownloadObject, DownloadState};
use crate::format::{self, fill};

/// Column ids, also stored in the `hidden-columns` setting.
pub const COLUMNS: [&str; 8] = ["name", "size", "status", "progress", "speed", "eta", "connections", "added"];

pub fn column_title(id: &str) -> String {
    match id {
        "name" => gettext("Name"),
        "size" => gettext("Size"),
        "status" => gettext("Status"),
        "progress" => gettext("Progress"),
        "speed" => gettext("Speed"),
        "eta" => gettext("Time Left"),
        "connections" => gettext("Connections"),
        "added" => gettext("Added"),
        _ => id.to_string(),
    }
}

/// Short state text for the table and the details.
pub fn status_text(d: &DownloadObject) -> String {
    match d.state() {
        DownloadState::Queued => gettext("Waiting"),
        DownloadState::Downloading => pgettext("status", "Downloading"),
        DownloadState::Paused => pgettext("status", "Paused"),
        DownloadState::Completed => pgettext("status", "Finished"),
        DownloadState::Failed => {
            let error = d.error();
            if error.is_empty() { pgettext("status", "Failed") } else { error }
        }
        DownloadState::Cancelled => pgettext("status", "Cancelled"),
    }
}

/// The state in one or two words, for the narrow status column (the reason of a failure goes in the tooltip).
fn status_short(d: &DownloadObject) -> String {
    match d.state() {
        DownloadState::Failed => pgettext("status", "Failed"),
        _ => status_text(d),
    }
}

fn size_text(d: &DownloadObject) -> String {
    let size = d.size();
    if size == 0 { "—".into() } else { format::size(size) }
}

fn progress_text(d: &DownloadObject) -> String {
    match (d.state(), d.fraction()) {
        (DownloadState::Completed, _) => "100 %".into(),
        (_, Some(f)) => format!("{:.0} %", (f * 100.0).floor()),
        (_, None) if d.downloaded() > 0 => format::size(d.downloaded()),
        _ => String::new(),
    }
}

fn speed_text(d: &DownloadObject) -> String {
    if d.state() == DownloadState::Downloading && d.speed() > 0 { format::speed(d.speed()) } else { String::new() }
}

pub fn eta_seconds(d: &DownloadObject) -> Option<u64> {
    let (size, speed) = (d.size(), d.speed());
    (d.state() == DownloadState::Downloading && size > 0 && speed > 0)
        .then(|| size.saturating_sub(d.downloaded()) / speed.max(1))
}

fn eta_text(d: &DownloadObject) -> String {
    eta_seconds(d).map(format::duration).unwrap_or_default()
}

fn connections_text(d: &DownloadObject) -> String {
    if d.state() == DownloadState::Downloading { d.connections().to_string() } else { String::new() }
}

pub fn time_text(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    glib::DateTime::from_unix_local(unix)
        .and_then(|t| {
            let today = glib::DateTime::now_local()?;
            let same_day = t.year() == today.year() && t.day_of_year() == today.day_of_year();
            // Time only for today, the date otherwise.
            t.format(if same_day { "%H:%M" } else { "%x" })
        })
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The download of a cell's row. GTK passes the cell (`this`) first, then the parameter values.
fn cell_item(values: &[glib::Value]) -> Option<DownloadObject> {
    values.iter().find_map(|v| v.get::<Option<glib::Object>>().ok().flatten()?.downcast::<DownloadObject>().ok())
}

/// An expression that recomputes `f(item)` whenever one of `deps` (properties of the download) changes.
fn item_expression<R: glib::value::ValueType + Default + 'static>(
    deps: &[&str],
    f: impl Fn(&DownloadObject) -> R + 'static,
) -> gtk::ClosureExpression {
    let mut params: Vec<gtk::Expression> = vec![gtk::ColumnViewCell::this_expression("item").upcast()];
    for dep in deps {
        params.push(gtk::ColumnViewCell::this_expression("item").chain_property::<DownloadObject>(dep).upcast());
    }
    gtk::ClosureExpression::with_callback(params, move |values: &[glib::Value]| {
        cell_item(values).map(|d| f(&d)).unwrap_or_default()
    })
}

type Opener = Rc<dyn Fn(&gtk::Widget, &gtk::ColumnViewCell, f64, f64)>;

fn text_factory(
    deps: &'static [&'static str],
    xalign: f32,
    numeric: bool,
    text: fn(&DownloadObject) -> String,
    tooltip: fn(&DownloadObject) -> String,
    open_menu: Opener,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, obj| {
        let cell = obj.downcast_ref::<gtk::ColumnViewCell>().expect("a column view cell");
        let label = gtk::Label::builder().xalign(xalign).ellipsize(pango::EllipsizeMode::End).build();
        if numeric {
            label.add_css_class("numeric");
        }
        item_expression(deps, text).bind(&label, "label", Some(cell));
        item_expression(deps, tooltip).bind(&label, "tooltip-text", Some(cell));
        attach_menu(label.upcast_ref(), cell, open_menu.clone());
        cell.set_child(Some(&label));
    });
    factory
}

/// The file name with its type: the theme's symbolic icon, or the colour picture of its type in the classic layout.
fn name_factory(open_menu: Opener, classic: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, obj| {
        let cell = obj.downcast_ref::<gtk::ColumnViewCell>().expect("a column view cell");
        let icon = gtk::Image::new();
        let label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::Middle).build();
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&icon);
        row.append(&label);
        if classic {
            icon.set_pixel_size(16);
            item_expression(&["name"], |d| crate::sidebar::Section::Kind(d.category()).texture()).bind(
                &icon,
                "paintable",
                Some(cell),
            );
        } else {
            item_expression(&["name"], |d| {
                let (content_type, _) = gio::content_type_guess(Some(d.name().as_str()), None);
                Some(gio::content_type_get_symbolic_icon(&content_type))
            })
            .bind(&icon, "gicon", Some(cell));
        }
        item_expression(&["name"], |d| d.name()).bind(&label, "label", Some(cell));
        item_expression(&["name", "url"], |d| format!("{}\n{}", d.name(), d.url())).bind(
            &row,
            "tooltip-text",
            Some(cell),
        );
        attach_menu(row.upcast_ref(), cell, open_menu.clone());
        cell.set_child(Some(&row));
    });
    factory
}

fn progress_factory(open_menu: Opener) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, obj| {
        let cell = obj.downcast_ref::<gtk::ColumnViewCell>().expect("a column view cell");
        let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).hexpand(true).build();
        let label = gtk::Label::builder().xalign(1.0).width_chars(5).build();
        label.add_css_class("numeric");
        label.add_css_class("caption");
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&bar);
        row.append(&label);
        let deps: &[&str] = &["downloaded", "size", "state"];
        item_expression(
            deps,
            |d| if d.state() == DownloadState::Completed { 1.0 } else { d.fraction().unwrap_or(0.0) },
        )
        .bind(&bar, "fraction", Some(cell));
        item_expression(deps, progress_text).bind(&label, "label", Some(cell));
        attach_menu(row.upcast_ref(), cell, open_menu.clone());
        cell.set_child(Some(&row));
    });
    factory
}

/// Right click (or a long press on touch screens) opens the row menu for this row.
fn attach_menu(widget: &gtk::Widget, cell: &gtk::ColumnViewCell, open_menu: Opener) {
    let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
    let (w, c, o) = (widget.downgrade(), cell.downgrade(), open_menu.clone());
    click.connect_pressed(move |_, _, x, y| {
        if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
            o(&w, &c, x, y);
        }
    });
    widget.add_controller(click);
    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    let (w, c) = (widget.downgrade(), cell.downgrade());
    press.connect_pressed(move |_, x, y| {
        if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
            open_menu(&w, &c, x, y);
        }
    });
    widget.add_controller(press);
}

fn sorter(compare: fn(&DownloadObject, &DownloadObject) -> Ordering) -> gtk::CustomSorter {
    gtk::CustomSorter::new(move |a, b| match (a.downcast_ref::<DownloadObject>(), b.downcast_ref::<DownloadObject>()) {
        (Some(a), Some(b)) => compare(a, b).into(),
        _ => gtk::Ordering::Equal,
    })
}

#[derive(Clone)]
pub struct Table {
    view: gtk::ColumnView,
    selection: gtk::MultiSelection,
    columns: Rc<Vec<(&'static str, gtk::ColumnViewColumn)>>,
}

impl Table {
    /// `row_menu` is shown on right click; `header_menu` on the column headers (to show or hide columns).
    /// `classic`: the classic layout's colour file pictures.
    pub fn new(
        model: &impl IsA<gio::ListModel>,
        row_menu: &gio::MenuModel,
        header_menu: &gio::MenuModel,
        classic: bool,
    ) -> Self {
        let sorted = gtk::SortListModel::new(Some(model.clone()), None::<gtk::Sorter>);
        let selection = gtk::MultiSelection::new(Some(sorted.clone()));
        let view = gtk::ColumnView::builder().model(&selection).reorderable(true).build();
        view.add_css_class("data-table");
        view.update_property(&[gtk::accessible::Property::Label(&gettext("Downloads"))]);
        sorted.set_sorter(view.sorter().as_ref());

        let popover = gtk::PopoverMenu::from_model(Some(row_menu));
        popover.set_parent(&view);
        // A parented popover is not a regular child: let it go with the view (the window can be replaced).
        let p = popover.clone();
        view.connect_destroy(move |_| p.unparent());
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        let (v, sel) = (view.downgrade(), selection.downgrade());
        let open_menu: Opener = Rc::new(move |widget, cell, x, y| {
            let (Some(view), Some(selection)) = (v.upgrade(), sel.upgrade()) else { return };
            let pos = cell.position();
            if !selection.is_selected(pos) {
                selection.select_item(pos, true);
            }
            let point = widget.compute_point(&view, &gtk::graphene::Point::new(x as f32, y as f32));
            let (px, py) = point.map(|p| (p.x() as i32, p.y() as i32)).unwrap_or((0, 0));
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(px, py, 1, 1)));
            popover.popup();
        });

        let mut columns = Vec::new();
        let mut add = |id: &'static str, factory: gtk::SignalListItemFactory, s: gtk::CustomSorter, expand: bool| {
            let column = gtk::ColumnViewColumn::builder()
                .title(column_title(id))
                .factory(&factory)
                .sorter(&s)
                .resizable(true)
                .expand(expand)
                .header_menu(header_menu)
                .build();
            column.set_id(Some(id));
            view.append_column(&column);
            columns.push((id, column));
        };
        add(
            "name",
            name_factory(open_menu.clone(), classic),
            sorter(|a, b| a.name().to_lowercase().cmp(&b.name().to_lowercase())),
            true,
        );
        add(
            "size",
            text_factory(&["size"], 1.0, true, size_text, size_text, open_menu.clone()),
            sorter(|a, b| a.size().cmp(&b.size())),
            false,
        );
        add(
            "status",
            text_factory(&["state", "error"], 0.0, false, status_short, status_text, open_menu.clone()),
            sorter(|a, b| (a.state() as i32).cmp(&(b.state() as i32))),
            false,
        );
        add(
            "progress",
            progress_factory(open_menu.clone()),
            sorter(|a, b| {
                let f = |d: &DownloadObject| {
                    if d.state() == DownloadState::Completed { 1.0 } else { d.fraction().unwrap_or(0.0) }
                };
                f(a).total_cmp(&f(b))
            }),
            false,
        );
        add(
            "speed",
            text_factory(&["speed", "state"], 1.0, true, speed_text, speed_text, open_menu.clone()),
            sorter(|a, b| a.speed().cmp(&b.speed())),
            false,
        );
        add(
            "eta",
            text_factory(&["speed", "downloaded", "size", "state"], 1.0, true, eta_text, eta_text, open_menu.clone()),
            sorter(|a, b| eta_seconds(a).unwrap_or(u64::MAX).cmp(&eta_seconds(b).unwrap_or(u64::MAX))),
            false,
        );
        add(
            "connections",
            text_factory(&["connections", "state"], 1.0, true, connections_text, connections_text, open_menu.clone()),
            sorter(|a, b| a.connections().cmp(&b.connections())),
            false,
        );
        add(
            "added",
            text_factory(&["added"], 1.0, true, |d| time_text(d.added()), |d| time_text(d.added()), open_menu.clone()),
            sorter(|a, b| a.added().cmp(&b.added()).then(a.id().cmp(&b.id()))),
            false,
        );
        let columns = Rc::new(columns);
        // Newest first.
        if let Some((_, added)) = columns.iter().find(|(id, _)| *id == "added") {
            view.sort_by_column(Some(added), gtk::SortType::Descending);
        }
        // Widths that fit typical values.
        for (id, column) in columns.iter() {
            let width = match *id {
                "name" if classic => 120,
                "added" if classic => 94,
                "eta" if classic => 90,
                "size" => 84,
                "speed" => 88,
                "status" => 104,
                "progress" => 132,
                "eta" | "added" => 76,
                "connections" => 64,
                _ => -1,
            };
            column.set_fixed_width(width);
        }
        Self { view, selection, columns }
    }

    pub fn widget(&self) -> &gtk::ColumnView {
        &self.view
    }

    pub fn selected(&self) -> Vec<DownloadObject> {
        let bits = self.selection.selection();
        let mut out = Vec::new();
        if let Some((mut iter, first)) = gtk::BitsetIter::init_first(&bits) {
            let mut pos = Some(first);
            while let Some(p) = pos {
                if let Some(d) = self.selection.item(p).and_downcast::<DownloadObject>() {
                    out.push(d);
                }
                pos = iter.next();
            }
        }
        out
    }

    /// Runs `f` when the selection changes, also when selected rows leave the list (removed, or filtered out), which
    /// the selection itself does not report.
    pub fn connect_selection_changed(&self, f: impl Fn() + 'static) {
        let f = std::rc::Rc::new(f);
        let g = f.clone();
        self.selection.connect_selection_changed(move |_, _, _| g());
        self.selection.connect_items_changed(move |_, _, removed, _| {
            if removed > 0 {
                f();
            }
        });
    }

    /// Double click or Enter on a row.
    pub fn connect_activate(&self, f: impl Fn(DownloadObject) + 'static) {
        let selection = self.selection.clone();
        self.view.connect_activate(move |_, pos| {
            if let Some(d) = selection.item(pos).and_downcast::<DownloadObject>() {
                f(d);
            }
        });
    }

    pub fn set_hidden(&self, hidden: &[String]) {
        for (id, column) in self.columns.iter() {
            // The name always stays.
            column.set_visible(*id == "name" || !hidden.iter().any(|h| h == id));
        }
    }

    pub fn column(&self, id: &str) -> Option<gtk::ColumnViewColumn> {
        self.columns.iter().find(|(i, _)| *i == id).map(|(_, c)| c.clone())
    }
}

/// A one-line summary for several selected downloads.
pub fn selection_summary(n: usize) -> String {
    // Translators: the placeholder is a number of downloads
    fill(&gettext("{} downloads selected"), &[&n.to_string()])
}
