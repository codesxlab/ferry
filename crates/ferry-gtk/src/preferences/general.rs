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
    page
}
