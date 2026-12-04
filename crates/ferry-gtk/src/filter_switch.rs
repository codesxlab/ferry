//! The All / Active / Finished switch in the header bar (and in the bottom bar on narrow windows).
//!
//! With the `gnome-50` feature (the Flatpak) it is an `AdwToggleGroup`. Without it Ferry builds against
//! libadwaita 1.5 / GTK 4.14 (Ubuntu 24.04 and friends), where the same switch is a row of linked toggle buttons.

use std::cell::RefCell;
use std::rc::Rc;

use gettextrs::gettext;
use gtk::prelude::*;

type Handler = Box<dyn Fn(&str)>;

#[derive(Clone)]
pub struct FilterSwitch(Rc<Inner>);

struct Inner {
    #[cfg(feature = "gnome-50")]
    group: adw::ToggleGroup,
    #[cfg(not(feature = "gnome-50"))]
    row: gtk::Box,
    #[cfg(not(feature = "gnome-50"))]
    buttons: Vec<(&'static str, gtk::ToggleButton)>,
    handlers: Rc<RefCell<Vec<Handler>>>,
}

fn entries() -> [(&'static str, String); 3] {
    [("all", gettext("All")), ("active", gettext("Active")), ("finished", gettext("Finished"))]
}

impl FilterSwitch {
    #[cfg(feature = "gnome-50")]
    pub fn new() -> Self {
        let group = adw::ToggleGroup::new();
        group.add_css_class("round");
        for (name, label) in entries() {
            group.add(adw::Toggle::builder().name(name).label(label).build());
        }
        group.set_active_name(Some("all"));
        let handlers: Rc<RefCell<Vec<Handler>>> = Rc::default();
        let h = handlers.clone();
        group.connect_active_name_notify(move |g| {
            let name = g.active_name().map(|n| n.to_string()).unwrap_or_default();
            h.borrow().iter().for_each(|f| f(&name));
        });
        Self(Rc::new(Inner { group, handlers }))
    }

    #[cfg(not(feature = "gnome-50"))]
    pub fn new() -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("linked");
        let mut buttons: Vec<(&'static str, gtk::ToggleButton)> = Vec::new();
        for (name, label) in entries() {
            let button = gtk::ToggleButton::with_label(&label);
            if let Some((_, first)) = buttons.first() {
                button.set_group(Some(first));
            }
            row.append(&button);
            buttons.push((name, button));
        }
        buttons[0].1.set_active(true);
        let handlers: Rc<RefCell<Vec<Handler>>> = Rc::default();
        for (name, button) in &buttons {
            let h = handlers.clone();
            let name = *name;
            button.connect_toggled(move |b| {
                if b.is_active() {
                    h.borrow().iter().for_each(|f| f(name));
                }
            });
        }
        Self(Rc::new(Inner { row, buttons, handlers }))
    }

    pub fn widget(&self) -> gtk::Widget {
        #[cfg(feature = "gnome-50")]
        return self.0.group.clone().upcast();
        #[cfg(not(feature = "gnome-50"))]
        return self.0.row.clone().upcast();
    }

    pub fn active_name(&self) -> String {
        #[cfg(feature = "gnome-50")]
        return self.0.group.active_name().map(|n| n.to_string()).unwrap_or_default();
        #[cfg(not(feature = "gnome-50"))]
        return self.0.buttons.iter().find(|(_, b)| b.is_active()).map(|(n, _)| n.to_string()).unwrap_or_default();
    }

    pub fn set_active_name(&self, name: &str) {
        if self.active_name() == name {
            return;
        }
        #[cfg(feature = "gnome-50")]
        self.0.group.set_active_name(Some(name));
        #[cfg(not(feature = "gnome-50"))]
        if let Some((_, b)) = self.0.buttons.iter().find(|(n, _)| *n == name) {
            b.set_active(true);
        }
    }

    /// Calls `f` with the new name whenever the selection changes.
    pub fn connect_changed(&self, f: impl Fn(&str) + 'static) {
        self.0.handlers.borrow_mut().push(Box::new(f));
    }

    /// Keeps two switches on the same selection.
    pub fn mirror(&self, other: &FilterSwitch) {
        let o = Rc::downgrade(&other.0);
        self.connect_changed(move |name| {
            if let Some(o) = o.upgrade() {
                FilterSwitch(o).set_active_name(name);
            }
        });
        let s = Rc::downgrade(&self.0);
        other.connect_changed(move |name| {
            if let Some(s) = s.upgrade() {
                FilterSwitch(s).set_active_name(name);
            }
        });
    }
}
