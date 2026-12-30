#!/usr/bin/env python3
"""Writes the third-party notices of what we ship.

  python3 -I scripts/notices.py          rewrite THIRD-PARTY-NOTICES and crates/hf-ffi/THIRD-PARTY-NOTICES
  python3 -I scripts/notices.py --check  fail if the dependencies changed since they were written

Rewriting needs cargo (downloads crates, compiles nothing) and npm. The check only hashes the inputs.
"""
import hashlib
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
INPUTS = [
    "Cargo.lock",
    "desktop/app/package-lock.json",
    "crates/hf-ffi/android/build.gradle.kts",
    "i18n/pictures/OFL.txt",
    "scripts/notices.py",
]
DESKTOP = (
    "THIRD-PARTY-NOTICES",
    ["homeflight", "hf-cli", "hf-relay", "hf-push"],
    [
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
    ],
)
MOBILE = (
    "crates/hf-ffi/THIRD-PARTY-NOTICES",
    ["hf-ffi"],
    [
        "aarch64-linux-android",
        "armv7-linux-androideabi",
        "x86_64-linux-android",
        "aarch64-apple-ios",
        "aarch64-apple-ios-sim",
        "x86_64-apple-ios",
    ],
)
# npm packages whose code ends up in the app: its dependencies and Svelte's runtime.
NPM = ["@tauri-apps/api", "qrcode-generator", "svelte", "devalue", "esm-env"]
NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
# For a package that ships no licence file: the first of these that its expression offers.
PREFERRED = ["MIT", "Apache-2.0", "BSD-3-Clause", "Zlib", "BSL-1.0", "Unlicense", "MPL-2.0"]
MIT = """MIT License

Copyright (c) the authors of the packages listed above

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without
limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the
Software, and to permit persons to whom the Software is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE."""
# The bundler of Tauri puts this library in the .deb and the .rpm. It comes built, inside the bundler, so Cargo.lock does not
# name it nor its parts: they are those of the Cargo.lock of its tag, without what only builds.
GSTREAMER = """usr/lib/Homeflight/gstreamer-1.0/libgsttauriasset.so, in the Linux packages: gst-plugin-tauri 0.0.2 (MIT OR Apache-2.0,
https://github.com/tauri-apps/tauri-gstreamer-plugin), as its authors publish it. It and what it contains are used
under the MIT licence below:

- gst-plugin-tauri 0.0.2. Copyright (c) 2017 - Present Tauri Apps Contributors
- gstreamer, gstreamer-base, gstreamer-sys, gstreamer-base-sys 0.25.4 (gstreamer-rs). Sebastian Dröge
- glib 0.22.10, glib-sys, gobject-sys, gio-sys 0.22.9. The gtk-rs Project Developers
- atomic_refcell 0.1.14. Copyright (c) 2022 Bobby Holley
- bitflags 2.13.2, num-integer 0.1.47, num-rational 0.4.2, num-traits 0.2.19. Copyright (c) 2014 The Rust Project
  Developers
- cfg-if 1.0.5. Copyright (c) 2014 Alex Crichton
- either 1.18.0, itertools 0.15.0. Copyright (c) 2015, their authors
- futures-channel, futures-core, futures-executor, futures-task, futures-util 0.3.34. Copyright (c) 2016 Alex Crichton,
  Copyright (c) 2017 The Tokio Authors
- kstring 2.0.5. Copyright (c) Individual contributors
- libc 0.2.190. Copyright (c) The Rust Project Developers
- memchr 2.8.3. Copyright (c) 2015 Andrew Gallant
- muldiv 1.0.1. Copyright (c) 2017 Sebastian Dröge
- option-operations 0.6.1. François Laignel
- percent-encoding 2.3.2. Copyright (c) 2013-2025 The rust-url developers
- pin-project-lite 0.2.17. Its authors
- slab 0.4.12. Copyright (c) 2019 Carl Lerche
- smallvec 1.16.2. Copyright (c) 2018 The Servo Project Developers
- static_assertions 1.1.0. Copyright (c) 2017 Nikolai Vazquez
- thiserror 2.0.21. David Tolnay"""
# How each standard text that is not written here is recognised among the files of other packages.
MARKS = {
    "Apache-2.0": ("Apache License", "TERMS AND CONDITIONS FOR USE, REPRODUCTION"),
    "BSD-3-Clause": ("Redistribution and use in source and binary forms", "Neither the name"),
    "Zlib": ("This software is provided 'as-is'", "Altered source versions"),
    "BSL-1.0": ("Boost Software License - Version 1.0",),
    "Unlicense": ("This is free and unencumbered software",),
    "MPL-2.0": ("Mozilla Public License Version 2.0", "Exhibit A"),
}


def digest():
    h = hashlib.sha256()
    for name in INPUTS:
        h.update((ROOT / name).read_bytes().replace(b"\r\n", b"\n"))
    return h.hexdigest()


def check():
    stamp = f"Inputs: {digest()}"
    stale = [
        name
        for name, _, _ in (DESKTOP, MOBILE)
        if not (ROOT / name).is_file() or stamp not in (ROOT / name).read_text(encoding="utf-8")[:600]
    ]
    if stale:
        sys.exit(f"out of date: {', '.join(stale)}; run python3 -I scripts/notices.py")


def clean(path):
    text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip()


