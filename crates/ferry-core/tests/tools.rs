//! Setting up yt-dlp for real: needs the network, so it runs only on request (`cargo test -- --ignored`).

#[test]
#[ignore = "downloads yt-dlp from GitHub"]
fn installs_and_verifies_ytdlp() {
    let dir = std::env::temp_dir().join(format!("ferry-ytdlp-{}", std::process::id()));
    let version = ferry_core::tools::install_ytdlp(&dir).expect("installed");
    assert!(version.chars().next().is_some_and(|c| c.is_ascii_digit()), "{version}");
    assert_eq!(ferry_core::tools::find_ytdlp(&dir), Some(ferry_core::tools::tools_dir(&dir).join("yt-dlp")));
    std::fs::remove_dir_all(&dir).unwrap();
}
