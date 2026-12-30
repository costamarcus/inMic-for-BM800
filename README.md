<p align="center"><img src="assets/incube.svg" width="96" alt="Logo da InCube: um cubo dentro do outro"></p>
<h1 align="center">inMic for BM800</h1>
<p align="center">Grave, melhore a voz e troque de voz em qualquer programa. Para Linux e Windows.</p>

![Tela principal, com as vozes prontas abertas ao lado](docs/tela.png)

<p align="center"><img src="docs/abertura.png" width="240" alt="Animação da primeira abertura, com a logo e o nome do aplicativo"></p>

## O que ele faz

- **Grava** em WAV, com nível do som, ganho e mudo.
- **Melhora a voz:** reduz ruído, nivela o volume, corta ronco e ajusta graves, médios e agudos.
- **Troca a voz:** cinco masculinas (Carlos, Alex, Bruno, Rafael e Heitor) e cinco femininas (Ana, Sofia, Helena, Laura e Júlia), com ajuste de tom, timbre, entonação e brilho.
- **Aplica efeitos:** voz grave, voz aguda, robô, eco e rádio, com intensidade ajustável.
- **Funciona em outros programas**, como Discord, OBS e Meet, por meio de um microfone virtual.
- **Deixa ouvir na hora:** retorno ao vivo no fone e comparação de antes e depois.
- **Atualiza com um clique** quando sai uma versão nova.
- **Fica na bandeja do sistema** ao minimizar, com atalhos para gravar e silenciar.

Foi feito para o BM800 ligado por USB, mas aceita qualquer microfone que o sistema reconheça.

## Instalar

Baixe a versão mais recente na página de [Releases](../../releases).

### Windows

1. Abra o arquivo que termina em `-instalador-windows.exe` e siga os passos.
2. O Windows pode mostrar um aviso, porque o instalador não tem assinatura digital. Clique em **Mais informações** e em **Executar assim mesmo**.
3. Para usar a voz em outros programas, instale também o [VB-CABLE](https://vb-audio.com/Cable/).

O VB-CABLE é um produto da VB-Audio, distribuído como donationware: é gratuito e aceita doações. Ele não vem junto com o inMic.

### Linux

```sh
tar xzf inMic-for-BM800-*-linux.tar.gz
cd inMic-for-BM800-*-linux/
./inmic
```

Na primeira abertura, o inMic entra no menu de aplicativos. Para tirar, apague a pasta do programa e o arquivo `~/.local/share/applications/inmic.desktop`.

Precisa de Ubuntu 22.04 ou equivalente mais novo, com PipeWire ou PulseAudio. O microfone virtual usa o comando `pactl`, do pacote `pulseaudio-utils`. No GNOME, o ícone da bandeja depende da extensão [AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/), que já vem no Ubuntu.

## Usar em outros programas

1. Ligue **Usar em outros programas**.
2. No outro programa, escolha o microfone **Microfone tratado** (Linux) ou **CABLE Output** (Windows).

No Linux, ele também vira o microfone padrão do sistema enquanto estiver ligado. Ao desligar ou fechar o inMic, o padrão anterior volta.

## Atualizações

Ao abrir, o inMic pergunta ao GitHub qual é a última versão. Se houver uma nova, o rodapé mostra **Atualizar**, com as novidades. Nada é baixado sem o seu clique, e o arquivo só é usado se conferir com a soma SHA-256 da release. Nenhum dado seu é enviado. A versão 0.0.1 ainda não tem essa função.

## Limites

- Os testes no Linux usaram um microfone simulado e, em parte, um BM800 real. No Windows, o GitHub testa a instalação, a janela, a atualização e a desinstalação, mas ninguém testou ainda com um microfone.
- A voz chega aos outros programas com um atraso de cerca de 0,1 segundo.
- As vozes prontas transformam a sua fala. O resultado muda de pessoa para pessoa.

## Compilar

Com [Rust](https://rustup.rs), no Linux:

```sh
sudo apt install libasound2-dev
cargo test
cargo run --release
```

`instalador/gerar.sh` monta os arquivos da release para os dois sistemas. Ele também precisa de `gcc-mingw-w64-x86-64`, `nsis` e do alvo `x86_64-pc-windows-gnu`.

| Arquivo | Função |
| --- | --- |
| `src/audio.rs`, `src/dsp.rs` | captura, ganho, mudo e medidor |
| `src/voice.rs`, `src/effects.rs` | melhoria da voz e efeitos |
| `src/character.rs` | vozes prontas |
| `src/update.rs`, `src/store.rs` | atualização e ajustes guardados |
| `src/virtual_mic.rs`, `src/live.rs` | microfone virtual e retorno ao vivo |
| `src/recorder.rs`, `src/playback.rs`, `src/preview.rs` | gravar, ouvir e comparar |
| `src/main.rs`, `src/tray.rs`, `src/brand.rs` | janela, bandeja e abertura |
| `src/desktop.rs`, `src/instance.rs` | menu do Linux e uma janela por vez |

## Licença

[MIT](LICENSE). © 2026 InCube.

A redução de ruído usa a rede [RNNoise](https://github.com/xiph/rnnoise), pela biblioteca [nnnoiseless](https://github.com/jneem/nnnoiseless). As licenças de todas as bibliotecas acompanham o programa em `LICENCAS-DE-TERCEIROS.txt`.
