"""Junta as licenças das bibliotecas usadas num arquivo só, para distribuir."""
import json, pathlib, subprocess, sys

meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version=1", "--locked"], capture_output=True, check=True).stdout)
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
used, todo = set(), [meta["resolve"]["root"]]
while todo:
    i = todo.pop()
    if i in used:
        continue
    used.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] is None for k in d["dep_kinds"]):
            todo.append(d["pkg"])
used.discard(meta["resolve"]["root"])

texts, missing = {}, []
for p in sorted((packages[i] for i in used), key=lambda p: p["name"]):
    label = f'{p["name"]} {p["version"]} ({p["license"] or "ver texto"})'
    folder = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in sorted([*folder.iterdir(), *folder.glob("fonts/*.txt")]) if f.is_file()
             and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "OFL", "UFL"))]
    for f in files:
        texts.setdefault(f.read_text(errors="replace").strip(), []).append(label)
    if not files:
        missing.append(f'{label} {p.get("repository") or ""}')

out = ["inMic for BM800 usa as bibliotecas abaixo. Obrigado a quem as mantém.\n"]
for text, labels in texts.items():
    out += ["=" * 78, *labels, "-" * 78, text, ""]
out += ["=" * 78, "Pacotes sem arquivo de licença próprio (vale a licença indicada):", *missing, ""]
pathlib.Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8")
print(len(used), "bibliotecas,", len(texts), "textos")
