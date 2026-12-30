#!/bin/sh
# Compila para Linux e Windows, a partir do Linux, e monta os arquivos da release em dist/.
set -e
cd "$(dirname "$0")/.."
VERSAO=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist
cargo build --release
CARGO_TARGET_DIR=target/win cargo build --release --target x86_64-pc-windows-gnu
EXE=target/win/x86_64-pc-windows-gnu/release/inmic.exe
python3 instalador/terceiros.py dist/LICENCAS-DE-TERCEIROS.txt
makensis -V2 -DVERSAO="$VERSAO" -DEXE="../$EXE" instalador/inmic.nsi
PASTA="inMic-for-BM800-$VERSAO-linux"
rm -rf "dist/$PASTA"; mkdir "dist/$PASTA"
cp target/release/inmic LICENSE dist/LICENCAS-DE-TERCEIROS.txt "dist/$PASTA/"
tar -C dist -czf "dist/$PASTA.tar.gz" "$PASTA"
rm -rf "dist/$PASTA"
(cd dist && sha256sum inMic-for-BM800-"$VERSAO"-*.exe "$PASTA.tar.gz" > SHA256SUMS.txt)
ls -l dist
