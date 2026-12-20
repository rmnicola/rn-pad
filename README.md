# RN-pad

Daemon Rust para comandar o desktop com o controle (evdev -> uinput).
TV/display ficam fora dele (ver `rn-pad-tv` nos Dotfiles). A UI fica para
depois (GPUI, separada do daemon).

## Estado atual

- `rn-pad run`: daemon do controle.
  - Lê o controle direto do `/dev/input/event*` (sem Steam Input / XTest e sem
    capturar o dispositivo: o controle continua chegando nativamente ao
    Steam/jogos; teclado/mouse físicos nunca são capturados).
  - Cria teclado e mouse virtuais via `/dev/uinput` (funciona em Hyprland/Wayland).
  - Perfil desktop configurável em JSON (mouse no analógico direito, cliques,
    scroll, atalhos de teclado, ações `exec`).
  - **Sem detecção automática de jogo/app.** O modo jogo é manual, ligado e
    desligado pelo chord `chords.toggle_game` (`M1 + R3`). Enquanto o modo
    jogo está ativo, todos os atalhos/controles de desktop ficam desligados; o
    mesmo chord religa. Chords `exec` também são ignorados no modo jogo.
  - Chords `exec` nomeados (`chords.exec` no config: botões simultâneos ->
    comando externo via `setsid`). Ex.: `tv_switch`/`tv_off` disparam o script
    `rn-pad-tv` (Dotfiles), que faz troca de display e energia da TV; o daemon
    não conhece TV, modos ou resolução.
- TV/display: script externo `rn-pad-tv` (Dotfiles `config/local/bin/`),
  acionado pelos chords `exec` e usável na linha de comando
  (`toggle|tv|monitor|on|off|power|pair`). Modos/scale/bitdepth são do
  Hyprland (`monitors.lua` + painel do Omarchy), nunca deste daemon.
- `rn-pad check`: valida config, mostra chords, controle e uinput.
- Serviço systemd do usuário (`systemd/rn-pad.service`, `Restart=on-failure`):
  inicia com a sessão gráfica, religa sozinho se cair e grava em
  `~/.local/state/rn-pad/daemon.log`. Instalar/ativar:

  ```bash
  cargo build --release
  mkdir -p ~/.config/systemd/user ~/.local/state/rn-pad ~/.local/bin
  cp target/release/rn-pad ~/.local/bin/rn-pad
  ln -sfn ~/Documents/rn-pad/systemd/rn-pad.service ~/.config/systemd/user/rn-pad.service
  systemctl --user daemon-reload
  systemctl --user enable --now rn-pad.service
  systemctl --user status rn-pad.service   # logs: tail -f ~/.local/state/rn-pad/daemon.log
  ```

- **Regra de releases (decisão do Rodrigo):** release novo só quando ele
  mandar explicitamente. Commits e fixes vão para a `main` sem tag e sem
  release — nunca crie tag/release automaticamente a partir de uma mudança.
  Quando ele decidir, `./scripts/release.sh [versao]` builda, tagueia e
  publica o binário (`rn-pad-linux-x86_64`) + sha256; o setup numa máquina
  nova só baixa esse asset para `~/.local/bin/rn-pad` (ver Dotfiles).
- Ainda pendente:
  - Encodar as regras da TV, serviço em background e RN-pad no Dotfiles/rn-setup.

## Build e uso

Rust foi instalado via `omarchy install dev-env rust`; o cargo fica em
`~/.local/share/cargo/bin` (adicione ao `PATH` da sessão se necessário).

```bash
export PATH="$HOME/.local/share/cargo/bin:$PATH"
cargo build
cargo test
./target/debug/rn-pad check
./target/debug/rn-pad run
```

Config: `~/.config/rn-pad/config.json` (exemplo em `config.example.json`).

```bash
mkdir -p ~/.config/rn-pad
cp config.example.json ~/.config/rn-pad/config.json
```

TV/display (externo, Dotfiles):

```bash
rn-pad-tv pair     # aceite o prompt na TV (client-key guardada em ~/.local/state/rn-pad/)
rn-pad-tv on       # Wake-on-LAN
rn-pad-tv off      # SSAP turnOff
rn-pad-tv monitor  # volta ao monitor (TV continua ligada)
rn-pad-tv tv       # troca para a TV (exige TV ligada)
rn-pad-tv toggle   # botao inteligente (WOL + espera 10s se TV off)
```

Config em `~/.config/rn-pad-tv/config.json` (`host`, `mac`, `broadcast`,
`port`, `bitdepth`/`cm` opcionais). Resolução, scale e refresh vêm da
config nominal do Hyprland para cada monitor; o script só habilita/desabilita
saídas e migra as workspaces preservando o slot.

## Estrutura

- `crates/rn-pad-core`: tipos do config JSON e mapeamento de botões/teclas.
- `crates/rn-pad-daemon`: binário `rn-pad`.
- `osk/shell.qml`: teclado virtual Quickshell (cópia ativa em
  `~/.config/rn-pad/osk/shell.qml`).

