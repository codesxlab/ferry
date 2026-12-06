//! General: quitting, sleep, existing files, what happens when a download finishes.

use adw::prelude::*;
use gettextrs::gettext;

use super::{choice_row, switch_row};
use crate::application::Ferry;

pub fn page(ferry: &Ferry) -> adw::PreferencesPage {
    let s = ferry.settings();
    let page =
        adw::PreferencesPage::builder().title(gettext("General")).icon_name("preferences-system-symbolic").build();

    let running = adw::PreferencesGroup::builder().title(gettext("While Downloading")).build();
    running.add(&switch_row(
        s,
        "confirm-quit",
        &gettext("Ask Before Quitting"),
        Some(&gettext("Running downloads continue where they stopped the next time either way")),
    ));
    running.add(&switch_row(
        s,
        "run-in-background",
        &gettext("Keep Running Without the Window"),
        Some(&gettext("Closing the window does not stop downloads or scheduled queues")),
    ));
    running.add(&switch_row(
        s,
        "show-tray-icon",
        &gettext("Show an Icon in the Panel"),
        Some(&gettext("On desktops that show panel icons, such as KDE Plasma, Cinnamon or Ubuntu")),
    ));
    running.add(&switch_row(
        s,
        "prevent-sleep",
        &gettext("Keep the Computer Awake"),
        Some(&gettext("While downloads run, the computer does not go to sleep on its own")),
    ));
    page.add(&running);

    let exists = adw::PreferencesGroup::builder()
        .title(gettext("When the File Already Exists"))
        .description(gettext("For new downloads whose file name is already taken in the folder"))
        .build();
    exists.add(&choice_row(
        s,
        "on-exists",
        &gettext("Existing File"),
        &["rename", "overwrite", "skip"],
        &[gettext("Save Under a New Name"), gettext("Replace It When Complete"), gettext("Skip the Download")],
    ));
    page.add(&exists);

    let finished = adw::PreferencesGroup::builder().title(gettext("When a Download Finishes")).build();
    finished.add(&switch_row(
        s,
        "notify",
        &gettext("Notify When Finished"),
        Some(&gettext("Only while Ferry’s window is not in front")),
    ));
    finished.add(&switch_row(s, "notify-errors", &gettext("Notify About Failed Downloads"), None));
    finished.add(&switch_row(s, "finished-dialog", &gettext("Show a Window With Open and Show in Folder"), None));
    page.add(&finished);

    let command = adw::PreferencesGroup::builder()
        .title(gettext("Command After Each Download"))
        .description(crate::application::finish_command_hint())
        .build();
    let enabled = switch_row(s, "finish-command-enabled", &gettext("Run a Command"), None);
    let line =
        adw::EntryRow::builder().use_markup(false).title(gettext("Command, for Example clamscan {file}")).build();
    line.set_text(&s.string("finish-command"));
    s.bind("finish-command-enabled", &line, "sensitive").get().build();
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).margin_top(6).build();
    problem.add_css_class("error");
    problem.add_css_class("caption");
    let (st, p) = (s.clone(), problem.clone());
    line.connect_changed(move |row| {
        let text = row.text();
        match crate::application::finish_command_problem(&text) {
            Some(why) => {
                row.add_css_class("error");
                p.set_label(&why);
                p.set_visible(true);
            }
            None => {
                row.remove_css_class("error");
                p.set_visible(false);
                let _ = st.set_string("finish-command", text.trim());
            }
        }
    });
    command.add(&enabled);
    command.add(&line);
    command.add(&problem);
    page.add(&command);
    page
}
