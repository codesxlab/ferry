#!/usr/bin/env python3
"""Writes build-aux/cargo-sources.json from Cargo.lock, so flatpak-builder can build offline.

Same output format as flatpak-cargo-generator (flatpak-builder-tools), for crates.io dependencies only,
without third-party Python modules. Run it after every Cargo.lock change:

    python3 build-aux/generate-cargo-sources.py
"""

import json
import pathlib
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


def main() -> None:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    sources = []
    for package in lock["package"]:
        source = package.get("source")
        if source is None:
            continue  # a workspace member
        if source != CRATES_IO:
            raise SystemExit(f"unsupported source for {package['name']}: {source}")
        name, version, checksum = package["name"], package["version"], package["checksum"]
        dest = f"cargo/vendor/{name}-{version}"
        sources.append(
            {
                "type": "archive",
                "archive-type": "tar-gzip",
                "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                "sha256": checksum,
                "dest": dest,
            }
        )
        sources.append(
            {
                "type": "inline",
                "contents": json.dumps({"package": checksum, "files": {}}),
                "dest": dest,
                "dest-filename": ".cargo-checksum.json",
            }
        )
    sources.append(
        {
            "type": "inline",
            "contents": '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
            '[source.crates-io]\nreplace-with = "vendored-sources"\n',
            "dest": "cargo",
            "dest-filename": "config.toml",
        }
    )
    out = ROOT / "build-aux" / "cargo-sources.json"
    out.write_text(json.dumps(sources, indent=2) + "\n", encoding="utf-8")
    print(f"{out.relative_to(ROOT)}: {len(sources) // 2} crates")


if __name__ == "__main__":
    main()
