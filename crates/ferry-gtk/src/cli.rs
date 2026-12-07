//! The command line: `ferry list`, `ferry add <link>`, `ferry pause|resume|remove <id>` and `ferry mcp`. They talk to
//! the running app over its D-Bus interface ([`crate::dbus_api`]); `add` starts the app when it is not running
//! (D-Bus activation where Ferry is installed, else by starting the program and waiting for it).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use gtk::gio;
use gtk::glib::{self, Variant};
use gtk::prelude::*;

use crate::config::APP_ID;
use crate::dbus_api::{Entry, INTERFACE, object_path};
use crate::format::fill;

/// The subcommands, as the first argument.
const COMMANDS: [&str; 9] = ["list", "add", "pause", "resume", "remove", "mcp", "help", "--help", "-h"];

pub fn is_cli_call(args: &[String]) -> bool {
    args.get(1).is_some_and(|a| COMMANDS.contains(&a.as_str()))
}

pub fn run(args: &[String]) -> glib::ExitCode {
    let command = args[1].as_str();
    // A window program on Windows has no console of its own: print to the one it was started from. Not for `mcp`,
    // whose input and output are pipes from the program that started it.
    #[cfg(windows)]
    if command != "mcp" {
        crate::win32::attach_parent_console();
    }
    let rest = &args[2..];
    let result = match command {
        "list" => list(),
        "add" => add(rest),
        "pause" | "resume" | "remove" => by_id(command, rest),
        "mcp" => return crate::mcp::run(),
        _ => {
            print_help();
            Ok(())
        }
    };
    match result {
        Ok(()) => glib::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("ferry: {message}");
            glib::ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!("{}", gettext("Usage:"));
    println!("  ferry [LINK…]                 {}", gettext("Open Ferry, adding the links"));
    println!("  ferry list                    {}", gettext("Show the downloads"));
    println!("  ferry add LINK [OPTIONS]      {}", gettext("Add a download"));
    println!(
        "      --folder FOLDER           {}",
        gettext("Save it in this folder (outside the download folder: after you confirm)")
    );
    println!("      --name NAME               {}", gettext("Save it under this name"));
    println!("      --checksum SHA256         {}", gettext("Check the finished file against this checksum"));
    println!("      --paused                  {}", gettext("Add it paused"));
    println!("  ferry pause|resume|remove ID  {}", gettext("Pause, resume or remove a download (see “ferry list”)"));
    println!("  ferry mcp                     {}", gettext("Serve AI assistants over the Model Context Protocol"));
}

/// Calls `method` on the running app. With `start`, an app that is not running is started first.
pub fn call(method: &str, params: Option<&Variant>, start: bool) -> Result<Variant, String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| e.to_string())?;
    let attempt = |flags| {
        bus.call_sync(
            Some(APP_ID),
            &object_path(),
            INTERFACE,
            method,
            params,
            None,
            flags,
            30_000,
            gio::Cancellable::NONE,
        )
    };
    let flags = if start { gio::DBusCallFlags::NONE } else { gio::DBusCallFlags::NO_AUTO_START };
    match attempt(flags) {
        Ok(reply) => Ok(reply),
        Err(e) if !is_not_running(&e) => Err(remote_message(&e)),
        Err(_) if !start => Err(gettext("Ferry is not running")),
        Err(_) => {
            // No D-Bus activation here (Windows, AppImage, a build from the source tree): start it and wait.
            let program = crate::config::launcher().map_err(|e| e.to_string())?;
            std::process::Command::new(program)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            let started = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(300));
                match attempt(gio::DBusCallFlags::NO_AUTO_START) {
                    Ok(reply) => return Ok(reply),
                    Err(e) if !is_not_running(&e) => return Err(remote_message(&e)),
                    Err(_) if started.elapsed() > Duration::from_secs(20) => {
                        return Err(gettext("Ferry did not start"));
                    }
                    Err(_) => {}
                }
            }
        }
    }
}

/// The app is not on the bus (or not yet serving the interface).
fn is_not_running(e: &glib::Error) -> bool {
    let remote = gio::DBusError::remote_error(e).map(|s| s.to_string()).unwrap_or_default();
    remote == "org.freedesktop.DBus.Error.ServiceUnknown"
        || remote == "org.freedesktop.DBus.Error.NameHasNoOwner"
        || remote == "org.freedesktop.DBus.Error.UnknownObject"
        || remote == "org.freedesktop.DBus.Error.UnknownInterface"
        || remote == "org.freedesktop.DBus.Error.UnknownMethod"
}

/// What the app said, without D-Bus' prefix.
fn remote_message(e: &glib::Error) -> String {
    let mut e = e.clone();
    gio::DBusError::strip_remote_error(&mut e);
    e.message().to_string()
}

/// The list as the app gives it.
pub fn downloads() -> Result<Vec<Entry>, String> {
    let reply = call("List", None, false)?;
    reply.get::<(Vec<Entry>,)>().map(|(list,)| list).ok_or_else(|| "unexpected answer".into())
}

fn list() -> Result<(), String> {
    let list = downloads()?;
    if list.is_empty() {
        println!("{}", gettext("No downloads"));
        return Ok(());
    }
    for (id, name, _, state, _, size, done, speed, error) in list {
        let progress = match done.saturating_mul(100).checked_div(size) {
            _ if state == "finished" => "100%".to_string(),
            Some(p) => format!("{p:>3}%"),
            None => "    ".to_string(),
        };
        let mut line = format!("{id:>5}  {state:<11} {progress}  {:>10}  {name}", crate::format::size(size.max(done)));
        if speed > 0 {
            line.push_str(&format!("  ({})", crate::format::speed(speed)));
        }
        if !error.is_empty() {
            line.push_str(&format!("  – {error}"));
        }
        println!("{line}");
    }
    Ok(())
}

fn add(args: &[String]) -> Result<(), String> {
    let mut url = None;
    let mut options: HashMap<String, Variant> = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).cloned().ok_or_else(|| fill(&gettext("{} needs a value"), &[&args[i]]));
        match args[i].as_str() {
            "--folder" => {
                let folder = std::path::absolute(value(i)?).map_err(|e| e.to_string())?;
                options.insert("folder".into(), folder.to_string_lossy().to_variant());
                i += 1;
            }
            "--name" => {
                options.insert("filename".into(), value(i)?.to_variant());
                i += 1;
            }
            "--checksum" => {
                options.insert("checksum".into(), value(i)?.to_variant());
                i += 1;
            }
            "--paused" => {
                options.insert("paused".into(), true.to_variant());
            }
            other if url.is_none() && !other.starts_with("--") => url = Some(other.to_string()),
            other => return Err(fill(&gettext("unknown option {}"), &[other])),
        }
        i += 1;
    }
    let url = url.ok_or_else(|| gettext("a link is needed"))?;
    let reply = call("Add", Some(&(url, options).to_variant()), true)?;
    let (id,) = reply.get::<(u64,)>().ok_or("unexpected answer")?;
    if id == 0 {
        println!(
            "{}",
            gettext(
                "Ferry asks you to confirm this download in its window (the folder is outside your download folder)"
            )
        );
    } else {
        println!("{id}");
    }
    Ok(())
}

fn by_id(method: &str, args: &[String]) -> Result<(), String> {
    let id: u64 = args.first().and_then(|a| a.parse().ok()).ok_or_else(|| gettext("a download number is needed"))?;
    let method = match method {
        "pause" => "Pause",
        "resume" => "Resume",
        _ => "Remove",
    };
    call(method, Some(&(id,).to_variant()), false).map(|_| ())
}
