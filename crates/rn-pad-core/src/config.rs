use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const DEFAULT_CONFIG_JSON: &str = include_str!("../../../config.example.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub controller: ControllerConfig,
    #[serde(default)]
    pub desktop: DesktopConfig,
    #[serde(default)]
    pub chords: ChordsConfig,
    #[serde(default)]
    pub passthrough: PassthroughConfig,
}

/// Apps that read the controller themselves (e.g. Kodi). While one of them
/// is focused, the desktop mapping is off; it comes back on focus change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PassthroughConfig {
    /// Hyprland window classes, compared case-insensitively.
    #[serde(default)]
    pub classes: Vec<String>,
    /// Names of `chords.exec` entries that keep working in those apps.
    #[serde(default)]
    pub allow_exec: Vec<String>,
}

impl PassthroughConfig {
    pub fn matches(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c.eq_ignore_ascii_case(class))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControllerConfig {
    #[serde(default = "default_controller_name")]
    pub name_contains: String,
    /// Segundo controle, usado só quando o primário não aparece (ex.:
    /// 8BitDo de backup): com o primário presente ele nem é lido — continua
    /// sendo um gamepad comum para os jogos (Player 2). Sem o primário,
    /// assume o papel de principal (com os chords alternativos do config).
    #[serde(default)]
    pub fallback_name_contains: Option<String>,
    /// Tradução de códigos de botão só para o controle fallback (pares
    /// `[de, para]`): o 8BitDo em DInput reporta as faces pelo código do
    /// layout dele; remapear faz as posições valerem como no Vander
    /// (direita→B, esquerda→Y), preservando a memória muscular.
    #[serde(default)]
    pub fallback_code_remap: Vec<[u16; 2]>,
    /// `xinput` (Xbox 360 pad) or `dinput` (Flydigi VADER4).
    #[serde(default = "default_controller_profile")]
    pub profile: String,
    /// Ponte de rumble para o perfil `dinput`: em DInput o kernel não expõe
    /// force feedback (`ff: 0`), então o daemon cria um gamepad virtual via
    /// uinput com FF_RUMBLE, captura o evdev físico e traduz os efeitos para
    /// o comando de vibração da Flydigi pela hidraw IF2. Ignorado fora de
    /// DInput (em XInput o driver `xpad` já expõe FF).
    #[serde(default)]
    pub rumble_bridge: bool,
    /// Escala global dos motores da ponte (0–100, %). Alguns jogos mandam
    /// magnitudes quase máximas até para eventos fracos (ex.: GTA V, que só
    /// tem liga/desliga); 100 = força cheia do efeito.
    #[serde(default = "default_rumble_scale")]
    pub rumble_scale: u32,
}

impl ControllerConfig {
    pub fn is_dinput(&self) -> bool {
        self.profile.eq_ignore_ascii_case("dinput")
    }
}

impl Default for ControllerConfig {
    fn default() -> Self {
        Self {
            name_contains: default_controller_name(),
            fallback_name_contains: None,
            fallback_code_remap: Vec::new(),
            profile: default_controller_profile(),
            rumble_bridge: false,
            rumble_scale: default_rumble_scale(),
        }
    }
}

fn default_controller_name() -> String {
    "X-Box 360 pad".to_string()
}

fn default_controller_profile() -> String {
    "xinput".to_string()
}

fn default_rumble_scale() -> u32 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopConfig {
    #[serde(default = "default_trigger_threshold")]
    pub trigger_threshold: i32,
    #[serde(default = "default_workspace_count")]
    pub workspace_count: usize,
    #[serde(default)]
    pub buttons: BTreeMap<String, Action>,
    #[serde(default)]
    pub left_stick: StickConfig,
    #[serde(default)]
    pub right_stick: StickConfig,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            trigger_threshold: default_trigger_threshold(),
            workspace_count: default_workspace_count(),
            buttons: BTreeMap::new(),
            left_stick: StickConfig::None,
            right_stick: StickConfig::None,
        }
    }
}

fn default_trigger_threshold() -> i32 {
    64
}

