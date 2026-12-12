//! Both layouts share the download list. The modern layout keeps a details pane under it,
//! while the classic layout opens a separate progress window for each download.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gdk, gio, glib};

use crate::application::Ferry;
use crate::classic::progress::Progress;
use crate::config::APP_ID;
use crate::details::Details;
use crate::download_object::{DownloadObject, DownloadState};
use crate::format::fill;
use crate::sidebar::{QueueEntry, Section, Sidebar};
use crate::table::{self, Table};

#[derive(Clone)]
pub struct FerryWindow(Rc<Parts>);

struct Parts {
    /// An `adw::ApplicationWindow`, except for the classic layout on Windows: a plain window keeps the system's own
    /// title bar there.
    window: gtk::ApplicationWindow,
    toasts: adw::ToastOverlay,
    layout: Layout,
    stack: gtk::Stack,
    filtered_empty: adw::StatusPage,
    filter: gtk::CustomFilter,
    filtered: gtk::FilterListModel,
    model: gio::ListStore,
    section: Rc<Cell<Section>>,
    sidebar: Sidebar,
    table: Table,
    /// "Move to Queue" in the row menu: one item per queue, rebuilt when the queues change.
    queue_menu: gio::Menu,
    ferry: Ferry,
}

enum Layout {
    Modern {
        split: adw::NavigationSplitView,
        content_page: adw::NavigationPage,
        details: Details,
        paned: gtk::Paned,
    },
    /// The status bar: how many downloads, and what is running.
    Classic {
        status_left: gtk::Label,
        status_right: gtk::Label,
        progress: RefCell<HashMap<u64, Progress>>,
    },
}

/// Actions on the selected downloads, in toolbar order: (action, icon, label).
fn toolbar_actions() -> [(&'static str, &'static str, String); 6] {
    [
        ("resume", "media-playback-start-symbolic", gettext("Resume")),
        ("pause", "media-playback-pause-symbolic", gettext("Pause")),
        ("restart", "view-refresh-symbolic", gettext("Restart")),
        ("cancel", "process-stop-symbolic", gettext("Cancel")),
        ("remove", "edit-delete-symbolic", gettext("Remove")),
        ("open-folder", "folder-open-symbolic", gettext("Show in Folder")),
    ]
}

fn row_menu(queue_menu: &gio::Menu, classic: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let open = gio::Menu::new();
    if classic {
        open.append(Some(&gettext("Progress")), Some("win.progress"));
    }
    open.append(Some(&gettext("_Open")), Some("win.open"));
    open.append(Some(&gettext("Pre_view")), Some("win.preview"));
    open.append(Some(&gettext("Show in _Folder")), Some("win.open-folder"));
    menu.append_section(None, &open);
    let control = gio::Menu::new();
    control.append(Some(&gettext("_Resume")), Some("win.resume"));
    control.append(Some(&gettext("_Pause")), Some("win.pause"));
    // Translators: ends a live stream (internet radio) and keeps what was recorded as the finished file
    control.append(Some(&gettext("Stop and _Keep")), Some("win.keep"));
    control.append(Some(&gettext("Re_start")), Some("win.restart"));
    control.append(Some(&gettext("_Cancel Download")), Some("win.cancel"));
    control.append(Some(&gettext("Download in _Order")), Some("win.in-order"));
    menu.append_section(None, &control);
    let more = gio::Menu::new();
    more.append_submenu(Some(&gettext("Move to _Queue")), queue_menu);
    more.append(Some(&gettext("Copy _Address")), Some("win.copy-url"));
    more.append(Some(&gettext("New _Link…")), Some("win.new-link"));
    more.append(Some(&gettext("C_hecksum…")), Some("win.checksum"));
    more.append(Some(&gettext("_Properties")), Some("win.properties"));
    more.append(Some(&gettext("Remove From _List")), Some("win.remove"));
    if classic {
        more.append(Some(&gettext("Move to _Trash")), Some("win.trash"));
    }
    menu.append_section(None, &more);
    menu
}

fn header_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let columns = gio::Menu::new();
    for id in table::COLUMNS.iter().filter(|id| **id != "name") {
        columns.append(Some(&table::column_title(id)), Some(&format!("win.column-{id}")));
    }
    menu.append_section(Some(&gettext("Columns")), &columns);
    menu
}

fn main_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let downloads = gio::Menu::new();
    downloads.append(Some(&gettext("Add _Many Links…")), Some("app.grab-links"));
    downloads.append(Some(&gettext("_Pause All")), Some("app.pause-all"));
    downloads.append(Some(&gettext("_Resume All")), Some("app.resume-all"));
    downloads.append(Some(&gettext("_Clear Finished")), Some("app.clear-finished"));
    downloads.append(Some(&gettext("_Queues and Schedules")), Some("app.queues"));
    menu.append_section(None, &downloads);
    let view = gio::Menu::new();
    view.append(Some(&gettext("Show _Details")), Some("win.show-details"));
    view.append_submenu(Some(&gettext("_Layout")), &layout_menu());
    menu.append_section(None, &view);
    let app_section = gio::Menu::new();
    app_section.append(Some(&gettext("_Preferences")), Some("app.preferences"));
    app_section.append(Some(&gettext("_Export Settings…")), Some("app.export-settings"));
    app_section.append(Some(&gettext("_Import Settings…")), Some("app.import-settings"));
    app_section.append(Some(&gettext("_About Ferry")), Some("app.about"));
    menu.append_section(None, &app_section);
    menu
}

