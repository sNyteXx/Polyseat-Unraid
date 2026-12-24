#!/usr/bin/env python3
"""The licence texts of everything inside the phone board's program, as one file. Called by build-board.sh.

What is linked comes from Cargo: its resolved graph for the release target, without what only runs while building (build
scripts, procedural macros and what those need). A crate or a font without a licence text stops the build, because leaving
it out would read as if there were nothing to say about it. Cargo does not know Rust's own standard library and musl, so
their terms are added here. Reads files and writes one, uses no network.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import textwrap
from pathlib import Path

PROGRAM = "polyseat-board"
OWN_LICENCE = "GPL-3.0-or-later"
LICENCE_FILE = re.compile(r"(^|[-_.])(licen[cs]e|copying|copyright|notice|unlicense|ofl)([-_.]|$)", re.IGNORECASE)
FONTS = (".woff2", ".woff", ".ttf", ".otf")
# The comment a source file begins with.
HEAD = re.compile(r"\s*/\*(.*?)\*/", re.DOTALL)
# Terms whose condition for a program without its source is one sentence in the documentation. Keyed by SPDX name.
SENTENCES = {"IJG": "This software is based in part on the work of the Independent JPEG Group."}
RULE = "=" * 100
# https://git.musl-libc.org/cgit/musl/tree/COPYRIGHT, the terms of musl as a whole.
MUSL = """\
musl as a whole is licensed under the following standard MIT license:

Copyright © 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def linked(metadata: dict) -> list[dict]:
    """The packages whose code ends up in the program, itself included, sorted by name."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    roots = [i for i in metadata["workspace_members"] if packages[i]["name"] == PROGRAM]
    if len(roots) != 1:
        raise ValueError(f"the workspace has no package {PROGRAM}")
    seen: set[str] = set()
    todo = roots
    while todo:
        package = todo.pop()
        if package in seen:
            continue
        seen.add(package)
        for dep in nodes[package]["deps"]:
            # kind null is an ordinary dependency; "build" and "dev" never reach the program, nor does a macro crate.
            macro = any("proc-macro" in t["kind"] for t in packages[dep["pkg"]]["targets"])
            if not macro and any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    return sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def read(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    text = "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")
    if not text.strip():
        raise ValueError(f"empty licence text: {path}")
    return text


def texts_in(directory: Path) -> list[str]:
    return [read(f) for f in sorted(directory.iterdir()) if f.is_file() and LICENCE_FILE.search(f.name)]


def text_in_source(package: dict) -> list[str]:
    """Some crates have their terms nowhere but at the head of their source. A mere mention of a licence there is no text."""
    source = Path(package["manifest_path"]).parent / "src/lib.rs"
    head = HEAD.match(source.read_text(encoding="utf-8")) if source.is_file() else None
    if not head or "Copyright" not in head[1] or "Permission is hereby granted" not in head[1]:
        return []
    return ["\n".join(re.sub(r"^\s*\*? ?", "", line).rstrip() for line in head[1].splitlines()).strip("\n")]


def collect(metadata: dict, sysroot: Path, own: Path) -> str:
    parts: list[tuple[str, str]] = []  # what is inside, and its terms in short
    texts: dict[str, tuple[str, list[str]]] = {}  # compared without regard to line breaks, printed as found
    sentences: list[str] = []

    def add(name: str, terms: str, found: list[str]) -> None:
        parts.append((name, terms))
        for text in found:
            names = texts.setdefault(" ".join(text.split()), (text, []))[1]
            if name not in names:
                names.append(name)
        for spdx, sentence in SENTENCES.items():
            if re.search(rf"\b{re.escape(spdx)}\b", terms) and sentence not in sentences:
                sentences.append(sentence)

    version = ""
    for package in linked(metadata):
        name = f"{package['name']} {package['version']}"
        found = texts_in(Path(package["manifest_path"]).parent)
        terms = package.get("license") or "see its text"
        if package["name"] == PROGRAM:
            version = package["version"]
        if package["source"] is None and not found:
            # Part of this repository, so its licence is the repository's.
            if terms != OWN_LICENCE:
                raise ValueError(f"{name} is under {terms}, but has no licence text of its own")
            found = [read(own)]
        found = found or text_in_source(package)
        if not found:
            raise ValueError(f"{name} ({terms}) comes without a licence text: look up its terms and add them to {Path(__file__).name}")
        add(name, terms, found)

    web = Path(metadata["workspace_root"]) / "web"
    if web.is_dir():
        found = texts_in(web)
        fonts = sorted(f.name for f in web.iterdir() if f.suffix.lower() in FONTS)
        if fonts and not found:
            raise ValueError(f"the web app has a font without a licence text next to it: {', '.join(fonts)}")
        if fonts:
            add(f"the web app's font ({', '.join(fonts)})", "see its text", found)

    docs = sysroot / "share/doc/rust/licenses"
    add("Rust's standard library", "MIT OR Apache-2.0", [read(docs / "Apache-2.0.txt")])
    add("LLVM's compiler-rt and libunwind (with Rust)", "Apache-2.0 WITH LLVM-exception",
        [read(docs / "Apache-2.0.txt"), read(docs / "LLVM-exception.txt")])
    add("musl", "MIT", [MUSL])

    width = max(len(name) for name, _ in parts)
    head = [f"{PROGRAM} {version} is free software under the {OWN_LICENCE}. Its source is the directory unraid/board of the repository",
            "this plugin is built from. The program contains the parts below. Each licence text follows once, with the names of the",
            "parts it belongs to. Where a part offers a choice of licences, all texts it comes with are here.", ""]
    head += [f"  {name:<{width}}  {terms}" for name, terms in parts]
    head += [""] + sentences
    head += ["The authors of the Rust parts that come with the compiler are listed in share/doc/rust/COPYRIGHT-library.html of the",
             "Rust toolchain that built this program (unraid/board/rust-toolchain.toml).", ""]
    body = []
    for text, names in texts.values():
        body += [RULE, *textwrap.wrap(", ".join(names), 100, break_long_words=False, break_on_hyphens=False), RULE, "", text, ""]
    return "\n".join(head + body)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("metadata", type=Path, help="output of: cargo metadata --format-version 1 --filter-platform TARGET")
    parser.add_argument("sysroot", type=Path, help="output of: rustc --print sysroot")
    parser.add_argument("own", type=Path, help="the repository's LICENSE")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        text = collect(json.loads(args.metadata.read_text(encoding="utf-8")), args.sysroot, args.own)
        args.output.write_text(text, encoding="utf-8")
    except (OSError, ValueError, KeyError) as error:
        what = f"cargo metadata has no {error}" if isinstance(error, KeyError) else error
        parser.exit(2, f"BLOCKED: {what}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
