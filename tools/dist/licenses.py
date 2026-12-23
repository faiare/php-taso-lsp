#!/usr/bin/env python3
"""配布する実行ファイルに入るクレートと、Rust の標準ライブラリのライセンスを RUST_LICENSES に書き出す。

使い方: tools/dist/licenses.py [--check]

--check は、書き出さずに、今の RUST_LICENSES と同じかだけを確かめる。
Phpactor・Mago など、ソースを取り込んだものは THIRD_PARTY_LICENSES に手で書いてある。
"""

import html
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "RUST_LICENSES"
TARGETS = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
]
RULE = "=" * 80
# 標準ライブラリが、上の TARGETS で使うクレート。`adler2` と `miniz_oxide` も使うが、自分の依存として書き出す。
STANDARD = {"cfg-if", "gimli", "hashbrown", "libc", "memchr", "rustc-demangle"}
# 同じく使うが、Rust の付ける一覧（COPYRIGHT-library.html）に載っていないものの、著作権者。
STANDARD_UNLISTED = {
    "addr2line": "2016-2018 The gimli Developers",
    "object": "2015 The Gimli Developers",
}
# ライセンス文を配布していないクレートの、著作権者（Cargo.toml の authors は空）。
WITHOUT_TEXT = {"objc2-core-foundation": "Mads Marquart", "objc2-core-services": "Mads Marquart"}
MIT = """MIT License

Copyright (c) {holder}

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
SOFTWARE.
"""


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def is_mit(text):
    return "permission is hereby granted, free of charge" in " ".join(text.lower().split())


def linked():
    """実行ファイルに入るクレートの (名前, 版)。"""
    found = set()
    for target in TARGETS:
        tree = run("cargo", "tree", "--locked", "-e", "normal,no-proc-macro", "--prefix", "none",
                   "-f", "{p}", "--target", target)
        for line in tree.splitlines():
            name, version = line.split()[:2]
            found.add((name, version.removeprefix("v")))
    return found


def crate_text(package):
    """MIT を選べるなら MIT の文だけ、選べなければすべての文。"""
    directory = Path(package["manifest_path"]).parent
    named = r"(?i)(un)?licen[sc]e|copying|copyright|notice"
    files = [path for path in directory.iterdir() if re.match(named, path.name)]
    # `license/MIT` のように、ディレクトリに分けたもの。
    files.extend(inner for path in files if path.is_dir() for inner in path.iterdir())
    files = sorted(path for path in files if path.is_file())
    texts = {path.name: path.read_text(encoding="utf-8").strip() + "\n" for path in files}
    if "MIT" in re.split(r"[^\w.-]+", package["license"]):
        mit = {
            name: text for name, text in texts.items()
            if is_mit(text)
        }
        # 著作権の一覧などは、いっしょに残す。
        notices = {name: text for name, text in texts.items() if re.match(r"(?i)copyright|notice", name)}
        texts = {**mit, **notices} if mit else {}
    if not texts and package["name"] in WITHOUT_TEXT:
        return MIT.format(holder=WITHOUT_TEXT[package["name"]])
    if not texts:
        sys.exit(f"{package['name']} {package['version']} のライセンス文が見つからない")
    return "\n".join(texts.values())


def standard_library():
    """標準ライブラリと、それに含まれるクレート。"""
    documents = Path(run("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
    page = (documents / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    unicode = (documents / "licenses/Unicode-3.0.txt").read_text(encoding="utf-8").strip()
    holder = "The Rust Project Developers (see https://thanks.rust-lang.org)"
    yield ("The Rust Standard Library", "https://github.com/rust-lang/rust",
           "MIT OR Apache-2.0, and Unicode-3.0 for library/core/src/unicode",
           "Parts are Copyright (c) 2014 Alex Crichton and Copyright (c) 2019 The Crossbeam\n"
           "Project Developers, under the same license.\n\n"
           + MIT.format(holder=holder) + "\n" + unicode + "\n")
    for name, unlisted in STANDARD_UNLISTED.items():
        yield (f"{name} (used by the Rust Standard Library)", f"https://crates.io/crates/{name}",
               "MIT OR Apache-2.0", MIT.format(holder=unlisted))
    seen = set()
    for block in page.split("<h3>")[1:]:
        title = re.match(r"\W*([\w-]+?)-(\d[^<]*)</h3>", block)
        if not title or title[1] not in STANDARD:
            continue
        seen.add(title[1])
        license = html.unescape(re.search(r"<b>License:</b>\s*(.*?)</p>", block)[1])
        notices = re.findall(r"(?s)<pre>(.*?)</pre>", block)
        notices = [html.unescape(text).strip() + "\n" for text in notices]
        mit = [text for text in notices if is_mit(text)]
        if not mit:
            sys.exit(f"標準ライブラリの {title[1]} の MIT の文が見つからない")
        yield (f"{title[1]} {title[2]} (used by the Rust Standard Library)",
               f"https://crates.io/crates/{title[1]}", license, mit[0])
    if missing := STANDARD - seen:
        sys.exit(f"標準ライブラリの一覧にない: {', '.join(sorted(missing))}")


def main():
    metadata = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))
    packages = {(package["name"], package["version"]): package for package in metadata["packages"]}
    entries = []
    for key in sorted(linked()):
        package = packages[key]
        # 自分と、THIRD_PARTY_LICENSES に書いた Mago。
        if key[0] == "php-taso-lsp" or key[0].startswith("mago-"):
            continue
        url = package["repository"] or f"https://crates.io/crates/{key[0]}"
        entries.append((" ".join(key), url, package["license"], crate_text(package)))
    entries.extend(standard_library())

    # 同じ文は、1 度だけ書く。
    grouped = {}
    for name, url, license, text in entries:
        text = "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")
        grouped.setdefault(text, []).append(f"{name}\n  {url}\n  License: {license}")
    parts = ["The php-taso-lsp executable contains the Rust crates below. Where a crate offers a\n"
             "choice of licenses including the MIT License, it is used under the MIT License.\n"]
    for text, names in grouped.items():
        parts.append("\n".join([RULE, *names, RULE, "", text, ""]))
    written = "\n".join(parts)
    if "--check" in sys.argv[1:]:
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != written:
            sys.exit("RUST_LICENSES が古い。tools/dist/licenses.py で作り直す")
        return
    OUTPUT.write_text(written, encoding="utf-8")


main()
