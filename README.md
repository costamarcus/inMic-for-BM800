# Microfone

Aplicativo para Linux e Windows: mostra o nível do microfone, ajusta ganho e mudo, melhora a voz e grava em WAV.

- Código: `src/dsp.rs` (ganho, mudo, medidor), `src/voice.rs` (melhoria da voz), `src/preview.rs` (teste de antes e depois), `src/tray.rs` (bandeja), `src/recorder.rs` (WAV), `src/audio.rs` (captura), `src/main.rs` (janela).
- Testes: `cargo test`
- Linux: `cargo build --release` (precisa de `libasound2-dev`)
- Windows, a partir do Linux: `cargo build --release --target x86_64-pc-windows-gnu` (precisa de `gcc-mingw-w64-x86-64`)
- `microfone --diagnostico` lista os microfones, os formatos e, no Linux, se há ganho no aparelho.

O ganho e o mudo valem para o que este programa grava. Ainda não afetam outros programas (etapa 3 do plano).
