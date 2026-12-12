//! "Add Download": a link (filled from the clipboard), the folder, the number of connections, the queue, and for
//! video pages the quality to fetch with yt-dlp.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use crate::application::{Ferry, NewDownload};

/// Returns the text as a download link if it is a single http(s) URL with a host, normalised the way the engine reads
/// it (so the host the UI sees is the host the engine connects to).
pub fn download_url(text: &str) -> Option<String> {
    let candidate = text.trim().lines().next()?.trim();
    ferry_core::parse_link(candidate).map(|link| link.url)
}

/// Sites whose links are pages with a video, not files: the video options open by themselves for them.
const VIDEO_SITES: [&str; 16] = [
    "youtube.com",
    "youtu.be",
    "vimeo.com",
    "dailymotion.com",
    "twitch.tv",
    "tiktok.com",
    "instagram.com",
    "facebook.com",
    "x.com",
    "twitter.com",
    "reddit.com",
    "soundcloud.com",
    "bilibili.com",
    "rumble.com",
    "streamable.com",
    "bandcamp.com",
];

/// Reads the mirrors field: one link per line, empty lines ignored. `Err` when a line is not a download link.
pub fn read_mirrors(text: &str) -> Result<Vec<String>, ()> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| download_url(l).ok_or(())).collect()
}

pub fn is_video_site(url: &str) -> bool {
    ferry_core::parse_link(url)
        .is_some_and(|l| VIDEO_SITES.iter().any(|site| l.host == *site || l.host.ends_with(&format!(".{site}"))))
}

/// The quality choices: (label, request).
fn qualities() -> Vec<(String, ferry_core::VideoQuality)> {
    use ferry_core::VideoQuality as Q;
    vec![
        (gettext("Best Available"), Q::Best),
        (gettext("Up to 2160p (4K)"), Q::MaxHeight(2160)),
        (gettext("Up to 1080p"), Q::MaxHeight(1080)),
        (gettext("Up to 720p"), Q::MaxHeight(720)),
        (gettext("Up to 480p"), Q::MaxHeight(480)),
        (gettext("Sound Only"), Q::Audio),
    ]
}

pub fn show(ferry: &Ferry, url: Option<String>) {
    show_new(ferry, NewDownload { url: url.unwrap_or_default(), ..Default::default() });
}

/// In the classic layout the guessed name is a hint, not an override of the server's file name.
struct ClassicForm {
    grid: gtk::Grid,
    name: gtk::Entry,
    path: gtk::Entry,
}

