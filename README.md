# RN-pad

Daemon Rust para comandar o desktop com o controle (evdev -> uinput) e
controlar a TV LG WebOS pela rede. A UI fica para depois (GPUI, separada do
daemon).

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
    mesmo chord religa. Os chords `toggle_tv` e `tv_off` são ignorados no modo jogo.
  - `chords.tv_off` (`M2 + L3`) só desliga a TV: se estiver ligada manda SSAP
    `turnOff`; se já estiver desligada apenas informa (não manda Wake-on-LAN e
    não troca o display).
  - `chords.toggle_tv` (`M3 + R3`) é o botão inteligente de display: se a TV
    estiver disponível, alterna instantaneamente monitor-only / TV-only; se a
    TV não estiver disponível (porta SSAP sem resposta ou saída HDMI ausente),
    manda Wake-on-LAN, espera 10s e então troca. A troca move todas as
    workspaces da saída ativa para a outra mantendo o mesmo slot (1→11, 2→12,
    ... na ida; 11→1, 12→2, ... na volta) e desativa a saída antiga, então o
    monitor fica sem as workspaces quando a TV está ativa. Ao voltar para o
    monitor a TV fica ligada (em standby), sem `turnOff`; se o monitor não
    estiver disponível, não faz nada e mostra erro.
- `rn-pad tv pair|on|off`: pareamento SSAP (client-key em
  `~/.local/state/rn-pad/lg-tv-client-key`), Wake-on-LAN e `turnOff`.
- `rn-pad display monitor|tv|toggle`: mesma troca de saída do chord, útil para
  testar pela linha de comando.
- `rn-pad check`: valida config, mostra chords, controle, uinput e TV.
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

TV:

```bash
./target/debug/rn-pad tv pair   # aceite o prompt na TV
./target/debug/rn-pad tv on     # Wake-on-LAN
./target/debug/rn-pad tv off    # SSAP turnOff
./target/debug/rn-pad display monitor
./target/debug/rn-pad display tv
./target/debug/rn-pad display toggle  # botão inteligente (WOL + espera 10s se TV off)
```

O `display` usa `display.monitor_output` / `display.tv_output` (auto-detecta
pela descrição `LG TV` se omitidos) e `display.tv_scale` (padrão 2.0). A troca
é instantânea e migra as workspaces preservando o slot; o campo `tv.ip` aceita hostname ou IP (padrão atual:
`LGwebOSTV.local`, resolvido por mDNS/Avahi).

## Estrutura

- `crates/rn-pad-core`: tipos do config JSON, mapeamento de botões/teclas,
  WebOS SSAP, Wake-on-LAN e troca de display.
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
- `toggle_tv` = `M3 + R3` = `[705, 318]`: botão inteligente monitor-only /
  TV-only; se a TV não estiver disponível manda Wake-on-LAN, espera 10s e
  troca. Ao voltar para o monitor a TV continua ligada (ignorado no modo jogo).
- `tv_off` = `M2 + L3` = `[704, 317]`: só desliga a TV via SSAP `turnOff`
  (se já estiver desligada, não faz nada; ignorado no modo jogo).
- Com o teclado virtual aberto (estilo Steam): `A` seleciona; `Y` = espaço;
  `X` = backspace; `RT` = Enter (e fecha); `LB` segurado = camada de símbolos;
  `RB` = caps lock; `LT` segurado ou tecla `Shift` = maiúsculas/símbolos;
  `R3` = clique do meio do mouse; `L3` ou `B` fecha; d-pad navega e também
  move o cursor pelas setas da fileira inferior.

O analógico direito em DInput usa `ABS_Z`/`ABS_RZ`; os gatilhos são
`BTN_TL2`/`BTN_TR2` (e/ou `ABS_BRAKE`/`ABS_GAS`), e o daemon mantém as
interfaces `hidraw` do controle abertas para o firmware continuar entregando os
eventos.
