"""Escreve as notas de uma release: o texto de docs/notas e tudo o que entrou.

Uso: python3 instalador/notas.py 0.0.2
"""
import pathlib, subprocess, sys

RAIZ = pathlib.Path(__file__).resolve().parent.parent
SITE = "https://github.com/costamarcus/inMic-for-BM800"
versao = sys.argv[1]


def git(*args):
    return subprocess.run(["git", "-C", RAIZ, *args], capture_output=True, text=True, check=True).stdout.split("\n")


def numeros(tag):
    partes = tag.split(".")
    return tuple(map(int, partes)) if len(partes) == 3 and all(p.isdigit() for p in partes) else None


fim = versao if versao in git("tag") else "HEAD"
antes = [t for t in git("tag") if numeros(t) and numeros(t) < numeros(versao)]
anterior = max(antes, key=numeros, default=None)
mudancas = git("log", "--no-merges", "--format=- %s (%h)", f"{anterior}..{fim}" if anterior else fim)

print((RAIZ / "docs/notas" / f"{versao}.md").read_text(encoding="utf-8").strip())
print("\n## Tudo o que entrou\n")
print("\n".join(m for m in mudancas if m))
if anterior:
    print(f"\n[Comparar com a {anterior}]({SITE}/compare/{anterior}...{versao})")