/// The two window layouts, as radio items.
fn layout_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for (value, label) in [("modern", gettext("_Modern")), ("classic", gettext("_Classic"))] {
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("app.interface-style"), Some(&value.to_variant()));
        menu.append_item(&item);
    }
    menu
}

/// The classic menu bar.
fn menu_bar(queue_menu: &gio::Menu) -> gio::Menu {
    let bar = gio::Menu::new();

    let tasks = gio::Menu::new();
    let add = gio::Menu::new();
    add.append(Some(&gettext("_Add Download…")), Some("app.add"));
    add.append(Some(&gettext("Add _Many Links…")), Some("app.grab-links"));
    add.append(Some(&gettext("_Paste Link")), Some("app.paste"));
    tasks.append_section(None, &add);
    let manage = gio::Menu::new();
    manage.append(Some(&gettext("_Queues and Schedules…")), Some("app.queues"));
    manage.append(Some(&gettext("_Options…")), Some("app.preferences"));
    manage.append(Some(&gettext("_Export Settings…")), Some("app.export-settings"));
    manage.append(Some(&gettext("_Import Settings…")), Some("app.import-settings"));
    tasks.append_section(None, &manage);
    let quit = gio::Menu::new();
    quit.append(Some(&gettext("_Quit")), Some("app.quit"));
    tasks.append_section(None, &quit);
    bar.append_submenu(Some(&gettext("_Tasks")), &tasks);

    let file = gio::Menu::new();
    let open = gio::Menu::new();
    open.append(Some(&gettext("_Open")), Some("win.open"));
    open.append(Some(&gettext("Pre_view")), Some("win.preview"));
    open.append(Some(&gettext("Show in _Folder")), Some("win.open-folder"));
    file.append_section(None, &open);
    let more = gio::Menu::new();
    more.append(Some(&gettext("Copy _Address")), Some("win.copy-url"));
    more.append(Some(&gettext("New _Link…")), Some("win.new-link"));
    more.append(Some(&gettext("C_hecksum…")), Some("win.checksum"));
    more.append(Some(&gettext("_Properties")), Some("win.properties"));
    more.append(Some(&gettext("Remove From _List")), Some("win.remove"));
    more.append(Some(&gettext("Move to _Trash")), Some("win.trash"));
    file.append_section(None, &more);
    bar.append_submenu(Some(&gettext("_File")), &file);

    let downloads = gio::Menu::new();
    let control = gio::Menu::new();
    control.append(Some(&gettext("_Resume")), Some("win.resume"));
    control.append(Some(&gettext("_Pause")), Some("win.pause"));
    // Translators: ends a live stream (internet radio) and keeps what was recorded as the finished file
    control.append(Some(&gettext("Stop and _Keep")), Some("win.keep"));
    control.append(Some(&gettext("Re_start")), Some("win.restart"));
    control.append(Some(&gettext("_Cancel Download")), Some("win.cancel"));
    control.append(Some(&gettext("Download in _Order")), Some("win.in-order"));
    downloads.append_section(None, &control);
    let all = gio::Menu::new();
    all.append(Some(&gettext("Pause _All")), Some("app.pause-all"));
    all.append(Some(&gettext("Resume A_ll")), Some("app.resume-all"));
    downloads.append_section(None, &all);
    let tidy = gio::Menu::new();
    tidy.append(Some(&gettext("Clear _Finished")), Some("app.clear-finished"));
    tidy.append(Some(&gettext("Clear Ca_ncelled")), Some("app.clear-cancelled"));
    tidy.append_submenu(Some(&gettext("Move to _Queue")), queue_menu);
    downloads.append_section(None, &tidy);
    bar.append_submenu(Some(&gettext("_Downloads")), &downloads);

    let view = gio::Menu::new();
    let panes = gio::Menu::new();
    panes.append(Some(&gettext("Progress")), Some("win.progress"));
    panes.append(Some(&gettext("Show Progress for New Downloads")), Some("win.show-progress-window"));
    panes.append_submenu(Some(&gettext("_Columns")), &header_menu());
    view.append_section(None, &panes);
    view.append_section(Some(&gettext("Layout")), &layout_menu());
    bar.append_submenu(Some(&gettext("_View")), &view);

    let help = gio::Menu::new();
    help.append(Some(&gettext("Project _Website")), Some("app.website"));
    help.append(Some(&gettext("_Report a Problem")), Some("app.report-problem"));
    help.append(Some(&gettext("_About Ferry")), Some("app.about"));
    bar.append_submenu(Some(&gettext("_Help")), &help);
    bar
}

