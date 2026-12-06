//! "Queues": the list of queues with a switch to start or stop each one, and a page per queue with its name, how many
//! of its downloads run at once, its schedule and what happens when it is done.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use ferry_core::{QueueId, Schedule};
use gettextrs::gettext;
use gtk::glib;

use crate::application::Ferry;
use crate::format::fill;
use crate::queues::{self, Queue, WhenDone};

#[derive(Clone)]
struct QueueDialog(Rc<Parts>);

struct Parts {
    ferry: Ferry,
    nav: adw::NavigationView,
    list: RefCell<Option<adw::PreferencesGroup>>,
    list_page: adw::PreferencesPage,
}

pub fn show(ferry: &Ferry) {
    let nav = adw::NavigationView::new();
    let list_page = adw::PreferencesPage::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&list_page));
    nav.add(&adw::NavigationPage::builder().title(gettext("Queues")).tag("list").child(&view).build());

    let this =
        QueueDialog(Rc::new(Parts { ferry: ferry.clone(), nav: nav.clone(), list: RefCell::new(None), list_page }));
    this.fill_list();
    // Back from a queue's page: its name or schedule may have changed.
    let weak = Rc::downgrade(&this.0);
    nav.connect_popped(move |_, _| {
        if let Some(p) = weak.upgrade() {
            QueueDialog(p).fill_list();
        }
    });

    let dialog =
        adw::Dialog::builder().title(gettext("Queues")).content_width(560).content_height(600).child(&nav).build();
    // The callbacks only hold weak references: the dialog keeps its state alive until it closes.
    let keep = RefCell::new(Some(this));
    dialog.connect_closed(move |_| {
        keep.borrow_mut().take();
    });
    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
}

