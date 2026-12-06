//! Downloads: the folder, sorting by file type with editable extensions and folders, the queue.

use adw::prelude::*;
use ferry_core::{Category, Rules, builtin_extensions};
use gettextrs::gettext;
use gtk::gio;

use super::{spin_row, switch_row};
use crate::add_dialog::display_path;
use crate::application::Ferry;
use crate::categories;
use crate::sidebar::Section;

pub fn page(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let s = ferry.settings().clone();
    let page =
        adw::PreferencesPage::builder().title(gettext("Downloads")).icon_name("folder-download-symbolic").build();

    // Folder
    let folders = adw::PreferencesGroup::builder().title(gettext("Folder")).build();
    let folder = adw::ActionRow::builder().use_markup(false).title(gettext("Download Folder")).build();
    folder.set_subtitle(&display_path(&ferry.dest_dirs().default));
    let change =
        gtk::Button::builder().label(gettext("_Change…")).use_underline(true).valign(gtk::Align::Center).build();
    folder.add_suffix(&change);
    folder.set_activatable_widget(Some(&change));
    let (f, st, row, d) = (ferry.clone(), s.clone(), folder.clone(), dialog.clone());
    change.connect_clicked(move |_| {
        let (f, st, row) = (f.clone(), st.clone(), row.clone());
        pick_folder(&d, &gettext("Download Folder"), move |path| {
            let _ = st.set_string("download-dir", &path.to_string_lossy());
            row.set_subtitle(&display_path(&f.dest_dirs().default));
        });
    });
    folders.add(&folder);
    folders.add(&switch_row(
        &s,
        "sort-by-type",
        &gettext("Sort Into Folders by Type"),
        Some(&gettext("Each file type goes to its own folder, set below")),
    ));
    page.add(&folders);

    // File types
    let types = adw::PreferencesGroup::builder()
        .title(gettext("File Types"))
        .description(gettext(
            "Extensions decide the type of a file in the sidebar and its folder. Your extensions come first.",
        ))
        .build();
    for category in Category::ALL {
        types.add(&type_row(&s, dialog, category));
    }
    page.add(&types);

    // Queue
    let queue = adw::PreferencesGroup::builder().title(gettext("Queue")).build();
    queue.add(&spin_row(
        &s,
        "max-active",
        &gettext("Simultaneous Downloads"),
        &gettext("Others wait in the queue"),
        (1.0, 10.0, 1.0),
    ));
    queue.add(&switch_row(
        &s,
        "watch-clipboard",
        &gettext("Offer Copied Links"),
        Some(&gettext("A copied download link can be added with one click. On Wayland, Ferry notices it when its window is in front")),
    ));
    queue.add(&switch_row(
        &s,
        "browser-confirm",
        &gettext("Ask Before Downloading From the Browser"),
        Some(&gettext("Shows the Add Download window instead of starting at once")),
    ));
    page.add(&queue);
    page.add(&video_group(ferry, dialog));
    page
}

/// Videos: yt-dlp and Deno (with a button that sets up or updates both) and ffmpeg.
fn video_group(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Videos"))
        .description(gettext(
            "Videos on web pages are fetched with yt-dlp, which needs Deno for all of YouTube’s formats; ffmpeg joins the best video and sound. Setting up downloads yt-dlp and Deno, about 80 MB.",
        ))
        .build();
    let ytdlp = adw::ActionRow::builder().use_markup(false).title("yt-dlp").build();
    let button =
        gtk::Button::builder().label(gettext("_Set Up")).use_underline(true).valign(gtk::Align::Center).build();
    ytdlp.add_suffix(&button);
    let deno = adw::ActionRow::builder().use_markup(false).title("Deno").build();
    let ffmpeg = adw::ActionRow::builder().use_markup(false).title("ffmpeg").build();
    group.add(&ytdlp);
    group.add(&deno);
    group.add(&ffmpeg);
    let refresh = {
        let (ytdlp, deno, ffmpeg, button) = (ytdlp.clone(), deno.clone(), ffmpeg.clone(), button.clone());
        std::rc::Rc::new(move || {
            let (ytdlp, deno, ffmpeg, button) = (ytdlp.clone(), deno.clone(), ffmpeg.clone(), button.clone());
            gtk::glib::spawn_future_local(async move {
                let status = crate::video_tools::status().await;
                ytdlp.set_subtitle(&status.ytdlp);
                deno.set_subtitle(&status.deno);
                ffmpeg.set_subtitle(&status.ffmpeg);
                button.set_label(&if status.ytdlp_ready { gettext("_Update") } else { gettext("_Set Up") });
            });
        })
    };
    refresh();
    let (f, d) = (ferry.clone(), dialog.clone());
    button.connect_clicked(move |b| {
        let (d, refresh) = (d.clone(), refresh.clone());
        crate::video_tools::install(&f, b, move |text| {
            d.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
            refresh();
        });
    });
    group
}

