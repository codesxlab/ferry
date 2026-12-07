//! On Windows: Ferry's icon and version in ferry.exe, when the build is given an .ico (`FERRY_ICO`, which
//! build-aux/package-windows.sh sets) and windres is there. Nothing happens elsewhere.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=FERRY_ICO");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Ok(ico) = std::env::var("FERRY_ICO") else { return };
    println!("cargo:rerun-if-changed={ico}");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets the version");
    let mut numbers: Vec<u32> = version.split(['.', '-']).filter_map(|n| n.parse().ok()).take(3).collect();
    numbers.resize(3, 0);
    let [major, minor, patch] = [numbers[0], numbers[1], numbers[2]];
    let rc = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "CodesXlab"
      VALUE "FileDescription", "Ferry"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "ferry"
      VALUE "LegalCopyright", "GPL-3.0-or-later"
      VALUE "OriginalFilename", "ferry.exe"
      VALUE "ProductName", "Ferry"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.replace('\\', "/"),
    );
    let rc_path = out.join("ferry.rc");
    std::fs::write(&rc_path, rc).expect("OUT_DIR is writable");
    let object = out.join("ferry-res.o");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".into());
    let built = Command::new(windres)
        .args(["-O", "coff", "-i"])
        .arg(&rc_path)
        .arg("-o")
        .arg(&object)
        .status()
        .is_ok_and(|s| s.success());
    if built {
        println!("cargo:rustc-link-arg-bins={}", object.display());
    } else {
        println!("cargo:warning=windres failed: ferry.exe is built without its icon");
    }
}
