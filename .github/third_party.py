"""Writes the licence texts of all libraries built into OpenTS-Tools.exe (normal dependencies of ts-app, Windows x64).

    python .github/third_party.py THIRD-PARTY-LICENSES.txt

Fails when a library has no licence text and none of the standard fallbacks fits, so nothing is left out silently.
"""
import collections, json, os, re, subprocess, sys

FILE = re.compile(r"(?i)^(licen[sc]e|copying|notice|copyright|unlicense|ofl|ufl)")


def main(out):
    meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"], encoding="utf-8"))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [i for i, p in packages.items() if p["name"] == "ts-app"]
    seen = set()
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    libs = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))

    texts = collections.OrderedDict()  # text -> names of the libraries it belongs to
    standard = {}  # licence id -> a standard text found in one of the libraries
    bare = []
    for p in libs:
        root, found = os.path.dirname(p["manifest_path"]), []
        for folder, dirs, files in os.walk(root):
            dirs.sort()
            found += [os.path.join(folder, f) for f in sorted(files) if FILE.match(f) and not f.endswith(".rs")]
        name = f"{p['name']} {p['version']}"
        for path in found:
            with open(path, encoding="utf-8", errors="replace") as f:
                text = f.read().replace("\r\n", "\n").strip()
            texts.setdefault(text, []).append(f"{name} ({os.path.relpath(path, root).replace(os.sep, '/')})")
            if "Apache License" in text and "TERMS AND CONDITIONS" in text:
                standard.setdefault("Apache-2.0", text)
            if text.startswith("Boost Software License"):
                standard.setdefault("BSL-1.0", text)
        if not found:
            bare.append(p)
    for p in bare:
        fit = [i for i in standard if i in (p["license"] or "")]
        if not fit:
            sys.exit(f"no licence text for {p['name']} {p['version']} ({p['license']})")
        by = ", ".join(p["authors"]) or "the authors"
        texts[standard[fit[0]]].append(f"{p['name']} {p['version']} (by {by}; {p['repository']})")

    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("Third-party software in OpenTS-Tools.exe\n\nOpenTS-Tools itself is licensed under the AGPL-3.0 (see LICENSE). It contains these libraries,\n")
        f.write("each under its own licence, and the Rust standard library (MIT OR Apache-2.0).\n\n")
        for p in libs:
            f.write(f"  {p['name']} {p['version']}: {p['license']}\n")
        for text, names in texts.items():
            f.write("\n" + "=" * 100 + "\n" + "\n".join(names) + "\n" + "-" * 100 + "\n" + text + "\n")
    print(f"{out}: {len(libs)} libraries, {len(texts)} texts")


if __name__ == "__main__":
    main(sys.argv[1])