fn pick_folder(dialog: &adw::PreferencesDialog, title: &str, done: impl Fn(std::path::PathBuf) + 'static) {
    let picker = gtk::FileDialog::builder().title(title).modal(true).build();
    let parent = dialog.root().and_downcast::<gtk::Window>();
    picker.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        if let Ok(dir) = result
            && let Some(path) = dir.path()
        {
            done(path);
        }
    });
}

fn folder_text(s: &gio::Settings, c: Category) -> String {
    match categories::folder(s, c) {
        Some(p) => display_path(&p),
        None => gettext("Download folder"),
    }
}

/// One expandable row per type: built-in extensions, the user's own, and the folder.
fn type_row(s: &gio::Settings, dialog: &adw::PreferencesDialog, c: Category) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(Section::Kind(c).title())
        .subtitle(folder_text(s, c))
        .build();

    let builtin = builtin_extensions(c);
    let builtin_row = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Built In"))
        .subtitle(if builtin.is_empty() {
            gettext("Everything that is not listed elsewhere")
        } else {
            builtin.join(", ")
        })
        .subtitle_selectable(true)
        .build();
    row.add_row(&builtin_row);

    let extra = adw::EntryRow::builder()
        .use_markup(false)
        .title(gettext("Your Extensions, Separated by Commas"))
        .text(categories::user_extensions(s, c).join(", "))
        .show_apply_button(true)
        .build();
    let st = s.clone();
    extra.connect_apply(move |entry| {
        let list = Rules::parse_list(&entry.text());
        entry.set_text(&list.join(", "));
        categories::set_user_extensions(&st, c, list);
    });
    row.add_row(&extra);

    let folder = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Folder When Sorting by Type"))
        .subtitle(folder_text(s, c))
        .build();
    let change = gtk::Button::builder().icon_name("folder-open-symbolic").valign(gtk::Align::Center).build();
    change.add_css_class("flat");
    change.set_tooltip_text(Some(&gettext("Choose Folder")));
    change.update_property(&[gtk::accessible::Property::Label(&gettext("Choose Folder"))]);
    let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").valign(gtk::Align::Center).build();
    reset.add_css_class("flat");
    reset.set_tooltip_text(Some(&gettext("Use the Default Folder")));
    reset.update_property(&[gtk::accessible::Property::Label(&gettext("Use the Default Folder"))]);
    folder.add_suffix(&change);
    folder.add_suffix(&reset);
    let (st, fr, er, d) = (s.clone(), folder.clone(), row.clone(), dialog.clone());
    change.connect_clicked(move |_| {
        let (st, fr, er) = (st.clone(), fr.clone(), er.clone());
        pick_folder(&d, &gettext("Choose Folder"), move |path| {
            categories::set_folder(&st, c, Some(path));
            fr.set_subtitle(&folder_text(&st, c));
            er.set_subtitle(&folder_text(&st, c));
        });
    });
    let (st, fr, er) = (s.clone(), folder.clone(), row.clone());
    reset.connect_clicked(move |_| {
        categories::set_folder(&st, c, None);
        fr.set_subtitle(&folder_text(&st, c));
        er.set_subtitle(&folder_text(&st, c));
    });
    row.add_row(&folder);
    row
}