impl ClassicForm {
    fn new(
        url: &gtk::Editable,
        change: &gtk::Button,
        connections: &adw::SpinRow,
        template: &NewDownload,
        dirs: ferry_core::DestDirs,
        chosen: Rc<RefCell<Option<PathBuf>>>,
    ) -> Self {
        let grid = gtk::Grid::builder().column_spacing(10).row_spacing(9).build();
        grid.add_css_class("form-grid");
        let field = |title: String, widget: &gtk::Widget, row, width| {
            let label = gtk::Label::builder().label(title).xalign(0.0).mnemonic_widget(widget).build();
            widget.bind_property("visible", &label, "visible").sync_create().build();
            grid.attach(&label, 0, row, 1, 1);
            grid.attach(widget, 1, row, width, 1);
        };
        url.set_hexpand(true);
        field(gettext("Address"), url.upcast_ref(), 0, 2);
        let name = gtk::Entry::builder().hexpand(true).activates_default(true).build();
        field(gettext("Name"), name.upcast_ref(), 1, 2);
        let path = gtk::Entry::builder().editable(false).hexpand(true).build();
        field(gettext("Save To"), path.upcast_ref(), 2, 1);
        change.add_css_class("browse-button");
        grid.attach(change, 2, 2, 1, 1);

        let line = gtk::Box::builder().spacing(6).build();
        let icon = gtk::Image::builder().pixel_size(22).build();
        let category =
            gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        line.append(&icon);
        line.append(&category);
        let count = gtk::SpinButton::new(Some(&connections.adjustment()), 1.0, 0);
        let label = gtk::Label::builder().label(gettext("Connections")).mnemonic_widget(&count).build();
        count.set_tooltip_text(Some(&gettext("Used when the server allows it")));
        line.append(&label);
        line.append(&count);
        connections.bind_property("visible", &line, "visible").sync_create().build();
        grid.attach(&line, 0, 3, 3, 1);

        let (original, filename) = (template.url.clone(), template.filename.clone());
        let refresh = {
            let (path, name) = (path.clone(), name.downgrade());
            Rc::new(move || {
                let Some(name) = name.upgrade() else { return };
                let text = name.text();
                let hint = name.placeholder_text().unwrap_or_default();
                let file = if !name.get_visible() {
                    ""
                } else if text.trim().is_empty() {
                    &hint
                } else {
                    text.trim()
                };
                let section = crate::sidebar::Section::Kind(dirs.rules.category_for(file));
                icon.set_paintable(section.texture().as_ref());
                category.set_label(&section.title());
                let dir = chosen.borrow().clone().unwrap_or_else(|| dirs.dir_for(file));
                path.set_text(&display_path(&dir));
                path.set_tooltip_text(Some(&dir.display().to_string()));
            })
        };
        refresh();
        let r = refresh.clone();
        name.connect_changed(move |_| r());
        let r = refresh.clone();
        name.connect_visible_notify(move |_| r());
        let entry = name.clone();
        url.connect_changed(move |row| {
            let link = download_url(&row.text());
            let hint = link
                .as_deref()
                .and_then(|u| filename.clone().filter(|_| u == original).or_else(|| crate::application::url_name_of(u)))
                .map(|n| ferry_core::naming::sanitize(&n));
            entry.set_placeholder_text(hint.as_deref());
            refresh();
        });
        Self { grid, name, path }
    }
}

