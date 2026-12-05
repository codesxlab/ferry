//! "Add Many Links": paste any text (a list, a message, a page's source), tick the links to download, filter them by
//! file type or name, and add them at once to a folder and a queue.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use ferry_core::Category;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib, pango};

use crate::add_dialog::display_path;
use crate::application::{Ferry, NewDownload};
use crate::categories;
use crate::format::fill;
use crate::sidebar::Section;

struct Item {
    url: String,
    name: String,
    host: String,
    category: Category,
    row: gtk::ListBoxRow,
    check: gtk::CheckButton,
}

struct Parts {
    ferry: Ferry,
    items: RefCell<Vec<Item>>,
    list: gtk::ListBox,
    search: gtk::SearchEntry,
    kind: gtk::DropDown,
    start: gtk::Button,
    found: gtk::Label,
}

/// The file types offered in the filter, after "All Types".
const KINDS: [Category; 7] = [
    Category::Video,
    Category::Audio,
    Category::Document,
    Category::Archive,
    Category::Program,
    Category::Image,
    Category::Other,
];

/// Opens the window with `text` already in it (links from the clipboard or a drop), or empty.
pub fn show(ferry: &Ferry, text: &str) {
    let input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    input.add_css_class("card");
    input.update_property(&[gtk::accessible::Property::Label(&gettext("Text with links"))]);
    let input_scroll =
        gtk::ScrolledWindow::builder().min_content_height(90).max_content_height(140).child(&input).build();
    let input_label = gtk::Label::builder()
        .label(gettext("Paste links or any text that contains them:"))
        .xalign(0.0)
        .mnemonic_widget(&input)
        .build();

    let search = gtk::SearchEntry::builder().placeholder_text(gettext("Filter by name")).hexpand(true).build();
    let mut kind_names = vec![gettext("All Types")];
    kind_names.extend(KINDS.iter().map(|k| Section::Kind(*k).title()));
    let kind = gtk::DropDown::builder()
        .model(&gtk::StringList::new(&kind_names.iter().map(String::as_str).collect::<Vec<_>>()))
        .build();
    kind.update_property(&[gtk::accessible::Property::Label(&gettext("File type"))]);
    let all = gtk::Button::builder().label(gettext("Select _All")).use_underline(true).build();
    let none = gtk::Button::builder().label(gettext("Select _None")).use_underline(true).build();
    let filters = gtk::Box::builder().spacing(8).build();
    filters.append(&search);
    filters.append(&kind);
    filters.append(&all);
    filters.append(&none);

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    list.update_property(&[gtk::accessible::Property::Label(&gettext("Links found"))]);
    let placeholder = gtk::Label::builder().label(gettext("No links yet")).margin_top(18).margin_bottom(18).build();
    placeholder.add_css_class("dimmed");
    list.set_placeholder(Some(&placeholder));
    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .min_content_height(200)
        .child(&list)
        .build();
    let found = gtk::Label::builder().xalign(0.0).build();
    found.add_css_class("dimmed");
    found.add_css_class("caption");

    // ---- where and when ----
    let chosen: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let folder = gtk::Label::builder()
        .label(display_path(&ferry.dest_dirs().default))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .build();
    let change = gtk::Button::builder().label(gettext("_Change…")).use_underline(true).build();
    let folder_label = gtk::Label::builder().label(gettext("Save to:")).xalign(0.0).mnemonic_widget(&change).build();
    let queues = ferry.queues();
    let titles: Vec<String> = queues.iter().map(|q| q.title()).collect();
    let queue = gtk::DropDown::builder()
        .model(&gtk::StringList::new(&titles.iter().map(String::as_str).collect::<Vec<_>>()))
        .build();
    let queue_label = gtk::Label::builder().label(gettext("Queue:")).xalign(0.0).mnemonic_widget(&queue).build();
    queue.set_visible(queues.len() > 1);
    queue_label.set_visible(queues.len() > 1);
    let start_now = gtk::CheckButton::builder().label(gettext("Start downloading now")).active(true).build();
    let options = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    options.attach(&folder_label, 0, 0, 1, 1);
    options.attach(&folder, 1, 0, 1, 1);
    options.attach(&change, 2, 0, 1, 1);
    options.attach(&queue_label, 0, 1, 1, 1);
    options.attach(&queue, 1, 1, 2, 1);
    options.attach(&start_now, 0, 2, 3, 1);

    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).build();
    let start = gtk::Button::builder().label(gettext("_Download")).use_underline(true).sensitive(false).build();
    start.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&start);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();
    body.append(&input_label);
    body.append(&input_scroll);
    body.append(&filters);
    body.append(&list_scroll);
    body.append(&found);
    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    body.append(&options);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title(gettext("Add Many Links"))
        .content_width(720)
        .content_height(640)
        .child(&view)
        .focus_widget(&input)
        .build();

    let p = Rc::new(Parts {
        ferry: ferry.clone(),
        items: RefCell::new(Vec::new()),
        list,
        search: search.clone(),
        kind: kind.clone(),
        start: start.clone(),
        found,
    });

    // Re-read the text a moment after the last change.
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let p = p.clone();
        input.buffer().connect_changed(move |buffer| {
            if let Some(source) = pending.borrow_mut().take() {
                source.remove();
            }
            let (p2, buffer, pending2) = (p.clone(), buffer.clone(), pending.clone());
            let source = glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                pending2.borrow_mut().take();
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                fill_list(&p2, &text);
            });
            *pending.borrow_mut() = Some(source);
        });
    }
    if !text.is_empty() {
        input.buffer().set_text(text);
        fill_list(&p, text);
    }
    {
        let p = p.clone();
        search.connect_search_changed(move |_| apply_filter(&p));
    }
    {
        let p = p.clone();
        kind.connect_selected_notify(move |_| apply_filter(&p));
    }
    for (button, on) in [(&all, true), (&none, false)] {
        let p = p.clone();
        button.connect_clicked(move |_| {
            // Only what the filter shows.
            for item in p.items.borrow().iter().filter(|i| i.row.is_visible()) {
                item.check.set_active(on);
            }
            update_count(&p);
        });
    }

    {
        let (c, label, d) = (chosen.clone(), folder.clone(), dialog.clone());
        change.connect_clicked(move |_| {
            let picker = gtk::FileDialog::builder().title(gettext("Save Downloads To")).modal(true).build();
            let parent = d.root().and_downcast::<gtk::Window>();
            let (c, label) = (c.clone(), label.clone());
            picker.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
                if let Ok(dir) = result
                    && let Some(path) = dir.path()
                {
                    label.set_label(&display_path(&path));
                    *c.borrow_mut() = Some(path);
                }
            });
        });
    }
    {
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
    }
    {
        let (p, d) = (p.clone(), dialog.clone());
        start.connect_clicked(move |_| {
            let queue_id = queues.get(queue.selected() as usize).map(|q| q.id);
            let picked: Vec<String> =
                p.items.borrow().iter().filter(|i| i.check.is_active()).map(|i| i.url.clone()).collect();
            for url in picked {
                p.ferry.add(NewDownload {
                    url,
                    dir: chosen.borrow().clone(),
                    queue: queue_id,
                    paused: !start_now.is_active(),
                    ..Default::default()
                });
            }
            d.close();
        });
    }
    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
}

