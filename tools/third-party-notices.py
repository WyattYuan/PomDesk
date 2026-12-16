"""Generate Windows notices offline with Python 3.11+ and Cargo. Use --check in CI."""

import argparse
from collections import defaultdict
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "THIRD-PARTY-NOTICES.txt"
CACHE = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
TARGET = "x86_64-pc-windows-msvc"
TAFFY_REV = "d0ab9cf7344d702d2d24774d31e5237bde989c14"
TAFFY_SOURCE = f"https://github.com/DioxusLabs/taffy/blob/{TAFFY_REV}/LICENSE"
TAFFY_SHA256 = "f97daf1a0124413dccf399a4e6626b4b74acd05282f80b6d64ac82225650b77a"


def packages():
    """Use Cargo for feature and target selection, and all lockfiles for integrity."""
    checksums = {}
    for directory in (ROOT, ROOT / "settings-app", ROOT / "updater"):
        manifest = tomllib.loads((directory / "Cargo.toml").read_text("utf-8"))
        lock = tomllib.loads((directory / "Cargo.lock").read_text("utf-8"))
        hashes = {(p["name"], p["version"]): p["checksum"] for p in lock["package"]
                  if p.get("source") == "registry+https://github.com/rust-lang/crates.io-index"}
        tree = subprocess.check_output(
            ["cargo", "tree", "--locked", "--offline", "--target", TARGET,
             "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"],
            cwd=directory, encoding="utf-8",
        )
        for line in tree.splitlines():
            if line.startswith(manifest["package"]["name"] + " v"):
                continue
            match = re.fullmatch(r"(\S+) v(\S+)(?: \(\*\))?", line)
            if not match or match.groups() not in hashes:
                raise ValueError(f"Review dependency source: {line}")
            key = match.groups()
            if checksums.setdefault(key, hashes[key]) != hashes[key]:
                raise ValueError(f"Conflicting lockfiles: {key}")
    return checksums


def read_crate(name, version, checksum):
    """Read license files directly from a verified archive without extracting it."""
    stem = f"{name}-{version}"
    for path in CACHE.glob(f"*/{stem}.crate"):
        if hashlib.sha256(path.read_bytes()).hexdigest() == checksum:
            break
    else:
        raise FileNotFoundError(f"No matching cached archive for {stem} in {CACHE}")
    files = {}
    with tarfile.open(path, "r|gz") as archive:
        for member in archive:
            key = member.name.removeprefix(stem + "/").upper()
            if not member.isfile() or "/" in key:
                continue
            if key.startswith(("LICENSE", "LICENCE", "NOTICE", "COPYING")) or key in (
                "CARGO.TOML", ".CARGO_VCS_INFO.JSON"
            ):
                files[key] = archive.extractfile(member).read().decode("utf-8-sig").replace("\r\n", "\n")
    return files


