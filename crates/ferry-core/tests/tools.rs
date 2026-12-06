//! Setting up yt-dlp for real: needs the network, so it runs only on request (`cargo test -- --ignored`).

#[test]
#[ignore = "downloads yt-dlp from GitHub"]
fn installs_and_verifies_ytdlp() {
    let dir = std::env::temp_dir().join(format!("ferry-ytdlp-{}", std::process::id()));
    let version = ferry_core::tools::install_ytdlp(&dir).expect("installed");
    assert!(version.chars().next().is_some_and(|c| c.is_ascii_digit()), "{version}");
    assert_eq!(
        ferry_core::tools::find_ytdlp(&dir),
        Some(ferry_core::tools::tools_dir(&dir).join(format!("yt-dlp{}", std::env::consts::EXE_SUFFIX)))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "downloads Deno (about 40 MB) from GitHub"]
fn installs_and_verifies_deno() {
    let dir = std::env::temp_dir().join(format!("ferry-deno-{}", std::process::id()));
    let version = ferry_core::tools::install_deno(&dir).expect("installed");
    assert!(version.chars().next().is_some_and(|c| c.is_ascii_digit()), "{version}");
    let deno = ferry_core::tools::tools_dir(&dir).join(format!("deno{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(ferry_core::tools::find_deno(&dir), Some(deno.clone()));
    assert_eq!(ferry_core::tools::deno_version(&deno), Some(version.clone()));
    // Already the latest: nothing is downloaded again.
    assert_eq!(ferry_core::tools::install_deno(&dir).expect("checked"), version);
    std::fs::remove_dir_all(&dir).unwrap();
}