## Mapeamento dos botões (Flydigi VADER4 em DInput)

Códigos evdev observados no controle em modo DInput (`04b4:2412`):

| Botão | Código evdev |
| --- | --- |
| C | 306 (`BTN_C`) |
| Z | 309 (`BTN_Z`) |
| M1 | 319 |
| M2 | 704 (`BTN_TRIGGER_HAPPY1`) |
| M3 | 705 (`BTN_TRIGGER_HAPPY2`) |
| M4 | 706 (`BTN_TRIGGER_HAPPY3`) |
| L3 | 317 (`BTN_THUMBL`) |
| R3 | 318 (`BTN_THUMBR`) |
| A / B / X / Y | 304 / 305 / 307 / 308 |
| Home | 398 (`KEY_RED`) |
| Select / Start | 314 / 315 |
| Fn (botão "zero") | não gera evento em DInput |

Mapeamento desktop atual:

- `A` = Space; `B` = Ctrl+T (nova aba); `X` = Ctrl+W (fechar aba); `Y` = F;
  `C` = Super+F (fullscreen); `Z` = Super+Q (fechar janela); `LB`/`RB` = aba anterior/próxima.
- `LT` = clique direito; `RT` = clique esquerdo; `R3` = clique do meio do
  mouse; `L3` = abre/fecha o teclado virtual (apertar L3 de novo fecha);
  analógico direito = mouse.
- `Home` = abre Steam em Big Picture Mode via `rn-pad-steam` (`scripts/rn-pad-steam`,
  symlink em `~/.local/bin/rn-pad-steam`): consulta o monitor ativo no Hyprland e
  passa a resolução/refresh nativos ao gamescope (`-W/-H/-r`), então no monitor
  usa 2560x1440@240 e na TV 3840x2160@120 (HDR dentro do gamescope só na TV,
  `--hdr-enabled` — caminho 10-bit do gamescope — e VRR via `--adaptive-sync`
  nos dois casos; no monitor o gamescope roda SDR sobre o desktop; o desktop
  é SDR 10-bit nos dois monitores
  — ver `monitors.lua`, `bitdepth = 10`, `cm = "srgb"` — e sem VRR); exporta
  `PULSE_SINK` com o default sink atual
  do Omarchy (saída analógica) e sobe `rn-pad-steam-audio`
  (`scripts/rn-pad-steam-audio`), que muta os streams do `steamwebhelper`
  enquanto a janela do Steam não está na workspace ativa e desmuta ao voltar.
  `Start` = app launcher do Omarchy (`Super+Alt+Space`).
- d-pad esquerda/direita = abre o picker de temas do Omarchy
  via IPC do shell (`omarchy-shell shell summon omarchy.image-picker`
  com `source:"themes"` — o script standalone abre um seletor genérico cujo
  Enter não aplica nada); segurando `M1`, abre o picker de wallpapers
  (mesmo caminho, `source:"backgrounds"`). Com um picker aberto (detectado via
  `hyprctl layers`, namespace `omarchy-image-selector`), o d-pad vira
  setas do teclado, `A`/`Start`/`RT` = Enter (aplica, com retry enquanto a
  layer do picker estiver aberta) e `B` = Esc (fecha)
  — cliques do mouse não selecionam no picker.
  As setas esquerda/direita continuam no analógico esquerdo;
  d-pad cima/baixo = workspace anterior/próximo,
  sequencial com volta cíclica nos 5 primeiros slots de cada bloco do monitor
  (DP-1: 1–5; TV: 11–15), incluindo workspaces vazios. `desktop.workspace_count`
  controla o tamanho do ciclo (padrão 5).

Chords (pensados para uma mão, lado direito):
- `toggle_game` = `M1 + R3` = `[319, 318]`: liga/desliga modo jogo (desliga
  todos os atalhos de desktop enquanto ativo).
- Chords `exec` (genéricos, `chords.exec` no config; ignorados no modo
  jogo): `tv_switch` = `M3 + R3` = `[705, 318]` -> `rn-pad-tv toggle`;
  `tv_off` = `M2 + L3` = `[704, 317]` -> `rn-pad-tv off`;
  `wallpaper_picker_left/right` = `M1` + d-pad = `[319, 772]`/`[319, 773]`
  -> summon do picker de wallpapers.
- Com o teclado virtual aberto (estilo Steam): `A` seleciona; `Y` = espaço;
  `X` = backspace; `RT` = Enter (e fecha); `LB` segurado = camada de símbolos;
  `RB` = caps lock; `LT` segurado ou tecla `Shift` = maiúsculas/símbolos;
  `R3` = clique do meio do mouse; `L3` ou `B` fecha; d-pad navega e também
  move o cursor pelas setas da fileira inferior.

O analógico direito em DInput usa `ABS_Z`/`ABS_RZ`; os gatilhos são
`BTN_TL2`/`BTN_TR2` (e/ou `ABS_BRAKE`/`ABS_GAS`), e o daemon mantém as
interfaces `hidraw` do controle abertas para o firmware continuar entregando os
eventos.