/// Rebuilds the list from the text, keeping the ticks of links that were already there.
fn fill_list(p: &Rc<Parts>, text: &str) {
    let urls = ferry_core::links::extract(text);
    let old: Vec<(String, bool)> = p.items.borrow().iter().map(|i| (i.url.clone(), i.check.is_active())).collect();
    for item in p.items.borrow_mut().drain(..) {
        p.list.remove(&item.row);
    }
    let mut items = Vec::new();
    for url in urls {
        let name = crate::application::url_name_of(&url).unwrap_or_else(|| url.clone());
        let host = ferry_core::parse_link(&url).map(|l| l.host).unwrap_or_default();
        let category = categories::category_for(&name);
        let ticked = old.iter().find(|(u, _)| *u == url).is_none_or(|(_, on)| *on);
        let check = gtk::CheckButton::builder().active(ticked).valign(gtk::Align::Center).build();
        let icon = gtk::Image::from_icon_name(match category {
            Category::Video => "video-x-generic-symbolic",
            Category::Audio => "audio-x-generic-symbolic",
            Category::Document => "x-office-document-symbolic",
            Category::Archive => "package-x-generic-symbolic",
            Category::Program => "application-x-executable-symbolic",
            Category::Image => "image-x-generic-symbolic",
            Category::Other => "text-x-generic-symbolic",
        });
        let title = gtk::Label::builder().label(&name).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
        let sub = gtk::Label::builder().label(&host).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        sub.add_css_class("dimmed");
        sub.add_css_class("caption");
        let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        texts.append(&title);
        texts.append(&sub);
        let line =
            gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(10).margin_end(10).build();
        line.append(&check);
        line.append(&icon);
        line.append(&texts);
        let row = gtk::ListBoxRow::builder().child(&line).activatable(true).build();
        row.set_tooltip_text(Some(&url));
        // The check box carries the name for screen readers; the row toggles it.
        check.update_property(&[gtk::accessible::Property::Label(&format!("{name}, {host}"))]);
        let c = check.clone();
        row.connect_activate(move |_| c.set_active(!c.is_active()));
        let p2 = p.clone();
        check.connect_toggled(move |_| update_count(&p2));
        p.list.append(&row);
        items.push(Item { url, name, host, category, row, check });
    }
    *p.items.borrow_mut() = items;
    apply_filter(p);
}

fn apply_filter(p: &Rc<Parts>) {
    let needle = p.search.text().to_lowercase();
    let kind = match p.kind.selected() {
        0 => None,
        i => KINDS.get(i as usize - 1).copied(),
    };
    for item in p.items.borrow().iter() {
        let by_kind = kind.is_none_or(|k| item.category == k);
        let by_name = needle.is_empty() || item.name.to_lowercase().contains(&needle) || item.host.contains(&needle);
        item.row.set_visible(by_kind && by_name);
    }
    update_count(p);
}

fn update_count(p: &Rc<Parts>) {
    let items = p.items.borrow();
    let ticked = items.iter().filter(|i| i.check.is_active()).count() as u32;
    let total = items.len() as u32;
    // Translators: e.g. "12 links found, 10 selected"
    let text = fill(
        &ngettext("{} link found, {} selected", "{} links found, {} selected", total),
        &[&total.to_string(), &ticked.to_string()],
    );
    p.found.set_label(&text);
    p.start.set_sensitive(ticked > 0);
    let label = if ticked > 0 {
        // Translators: the button that adds the selected links; the placeholder is how many
        fill(&ngettext("_Download {}", "_Download {}", ticked), &[&ticked.to_string()])
    } else {
        gettext("_Download")
    };
    p.start.set_label(&label);
}