/// The classic toolbar: (action, picture, label). `None` is a separator.
fn classic_toolbar_actions() -> Vec<Option<(&'static str, &'static [u8], String)>> {
    vec![
        Some(("app.add", include_bytes!("icons/toolbar/add.png"), gettext("Add Download"))),
        None,
        Some(("win.resume", include_bytes!("icons/toolbar/resume.png"), gettext("Resume"))),
        Some(("win.pause", include_bytes!("icons/toolbar/pause.png"), gettext("Pause"))),
        Some(("app.pause-all", include_bytes!("icons/toolbar/pause-all.png"), gettext("Pause All"))),
        None,
        Some(("win.remove", include_bytes!("icons/toolbar/remove.png"), gettext("Remove"))),
        Some(("app.clear-finished", include_bytes!("icons/toolbar/clear-finished.png"), gettext("Clear Finished"))),
        None,
        Some(("app.preferences", include_bytes!("icons/toolbar/options.png"), gettext("Options"))),
        Some(("app.queues", include_bytes!("icons/toolbar/queues.png"), gettext("Queues"))),
        Some(("win.open-folder", include_bytes!("icons/toolbar/show-in-folder.png"), gettext("Show in Folder"))),
    ]
}

impl FerryWindow {
    pub fn new(ferry: &Ferry) -> Self {
        let classic = ferry.classic();
        let settings = ferry.settings();
        let window: gtk::ApplicationWindow = if classic && cfg!(windows) {
            gtk::ApplicationWindow::builder().application(ferry.app()).build()
        } else {
            adw::ApplicationWindow::builder().application(ferry.app()).build().upcast()
        };
        window.set_title(Some("Ferry"));
        window.set_icon_name(Some(APP_ID));
        window.set_default_size(settings.int("window-width"), settings.int("window-height"));
        window.set_maximized(settings.boolean("window-maximized"));
        window.set_size_request(360, 294);

        // ---- the list, filtered by the sidebar ----
        let model = ferry.model().clone();
        let section = Rc::new(Cell::new(Section::All));
        let s = section.clone();
        let filter = gtk::CustomFilter::new(move |item| {
            item.downcast_ref::<DownloadObject>().is_some_and(|d| s.get().matches(d))
        });
        let filtered = gtk::FilterListModel::new(Some(model.clone()), Some(filter.clone()));
        let queue_menu = gio::Menu::new();
        let table = Table::new(&filtered, &row_menu(&queue_menu, classic).upcast(), &header_menu().upcast(), classic);
        let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(table.widget()).build();

        // ---- empty states ----
        let start = gtk::Button::builder()
            .label(gettext("_Add Download"))
            .use_underline(true)
            .halign(gtk::Align::Center)
            .action_name("app.add")
            .build();
        start.add_css_class("pill");
        start.add_css_class("suggested-action");
        let empty = adw::StatusPage::builder()
            .icon_name("folder-download-symbolic")
            .title(gettext("No Downloads"))
            .description(gettext(
                "Add a link with the + button, paste one with Ctrl+V or drop it here. With the browser extension, downloads open in Ferry by themselves.",
            ))
            .child(&start)
            .build();
        let filtered_empty = adw::StatusPage::builder().icon_name("folder-download-symbolic").build();
        filtered_empty.add_css_class("compact");
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scrolled, Some("list"));
        stack.add_named(&filtered_empty, Some("filtered-empty"));

        let toasts = adw::ToastOverlay::new();
        let sidebar = Sidebar::new(classic);
        let layout = match window.downcast_ref::<adw::ApplicationWindow>() {
            Some(w) if !classic => {
                let details = Details::new(ferry);
                let paned = gtk::Paned::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .start_child(&stack)
                    .end_child(details.widget())
                    .resize_start_child(true)
                    .resize_end_child(false)
                    .shrink_end_child(false)
                    .build();
                details.widget().set_size_request(-1, 150);
                details.widget().set_visible(settings.boolean("show-details"));
                toasts.set_child(Some(&paned));
                Self::build_modern(w, &sidebar, &toasts, &table, details, paned)
            }
            _ => {
                table.widget().set_show_column_separators(true);
                table.widget().set_show_row_separators(true);
                toasts.set_child(Some(&stack));
                Self::build_classic(&window, &sidebar, &toasts, &queue_menu, &table)
            }
        };

