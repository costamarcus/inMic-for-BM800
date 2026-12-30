#!/bin/sh
# Compila para Linux e Windows, a partir do Linux, e monta os arquivos da release em dist/.
set -e
cd "$(dirname "$0")/.."
VERSAO=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh instalador/linux.sh
CARGO_TARGET_DIR=target/win cargo build --release --target x86_64-pc-windows-gnu
EXE=target/win/x86_64-pc-windows-gnu/release/inmic.exe
makensis -V2 -DVERSAO="$VERSAO" -DEXE="../$EXE" instalador/inmic.nsi
(cd dist && sha256sum inMic-for-BM800-"$VERSAO"-*.exe inMic-for-BM800-"$VERSAO"-linux.tar.gz > SHA256SUMS.txt)
ls -l dist
