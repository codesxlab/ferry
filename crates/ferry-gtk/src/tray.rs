//! A status icon in the panel for desktops that show one (KDE Plasma, Cinnamon, Xfce, MATE, GNOME with the
//! AppIndicator extension, as on Ubuntu): the StatusNotifierItem and com.canonical.dbusmenu interfaces, served on the
//! application's own D-Bus connection. A click shows Ferry; the menu pauses, resumes or quits. Plain GNOME has no
//! panel icons, and nothing happens there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gettextrs::gettext;
use gtk::gio;
use gtk::glib::{self, Variant};
use gtk::prelude::*;

use crate::config::APP_ID;

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

const ITEM_XML: &str = r#"<node><interface name="org.kde.StatusNotifierItem">
  <property name="Category" type="s" access="read"/>
  <property name="Id" type="s" access="read"/>
  <property name="Title" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="IconName" type="s" access="read"/>
  <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
  <property name="ItemIsMenu" type="b" access="read"/>
  <property name="Menu" type="o" access="read"/>
  <method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
  <method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
  <method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
  <method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
  <signal name="NewTitle"/>
  <signal name="NewIcon"/>
  <signal name="NewToolTip"/>
  <signal name="NewStatus"><arg name="status" type="s"/></signal>
</interface></node>"#;

const MENU_XML: &str = r#"<node><interface name="com.canonical.dbusmenu">
  <property name="Version" type="u" access="read"/>
  <property name="TextDirection" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="IconThemePath" type="as" access="read"/>
  <method name="GetLayout">
    <arg name="parentId" type="i" direction="in"/><arg name="recursionDepth" type="i" direction="in"/>
    <arg name="propertyNames" type="as" direction="in"/>
    <arg name="revision" type="u" direction="out"/><arg name="layout" type="(ia{sv}av)" direction="out"/>
  </method>
  <method name="GetGroupProperties">
    <arg name="ids" type="ai" direction="in"/><arg name="propertyNames" type="as" direction="in"/>
    <arg name="properties" type="a(ia{sv})" direction="out"/>
  </method>
  <method name="GetProperty">
    <arg name="id" type="i" direction="in"/><arg name="name" type="s" direction="in"/>
    <arg name="value" type="v" direction="out"/>
  </method>
  <method name="Event">
    <arg name="id" type="i" direction="in"/><arg name="eventId" type="s" direction="in"/>
    <arg name="data" type="v" direction="in"/><arg name="timestamp" type="u" direction="in"/>
  </method>
  <method name="EventGroup">
    <arg name="events" type="a(isvu)" direction="in"/><arg name="idErrors" type="ai" direction="out"/>
  </method>
  <method name="AboutToShow"><arg name="id" type="i" direction="in"/><arg name="needUpdate" type="b" direction="out"/></method>
  <method name="AboutToShowGroup">
    <arg name="ids" type="ai" direction="in"/>
    <arg name="updatesNeeded" type="ai" direction="out"/><arg name="idErrors" type="ai" direction="out"/>
  </method>
  <signal name="ItemsPropertiesUpdated"><arg name="updatedProps" type="a(ia{sv})"/><arg name="removedProps" type="a(ias)"/></signal>
  <signal name="LayoutUpdated"><arg name="revision" type="u"/><arg name="parent" type="i"/></signal>
  <signal name="ItemActivationRequested"><arg name="id" type="i"/><arg name="timestamp" type="u"/></signal>
</interface></node>"#;

/// What a menu entry does.
#[derive(Clone, Copy)]
enum Entry {
    Show,
    PauseAll,
    ResumeAll,
    Quit,
    Separator,
}

/// The menu, in order; an entry's id is its index + 1 (0 is the root).
fn entries() -> [Entry; 6] {
    [Entry::Show, Entry::Separator, Entry::PauseAll, Entry::ResumeAll, Entry::Separator, Entry::Quit]
}

fn entry_props(entry: Entry) -> HashMap<String, Variant> {
    let mut p = HashMap::new();
    let label = match entry {
        Entry::Show => gettext("Show Ferry"),
        Entry::PauseAll => gettext("Pause All"),
        Entry::ResumeAll => gettext("Resume All"),
        Entry::Quit => gettext("Quit"),
        Entry::Separator => {
            p.insert("type".to_string(), "separator".to_variant());
            return p;
        }
    };
    p.insert("label".to_string(), label.to_variant());
    p
}

/// The serving side of the icon: dropping it removes the icon.
pub struct Tray {
    connection: gio::DBusConnection,
    registrations: Vec<gio::RegistrationId>,
    watch: Option<gio::WatcherId>,
    tooltip: Rc<RefCell<String>>,
}

