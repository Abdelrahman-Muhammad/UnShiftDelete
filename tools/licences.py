"""Writes THIRD-PARTY-LICENSES.txt: every crate that ends up in the program, with its licence texts.
Run from the project's folder: python tools/licences.py"""
import json, pathlib, subprocess

meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", "x86_64-pc-windows-gnu"],
    capture_output=True, check=True).stdout)
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# What is only needed to build or to test does not end up in the program.
used, todo = set(), [i for i, p in packages.items() if p["name"] == "undelete-gui"]
while todo:
    i = todo.pop()
    if i in used:
        continue
    used.add(i)
    for d in nodes[i]["deps"]:
        macro = any("proc-macro" in t["kind"] for t in packages[d["pkg"]]["targets"])
        if any(k["kind"] is None for k in d["dep_kinds"]) and not macro:
            todo.append(d["pkg"])

texts, without = {}, []
for p in sorted((packages[i] for i in used if packages[i]["source"]), key=lambda p: p["name"]):
    folder = pathlib.Path(p["manifest_path"]).parent
    name = f'{p["name"]} {p["version"]}  ({p["license"] or "see its text"})  {p["repository"] or ""}'.rstrip()
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT"))]
    files += sorted(folder.glob("fonts/*.txt"))
    if not files:
        without.append(name)
    for f in files:
        text = "\n".join(l.rstrip() for l in f.read_text(encoding="utf8", errors="replace").strip().splitlines())
        texts.setdefault(text, []).append(name)

out = ["UnShiftDelete is made with the work of others. These are the parts it contains and their licences.",
       "UnShiftDelete itself is under the GNU General Public License, version 3.", ""]
out += ["=" * 90, "Icons: Lucide  (ISC)  https://lucide.dev", "=" * 90, "", pathlib.Path("gui/assets/icons/LICENSE-LUCIDE").read_text(encoding="utf8").strip(), ""]
if without:
    out += ["=" * 90, "These come without a licence text of their own. They are used under the Apache License 2.0, whose text is below:", *without, "=" * 90, ""]
for text, names in sorted(texts.items(), key=lambda t: t[1][0].lower()):
    out += ["=" * 90, *names, "=" * 90, "", text, ""]
pathlib.Path("THIRD-PARTY-LICENSES.txt").write_text("\n".join(out), encoding="utf8", newline="\n")
assert not without or any("Apache License" in t and "TERMS AND CONDITIONS" in t for t in texts)
print(len(used) - 2, "crates,", len(texts), "texts,", len(without), "without a text:", *without, sep=" ")
kinds = {}
for i in used:
    kinds.setdefault(packages[i]["license"], []).append(packages[i]["name"])
for k, v in kinds.items():
    print(k, len(v), v[:4])