        let this = FerryWindow(Rc::new(Parts {
            window,
            toasts,
            layout,
            stack,
            filtered_empty,
            filter,
            filtered,
            model,
            section,
            sidebar,
            table,
            queue_menu,
            ferry: ferry.clone(),
        }));
        this.setup_actions();
        this.setup_signals();
        this.setup_drop();
        this.setup_close();
        this.queues_changed();
        this
    }

    /// The modern layout: a sidebar beside the list, a header bar with the add button and the main menu.
    fn build_modern(
        window: &adw::ApplicationWindow,
        sidebar: &Sidebar,
        toasts: &adw::ToastOverlay,
        table: &Table,
        details: Details,
        paned: gtk::Paned,
    ) -> Layout {
        // ---- toolbar under the header bar ----
        let toolbar = gtk::Box::builder().spacing(4).build();
        toolbar.add_css_class("toolbar");
        let mut labels = Vec::new();
        for (i, (action, icon, label)) in toolbar_actions().into_iter().enumerate() {
            if i == 5 {
                toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
            }
            let content = adw::ButtonContent::builder().icon_name(icon).label(&label).build();
            let button = gtk::Button::builder().child(&content).action_name(format!("win.{action}")).build();
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
            toolbar.append(&button);
            labels.push(content);
        }

        // ---- header bars ----
        let add = gtk::Button::builder().icon_name("list-add-symbolic").action_name("app.add").build();
        add.set_tooltip_text(Some(&gettext("Add Download")));
        add.update_property(&[gtk::accessible::Property::Label(&gettext("Add Download"))]);
        let menu_button =
            gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&main_menu()).primary(true).build();
        menu_button.set_tooltip_text(Some(&gettext("Main Menu")));
        menu_button.update_property(&[gtk::accessible::Property::Label(&gettext("Main Menu"))]);
        let header = adw::HeaderBar::new();
        header.pack_start(&add);
        header.pack_end(&menu_button);

        let content_view = adw::ToolbarView::new();
        content_view.add_top_bar(&header);
        content_view.add_top_bar(&toolbar);
        content_view.set_content(Some(toasts));
        let content_page = adw::NavigationPage::builder().title(Section::All.title()).child(&content_view).build();

        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(sidebar.widget())
            .build();
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&adw::HeaderBar::new());
        sidebar_view.set_content(Some(&sidebar_scroll));
        let sidebar_page = adw::NavigationPage::builder().title("Ferry").child(&sidebar_view).build();

        let split = adw::NavigationSplitView::builder()
            .sidebar(&sidebar_page)
            .content(&content_page)
            .min_sidebar_width(190.0)
            .max_sidebar_width(260.0)
            // When collapsed (narrow window) the list comes first; the back button leads to the categories.
            .show_content(true)
            .build();
        window.set_content(Some(&split));

        // ---- narrow windows ----
        let medium = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 760sp").expect("a condition"));
        medium.add_setter(&split, "collapsed", Some(&true.to_value()));
        for l in &labels {
            medium.add_setter(l, "label", Some(&"".to_value()));
        }
        if let Some(c) = table.column("added") {
            medium.add_setter(&c, "visible", Some(&false.to_value()));
        }
        window.add_breakpoint(medium);
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 560sp").expect("a condition"));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        for l in &labels {
            narrow.add_setter(l, "label", Some(&"".to_value()));
        }
        for id in ["size", "status", "eta", "connections", "added"] {
            if let Some(c) = table.column(id) {
                narrow.add_setter(&c, "visible", Some(&false.to_value()));
            }
        }
        narrow.add_setter(details.widget(), "visible", Some(&false.to_value()));
        window.add_breakpoint(narrow);

        Layout::Modern { split, content_page, details, paned }
    }

    /// The classic layout: a menu bar, a toolbar with large buttons, the category tree beside the list and a
    /// status bar.
    fn build_classic(
        window: &gtk::ApplicationWindow,
        sidebar: &Sidebar,
        toasts: &adw::ToastOverlay,
        queue_menu: &gio::Menu,
        table: &Table,
    ) -> Layout {
        let menubar = gtk::PopoverMenuBar::from_model(Some(&menu_bar(queue_menu)));
        menubar.add_css_class("classic-menubar");
        menubar.update_property(&[gtk::accessible::Property::Label(&gettext("Main Menu"))]);

        let toolbar = gtk::Box::builder().spacing(1).build();
        toolbar.add_css_class("classic-toolbar");
        let mut tools = Vec::new();
        for item in classic_toolbar_actions() {
            let Some((action, picture, label)) = item else {
                toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
                continue;
            };
            let image = gtk::Image::builder().pixel_size(40).build();
            if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_static(picture)) {
                image.set_paintable(Some(&texture));
            }
            let text = gtk::Label::builder().label(&label).ellipsize(gtk::pango::EllipsizeMode::End).build();
            let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
            content.append(&image);
            content.append(&text);
            let button = gtk::Button::builder().child(&content).action_name(action).build();
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
            toolbar.append(&button);
            tools.push((image, text));
        }

        let tree_title = gtk::Label::builder().label(gettext("Categories")).xalign(0.0).build();
        tree_title.add_css_class("tree-heading");
        let tree_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(sidebar.widget())
            .build();
        let tree_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        tree_box.append(&tree_title);
        tree_box.append(&tree_scroll);
        let tree = gtk::Frame::builder().child(&tree_box).width_request(180).build();
        tree.add_css_class("classic-pane");
        let list_frame = gtk::Frame::builder().child(toasts).build();
        list_frame.add_css_class("classic-pane");
        let panes = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&tree)
            .end_child(&list_frame)
            .resize_start_child(false)
            .shrink_start_child(false)
            .position(226)
            .margin_start(3)
            .margin_end(3)
            .margin_top(3)
            .margin_bottom(1)
            .build();

        let status_left = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let status_right = gtk::Label::builder().xalign(1.0).build();
        status_right.add_css_class("transfer-rate");
        for l in [&status_left, &status_right] {
            l.add_css_class("caption");
            l.add_css_class("numeric");
        }
        let status = gtk::Box::builder().spacing(12).build();
        status.add_css_class("classic-statusbar");
        status.update_property(&[gtk::accessible::Property::Label(&gettext("Status"))]);
        status.append(&status_left);
        status.append(&status_right);

        let view = adw::ToolbarView::new();
        view.add_css_class("classic");
        let adw_window = window.downcast_ref::<adw::ApplicationWindow>();
        if adw_window.is_some() {
            view.add_top_bar(&adw::HeaderBar::new());
        }
        view.add_top_bar(&menubar);
        // Long translations and small windows can scroll without pushing actions out of reach.
        let toolbar_scroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&toolbar)
            .build();
        view.add_top_bar(&toolbar_scroll);
        view.set_content(Some(&panes));
        view.add_bottom_bar(&status);

        // Narrow windows: no tree, toolbar icons without text, fewer columns.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 640sp").expect("a condition"));
        narrow.add_setter(&tree, "visible", Some(&false.to_value()));
        for (image, label) in tools {
            narrow.add_setter(&label, "visible", Some(&false.to_value()));
            narrow.add_setter(&image, "pixel-size", Some(&24.to_value()));
        }
        for id in ["size", "eta", "connections", "added"] {
            if let Some(c) = table.column(id) {
                narrow.add_setter(&c, "visible", Some(&false.to_value()));
            }
        }
        match adw_window {
            Some(w) => {
                w.set_content(Some(&view));
                w.add_breakpoint(narrow);
            }
            None => {
                // The system draws the frame: the layout goes in a bin that knows the breakpoints.
                let bin = adw::BreakpointBin::builder().width_request(360).height_request(294).child(&view).build();
                bin.add_breakpoint(narrow);
                window.set_child(Some(&bin));
            }
        }
        Layout::Classic { status_left, status_right, progress: RefCell::default() }
    }

    fn setup_signals(&self) {
        let p = &self.0;
        let weak = Rc::downgrade(&self.0);
        p.sidebar.connect_changed(move |section| {
            let Some(p) = weak.upgrade() else { return };
            p.section.set(section);
            let w = FerryWindow(p);
            w.show_section_title();
            w.refilter();
        });
        let weak = Rc::downgrade(&self.0);
        p.sidebar.connect_activated(move || {
            if let Some(p) = weak.upgrade()
                && let Layout::Modern { split, .. } = &p.layout
            {
                split.set_show_content(true);
            }
        });
        let weak = Rc::downgrade(&self.0);
        p.table.connect_selection_changed(move || {
            if let Some(p) = weak.upgrade() {
                let w = FerryWindow(p);
                if let Layout::Modern { details, .. } = &w.0.layout {
                    details.show(&w.0.table.selected());
                }
                w.update_actions();
            }
        });
        let weak = Rc::downgrade(&self.0);
        p.table.connect_activate(move |d| {
            let Some(p) = weak.upgrade() else { return };
            if d.state() == DownloadState::Completed {
                p.ferry.launch(d.id(), false);
            } else {
                FerryWindow(p).show_progress(&d, false);
            }
        });
        for model in [p.model.upcast_ref::<gio::ListModel>(), p.filtered.upcast_ref()] {
            let weak = Rc::downgrade(&self.0);
            model.connect_items_changed(move |_, _, _, _| {
                if let Some(p) = weak.upgrade() {
                    let w = FerryWindow(p);
                    w.update_page();
                    w.0.sidebar.update_counts(&w.0.model);
                }
            });
        }

        // Coming to the front: a link copied meanwhile can be offered (Wayland only allows reading it now).
        let ferry = p.ferry.clone();
        p.window.connect_is_active_notify(move |w| {
            if w.is_active() {
                ferry.check_clipboard();
            }
        });

        // Hidden columns and the details pane follow the settings.
        let settings = p.ferry.settings().clone();
        p.table.set_hidden(&settings.strv("hidden-columns").iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let weak = Rc::downgrade(&self.0);
        settings.connect_changed(None, move |s, key| {
            let Some(p) = weak.upgrade() else { return };
            match key {
                "hidden-columns" => p.table.set_hidden(&s.strv(key).iter().map(|s| s.to_string()).collect::<Vec<_>>()),
                "show-details" => {
                    if let Layout::Modern { details, .. } = &p.layout {
                        details.widget().set_visible(s.boolean(key));
                    }
                }
                _ => {}
            }
        });
        // Total speed in the window title (taskbar, window switcher), when asked for.
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_seconds_local(1, move || {
            let Some(p) = weak.upgrade() else { return glib::ControlFlow::Break };
            FerryWindow(p.clone()).update_status();
            let mut title = "Ferry".to_string();
            if p.ferry.settings().boolean("speed-in-title") {
                let total: u64 = (0..p.model.n_items())
                    .filter_map(|i| p.model.item(i).and_downcast::<DownloadObject>())
                    .filter(|d| d.state() == DownloadState::Downloading)
                    .map(|d| d.speed())
                    .sum();
                if total > 0 {
                    title = format!("{} – Ferry", crate::format::speed(total));
                }
            }
            if p.window.title().as_deref() != Some(title.as_str()) {
                p.window.set_title(Some(&title));
            }
            glib::ControlFlow::Continue
        });
        // The pane keeps the details height the user chose.
        let weak = Rc::downgrade(&self.0);
        let Layout::Modern { paned, .. } = &p.layout else { return };
        paned.connect_map(move |paned| {
            let Some(p) = weak.upgrade() else { return };
            let height = p.ferry.settings().int("details-height").max(150);
            let paned = paned.clone();
            glib::idle_add_local_once(move || {
                let total = paned.height();
                if total > height + 120 {
                    paned.set_position(total - height);
                }
            });
        });
    }

    fn setup_actions(&self) {
        let window = &self.0.window;
        let selection_action = |name: &str, f: fn(&Ferry, &[DownloadObject])| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(&self.0);
            action.connect_activate(move |_, _| {
                if let Some(p) = weak.upgrade() {
                    f(&p.ferry, &p.table.selected());
                }
            });
            window.add_action(&action);
        };
        selection_action("resume", |f, s| f.resume_all_of(s));
        selection_action("pause", |f, s| f.pause_all_of(s));
        selection_action("keep", |f, s| f.keep_all_of(s));
        selection_action("restart", |f, s| f.restart_all_of(s));
        selection_action("cancel", |f, s| f.cancel_all_of(s));
        selection_action("remove", |f, s| f.remove_all_of(s));
        if matches!(self.0.layout, Layout::Classic { .. }) {
            selection_action("trash", |f, s| f.trash_all_of(s));
        }
        selection_action("open", |f, s| {
            if let [d] = s {
                f.launch(d.id(), false);
            }
        });
        selection_action("open-folder", |f, s| {
            if let Some(d) = s.first() {
                f.launch(d.id(), true);
            }
        });
        selection_action("checksum", |f, s| {
            if let [d] = s {
                crate::checksum_dialog::show(f, d);
            }
        });
        selection_action("preview", |f, s| {
            if let [d] = s {
                f.preview(d);
            }
        });
        let action = gio::SimpleAction::new_stateful("in-order", None, &false.to_variant());
        let weak = Rc::downgrade(&self.0);
        action.connect_change_state(move |action, value| {
            let (Some(p), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>())) else { return };
            action.set_state(&on.to_variant());
            p.ferry.set_sequential(&p.table.selected(), on);
        });
        window.add_action(&action);
        selection_action("new-link", |f, s| {
            if let [d] = s {
                crate::relink::ask(f, d);
            }
        });
        selection_action("copy-url", |_, s| {
            let urls: Vec<String> = s.iter().map(|d| d.url()).collect();
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&urls.join("\n"));
            }
        });
        let action = gio::SimpleAction::new("move-to-queue", Some(glib::VariantTy::UINT32));
        let weak = Rc::downgrade(&self.0);
        action.connect_activate(move |_, param| {
            if let (Some(p), Some(queue)) = (weak.upgrade(), param.and_then(|v| v.get::<u32>())) {
                p.ferry.move_to_queue(&p.table.selected(), queue);
            }
        });
        window.add_action(&action);

        let settings = self.0.ferry.settings();
        match &self.0.layout {
            Layout::Classic { .. } => {
                for (name, info) in [("progress", false), ("properties", true)] {
                    let action = gio::SimpleAction::new(name, None);
                    let weak = Rc::downgrade(&self.0);
                    action.connect_activate(move |_, _| {
                        if let Some(p) = weak.upgrade()
                            && let [d] = p.table.selected().as_slice()
                        {
                            FerryWindow(p).show_progress(d, info);
                        }
                    });
                    window.add_action(&action);
                }
                window.add_action(&settings.create_action("show-progress-window"));
            }
            Layout::Modern { .. } => {
                let action = gio::SimpleAction::new("properties", None);
                let weak = Rc::downgrade(&self.0);
                action.connect_activate(move |_, _| {
                    if let Some(p) = weak.upgrade()
                        && let Layout::Modern { details, .. } = &p.layout
                    {
                        let _ = p.ferry.settings().set_boolean("show-details", true);
                        details.show_info();
                    }
                });
                window.add_action(&action);
                window.add_action(&settings.create_action("show-details"));
            }
        }
        // One check item per column in the header menu.
        for id in table::COLUMNS.iter().filter(|id| **id != "name") {
            let hidden = settings.strv("hidden-columns").iter().any(|h| h == *id);
            let action = gio::SimpleAction::new_stateful(&format!("column-{id}"), None, &(!hidden).to_variant());
            let s = settings.clone();
            let id = id.to_string();
            action.connect_change_state(move |action, value| {
                let Some(show) = value.and_then(|v| v.get::<bool>()) else { return };
                action.set_state(&show.to_variant());
                let mut hidden: Vec<String> =
                    s.strv("hidden-columns").iter().map(|h| h.to_string()).filter(|h| *h != id).collect();
                if !show {
                    hidden.push(id.clone());
                }
                let _ = s.set_strv("hidden-columns", hidden.iter().map(String::as_str).collect::<Vec<_>>());
            });
            window.add_action(&action);
        }

        let app = self.0.ferry.app();
        app.set_accels_for_action("win.remove", &["Delete"]);
        app.set_accels_for_action("win.properties", &["<Alt>Return"]);
        app.set_accels_for_action("win.open-folder", &["<Control><Shift>o"]);
        app.set_accels_for_action("win.restart", &["<Control>r"]);
    }

    /// Enables the toolbar and menu actions that make sense for the selection.
    fn update_actions(&self) {
        let selected = self.0.table.selected();
        let any = |f: fn(DownloadState) -> bool| selected.iter().any(|d| f(d.state()));
        let single_done = matches!(selected.as_slice(), [d] if d.state() == DownloadState::Completed);
        let enabled = [
            ("resume", any(|s| matches!(s, DownloadState::Paused | DownloadState::Failed))),
            ("pause", any(DownloadState::is_active)),
            ("keep", selected.iter().any(Ferry::can_keep)),
            ("restart", !selected.is_empty()),
            ("cancel", any(|s| !s.is_over())),
            ("remove", !selected.is_empty()),
            ("trash", !selected.is_empty() && selected.iter().all(|d| d.state().is_finished() && !d.path().is_empty())),
            ("open", single_done),
            ("open-folder", selected.first().is_some_and(|d| !d.path().is_empty())),
            ("copy-url", !selected.is_empty()),
            ("new-link", matches!(selected.as_slice(), [d] if crate::relink::can_relink(d))),
            ("preview", matches!(selected.as_slice(), [d] if Ferry::can_preview(d))),
            ("checksum", matches!(selected.as_slice(), [d] if crate::checksum_dialog::applies(d))),
            // A stream has no end to fetch towards: it always arrives in order.
            ("in-order", selected.iter().any(|d| d.video().is_empty() && !d.state().is_over() && !Ferry::can_keep(d))),
            ("move-to-queue", selected.iter().any(|d| !d.state().is_over())),
            ("properties", selected.len() == 1),
            ("progress", selected.len() == 1),
        ];
        for (name, on) in enabled {
            if let Some(action) = self.0.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(on);
            }
        }
        // The check mark follows the first selected download.
        if let Some(action) = self.0.window.lookup_action("in-order").and_downcast::<gio::SimpleAction>() {
            action.set_state(&selected.first().is_some_and(|d| d.sequential()).to_variant());
        }
    }

    /// Only interactive, single additions may open a window automatically.
    pub fn show_new_download(&self, id: u64) {
        if self.0.ferry.settings().boolean("show-progress-window")
            && let Some(d) = self.0.ferry.get(id)
        {
            self.show_progress(&d, false);
        }
    }

    fn show_progress(&self, d: &DownloadObject, info: bool) {
        let Layout::Classic { progress, .. } = &self.0.layout else { return };
        let id = d.id();
        let mut windows = progress.borrow_mut();
        let item = windows.entry(id).or_insert_with(|| {
            let item = Progress::new(&self.0.ferry, &self.0.window, d);
            let weak = Rc::downgrade(&self.0);
            item.window.connect_close_request(move |_| {
                if let Some(p) = weak.upgrade()
                    && let Layout::Classic { progress, .. } = &p.layout
                {
                    progress.borrow_mut().remove(&id);
                }
                glib::Propagation::Proceed
            });
            item
        });
        item.present(info);
    }

    pub fn close_progress(&self, id: u64) {
        if let Layout::Classic { progress, .. } = &self.0.layout
            && let Some(item) = progress.borrow_mut().remove(&id)
        {
            item.window.destroy();
        }
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.0.window
    }

    pub fn toast(&self, text: &str) {
        // Plain text: file names and links must never be read as markup.
        self.0.toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }

    /// A toast with a button that runs `action`.
    pub fn toast_action(&self, text: &str, button: &str, action: &str) {
        let toast = adw::Toast::builder()
            .title(text)
            .use_markup(false)
            .button_label(button)
            .action_name(action)
            .timeout(8)
            .build();
        self.0.toasts.add_toast(toast);
    }

    /// The queues were added, renamed, started or stopped: the sidebar and the "Move to Queue" menu follow.
    pub fn queues_changed(&self) {
        let p = &self.0;
        let ferry = &p.ferry;
        let queues = ferry.queues();
        let entries: Vec<QueueEntry> = queues
            .iter()
            .map(|q| QueueEntry { id: q.id, title: q.title(), running: ferry.queue_running(q.id), main: q.is_main() })
            .collect();
        p.sidebar.set_queues(&entries);
        p.queue_menu.remove_all();
        let items = gio::Menu::new();
        for q in &queues {
            let item = gio::MenuItem::new(Some(&q.title()), None);
            item.set_action_and_target_value(Some("win.move-to-queue"), Some(&q.id.to_variant()));
            items.append_item(&item);
        }
        p.queue_menu.append_section(None, &items);
        let manage = gio::Menu::new();
        manage.append(Some(&gettext("_Edit Queues…")), Some("app.queues"));
        p.queue_menu.append_section(None, &manage);
        self.show_section_title();
        self.refilter();
    }

    /// The modern layout names the selected category above the list.
    fn show_section_title(&self) {
        if let Layout::Modern { content_page, .. } = &self.0.layout {
            content_page.set_title(&self.0.sidebar.title(self.0.section.get()));
        }
    }

    /// The classic status bar: the number of downloads, and how many run at what speed.
    fn update_status(&self) {
        let Layout::Classic { status_left, status_right, .. } = &self.0.layout else { return };
        let all: Vec<DownloadObject> =
            (0..self.0.model.n_items()).filter_map(|i| self.0.model.item(i).and_downcast()).collect();
        let n = all.len() as u32;
        // Translators: the status bar, the placeholder is a number
        status_left.set_label(&fill(&ngettext("{} download", "{} downloads", n), &[&n.to_string()]));
        let running: Vec<&DownloadObject> = all.iter().filter(|d| d.state() == DownloadState::Downloading).collect();
        let text = if running.is_empty() {
            crate::format::speed(0)
        } else {
            let speed: u64 = running.iter().map(|d| d.speed()).sum();
            let count = running.len() as u32;
            // Translators: the status bar, a number of downloads and the total speed, e.g. "2 downloading, 3 MB/s"
            fill(
                &ngettext("{} downloading, {}", "{} downloading, {}", count),
                &[&count.to_string(), &crate::format::speed(speed)],
            )
        };
        if status_right.label() != text {
            status_right.set_label(&text);
        }
    }

    /// Re-evaluates the filter, the counts and the actions after a state change.
    pub fn refilter(&self) {
        self.0.filter.changed(gtk::FilterChange::Different);
        self.0.sidebar.update_counts(&self.0.model);
        self.update_page();
        self.update_actions();
    }

    fn update_page(&self) {
        let p = &self.0;
        // The classic layout keeps the list with its column headers, empty or not.
        let page = if matches!(p.layout, Layout::Classic { .. }) {
            "list"
        } else if p.model.n_items() == 0 {
            "empty"
        } else if p.filtered.n_items() == 0 {
            let (title, description) = p.section.get().empty_text();
            p.filtered_empty.set_title(&title);
            p.filtered_empty.set_description(Some(&description));
            "filtered-empty"
        } else {
            "list"
        };
        p.stack.set_visible_child_name(page);
    }

    fn setup_drop(&self) {
        let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::COPY);
        let ferry = self.0.ferry.clone();
        drop.connect_drop(move |_, value, _, _| {
            let Ok(text) = value.get::<String>() else { return false };
            let links = ferry_core::links::extract(&text);
            if links.is_empty() {
                return false;
            }
            ferry.offer_links(&links);
            true
        });
        let content = match self.0.window.downcast_ref::<adw::ApplicationWindow>() {
            Some(w) => w.content(),
            None => self.0.window.child(),
        };
        if let Some(content) = content {
            content.add_controller(drop);
        }
    }

    fn setup_close(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0.window.connect_close_request(move |w| {
            let Some(parts) = weak.upgrade() else { return glib::Propagation::Proceed };
            let s = parts.ferry.settings();
            let _ = s.set_boolean("window-maximized", w.is_maximized());
            if !w.is_maximized() {
                let (width, height) = w.default_size();
                let _ = s.set_int("window-width", width);
                let _ = s.set_int("window-height", height);
            }
            if let Layout::Modern { details, paned, .. } = &parts.layout
                && details.widget().is_visible()
            {
                let height = paned.height() - paned.position();
                if height >= 150 {
                    let _ = s.set_int("details-height", height);
                }
            }
            // Downloads, scheduled queues or the panel icon keep Ferry running without its window.
            if parts.ferry.close_to_background() {
                if let Layout::Classic { progress, .. } = &parts.layout {
                    for (_, item) in progress.borrow_mut().drain() {
                        item.window.destroy();
                    }
                }
                w.set_visible(false);
                return glib::Propagation::Stop;
            }
            if parts.ferry.has_active_downloads() && s.boolean("confirm-quit") {
                FerryWindow(parts).request_quit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    /// Quits, after asking when downloads are running.
    pub fn request_quit(&self) {
        let app = self.0.ferry.app().clone();
        if !self.0.ferry.has_active_downloads() || !self.0.ferry.settings().boolean("confirm-quit") {
            app.quit();
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Quit Ferry?"))
            .body(gettext("Running downloads stop now and continue where they left off the next time you open Ferry."))
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("quit", &gettext("_Quit"))]);
        dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, response| {
            if response == "quit" {
                app.quit();
            }
        });
        dialog.present(Some(&self.0.window));
    }
}
