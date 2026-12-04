//! The main window: header bar with a filter, the download list, empty states, toasts and drag and drop.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use crate::add_dialog;
use crate::application::Ferry;
use crate::config::APP_ID;
use crate::download_object::{DownloadObject, DownloadState};
use crate::filter_switch::FilterSwitch;
use crate::row;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Active,
    Finished,
}

#[derive(Clone)]
pub struct FerryWindow(Rc<Parts>);

struct Parts {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    filtered_empty: adw::StatusPage,
    filter: gtk::CustomFilter,
    filtered: gtk::FilterListModel,
    model: gio::ListStore,
    mode: Rc<Cell<Filter>>,
    /// Header bar and bottom bar switch; kept here so their mirroring stays alive.
    _filters: [FilterSwitch; 2],
    ferry: Ferry,
}

/// GTK 4.14 gives wrapping labels without `max-width-chars` almost no natural width, so status page texts end up
/// in a column as narrow as their widest word. Newer GTK sizes them by the available width.
#[cfg(not(feature = "gnome-50"))]
fn widen_labels(widget: &gtk::Widget) {
    let mut child = widget.first_child();
    while let Some(w) = child {
        if let Some(label) = w.downcast_ref::<gtk::Label>() {
            label.set_max_width_chars(40);
        }
        widen_labels(&w);
        child = w.next_sibling();
    }
}

impl FerryWindow {
    pub fn new(ferry: &Ferry) -> Self {
        let settings = ferry.settings();
        let window = adw::ApplicationWindow::builder()
            .application(ferry.app())
            .title("Ferry")
            .icon_name(APP_ID)
            .default_width(settings.int("window-width"))
            .default_height(settings.int("window-height"))
            .maximized(settings.boolean("window-maximized"))
            .width_request(360)
            .height_request(294)
            .build();

        // Header bar: add, filter, menu.
        let add = gtk::Button::builder().icon_name("list-add-symbolic").action_name("app.add").build();
        add.set_tooltip_text(Some(&gettext("Add Download")));

        let menu = gio::Menu::new();
        let downloads = gio::Menu::new();
        downloads.append(Some(&gettext("_Pause All")), Some("app.pause-all"));
        downloads.append(Some(&gettext("_Resume All")), Some("app.resume-all"));
        downloads.append(Some(&gettext("_Clear Finished")), Some("app.clear-finished"));
        menu.append_section(None, &downloads);
        let app_section = gio::Menu::new();
        app_section.append(Some(&gettext("_Preferences")), Some("app.preferences"));
        app_section.append(Some(&gettext("_About Ferry")), Some("app.about"));
        menu.append_section(None, &app_section);
        let menu_button =
            gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).primary(true).build();
        menu_button.set_tooltip_text(Some(&gettext("Main Menu")));

        let toggles = FilterSwitch::new();
        // On narrow windows the filter moves from the header bar to a bottom bar.
        let bottom_toggles = FilterSwitch::new();
        toggles.mirror(&bottom_toggles);
        let bottom_bar = gtk::CenterBox::builder().center_widget(&bottom_toggles.widget()).build();
        bottom_bar.add_css_class("toolbar");

        let header = adw::HeaderBar::new();
        header.pack_start(&add);
        header.pack_end(&menu_button);
        header.set_title_widget(Some(&toggles.widget()));

