//! Listing whole folders: web index pages and FTP folders, with subfolders, limits and links that lead outside.

mod support;

use ferry_core::engine::Settings;
use ferry_core::folder::{FolderItem, Limits, list};
use support::ftp::{FtpOptions, FtpServer};
use support::{Options, Server};

fn paths(items: &[FolderItem]) -> Vec<String> {
    items.iter().map(|i| [i.folders.clone(), vec![i.name.clone()]].concat().join("/")).collect()
}

#[tokio::test]
async fn lists_an_index_page_and_its_subfolders() {
    let server = Server::start(Vec::new(), Options::default()).await;
    let elsewhere = server.url("/other/x.bin");
    server.page(
        "/pub/tools/",
        &format!(
            r#"<h1>Index of /pub/tools</h1><a href="?C=N;O=D">Name</a> <a href="/pub/">Parent Directory</a>
            <a href="hello-2.12.tar.gz">hello-2.12.tar.gz</a> <a href="old%20releases/">old releases/</a>
            <a href="{elsewhere}">elsewhere</a> <a href="hello-2.12.tar.gz">again</a> <a href="https://x.example/a">x</a>"#
        ),
    );
    server.page(
        "/pub/tools/old%20releases/",
        r#"<a href="../">../</a> <a href="hello-1.0.tar.gz">hello-1.0.tar.gz</a>
        <a href="../../../escape.bin">escape</a> <a href="%2e%2e/%2e%2e/escape.bin">escape</a> <a href="deep/">deep/</a>"#,
    );
    server.page("/pub/tools/old%20releases/deep/", r#"<a href="z.iso">z.iso</a>"#);

    let listing = list(&server.url("/pub/tools/"), &Settings::default(), &[], &Limits::default()).await.unwrap();
    assert_eq!(listing.name, "tools");
    assert_eq!(
        paths(&listing.items),
        ["hello-2.12.tar.gz", "old releases/hello-1.0.tar.gz", "old releases/deep/z.iso"]
    );
    assert_eq!(listing.items[1].url, server.url("/pub/tools/old%20releases/hello-1.0.tar.gz"));
    assert!(!listing.truncated);

    // One level only: the deepest folder is left out, and the listing says there is more.
    let shallow = Limits { depth: 1, ..Limits::default() };
    let listing = list(&server.url("/pub/tools/"), &Settings::default(), &[], &shallow).await.unwrap();
    assert_eq!(paths(&listing.items), ["hello-2.12.tar.gz", "old releases/hello-1.0.tar.gz"]);
    assert!(listing.truncated);
}

#[tokio::test]
async fn cookies_stay_with_the_site_they_came_from() {
    let first = Server::start(Vec::new(), Options::default()).await;
    let other = Server::start(Vec::new(), Options::default()).await;
    first.redirect("/moved/", &other.url("/pub/"));
    other.page("/pub/", r#"<a href="a.iso">a.iso</a> <a href="sub/">sub/</a>"#);
    other.page("/pub/sub/", r#"<a href="b.iso">b.iso</a>"#);
    let cookie = [("Cookie".to_string(), "session=secret".to_string())];
    let listing = list(&first.url("/moved/"), &Settings::default(), &cookie, &Limits::default()).await.unwrap();
    assert_eq!(paths(&listing.items), ["a.iso", "sub/b.iso"]);
    assert!(first.state.heads.lock().unwrap().iter().any(|h| h.contains("session=secret")));
    let heads = other.state.heads.lock().unwrap().join("\n");
    assert!(!heads.contains("secret"), "{heads}");
    assert!(!ferry_core::folder::same_site(&first.url("/moved/"), &listing.items[0].url));
}

#[tokio::test]
async fn a_file_link_is_not_a_folder() {
    let server = Server::start(vec![1, 2, 3], Options::default()).await;
    assert!(list(&server.url("/file.bin"), &Settings::default(), &[], &Limits::default()).await.is_err());
    // A path ending in "/" that is a file, not a page.
    assert!(list(&server.url("/file/"), &Settings::default(), &[], &Limits::default()).await.is_err());
}

#[tokio::test]
async fn lists_an_ftp_folder_with_mlsd_and_with_list() {
    for no_mlsd in [false, true] {
        let server = FtpServer::start(Vec::new(), FtpOptions { no_mlsd, ..FtpOptions::default() }).await;
        server.folder("/pub/", &[("a.iso", Some(100)), ("sub dir", None), ("link", None)]);
        server.folder("/pub/sub dir/", &[("b.bin", Some(7))]);
        server.folder("/pub/link/", &[]);
        let listing = list(&server.url("/pub/", None), &Settings::default(), &[], &Limits::default()).await.unwrap();
        assert_eq!(listing.name, "pub");
        assert_eq!(paths(&listing.items), ["a.iso", "sub dir/b.bin"], "no_mlsd: {no_mlsd}");
        assert_eq!(listing.items[1].size, Some(7));
        assert_eq!(listing.items[1].url, server.url("/pub/sub%20dir/b.bin", None));
        let commands = server.state.commands.lock().unwrap().join("\n");
        assert_eq!(commands.contains("LIST"), no_mlsd, "{commands}");
    }
}

#[tokio::test]
async fn an_ftp_listing_stops_at_the_file_limit() {
    let server = FtpServer::start(Vec::new(), FtpOptions::default()).await;
    server.folder("/f/", &[("1", Some(1)), ("2", Some(1)), ("3", Some(1))]);
    let limits = Limits { files: 2, ..Limits::default() };
    let listing = list(&server.url("/f/", None), &Settings::default(), &[], &limits).await.unwrap();
    assert_eq!(listing.items.len(), 2);
    assert!(listing.truncated);
}

#[tokio::test]
async fn a_refused_ftp_subfolder_is_left_out() {
    let server = FtpServer::start(Vec::new(), FtpOptions::default()).await;
    // "private" is listed but refuses to be read (550), like a folder without permission.
    server.folder("/pub/", &[("a.iso", Some(1)), ("private", None), ("open", None)]);
    server.folder("/pub/open/", &[("b.iso", Some(2))]);
    let listing = list(&server.url("/pub/", None), &Settings::default(), &[], &Limits::default()).await.unwrap();
    assert_eq!(paths(&listing.items), ["a.iso", "open/b.iso"]);
    assert!(listing.truncated);
    // The folder asked for must be readable.
    assert!(list(&server.url("/nothing/", None), &Settings::default(), &[], &Limits::default()).await.is_err());
}