fn default_workspace_count() -> usize {
    5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StickConfig {
    None,
    Mouse {
        #[serde(default = "default_mouse_deadzone")]
        deadzone: f32,
        #[serde(default = "default_mouse_sensitivity")]
        sensitivity: f32,
        #[serde(default = "default_mouse_exponent")]
        exponent: f32,
    },
    Directions {
        #[serde(default = "default_direction_deadzone")]
        deadzone: f32,
        #[serde(default)]
        up: Option<Action>,
        #[serde(default)]
        down: Option<Action>,
        #[serde(default)]
        left: Option<Action>,
        #[serde(default)]
        right: Option<Action>,
    },
}

impl Default for StickConfig {
    fn default() -> Self {
        StickConfig::None
    }
}

fn default_mouse_deadzone() -> f32 {
    0.06
}
fn default_mouse_sensitivity() -> f32 {
    1300.0
}
fn default_mouse_exponent() -> f32 {
    1.5
}
fn default_direction_deadzone() -> f32 {
    0.45
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Key {
        keys: Vec<String>,
        #[serde(default)]
        repeat_ms: Option<u64>,
        /// Fire once on button release instead of on press (never repeats
        /// while held). A chord completing while held cancels the release.
        #[serde(default)]
        on_release: bool,
    },
    MouseButton {
        button: MouseButton,
    },
    Scroll {
        direction: ScrollDirection,
        #[serde(default)]
        repeat_ms: Option<u64>,
    },
    WorkspacePrev,
    WorkspaceNext,
    Keyboard,
    Exec {
        command: Vec<String>,
    },
    None,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ButtonSpec {
    Name(String),
    Code(u16),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChordsConfig {
    #[serde(default)]
    pub toggle_game: Vec<ButtonSpec>,
    /// Chord alternativo do `toggle_game` para controles sem os botões do
    /// chord principal (ex.: Select+R3 num 8BitDo usado solo, que não tem
    /// os botões M do Flydigi). Vazio = desligado.
    #[serde(default)]
    pub toggle_game_alt: Vec<ButtonSpec>,
    #[serde(default)]
    pub exec: std::collections::BTreeMap<String, ExecChord>,
    #[serde(default)]
    pub type_text: std::collections::BTreeMap<String, TypeTextChord>,
    /// Named chords that hold keys down for as long as the buttons are held.
    #[serde(default)]
    pub hold: BTreeMap<String, HoldChord>,
    /// Botões (nomes lógicos, ex.: `["m3", "m4"]`) segurados juntos ao
    /// analógico esquerdo ↑/↓ para ajustar a escala do rumble da ponte em
    /// jogo (0–100% de 20 em 20, com pulso de vibração no novo nível; em 0 o
    /// silêncio é a confirmação). Dois paddles de propósito: acesso só
    /// deliberado, nunca acidental em jogo. Vale em qualquer modo, como o
    /// `toggle_game`; não é gravado no config (volta ao `rumble_scale` no
    /// restart). Lista vazia = desligado.
    #[serde(default)]
    pub rumble_adjust: Vec<ButtonSpec>,
}

/// Holds `keys` (names as in `Action::Key`) while every button is held, such
/// as Right Alt for push-to-talk dictation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HoldChord {
    pub buttons: Vec<ButtonSpec>,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecChord {
    #[serde(default)]
    pub buttons: Vec<ButtonSpec>,
    #[serde(default)]
    pub command: Vec<String>,
}

/// Chord that types a secret (e.g. the Bitwarden master password) into the
/// focused application. The secret itself never lives in the config: exactly
/// one source must be set — `env` (name of an environment variable in the
/// daemon's own process environment) or `secret_service`/`secret_item`
/// (GNOME Keyring / Secret Service item, read via `secret-tool lookup`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeTextChord {
    #[serde(default)]
    pub buttons: Vec<ButtonSpec>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub secret_service: Option<String>,
    #[serde(default)]
    pub secret_item: Option<String>,
}

impl Config {
    pub fn default_json() -> &'static str {
        DEFAULT_CONFIG_JSON
    }

    pub fn from_path(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let config: Config = serde_json::from_str(&text)
            .with_context(|| format!("parsing JSON config {}", path.display()))?;
        Ok(config)
    }

    pub fn from_str(text: &str) -> Result<Self> {
        Ok(serde_json::from_str(text)?)
    }
}

pub fn config_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(dir)
    } else {
        home_dir().join(".config")
    }
}

pub fn state_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(dir)
    } else {
        home_dir().join(".local/state")
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn default_config_path() -> PathBuf {
    config_home().join("rn-pad").join("config.json")
}

pub fn default_osk_config_path() -> PathBuf {
    config_home().join("rn-pad").join("osk").join("shell.qml")
}

pub fn default_osk_state_path() -> PathBuf {
    state_home().join("rn-pad").join("osk-state.json")
}
