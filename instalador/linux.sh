#!/bin/sh
# Compila para Linux e monta o pacote em dist/.
set -e
cd "$(dirname "$0")/.."
VERSAO=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
PASTA="inMic-for-BM800-$VERSAO-linux"
mkdir -p dist
cargo build --release --locked
python3 instalador/terceiros.py dist/LICENCAS-DE-TERCEIROS.txt
rm -rf "dist/$PASTA"; mkdir "dist/$PASTA"
cp target/release/inmic LICENSE dist/LICENCAS-DE-TERCEIROS.txt "dist/$PASTA/"
tar -C dist -czf "dist/$PASTA.tar.gz" "$PASTA"
rm -rf "dist/$PASTA"