        // The list.
        let mode = Rc::new(Cell::new(Filter::All));
        let m = mode.clone();
        let filter = gtk::CustomFilter::new(move |item| {
            let Some(d) = item.downcast_ref::<DownloadObject>() else { return false };
            match m.get() {
                Filter::All => true,
                Filter::Active => d.state() != DownloadState::Completed,
                Filter::Finished => d.state().is_finished(),
            }
        });
        let model = ferry.model().clone();
        let filtered = gtk::FilterListModel::new(Some(model.clone()), Some(filter.clone()));
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).build();
        list.add_css_class("boxed-list");
        list.update_property(&[gtk::accessible::Property::Label(&gettext("Downloads"))]);
        list.bind_model(Some(&filtered), |item| {
            row::build(item.downcast_ref::<DownloadObject>().expect("a download object"))
        });
        let clamp = adw::Clamp::builder()
            .maximum_size(860)
            .tightening_threshold(600)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .child(&list)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();

        // Empty states.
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

        #[cfg(not(feature = "gnome-50"))]
        for page in [&empty, &filtered_empty] {
            widen_labels(page.upcast_ref());
        }

        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scrolled, Some("list"));
        stack.add_named(&filtered_empty, Some("filtered-empty"));

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_bottom_bar(&bottom_bar);
        toolbar.set_reveal_bottom_bars(false);
        toolbar.set_content(Some(&toasts));
        window.set_content(Some(&toolbar));
        let narrow = adw::Breakpoint::new(
            adw::BreakpointCondition::parse("max-width: 520sp").expect("a valid breakpoint condition"),
        );
        narrow.add_setter(&toggles.widget(), "visible", Some(&false.to_value()));
        narrow.add_setter(&toolbar, "reveal-bottom-bars", Some(&true.to_value()));
        window.add_breakpoint(narrow);

        let this = FerryWindow(Rc::new(Parts {
            window,
            toasts,
            stack,
            filtered_empty,
            filter,
            filtered,
            model,
            mode,
            _filters: [toggles.clone(), bottom_toggles],
            ferry: ferry.clone(),
        }));

        let weak = Rc::downgrade(&this.0);
        toggles.connect_changed(move |name| {
            let Some(parts) = weak.upgrade() else { return };
            let mode = match name {
                "active" => Filter::Active,
                "finished" => Filter::Finished,
                _ => Filter::All,
            };
            parts.mode.set(mode);
            FerryWindow(parts).refilter();
        });
        for model in [this.0.model.upcast_ref::<gio::ListModel>(), this.0.filtered.upcast_ref()] {
            let weak = Rc::downgrade(&this.0);
            model.connect_items_changed(move |_, _, _, _| {
                if let Some(parts) = weak.upgrade() {
                    FerryWindow(parts).update_page();
                }
            });
        }
        this.update_page();
        this.setup_drop(&toolbar);
        this.setup_close();
        this
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.0.window
    }

    pub fn toast(&self, text: &str) {
        self.0.toasts.add_toast(adw::Toast::new(text));
    }

    /// Re-evaluates the filter after a state change.
    pub fn refilter(&self) {
        self.0.filter.changed(gtk::FilterChange::Different);
        self.update_page();
    }

    fn update_page(&self) {
        let p = &self.0;
        let page = if p.model.n_items() == 0 {
            "empty"
        } else if p.filtered.n_items() == 0 {
            let (title, description) = match p.mode.get() {
                Filter::Active => {
                    (gettext("Nothing Downloading"), gettext("Running and paused downloads show up here"))
                }
                _ => (gettext("Nothing Finished Yet"), gettext("Finished downloads show up here")),
            };
            p.filtered_empty.set_title(&title);
            p.filtered_empty.set_description(Some(&description));
            "filtered-empty"
        } else {
            "list"
        };
        p.stack.set_visible_child_name(page);
    }

    fn setup_drop(&self, target: &impl IsA<gtk::Widget>) {
        let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::COPY);
        let ferry = self.0.ferry.clone();
        drop.connect_drop(move |_, value, _, _| {
            let Ok(text) = value.get::<String>() else { return false };
            match text.lines().find_map(add_dialog::download_url) {
                Some(url) => {
                    add_dialog::show(&ferry, Some(url));
                    true
                }
                None => false,
            }
        });
        target.add_controller(drop);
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
            if parts.ferry.has_active_downloads() {
                FerryWindow(parts).request_quit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    /// Quits, after asking when downloads are running.
    pub fn request_quit(&self) {
        let app = self.0.ferry.app().clone();
        if !self.0.ferry.has_active_downloads() {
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