/// The dialog filled from `template` (a link from the browser keeps its cookies and file name). An empty link is
/// taken from the clipboard.
pub fn show_new(ferry: &Ferry, template: NewDownload) {
    let dirs = ferry.dest_dirs();
    let chosen: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(template.dir.clone()));

    let classic = ferry.classic();
    let parent = ferry.window().map(|w| w.window().clone());
    let url_row: gtk::Editable = if classic {
        gtk::Entry::builder().input_purpose(gtk::InputPurpose::Url).activates_default(true).build().upcast()
    } else {
        adw::EntryRow::builder()
            .use_markup(false)
            .title(gettext("Link"))
            .input_purpose(gtk::InputPurpose::Url)
            .activates_default(true)
            .build()
            .upcast()
    };
    let folder_row = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Save To"))
        .subtitle(display_path(template.dir.as_ref().unwrap_or(&dirs.default)))
        .build();
    let change =
        gtk::Button::builder().label(gettext("_Change…")).use_underline(true).valign(gtk::Align::Center).build();
    if !classic {
        folder_row.add_suffix(&change);
        folder_row.set_activatable_widget(Some(&change));
    }
    let connections = adw::SpinRow::with_range(1.0, 32.0, 1.0);
    connections.set_title(&gettext("Connections"));
    connections.set_subtitle(&gettext("Used when the server allows it"));
    connections.set_value(template.connections.map_or_else(|| ferry.default_connections() as f64, |n| n as f64));
    let form = classic.then(|| ClassicForm::new(&url_row, &change, &connections, &template, dirs, chosen.clone()));

    let checksum_row = adw::EntryRow::builder()
        .use_markup(false)
        .title(gettext("Checksum, SHA-256 or SHA-512 (Optional)"))
        .activates_default(true)
        .build();
    if let Some(c) = &template.checksum {
        checksum_row.set_text(&c.to_string());
    }

    // Other links to the same file.
    let mirrors_view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(10)
        .bottom_margin(10)
        .left_margin(12)
        .right_margin(12)
        .build();
    mirrors_view.update_property(&[gtk::accessible::Property::Label(&gettext("Mirrors, one link per line"))]);
    mirrors_view.buffer().set_text(&template.mirrors.join("\n"));
    let mirrors_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(72)
        .max_content_height(160)
        .propagate_natural_height(true)
        .child(&mirrors_view)
        .build();
    let mirrors_hint = gettext("Other links to the same file, one per line; each is checked before it is used");
    let mirrors_row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(gettext("Mirrors (Optional)"))
        .subtitle(&mirrors_hint)
        .expanded(!template.mirrors.is_empty())
        .build();
    mirrors_row
        .add_row(&gtk::ListBoxRow::builder().activatable(false).selectable(false).child(&mirrors_scroll).build());

    // The queue, when there is more than the main one.
    let queues = ferry.queues();
    let titles: Vec<String> = queues.iter().map(|q| q.title()).collect();
    let queue_row = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Queue"))
        .model(&gtk::StringList::new(&titles.iter().map(String::as_str).collect::<Vec<_>>()))
        .visible(queues.len() > 1)
        .build();
    queue_row.set_selected(template.queue.and_then(|id| queues.iter().position(|q| q.id == id)).unwrap_or(0) as u32);

    // ---- video page ----
    let video_row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(gettext("Video Page"))
        .subtitle(gettext("Fetch the video on this page with yt-dlp (YouTube and many other sites)"))
        .show_enable_switch(true)
        .enable_expansion(template.video.is_some())
        .expanded(template.video.is_some())
        .build();
    let quality_labels: Vec<String> = qualities().into_iter().map(|(l, _)| l).collect();
    let quality = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Quality"))
        .model(&gtk::StringList::new(&quality_labels.iter().map(String::as_str).collect::<Vec<_>>()))
        .build();
    if ferry_core::tools::find_ffmpeg(&crate::application::data_dir()).is_none() {
        quality.set_subtitle(&gettext("Without ffmpeg, the best single file the site offers"));
    }
    let playlist = adw::SwitchRow::builder()
        .use_markup(false)
        .title(gettext("Whole Playlist"))
        .subtitle(gettext("When the link belongs to a playlist"))
        .build();
    let subtitles =
        adw::EntryRow::builder().use_markup(false).title(gettext("Subtitles, for Example en,tr (Optional)")).build();
    video_row.add_row(&quality);
    video_row.add_row(&playlist);
    video_row.add_row(&subtitles);
    // Known video sites switch the options on by themselves, until the user decides.
    let touched = std::rc::Rc::new(std::cell::Cell::new(template.video.is_some()));
    {
        let t = touched.clone();
        video_row.connect_enable_expansion_notify(move |_| t.set(true));
    }

    // A link to a folder (ending in "/") is listed first; its files are chosen in the next window.
    let whole_folder = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("A Folder"))
        .subtitle(gettext("Ferry lists its files and subfolders, and you choose what to download"))
        .visible(false)
        .build();
    whole_folder.add_prefix(&gtk::Image::from_icon_name("folder-symbolic"));
    // A ZIP on a server can be looked into first, to unpack only some of its files.
    let zip_row = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("A ZIP File"))
        .subtitle(gettext("Look inside and unpack only the files you choose"))
        .visible(false)
        .build();
    let look_inside =
        gtk::Button::builder().label(gettext("_Look Inside…")).use_underline(true).valign(gtk::Align::Center).build();
    zip_row.add_suffix(&look_inside);
    zip_row.set_activatable_widget(Some(&look_inside));

    let group = adw::PreferencesGroup::new();
    let source = adw::PreferencesGroup::new();
    if classic {
        source.add(&whole_folder);
        source.add(&zip_row);
    } else {
        group.add(&url_row);
        group.add(&whole_folder);
        group.add(&zip_row);
        group.add(&folder_row);
        group.add(&connections);
    }
    group.add(&checksum_row);
    group.add(&mirrors_row);
    group.add(&queue_row);
    group.add(&video_row);
    let later = gtk::Button::with_mnemonic(&gettext("Download _Later"));
    let options = gtk::Expander::new(Some(&gettext("Options")));
    let name = form.as_ref().map(|f| f.name.clone());
    // Videos come through yt-dlp: no checksum and no mirrors for them; a folder has none either, and no video.
    let queues_visible = queues.len() > 1;
    let fit_rows = {
        let name = name.clone();
        Rc::new(glib::clone!(
            #[weak]
            url_row,
            #[weak]
            video_row,
            #[weak]
            zip_row,
            #[weak]
            whole_folder,
            #[weak]
            checksum_row,
            #[weak]
            mirrors_row,
            #[strong]
            connections,
            #[weak_allow_none]
            later,
            #[weak_allow_none]
            options,
            #[weak_allow_none]
            source,
            move || {
                let listable = download_url(&url_row.text()).and_then(|u| ferry_core::folder::listable(&u));
                let folder = listable.is_some();
                let video = video_row.enables_expansion();
                use ferry_core::folder::Listable;
                match listable {
                    Some(Listable::GitHubRelease) => {
                        whole_folder.set_title(&gettext("A GitHub Release"));
                        whole_folder.set_subtitle(&gettext(
                            "Ferry lists its files, each checked against the checksum GitHub publishes, and you choose what to download",
                        ));
                    }
                    Some(Listable::HuggingFace) => {
                        whole_folder.set_title(&gettext("A Hugging Face Repository"));
                        whole_folder.set_subtitle(&gettext(
                            "Ferry lists its files, large ones checked against their published checksums, and you choose what to download",
                        ));
                    }
                    _ => {
                        whole_folder.set_title(&gettext("A Folder"));
                        whole_folder.set_subtitle(&gettext(
                            "Ferry lists its files and subfolders, and you choose what to download",
                        ));
                    }
                }
                whole_folder.set_visible(folder);
                zip_row.set_visible(
                    !video && download_url(&url_row.text()).is_some_and(|u| ferry_core::remote_zip::is_zip_link(&u)),
                );
                if let Some(source) = source {
                    source.set_visible(folder || zip_row.get_visible());
                }
                if let Some(options) = options {
                    options.set_visible(!folder || queues_visible);
                    if video && !folder {
                        options.set_expanded(true);
                    }
                }
                if let Some(later) = later {
                    later.set_visible(!folder);
                }
                if let Some(name) = &name {
                    name.set_visible(!folder && !video);
                }
                video_row.set_visible(!folder);
                connections.set_visible(!folder);
                checksum_row.set_visible(!folder && !video);
                mirrors_row.set_visible(!folder && !video);
            }
        ))
    };
    {
        let f = fit_rows.clone();
        video_row.connect_enable_expansion_notify(move |_| f());
    }

    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).build();
    let start = gtk::Button::builder().label(gettext("_Download")).use_underline(true).sensitive(false).build();
    let close: Rc<dyn Fn()>;
    let chooser_parent: glib::WeakRef<gtk::Window>;
    if let Some(form) = &form {
        let dialog = crate::classic::dialogs::Dialog::new(
            parent.as_ref().map(|w| w.upcast_ref()),
            &gettext("Add Download"),
            576,
        );
        dialog.content.append(&form.grid);
        source.set_visible(false);
        dialog.content.append(&source);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(290)
            .child(&group)
            .build();
        options.set_child(Some(&scroll));
        options.set_expanded(template.video.is_some() || template.checksum.is_some() || !template.mirrors.is_empty());
        dialog.content.append(&options);
        dialog.actions.append(&later);
        dialog.spacer();
        dialog.actions.append(&start);
        dialog.actions.append(&cancel);
        dialog.window.set_default_widget(Some(&start));
        GtkWindowExt::set_focus(&dialog.window, Some(&url_row));
        chooser_parent = dialog.window.downgrade();
        let weak = dialog.window.downgrade();
        close = Rc::new(move || {
            if let Some(window) = weak.upgrade() {
                glib::idle_add_local_once(move || window.close());
            }
        });
        dialog.window.present();
    } else {
        start.add_css_class("suggested-action");
        let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
        header.pack_start(&cancel);
        header.pack_end(&start);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        body.append(&group);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&body));

        let dialog = adw::Dialog::builder()
            .title(gettext("Add Download"))
            .content_width(480)
            .child(&toolbar)
            .default_widget(&start)
            .focus_widget(&url_row)
            .build();

        chooser_parent = glib::WeakRef::new();
        chooser_parent.set(parent.as_ref().map(|p| p.upcast_ref()));
        let weak = dialog.downgrade();
        close = Rc::new(move || {
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        });
        dialog.present(parent.as_ref());
    }
    start.bind_property("sensitive", &later, "sensitive").sync_create().build();

    // Start needs a link, a checksum field that is empty or holds a checksum, and mirrors that are links.
    let can_start = {
        Rc::new(glib::clone!(
            #[weak]
            start,
            #[weak]
            url_row,
            #[weak]
            video_row,
            #[weak]
            checksum_row,
            #[weak]
            mirrors_row,
            #[weak]
            mirrors_view,
            move || {
                // A video ignores the (hidden) checksum and mirror fields.
                let skip = video_row.enables_expansion() || !video_row.get_visible();
                let sum_ok = skip || crate::checksum_dialog::read(&checksum_row.text()).is_ok();
                if sum_ok {
                    checksum_row.remove_css_class("error");
                } else {
                    checksum_row.add_css_class("error");
                }
                let mirrors_ok = skip || read_mirrors(&buffer_text(&mirrors_view)).is_ok();
                if mirrors_ok {
                    mirrors_row.remove_css_class("error");
                    mirrors_row.set_subtitle(&mirrors_hint);
                } else {
                    mirrors_row.add_css_class("error");
                    mirrors_row.set_subtitle(&gettext("Each line must be an http, https or ftp link"));
                }
                start.set_sensitive(download_url(&url_row.text()).is_some() && sum_ok && mirrors_ok);
            }
        ))
    };
    {
        let c = can_start.clone();
        checksum_row.connect_changed(move |_| c());
        let c = can_start.clone();
        mirrors_view.buffer().connect_changed(move |_| c());
        let c = can_start.clone();
        video_row.connect_enable_expansion_notify(move |_| c());
    }
    let s = can_start;
    let (v, t, fit, st) = (video_row.downgrade(), touched, fit_rows, start.downgrade());
    url_row.connect_changed(move |row| {
        let (Some(v), Some(st)) = (v.upgrade(), st.upgrade()) else { return };
        let url = download_url(&row.text());
        let folder = url.as_deref().and_then(ferry_core::folder::listable).is_some();
        st.set_label(&if folder { gettext("_List Files…") } else { gettext("_Download") });
        fit();
        s();
        if !t.get() {
            let video = url.as_deref().is_some_and(is_video_site);
            v.set_enable_expansion(video);
            v.set_expanded(video);
            // Set by the program, not the user.
            t.set(false);
        }
    });
    if template.url.is_empty() {
        fill_from_clipboard(&url_row);
    } else {
        url_row.set_text(&template.url);
    }

    let dismiss = close.clone();
    cancel.connect_clicked(move |_| dismiss());
    let path_entry = form.map(|form| form.path);
    let c = chosen.clone();
    let row = folder_row.downgrade();
    change.connect_clicked(move |_| {
        let file_dialog = gtk::FileDialog::builder().title(gettext("Save Downloads To")).modal(true).build();
        let c = c.clone();
        let row = row.upgrade();
        let path_entry = path_entry.clone();
        file_dialog.select_folder(chooser_parent.upgrade().as_ref(), gio::Cancellable::NONE, move |result| {
            if let Ok(folder) = result
                && let Some(path) = folder.path()
            {
                if let Some(entry) = path_entry {
                    entry.set_text(&display_path(&path));
                    entry.set_tooltip_text(Some(&path.display().to_string()));
                } else if let Some(row) = row {
                    row.set_subtitle(&display_path(&path));
                }
                *c.borrow_mut() = Some(path);
            }
        });
    });

    {
        let (f, dismiss, url_row, chosen, template_url, template_headers) = (
            ferry.clone(),
            close.clone(),
            url_row.clone(),
            chosen.clone(),
            template.url.clone(),
            template.headers.clone(),
        );
        look_inside.connect_clicked(move |_| {
            let Some(url) = download_url(&url_row.text()) else { return };
            // The browser's cookies only belong to the link they came with.
            let headers = if url == template_url { template_headers.clone() } else { Vec::new() };
            crate::zip_dialog::show(&f, url, headers, chosen.borrow().clone());
            dismiss();
        });
    }

    let f = ferry.clone();
    let submit = Rc::new(move |paused: bool| {
        let Some(url) = download_url(&url_row.text()) else { return };
        // The browser's cookies only belong to the link they came with.
        let same_link = url == template.url;
        if ferry_core::folder::listable(&url).is_some() {
            crate::link_grabber::show_folder(
                &f,
                crate::link_grabber::FolderRequest {
                    url,
                    headers: if same_link { template.headers.clone() } else { Vec::new() },
                    dir: chosen.borrow().clone(),
                    queue: queues.get(queue_row.selected() as usize).map(|q| q.id),
                },
            );
            close();
            return;
        }
        let video = video_row.enables_expansion();
        let (checksum, mirrors) = if video {
            (None, Vec::new())
        } else {
            let Ok(sum) = crate::checksum_dialog::read(&checksum_row.text()) else { return };
            let Ok(links) = read_mirrors(&buffer_text(&mirrors_view)) else { return };
            (sum, links)
        };
        let custom = name.as_ref().filter(|_| !video).map(|row| row.text()).filter(|s| !s.trim().is_empty());
        let added = f.add(NewDownload {
            url,
            filename: custom
                .map(|s| ferry_core::naming::sanitize(&s))
                .or_else(|| template.filename.clone().filter(|_| same_link)),
            headers: if same_link { template.headers.clone() } else { Vec::new() },
            dir: chosen.borrow().clone(),
            connections: Some(connections.value() as usize),
            queue: queues.get(queue_row.selected() as usize).map(|q| q.id),
            paused,
            video: video_row.enables_expansion().then(|| ferry_core::VideoRequest {
                quality: qualities().get(quality.selected() as usize).map_or_else(Default::default, |(_, q)| *q),
                playlist: playlist.is_active(),
                subtitles: Some(subtitles.text().trim().to_string()).filter(|s| !s.is_empty()),
            }),
            checksum,
            mirrors,
        });
        close();
        if !paused
            && let Some(id) = added
            && let Some(w) = f.window()
        {
            w.show_new_download(id);
        }
    });

    let download = submit.clone();
    start.connect_clicked(move |_| download(false));
    later.connect_clicked(move |_| submit(true));
}

fn buffer_text(view: &gtk::TextView) -> String {
    let buffer = view.buffer();
    buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
}

fn fill_from_clipboard(row: &gtk::Editable) {
    let Some(display) = gdk::Display::default() else { return };
    let clipboard = display.clipboard();
    let row = row.clone();
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await
            && let Some(url) = download_url(&text)
            && row.text().is_empty()
        {
            row.set_text(&url);
            row.select_region(0, -1);
        }
    });
}

/// `~/Downloads` instead of `/home/user/Downloads`.
pub fn display_path(path: &std::path::Path) -> String {
    let home = glib::home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_are_links_one_per_line() {
        assert_eq!(read_mirrors(""), Ok(Vec::new()));
        assert_eq!(
            read_mirrors(" https://a.example/f.iso \n\nhttp://b.example/f.iso\n"),
            Ok(vec!["https://a.example/f.iso".to_string(), "http://b.example/f.iso".to_string()])
        );
        assert_eq!(read_mirrors("https://a.example/f.iso\nftp://b.example/f.iso").map(|m| m.len()), Ok(2));
        assert_eq!(read_mirrors("https://a.example/f.iso\nfile:///etc/passwd"), Err(()));
        assert_eq!(read_mirrors("not a link"), Err(()));
    }
}
