"""Writes THIRD-PARTY-NOTICES.txt from what is actually linked into the app.

    python build/notices.py <vcpkg>/installed/<triplet> <rust target triple> <output file>

C++ libraries come from the copyright files vcpkg installs. Rust crates come from
`cargo tree`, with the licence files shipped inside each crate.
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RULE = "=" * 78

TABLER = """Tabler Icons, https://tabler.io/icons

MIT License

Copyright (c) 2020-2026 Paweł Kuna

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def run(*args: str) -> str:
    return subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout


def main() -> None:
    installed, target, output = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
    parts = [
        "Torrent7 is MIT licensed. It includes the third party work listed below.",
        "Slint is used under the Slint Royalty-free License 2.0, https://slint.dev.",
        TABLER,
    ]

    # Boost ships the same licence once per module, so identical texts are printed once.
    texts: dict[str, list[str]] = {}
    for share in sorted((installed / "share").iterdir()):
        copyright_file = share / "copyright"
        if copyright_file.is_file() and not share.name.startswith("vcpkg"):
            texts.setdefault(copyright_file.read_text(encoding="utf-8", errors="replace").strip(), []).append(share.name)
    if not any("libtorrent" in names for names in texts.values()):
        sys.exit(f"no libtorrent copyright under {installed}")

    used = set(run("cargo", "tree", "-p", "torrent7", "-e", "normal", "--target", target,
                   "--prefix", "none", "-f", "{p}").splitlines())
    used = {tuple(line.split()[:2]) for line in used if line.strip()}
    metadata = json.loads(run("cargo", "metadata", "--format-version", "1"))
    listing = []
    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        if package["source"] is None or (package["name"], "v" + package["version"]) not in used:
            continue
        name = f"{package['name']} {package['version']}"
        listing.append(f"{name}: {package['license'] or 'see its licence file'}, {package['repository'] or 'crates.io'}")
        folder = Path(package["manifest_path"]).parent
        for file in sorted(folder.iterdir()):
            if file.is_file() and file.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")):
                texts.setdefault(file.read_text(encoding="utf-8", errors="replace").strip(), []).append(name)

    parts.append("Rust crates\n\n" + "\n".join(listing))
    for text, names in texts.items():
        parts.append(f"Applies to: {', '.join(dict.fromkeys(names))}\n\n{text}")
    output.write_text(f"\n\n{RULE}\n\n".join(parts) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {output}: {len(listing)} crates, {output.stat().st_size // 1024} KiB")


if __name__ == "__main__":
    main()