impl QueueDialog {
    fn fill_list(&self) {
        let p = &self.0;
        if let Some(old) = p.list.borrow_mut().take() {
            p.list_page.remove(&old);
        }
        let add = gtk::Button::builder().icon_name("list-add-symbolic").valign(gtk::Align::Center).build();
        add.add_css_class("flat");
        add.set_tooltip_text(Some(&gettext("Add Queue")));
        add.update_property(&[gtk::accessible::Property::Label(&gettext("Add Queue"))]);
        let group = adw::PreferencesGroup::builder()
            .description(gettext(
                "Downloads wait in a queue. The main queue always runs; your own queues start with their switch or on a schedule.",
            ))
            .header_suffix(&add)
            .build();
        let weak = Rc::downgrade(p);
        add.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                let q = p.ferry.new_queue();
                QueueDialog(p).open(q.id);
            }
        });

        for q in p.ferry.queues() {
            let row = adw::ActionRow::builder().use_markup(false).title(q.title()).subtitle(subtitle(&q)).build();
            row.set_activatable(true);
            if !q.is_main() {
                let switch =
                    gtk::Switch::builder().active(p.ferry.queue_running(q.id)).valign(gtk::Align::Center).build();
                // Translators: accessible name of the switch that starts or stops a queue
                switch.update_property(&[gtk::accessible::Property::Label(&fill(&gettext("Run “{}”"), &[&q.title()]))]);
                let (f, id) = (p.ferry.clone(), q.id);
                switch.connect_active_notify(move |s| f.set_queue_running(id, s.is_active()));
                row.add_suffix(&switch);
            }
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (weak, id) = (Rc::downgrade(p), q.id);
            row.connect_activated(move |_| {
                if let Some(p) = weak.upgrade() {
                    QueueDialog(p).open(id);
                }
            });
            group.add(&row);
        }
        p.list_page.add(&group);
        *p.list.borrow_mut() = Some(group);
    }

    /// The page of one queue. Every change is saved at once.
    fn open(&self, id: QueueId) {
        let p = &self.0;
        let Some(q) = p.ferry.queues().into_iter().find(|q| q.id == id) else { return };
        let queue = Rc::new(RefCell::new(q.clone()));
        let page = adw::PreferencesPage::new();
        let nav_page = adw::NavigationPage::builder().title(q.title()).build();
        let save = {
            let (f, queue) = (p.ferry.clone(), queue.clone());
            move || f.update_queue(queue.borrow().clone())
        };
        let save = Rc::new(save);

        // ---- name and limit ----
        let general = adw::PreferencesGroup::new();
        if !q.is_main() {
            let name = adw::EntryRow::builder().use_markup(false).title(gettext("Name")).text(&q.name).build();
            let (queue, save, nav_page) = (queue.clone(), save.clone(), nav_page.clone());
            name.connect_changed(move |row| {
                queue.borrow_mut().name = row.text().trim().to_string();
                nav_page.set_title(&queue.borrow().title());
                save();
            });
            general.add(&name);
        }
        let limit = adw::SpinRow::with_range(0.0, 10.0, 1.0);
        limit.set_title(&gettext("Downloads at Once"));
        limit.set_subtitle(&gettext("0 means no limit of its own; the limit for all downloads still applies"));
        limit.set_value(q.max_active as f64);
        {
            let (queue, save) = (queue.clone(), save.clone());
            limit.connect_value_notify(move |row| {
                queue.borrow_mut().max_active = row.value() as u32;
                save();
            });
        }
        general.add(&limit);
        page.add(&general);

        // ---- schedule ----
        if !q.is_main() {
            page.add(&schedule_group(&queue, &save));
        }

        // ---- when done ----
        let done = adw::PreferencesGroup::builder()
            .title(gettext("When Done"))
            .description(gettext(
                "Only when no other download is running. Before suspending or shutting down, Ferry waits a minute so you can cancel.",
            ))
            .build();
        let labels: Vec<String> = WhenDone::ALL.iter().map(|w| w.label()).collect();
        let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        let when =
            adw::ComboRow::builder().use_markup(false).title(gettext("When the Queue Is Done")).model(&model).build();
        when.set_selected(WhenDone::ALL.iter().position(|w| *w == q.when_done).unwrap_or(0) as u32);
        {
            let (queue, save) = (queue.clone(), save.clone());
            when.connect_selected_notify(move |row| {
                queue.borrow_mut().when_done = WhenDone::ALL.get(row.selected() as usize).copied().unwrap_or_default();
                save();
            });
        }
        done.add(&when);
        page.add(&done);

        // ---- delete ----
        if !q.is_main() {
            let delete = gtk::Button::builder()
                .label(gettext("_Delete Queue"))
                .use_underline(true)
                .halign(gtk::Align::Center)
                .build();
            delete.add_css_class("destructive-action");
            delete.add_css_class("pill");
            let group = adw::PreferencesGroup::new();
            group.add(&delete);
            page.add(&group);
            let (weak, queue) = (Rc::downgrade(p), queue.clone());
            delete.connect_clicked(move |button| {
                let Some(p) = weak.upgrade() else { return };
                let title = queue.borrow().title();
                let dialog = adw::AlertDialog::builder()
                    // Translators: the placeholder is a queue name
                    .heading(fill(&gettext("Delete “{}”?"), &[&title]))
                    .body(gettext("Its downloads move to the main queue."))
                    .default_response("cancel")
                    .close_response("cancel")
                    .build();
                dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("delete", &gettext("_Delete"))]);
                dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
                let id = queue.borrow().id;
                dialog.connect_response(None, move |_, response| {
                    if response == "delete" {
                        p.ferry.remove_queue(id);
                        p.nav.pop();
                    }
                });
                dialog.present(Some(button));
            });
        }

        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        nav_page.set_child(Some(&view));
        p.nav.push(&nav_page);
    }
}

fn subtitle(q: &Queue) -> String {
    let when = if q.is_main() {
        gettext("Always running")
    } else {
        q.schedule.as_ref().map(queues::schedule_summary).unwrap_or_else(|| gettext("Started by hand"))
    };
    if q.when_done == WhenDone::Nothing {
        when
    } else {
        // Translators: a queue's schedule, then what happens when it is done
        fill(&gettext("{} · then: {}"), &[&when, &q.when_done.label()])
    }
}