impl Tray {
    /// Puts the icon up on `app`'s session connection. `act(name)` runs an application action by name ("show" means
    /// present the window).
    pub fn start(app: &gtk::Application, act: impl Fn(&str) + 'static) -> Option<Tray> {
        let connection = app.dbus_connection()?;
        let item = gio::DBusNodeInfo::for_xml(ITEM_XML).ok()?.lookup_interface("org.kde.StatusNotifierItem")?;
        let menu = gio::DBusNodeInfo::for_xml(MENU_XML).ok()?.lookup_interface("com.canonical.dbusmenu")?;
        let act = Rc::new(act);
        let tooltip = Rc::new(RefCell::new(String::new()));

        let a = act.clone();
        let t = tooltip.clone();
        let item_id = connection
            .register_object(ITEM_PATH, &item)
            .method_call(move |_, _, _, _, method, _, invocation| {
                if matches!(method, "Activate" | "SecondaryActivate") {
                    a("show");
                }
                invocation.return_value(None);
            })
            .property(move |_, _, _, _, name| match name {
                "Category" => "ApplicationStatus".to_variant(),
                "Id" => "ferry".to_variant(),
                "Title" => "Ferry".to_variant(),
                "Status" => "Active".to_variant(),
                "IconName" => APP_ID.to_variant(),
                "ToolTip" => {
                    let pixmaps: Vec<(i32, i32, Vec<u8>)> = Vec::new();
                    (APP_ID, pixmaps, "Ferry", t.borrow().clone()).to_variant()
                }
                "ItemIsMenu" => false.to_variant(),
                "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH.to_string())
                    .map(|p| p.to_variant())
                    .unwrap_or_else(|_| "/".to_variant()),
                _ => "".to_variant(),
            })
            .build()
            .ok()?;

        let a = act.clone();
        let menu_id = connection
            .register_object(MENU_PATH, &menu)
            .method_call(move |_, _, _, _, method, params, invocation| match method {
                "GetLayout" => {
                    let children: Vec<Variant> = entries()
                        .iter()
                        .enumerate()
                        .map(|(i, e)| (i as i32 + 1, entry_props(*e), Vec::<Variant>::new()).to_variant())
                        .collect();
                    let mut root = HashMap::new();
                    root.insert("children-display".to_string(), "submenu".to_variant());
                    invocation.return_value(Some(&(1u32, (0i32, root, children)).to_variant()));
                }
                "GetGroupProperties" => {
                    let ids = params.child_value(0).get::<Vec<i32>>().unwrap_or_default();
                    let props: Vec<(i32, HashMap<String, Variant>)> = entries()
                        .iter()
                        .enumerate()
                        .map(|(i, e)| (i as i32 + 1, *e))
                        .filter(|(id, _)| ids.is_empty() || ids.contains(id))
                        .map(|(id, e)| (id, entry_props(e)))
                        .collect();
                    invocation.return_value(Some(&(props,).to_variant()));
                }
                "GetProperty" => {
                    let id = params.child_value(0).get::<i32>().unwrap_or(0);
                    let name = params.child_value(1).get::<String>().unwrap_or_default();
                    let value = entries()
                        .get((id - 1).max(0) as usize)
                        .and_then(|e| entry_props(*e).remove(&name))
                        .unwrap_or_else(|| "".to_variant());
                    invocation.return_value(Some(&(value,).to_variant()));
                }
                "Event" => {
                    let id = params.child_value(0).get::<i32>().unwrap_or(0);
                    let event = params.child_value(1).get::<String>().unwrap_or_default();
                    if event == "clicked" {
                        run_entry(&*a, id);
                    }
                    invocation.return_value(None);
                }
                "EventGroup" => {
                    for i in 0..params.child_value(0).n_children() {
                        let ev = params.child_value(0).child_value(i);
                        if ev.child_value(1).get::<String>().as_deref() == Some("clicked") {
                            run_entry(&*a, ev.child_value(0).get::<i32>().unwrap_or(0));
                        }
                    }
                    invocation.return_value(Some(&(Vec::<i32>::new(),).to_variant()));
                }
                "AboutToShow" => invocation.return_value(Some(&(false,).to_variant())),
                "AboutToShowGroup" => {
                    invocation.return_value(Some(&(Vec::<i32>::new(), Vec::<i32>::new()).to_variant()));
                }
                _ => invocation.return_value(None),
            })
            .property(|_, _, _, _, name| match name {
                "Version" => 3u32.to_variant(),
                "TextDirection" => {
                    (if gtk::Widget::default_direction() == gtk::TextDirection::Rtl { "rtl" } else { "ltr" })
                        .to_variant()
                }
                "Status" => "normal".to_variant(),
                "IconThemePath" => Vec::<String>::new().to_variant(),
                _ => "".to_variant(),
            })
            .build();
        let menu_id = match menu_id {
            Ok(id) => id,
            Err(_) => {
                let _ = connection.unregister_object(item_id);
                return None;
            }
        };

        // Register with the panel now and whenever it (re)starts.
        let name = connection.unique_name()?.to_string();
        let watch = gio::bus_watch_name_on_connection(
            &connection,
            WATCHER,
            gio::BusNameWatcherFlags::NONE,
            move |conn, _, _| register(&conn, &name),
            |_, _| {},
        );
        Some(Tray { connection, registrations: vec![item_id, menu_id], watch: Some(watch), tooltip })
    }

    /// The hover text (running downloads and speed); the panel is told only when it changed.
    pub fn set_tooltip(&self, text: &str) {
        if *self.tooltip.borrow() == text {
            return;
        }
        *self.tooltip.borrow_mut() = text.to_string();
        let _ = self.connection.emit_signal(None, ITEM_PATH, "org.kde.StatusNotifierItem", "NewToolTip", None);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(w) = self.watch.take() {
            gio::bus_unwatch_name(w);
        }
        for id in self.registrations.drain(..) {
            let _ = self.connection.unregister_object(id);
        }
    }
}

fn run_entry(act: &dyn Fn(&str), id: i32) {
    match entries().get((id - 1).max(0) as usize) {
        Some(Entry::Show) => act("show"),
        Some(Entry::PauseAll) => act("pause-all"),
        Some(Entry::ResumeAll) => act("resume-all"),
        Some(Entry::Quit) => act("quit-now"),
        _ => {}
    }
}

fn register(connection: &gio::DBusConnection, name: &str) {
    connection.call(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        WATCHER,
        "RegisterStatusNotifierItem",
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        |_| {},
    );
}