def licence_files(directory):
    found = []
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory)
        if path.is_file() and path.name.upper().startswith(NAMES) and "node_modules" not in relative.parts:
            if path.suffix.lower() in ("", ".txt", ".md", ".mit", ".apache", ".apache2", ".bsd", ".zlib") or (
                path.name.upper().startswith(("LICENSE-", "LICENCE-"))
            ):
                found.append(path)
    return found


def crates(roots, targets):
    packages = {}
    for target in targets:
        command = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]
        meta = json.loads(subprocess.run(command, cwd=ROOT, check=True, capture_output=True).stdout)
        by_id = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        todo = [i for i in meta["workspace_members"] if by_id[i]["name"] in roots]
        seen = set()
        while todo:
            current = todo.pop()
            if current in seen:
                continue
            seen.add(current)
            # Normal dependencies only: build and dev dependencies are not shipped.
            todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
        for i in seen - set(meta["workspace_members"]):
            p = by_id[i]
            packages[(p["name"], p["version"])] = p
    for (name, version), p in sorted(packages.items()):
        source = f"https://crates.io/crates/{name}/{version}"
        if p["source"] is None:
            source += " (modified copy in third_party/ of the Homeflight repository)"
        yield {
            "name": f"{name} {version}",
            "licence": p["license"] or "see its files",
            "source": source,
            "authors": ", ".join(p["authors"]),
            "files": licence_files(pathlib.Path(p["manifest_path"]).parent),
        }


def npm():
    app = ROOT / "desktop/app"
    if not (app / "node_modules").is_dir():
        subprocess.run(["npm", "--prefix", str(app), "ci", "--ignore-scripts"], check=True, stdout=sys.stderr)
    for name in NPM:
        directory = app / "node_modules" / name
        meta = json.loads((directory / "package.json").read_text(encoding="utf-8"))
        author = meta.get("author", "")
        yield {
            "name": f"{name} {meta['version']} (npm)",
            "licence": meta["license"],
            "source": f"https://www.npmjs.com/package/{name}/v/{meta['version']}",
            "authors": author.get("name", "") if isinstance(author, dict) else author,
            "files": licence_files(directory),
        }


def standard(licence, pool):
    if licence == "MIT":
        return MIT
    fits = [t for t in pool if all(mark in t for mark in MARKS[licence])]
    return min(fits, key=lambda t: (len(t), t))


def render(title, packages, extra, pool):
    out = [title, f"Inputs: {digest()}", "Written by scripts/notices.py; do not edit.", ""]
    out += ["1. Packages", ""]
    for p in packages:
        out.append(f"- {p['name']}: {p['licence']}. {p['source']}")
    out += ["", "2. Other components", "", extra.strip(), ""]
    texts, bare = {}, {}
    for p in packages:
        for path in p["files"]:
            text = clean(path)
            texts.setdefault(re.sub(r"\s+", " ", text), (text, []))[1].append(p["name"])
        if not p["files"]:
            offered = re.findall(r"[A-Za-z0-9.-]+", p["licence"])
            choice = next(c for c in PREFERRED if c in offered)
            bare.setdefault(choice, []).append(p)
    for licence, lacking in sorted(bare.items()):
        text = standard(licence, pool)
        names = [f"{p['name']} ({p['authors'] or 'its authors'})" for p in lacking]
        texts.setdefault(re.sub(r"\s+", " ", text), (text, []))[1].extend(names)
    out += ["3. Licence texts", ""]
    for text, names in sorted(texts.values(), key=lambda item: sorted(item[1])):
        out += ["=" * 100, *sorted(set(names)), "-" * 100, text, ""]
    return "\n".join(out)


def write():
    desktop = [*crates(DESKTOP[1], DESKTOP[2]), *npm()]
    mobile = list(crates(MOBILE[1], MOBILE[2]))
    pool = {clean(path) for p in desktop + mobile for path in p["files"]}
    pictures = (
        "Pictures of the pairing screen: outlines from Noto Emoji 3.002 (monochrome), SIL Open Font License 1.1.\n\n"
        + clean(ROOT / "i18n/pictures/OFL.txt")
    )
    rust = "The Rust standard library (MIT OR Apache-2.0, https://github.com/rust-lang/rust)."
    desktop_extra = f"""{rust}
The Windows installer is built with NSIS (zlib/libpng licence, https://nsis.sourceforge.io) and installs
Microsoft's WebView2 runtime, under Microsoft's own terms; the program links Microsoft's WebView2Loader
(https://www.nuget.org/packages/Microsoft.Web.WebView2).

{GSTREAMER}

{MIT}

{pictures}"""
    mobile_extra = f"""{rust}
Android only, from Maven: net.java.dev.jna:jna 5.17.0 (used under Apache-2.0,
https://github.com/java-native-access/jna), org.jetbrains.kotlinx:kotlinx-coroutines-core 1.10.2 and the
Kotlin standard library (Apache-2.0, https://github.com/JetBrains/kotlin). The Apache-2.0 text is below.

{pictures}"""
    for (name, _, _), title, packages, extra in (
        (DESKTOP, "Homeflight: third-party notices (desktop programs and servers)", desktop, desktop_extra),
        (MOBILE, "Homeflight: third-party notices (phone apps: hf-ffi)", mobile, mobile_extra),
    ):
        (ROOT / name).write_text(render(title, packages, extra, pool), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        check()
    elif not sys.argv[1:]:
        write()
    else:
        sys.exit("usage: python3 -I scripts/notices.py [--check]")
