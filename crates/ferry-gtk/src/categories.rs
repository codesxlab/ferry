//! The file types of the sidebar and the per-type folders, with the user's own extensions from the settings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use ferry_core::{Category, Rules};
use gtk::prelude::*;
use gtk::{gio, glib};

thread_local! {
    static RULES: RefCell<Rules> = RefCell::new(Rules::default());
}

pub fn key(c: Category) -> &'static str {
    match c {
        Category::Archive => "archive",
        Category::Audio => "audio",
        Category::Video => "video",
        Category::Document => "document",
        Category::Image => "image",
        Category::Program => "program",
        Category::Other => "other",
    }
}

fn from_key(k: &str) -> Option<Category> {
    Category::ALL.into_iter().find(|c| key(*c) == k)
}

/// Reads the user's extensions from the settings (call again when they change).
pub fn load(settings: &gio::Settings) {
    let map = settings.value("category-extensions").get::<HashMap<String, Vec<String>>>().unwrap_or_default();
    let extensions = map.into_iter().filter_map(|(k, v)| from_key(&k).map(|c| (c, v))).collect();
    RULES.with(|r| *r.borrow_mut() = Rules { extensions });
}

pub fn rules() -> Rules {
    RULES.with(|r| r.borrow().clone())
}

pub fn category_for(name: &str) -> Category {
    RULES.with(|r| r.borrow().category_for(name))
}

pub fn user_extensions(settings: &gio::Settings, c: Category) -> Vec<String> {
    settings
        .value("category-extensions")
        .get::<HashMap<String, Vec<String>>>()
        .unwrap_or_default()
        .remove(key(c))
        .unwrap_or_default()
}

pub fn set_user_extensions(settings: &gio::Settings, c: Category, list: Vec<String>) {
    let mut map = settings.value("category-extensions").get::<HashMap<String, Vec<String>>>().unwrap_or_default();
    if list.is_empty() {
        map.remove(key(c));
    } else {
        map.insert(key(c).to_string(), list);
    }
    let _ = settings.set_value("category-extensions", &map.to_variant());
}

/// The folder for a type when sorting by type: the user's choice, else the matching XDG folder, else none (the
/// download folder).
pub fn folder(settings: &gio::Settings, c: Category) -> Option<PathBuf> {
    let chosen = settings.value("category-folders").get::<HashMap<String, String>>().unwrap_or_default();
    if let Some(dir) = chosen.get(key(c)).filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let xdg = match c {
        Category::Audio => glib::UserDirectory::Music,
        Category::Video => glib::UserDirectory::Videos,
        Category::Image => glib::UserDirectory::Pictures,
        Category::Document => glib::UserDirectory::Documents,
        _ => return None,
    };
    glib::user_special_dir(xdg)
}

/// `None` goes back to the default folder for the type.
pub fn set_folder(settings: &gio::Settings, c: Category, dir: Option<PathBuf>) {
    let mut map = settings.value("category-folders").get::<HashMap<String, String>>().unwrap_or_default();
    match dir {
        Some(d) => {
            map.insert(key(c).to_string(), d.to_string_lossy().into_owned());
        }
        None => {
            map.remove(key(c));
        }
    }
    let _ = settings.set_value("category-folders", &map.to_variant());
}