def generate():
    crates = {key: read_crate(*key, checksum) for key, checksum in sorted(packages().items())}
    groups = defaultdict(list)
    missing = []
    apache = []
    for (name, version), files in crates.items():
        package = tomllib.loads(files["CARGO.TOML"])["package"]
        label = f"{name} {version}"
        choices = re.split(r"\s+OR\s+|\s*/\s*", package["license"])
        for key, text in files.items():
            if key.startswith("NOTICE"):
                groups[text.strip()].append(f"{label} ({key})")
        if "Apache-2.0" in choices:
            apache.append(label)
            # The common license is already shipped as LICENSE. Preserve preambles.
            for key, text in files.items():
                if "APACHE" in key or key == "LICENSE":
                    header = re.search(r"Apache License\s+Version 2\.0", text)
                    if header and text[:header.start()].strip():
                        groups[text[:header.start()].strip()].append(label)
            continue
        license_id = "MIT" if "MIT" in choices else package["license"]
        if license_id not in {"MIT", "0BSD", "BSD-2-Clause", "BSD-3-Clause", "Zlib",
                              "BSL-1.0", "Unicode-3.0", "CC0-1.0", "ISC"}:
            raise ValueError(f"Review license selection for {label}: {license_id}")
        if (name, version) == ("seahash", "4.1.0") and "LICENSE" not in files:
            # Keep the archive omission visible. The next commit added LICENSE only.
            rev = "3088c5c912b70b586d27bf553fbe964e025a2c89"
            data = (ROOT / "licenses/seahash-3088c5c.txt").read_bytes()
            if (package["repository"] != "https://gitlab.redox-os.org/redox-os/seahash"
                    or license_id != "MIT"
                    or json.loads(files[".CARGO_VCS_INFO.JSON"])["git"]["sha1"]
                    != "94b632aeac099031c373599313d5b5f0acbbaec0"
                    or hashlib.sha256(data).hexdigest()
                    != "23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3"):
                raise ValueError("Review the supplemental SeaHash license reference")
            groups[data.decode("utf-8").strip()].append(
                "seahash 4.1.0 (MIT) - supplemental reference\n"
                "The published crate declares MIT but omits the license text.\n"
                "The text below comes from the next commit, which added only LICENSE.\n"
                "That file contains no copyright attribution.\n"
                f"Unofficial mirror: https://github.com/redox-unofficial-mirrors/seahash/blob/{rev}/LICENSE"
            )
            continue
        if (name, version) == ("taffy", "0.16.1"):
            # Cargo's include list omits the root LICENSE at this revision.
            data = (ROOT / "licenses/taffy-0.16.1.txt").read_bytes()
            if (package["repository"] != "https://github.com/DioxusLabs/taffy"
                    or json.loads(files[".CARGO_VCS_INFO.JSON"])["git"]["sha1"] != TAFFY_REV
                    or hashlib.sha256(data).hexdigest() != TAFFY_SHA256):
                raise ValueError(f"Verify {label} against {TAFFY_SOURCE}")
            groups[data.decode("utf-8").strip()].append(f"{label} ({license_id})\n{TAFFY_SOURCE}")
            continue
        if name == "rust-i18n-support" and "LICENSE" not in files:
            # The support crate is part of the same repository as the root package.
            root = crates["rust-i18n", version]
            vcs = json.loads(root[".CARGO_VCS_INFO.JSON"])
            if (vcs["path_in_vcs"] or vcs["git"] != json.loads(files[".CARGO_VCS_INFO.JSON"])["git"]
                    or package["repository"] != tomllib.loads(root["CARGO.TOML"])["package"]["repository"]):
                raise ValueError("Review rust-i18n workspace license")
            files = root
        keys = [f"LICENSE-{license_id.upper()}", "LICENSE-CC0" if license_id == "CC0-1.0" else "",
                "LICENSE", "LICENSE.MD", "LICENSE.TXT"]
        text = next((files[k].strip() for k in keys if k in files), None)
        if text:
            groups[text].append(f"{label} ({license_id})")
        else:
            missing.append(f"{label} ({license_id})  {package.get('repository', '')}".rstrip())

    parts = [
        "PomDesk third-party notices",
        f"Generated by tools/third-party-notices.py for {TARGET}.\n"
        f"Includes {len(crates)} locked normal dependencies of PomDesk, Settings and the updater.\n"
        "Build, development and procedural macro dependencies are excluded.\n"
        "For packages offering a choice, the selected license is shown.\n"
        "See NOTICE.txt for GPUI and the Lucide and Feather icon notices.",
    ]
    if missing:
        parts.append("License text missing from the published crate archives:\n" + "\n".join(missing))
    parts.append("Apache-2.0 (see the accompanying LICENSE for the full text)\n" + "\n".join(apache))
    for text, labels in groups.items():
        parts.append("-" * 72 + "\n" + "\n".join(labels) + "\n\n" + text)
    return re.sub(r"[ \t]+\n", "\n", "\n\n".join(parts) + "\n"), missing


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check for stale output without writing")
    args = parser.parse_args()
    result, missing = generate()
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text("utf-8") != result:
            raise SystemExit("Stale THIRD-PARTY-NOTICES.txt. Regenerate with tools/third-party-notices.py")
    else:
        OUTPUT.write_text(result, encoding="utf-8", newline="\n")
    if missing and args.check:
        raise SystemExit("Missing license texts: " + ", ".join(missing))
    for item in missing:
        print("Missing license text:", item)