/// Start on a schedule: the days, the start time and an optional stop time.
fn schedule_group(queue: &Rc<RefCell<Queue>>, save: &Rc<impl Fn() + 'static>) -> adw::PreferencesGroup {
    let current =
        queue.borrow().schedule.unwrap_or(Schedule { days: Schedule::EVERY_DAY, start: 23 * 60, stop: Some(7 * 60) });
    let group = adw::PreferencesGroup::builder().title(gettext("Schedule")).build();
    let enabled = adw::SwitchRow::builder()
        .use_markup(false)
        .title(gettext("Start on a Schedule"))
        .subtitle(gettext("Ferry has to be running, also in the background"))
        .active(queue.borrow().schedule.is_some())
        .build();

    // The days get a line of their own: seven buttons next to the title leave it no room on a narrow dialog.
    let days_title = gtk::Label::builder().label(gettext("Days")).xalign(0.0).build();
    let days_box = gtk::Box::builder().homogeneous(true).hexpand(true).build();
    days_box.add_css_class("linked");
    days_box.update_property(&[gtk::accessible::Property::Label(&gettext("Days"))]);
    let days_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    days_inner.append(&days_title);
    days_inner.append(&days_box);
    let days_row = gtk::ListBoxRow::builder().activatable(false).selectable(false).child(&days_inner).build();
    let toggles: Vec<gtk::ToggleButton> = queues::day_names()
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let t = gtk::ToggleButton::builder().label(name).active(current.days & (1 << i) != 0).build();
            days_box.append(&t);
            t
        })
        .collect();

    let (start_row, start_h, start_m) = time_row(&gettext("Start At"), current.start);
    let stop_enabled = adw::SwitchRow::builder()
        .use_markup(false)
        .title(gettext("Stop at a Set Time"))
        .subtitle(gettext("Otherwise the queue runs until it is done"))
        .active(current.stop.is_some())
        .build();
    let (stop_row, stop_h, stop_m) = time_row(&gettext("Stop At"), current.stop.unwrap_or(7 * 60));

    for row in [days_row.upcast_ref::<gtk::Widget>(), start_row.upcast_ref(), stop_enabled.upcast_ref()] {
        enabled.bind_property("active", row, "sensitive").sync_create().build();
    }
    let stop_sensitive = {
        let (enabled, stop_enabled, stop_row) = (enabled.clone(), stop_enabled.clone(), stop_row.clone());
        move || stop_row.set_sensitive(enabled.is_active() && stop_enabled.is_active())
    };
    stop_sensitive();

    // Reads every control into the queue and saves it.
    let read = {
        let queue = queue.clone();
        let save = save.clone();
        let enabled = enabled.clone();
        let stop_enabled = stop_enabled.clone();
        let toggles = toggles.clone();
        let (start_h, start_m, stop_h, stop_m) = (start_h.clone(), start_m.clone(), stop_h.clone(), stop_m.clone());
        Rc::new(move || {
            let minute = |h: &gtk::SpinButton, m: &gtk::SpinButton| (h.value() as u16) * 60 + m.value() as u16;
            let mut days = 0u8;
            for (i, t) in toggles.iter().enumerate() {
                if t.is_active() {
                    days |= 1 << i;
                }
            }
            let schedule = Schedule {
                days,
                start: minute(&start_h, &start_m),
                stop: stop_enabled.is_active().then(|| minute(&stop_h, &stop_m)),
            };
            // No day ticked: keep the old schedule rather than one that never runs.
            if enabled.is_active() && !schedule.is_valid() {
                return;
            }
            queue.borrow_mut().schedule = enabled.is_active().then_some(schedule);
            save();
        })
    };
    {
        let (read, stop_sensitive) = (read.clone(), stop_sensitive.clone());
        enabled.connect_active_notify(move |_| {
            stop_sensitive();
            read();
        });
    }
    {
        let read = read.clone();
        stop_enabled.connect_active_notify(move |_| {
            stop_sensitive();
            read();
        });
    }
    for t in &toggles {
        let read = read.clone();
        t.connect_toggled(move |_| read());
    }
    for spin in [&start_h, &start_m, &stop_h, &stop_m] {
        let read = read.clone();
        spin.connect_value_changed(move |_| read());
    }

    group.add(&enabled);
    group.add(&days_row);
    group.add(&start_row);
    group.add(&stop_enabled);
    group.add(&stop_row);
    group
}

/// A row with hour and minute spin buttons (24-hour clock).
fn time_row(title: &str, minute: u16) -> (adw::ActionRow, gtk::SpinButton, gtk::SpinButton) {
    let row = adw::ActionRow::builder().use_markup(false).title(title).build();
    let spin = |max: f64, value: u16, label: String| {
        let s = gtk::SpinButton::with_range(0.0, max, 1.0);
        s.set_wrap(true);
        s.set_numeric(true);
        s.set_width_chars(2);
        s.set_valign(gtk::Align::Center);
        s.set_value(value as f64);
        s.update_property(&[gtk::accessible::Property::Label(&label)]);
        s.connect_output(|s| {
            s.set_text(&format!("{:02}", s.value() as u32));
            glib::Propagation::Stop
        });
        s
    };
    let hours = spin(23.0, minute / 60, fill(&gettext("{}, hours"), &[title]));
    let minutes = spin(59.0, minute % 60, fill(&gettext("{}, minutes"), &[title]));
    let colon = gtk::Label::new(Some(":"));
    let b = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
    b.append(&hours);
    b.append(&colon);
    b.append(&minutes);
    row.add_suffix(&b);
    (row, hours, minutes)
}
