mod filter;
mod rumble;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, Device, EventType, InputEvent, KeyCode, RelativeAxisCode};
use rn_pad_core::config::{
    default_config_path, default_osk_config_path, default_osk_state_path, Action, ButtonSpec,
    Config, ScrollDirection, StickConfig,
};
use rn_pad_core::keys::{
    button_spec_code, key_code_from_name, logical_button_code, mouse_button_code, BTN_DPAD_DOWN,
    BTN_DPAD_LEFT, BTN_DPAD_RIGHT, BTN_DPAD_UP, BTN_LT, BTN_RT, STICK_LEFT_DOWN, STICK_LEFT_LEFT,
    STICK_LEFT_RIGHT, STICK_LEFT_UP,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// stderr goes to a plain file, so every line carries its own time.
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!(
            "{} rn-pad: {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            format_args!($($arg)*)
        )
    };
}

/// Buttons that launch a program must be held this long.
const EXEC_BUTTON_HOLD: Duration = Duration::from_millis(400);

const AXIS_X: u16 = 0;
const AXIS_Y: u16 = 1;
const AXIS_Z: u16 = 2;
const AXIS_RX: u16 = 3;
const AXIS_RY: u16 = 4;
const AXIS_RZ: u16 = 5;
const AXIS_GAS: u16 = 9;
const AXIS_BRAKE: u16 = 10;
const AXIS_HAT0X: u16 = 16;
const AXIS_HAT0Y: u16 = 17;
const CHORD_ACTION_GRACE: Duration = Duration::from_millis(80);

#[derive(Parser, Debug)]
#[command(
    name = "rn-pad",
    version,
    about = "RN-pad controller daemon and TV/display helper"
)]
struct Cli {
    /// Path to the JSON config (default: $XDG_CONFIG_HOME/rn-pad/config.json)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the controller daemon (default)
    Run,
    /// Validate config and show detected controller/uinput state
    Check,
    /// Print the built-in example config as JSON
    PrintDefaultConfig,
}

fn main() {
    if let Err(err) = real_main() {
        log!("{err:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let cli = Cli::parse();
    let config_path = cli.config.unwrap_or_else(default_config_path);

    match cli.command.unwrap_or(Command::Run) {
        Command::PrintDefaultConfig => {
            println!("{}", Config::default_json());
            Ok(())
        }
        Command::Check => {
            let config = load_config(&config_path)?;
            check_config(&config, &config_path)
        }
        Command::Run => {
            let config = load_config(&config_path)?;
            run_daemon(config)
        }
    }
}

fn load_config(path: &Path) -> Result<Config> {
    if !path.exists() {
        bail!(
            "config não encontrado em {}. Gere um exemplo com: rn-pad print-default-config > {}",
            path.display(),
            path.display()
        );
    }
    Config::from_path(path)
}

fn check_config(config: &Config, path: &Path) -> Result<()> {
    println!("config: {}", path.display());
    let actions = compile_actions(config)?;
    println!("ações compiladas: {}", actions.input_actions.len());
    let chords = compile_chords(config);
    println!(
        "chord toggle_game: {}",
        chords
            .toggle_game
            .as_ref()
            .map(|c| format!("{c:?}"))
            .unwrap_or_else(|| "desabilitado/inválido".to_string())
    );
    if let Some(codes) = &chords.toggle_game_alt {
        println!("chord toggle_game_alt: {codes:?}");
    }
    for ec in &chords.exec_chords {
        println!(
            "chord exec {}: {:?} -> {}",
            ec.name,
            ec.codes,
            ec.command.join(" ")
        );
    }
    for hc in &chords.hold_chords {
        println!("chord hold {}: {:?} -> {:?}", hc.name, hc.codes, hc.keys);
    }
    for tc in &chords.type_text_chords {
        // Never print the secret: only where it comes from and whether it
        // is currently available.
        let available = tc.source.is_available();
        println!(
            "chord type_text {}: {:?} -> {} ({})",
            tc.name,
            tc.codes,
            tc.source.describe(),
            if available {
                "segredo disponível"
            } else {
                "segredo NÃO disponível"
            }
        );
    }
    println!(
        "passthrough: classes {:?}, chords exec mantidos {:?}",
        config.passthrough.classes, config.passthrough.allow_exec
    );
    for name in &config.passthrough.allow_exec {
        if !chords.exec_chords.iter().any(|ec| &ec.name == name) {
            println!("passthrough: chord exec `{name}` não existe ou está inválido");
        }
    }
    {
        let wanted: Vec<&str> = std::iter::once(config.controller.name_contains.as_str())
            .chain(config.controller.fallback_name_contains.as_deref())
            .collect();
        match find_controller_any(&wanted)? {
            Some((path, dev, is_primary)) => println!(
                "controle: {} ({}){}",
                dev.name().unwrap_or("?"),
                path.display(),
                if is_primary { "" } else { " [fallback]" }
            ),
            None => println!(
                "controle: não encontrado (primario: {}; fallback: {})",
                config.controller.name_contains,
                config.controller.fallback_name_contains.as_deref().unwrap_or("-")
            ),
        }
    }
    if config.controller.rumble_bridge {
        println!(
            "ponte rumble: ligada (perfil {}, escala {}%)",
            config.controller.profile,
            config.controller.rumble_scale.min(100)
        );
    } else {
        println!("ponte rumble: desligada (perfil {})", config.controller.profile);
    }
    if !chords.rumble_adjust_codes.is_empty() {
        println!("chord rumble: segurar os botões de ajuste + analógico esquerdo ↑/↓ (0–100% de 20 em 20)");
    }
    match VirtualOutput::new(&actions.keyboard_keys) {
        Ok(_) => println!("uinput: ok"),
        Err(err) => println!("uinput: erro ({err})"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Config compilation / mode state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum CompiledAction {
    Key {
        keys: Vec<KeyCode>,
        repeat: Option<Duration>,
        on_release: bool,
    },
    MouseButton {
        button: KeyCode,
    },
    Scroll {
        up: bool,
        repeat: Option<Duration>,
    },
    WorkspacePrev,
    WorkspaceNext,
    Keyboard,
    Exec {
        command: Vec<String>,
    },
    None,
}

#[derive(Debug, Clone)]
struct CompiledActions {
    input_actions: HashMap<u16, CompiledAction>,
    keyboard_keys: Vec<KeyCode>,
    right_mouse: Option<RightMouse>,
    left_deadzone: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
struct RightMouse {
    deadzone: f32,
    sensitivity: f32,
    exponent: f32,
}

fn mouse_step(x: f64, y: f64, mouse: RightMouse, dt: f64) -> (f64, f64) {
    let deadzone = (mouse.deadzone as f64).clamp(0.0, 0.95);
    let exponent = (mouse.exponent as f64).max(1.0);
    let sensitivity = (mouse.sensitivity as f64).max(0.0);
    let mut dx = 0.0;
    let mut dy = 0.0;
    if x.abs() > deadzone {
        let sign = x.signum();
        let mag = ((x.abs() - deadzone) / (1.0 - deadzone)).clamp(0.0, 1.0);
        dx = sign * mag.powf(exponent) * sensitivity * dt;
    }
    if y.abs() > deadzone {
        let sign = y.signum();
        let mag = ((y.abs() - deadzone) / (1.0 - deadzone)).clamp(0.0, 1.0);
        dy = sign * mag.powf(exponent) * sensitivity * dt;
    }
    (dx, dy)
}

fn compile_action(action: &Action) -> Result<CompiledAction> {
    Ok(match action {
        Action::Key {
            keys,
            repeat_ms,
            on_release,
        } => {
            let mut codes = Vec::with_capacity(keys.len());
            for name in keys {
                let code = key_code_from_name(name)
                    .ok_or_else(|| anyhow!("tecla desconhecida no config: `{name}`"))?;
                codes.push(code);
            }
            if codes.is_empty() {
                CompiledAction::None
            } else {
                CompiledAction::Key {
                    keys: codes,
                    repeat: repeat_ms.map(Duration::from_millis),
                    on_release: *on_release,
                }
            }
        }
        Action::MouseButton { button } => CompiledAction::MouseButton {
            button: mouse_button_code(*button),
        },
        Action::Scroll {
            direction,
            repeat_ms,
        } => CompiledAction::Scroll {
            up: matches!(direction, ScrollDirection::Up),
            repeat: repeat_ms.map(Duration::from_millis),
        },
        Action::WorkspacePrev => CompiledAction::WorkspacePrev,
        Action::WorkspaceNext => CompiledAction::WorkspaceNext,
        Action::Keyboard => CompiledAction::Keyboard,
        Action::Exec { command } => {
            if command.is_empty() {
                bail!("ação exec sem comando");
            }
            CompiledAction::Exec {
                command: command.clone(),
            }
        }
        Action::None => CompiledAction::None,
    })
}

fn compile_actions(config: &Config) -> Result<CompiledActions> {
    let mut input_actions = HashMap::new();
    let mut keyboard_keys = Vec::new();
    for (name, action) in &config.desktop.buttons {
        let code = logical_button_code(name)
            .ok_or_else(|| anyhow!("botão desconhecido no config: `{name}`"))?;
        let compiled = compile_action(action)?;
        if let CompiledAction::Key { keys, .. } = &compiled {
            for key in keys {
                if !keyboard_keys.contains(key) {
                    keyboard_keys.push(*key);
                }
            }
        }
        input_actions.insert(code, compiled);
    }

    let held_keys = compile_chords(config)
        .hold_chords
        .into_iter()
        .flat_map(|hc| hc.keys);
    for key in typing_keys().into_iter().chain(held_keys) {
        if !keyboard_keys.contains(&key) {
            keyboard_keys.push(key);
        }
    }

    let mut left_deadzone = None;
    if let StickConfig::Directions {
        deadzone,
        up,
        down,
        left,
        right,
    } = &config.desktop.left_stick
    {
        left_deadzone = Some(*deadzone);
        for (code, action) in [
            (STICK_LEFT_UP, up),
            (STICK_LEFT_DOWN, down),
            (STICK_LEFT_LEFT, left),
            (STICK_LEFT_RIGHT, right),
        ] {
            if let Some(action) = action {
                let compiled = compile_action(action)?;
                if let CompiledAction::Key { keys, .. } = &compiled {
                    for key in keys {
                        if !keyboard_keys.contains(key) {
                            keyboard_keys.push(*key);
                        }
                    }
                }
                input_actions.insert(code, compiled);
            }
        }
    }

    let right_mouse = match &config.desktop.right_stick {
        StickConfig::Mouse {
            deadzone,
            sensitivity,
            exponent,
        } => Some(RightMouse {
            deadzone: *deadzone,
            sensitivity: *sensitivity,
            exponent: *exponent,
        }),
        _ => None,
    };

    Ok(CompiledActions {
        input_actions,
        keyboard_keys,
        right_mouse,
        left_deadzone,
    })
}

#[derive(Debug, Clone)]
struct CompiledExecChord {
    name: String,
    codes: Vec<u16>,
    command: Vec<String>,
}

#[derive(Debug, Clone)]
enum SecretSource {
    Env(String),
    SecretTool { service: String, item: String },
}

impl SecretSource {
    /// Short description safe to log (never carries the secret itself).
    fn describe(&self) -> String {
        match self {
            SecretSource::Env(name) => format!("variável de ambiente `{name}`"),
            SecretSource::SecretTool { service, item } => {
                format!("item `{item}` do serviço `{service}` no cofre da sessão")
            }
        }
    }
    fn is_available(&self) -> bool {
        match self {
            SecretSource::Env(name) => std::env::var(name).map(|v| !v.is_empty()).unwrap_or(false),
            SecretSource::SecretTool { service, item } => lookup_secret(service, item).is_some(),
        }
    }
    fn resolve(&self) -> Option<String> {
        match self {
            SecretSource::Env(name) => std::env::var(name).ok().filter(|v| !v.is_empty()),
            SecretSource::SecretTool { service, item } => lookup_secret(service, item),
        }
    }
}

#[derive(Debug, Clone)]
struct CompiledHoldChord {
    name: String,
    codes: Vec<u16>,
    keys: Vec<KeyCode>,
}

#[derive(Debug, Clone)]
struct CompiledTypeTextChord {
    name: String,
    codes: Vec<u16>,
    source: SecretSource,
}

#[derive(Debug, Default)]
struct CompiledChords {
    toggle_game: Option<Vec<u16>>,
    toggle_game_alt: Option<Vec<u16>>,
    exec_chords: Vec<CompiledExecChord>,
    type_text_chords: Vec<CompiledTypeTextChord>,
    hold_chords: Vec<CompiledHoldChord>,
    /// Botões segurados juntos para ajustar o rumble com o analógico
    /// esquerdo ↑/↓ (vazio = desligado).
    rumble_adjust_codes: Vec<u16>,
}

impl CompiledChords {
    /// Env var names holding secrets; scrubbed from every child process.
    fn secret_env_names(&self) -> Vec<String> {
        self.type_text_chords
            .iter()
            .filter_map(|tc| match &tc.source {
                SecretSource::Env(name) => Some(name.clone()),
                SecretSource::SecretTool { .. } => None,
            })
            .collect()
    }
}

/// Reads a secret from the Secret Service (GNOME Keyring) via `secret-tool`.
/// Returns None when the item does not exist, the keyring is locked, or the
/// lookup takes too long (a locked keyring may try to prompt the user).
/// The secret travels over a pipe only; it is never logged.
fn lookup_secret(service: &str, item: &str) -> Option<String> {
    use std::io::Read;
    let mut cmd = ProcessCommand::new("secret-tool");
    cmd.args(["lookup", "service", service, "item", item])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }
    let mut out = Vec::new();
    child.stdout.take()?.read_to_end(&mut out).ok()?;
    let text = String::from_utf8(out).ok()?;
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn compile_chord(specs: &[ButtonSpec], label: &str) -> Option<Vec<u16>> {
    if specs.is_empty() {
        return None;
    }
    let mut codes = Vec::with_capacity(specs.len());
    for spec in specs {
        match button_spec_code(spec) {
            Some(code) => codes.push(code),
            None => {
                log!("chord `{label}` desabilitado: botao nao reconhecido: {spec:?}");
                return None;
            }
        }
    }
    Some(codes)
}

fn compile_chords(config: &Config) -> CompiledChords {
    let mut exec_chords = Vec::new();
    for (name, chord) in &config.chords.exec {
        if chord.command.is_empty() {
            log!("chord exec `{name}` sem comando; ignorado");
            continue;
        }
        if let Some(codes) = compile_chord(&chord.buttons, name) {
            exec_chords.push(CompiledExecChord {
                name: name.clone(),
                codes,
                command: chord.command.clone(),
            });
        }
    }
    let mut type_text_chords = Vec::new();
    for (name, chord) in &config.chords.type_text {
        let source = match (&chord.env, &chord.secret_service, &chord.secret_item) {
            (Some(env), None, None) if !env.trim().is_empty() => {
                Some(SecretSource::Env(env.clone()))
            }
            (None, Some(service), Some(item))
                if !service.trim().is_empty() && !item.trim().is_empty() =>
            {
                Some(SecretSource::SecretTool {
                    service: service.clone(),
                    item: item.clone(),
                })
            }
            _ => {
                log!(
                    "chord type_text `{name}` desabilitado: defina `env` OU `secret_service`+`secret_item`"
                );
                None
            }
        };
        if let (Some(source), Some(codes)) = (source, compile_chord(&chord.buttons, name)) {
            type_text_chords.push(CompiledTypeTextChord {
                name: name.clone(),
                codes,
                source,
            });
        }
    }
    let mut hold_chords = Vec::new();
    for (name, chord) in &config.chords.hold {
        let keys: Option<Vec<KeyCode>> = chord.keys.iter().map(|k| key_code_from_name(k)).collect();
        let Some(keys) = keys.filter(|keys| !keys.is_empty()) else {
            log!("chord hold `{name}` desabilitado: teclas inválidas");
            continue;
        };
        if let Some(codes) = compile_chord(&chord.buttons, name) {
            hold_chords.push(CompiledHoldChord {
                name: name.clone(),
                codes,
                keys,
            });
        }
    }
    let rumble_adjust_codes =
        compile_chord(&config.chords.rumble_adjust, "rumble_adjust").unwrap_or_default();
    CompiledChords {
        toggle_game: compile_chord(&config.chords.toggle_game, "toggle_game"),
        toggle_game_alt: compile_chord(&config.chords.toggle_game_alt, "toggle_game_alt"),
        exec_chords,
        type_text_chords,
        hold_chords,
        rumble_adjust_codes,
    }
}

// ---------------------------------------------------------------------------
// uinput virtual devices
// ---------------------------------------------------------------------------

struct VirtualOutput {
    keyboard: VirtualDevice,
    mouse: VirtualDevice,
}

impl VirtualOutput {
    fn new(keyboard_keys: &[KeyCode]) -> Result<Self> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for key in keyboard_keys {
            keys.insert(*key);
        }
        if keyboard_keys.is_empty() {
            keys.insert(KeyCode::KEY_A);
        }

        let mut mouse_keys = AttributeSet::<KeyCode>::new();
        for button in [
            KeyCode::BTN_LEFT,
            KeyCode::BTN_RIGHT,
            KeyCode::BTN_MIDDLE,
            KeyCode::BTN_SIDE,
            KeyCode::BTN_EXTRA,
        ] {
            mouse_keys.insert(button);
        }

        let mut rel = AttributeSet::<RelativeAxisCode>::new();
        rel.insert(RelativeAxisCode::REL_X);
        rel.insert(RelativeAxisCode::REL_Y);
        rel.insert(RelativeAxisCode::REL_WHEEL);

        let keyboard = VirtualDevice::builder()
            .context("abrindo /dev/uinput para teclado virtual")?
            .name("rn-pad keyboard")
            .with_keys(&keys)
            .context("configurando teclas do teclado virtual")?
            .build()
            .context("criando teclado virtual via uinput")?;

        let mouse = VirtualDevice::builder()
            .context("abrindo /dev/uinput para mouse virtual")?
            .name("rn-pad mouse")
            .with_keys(&mouse_keys)
            .context("configurando botões do mouse virtual")?
            .with_relative_axes(&rel)
            .context("configurando eixos do mouse virtual")?
            .build()
            .context("criando mouse virtual via uinput")?;

        Ok(Self { keyboard, mouse })
    }

    fn key_chord(&mut self, keys: &[KeyCode], pressed: bool) -> Result<()> {
        let events: Vec<InputEvent> = if pressed {
            keys.iter()
                .map(|k| InputEvent::new(EventType::KEY.0, k.code(), 1))
                .collect()
        } else {
            keys.iter()
                .rev()
                .map(|k| InputEvent::new(EventType::KEY.0, k.code(), 0))
                .collect()
        };
        if events.is_empty() {
            return Ok(());
        }
        self.keyboard
            .emit(&events)
            .context("emitindo chord de teclas virtual")
    }

    fn mouse_button(&mut self, button: KeyCode, pressed: bool) -> Result<()> {
        let value = if pressed { 1 } else { 0 };
        self.mouse
            .emit(&[InputEvent::new(EventType::KEY.0, button.code(), value)])
            .context("emitindo botão do mouse virtual")
    }

    fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut events = Vec::new();
        if dx != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_X.0,
                dx,
            ));
        }
        if dy != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_Y.0,
                dy,
            ));
        }
        if events.is_empty() {
            return Ok(());
        }
        self.mouse.emit(&events).context("movendo mouse virtual")
    }

    fn mouse_wheel(&mut self, up: bool) -> Result<()> {
        let value = if up { 1 } else { -1 };
        self.mouse
            .emit(&[InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_WHEEL.0,
                value,
            )])
            .context("emitindo scroll do mouse virtual")
    }
}

// ---------------------------------------------------------------------------
// Controller reader + Hyprland game watcher
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct RawEvent {
    event_type: u16,
    code: u16,
    value: i32,
}

enum Msg {
    Event(RawEvent),
    ControllerConnected(String, String),
    ControllerLost(String),
    /// Class of the focused window (empty when none / unknown).
    Focus(String),
}

fn parse_active_window(line: &str) -> Option<&str> {
    let data = line.strip_prefix("activewindow>>")?;
    Some(data.split_once(',').map_or(data, |(class, _)| class))
}

fn focused_class(scrub_env: &[String]) -> Option<String> {
    let mut cmd = ProcessCommand::new("hyprctl");
    cmd.args(["-j", "activewindow"]);
    for name in scrub_env {
        cmd.env_remove(name);
    }
    let output = cmd.output().ok().filter(|o| o.status.success())?;
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(value.get("class")?.as_str()?.to_string())
}

/// Follows Hyprland's event socket and reports the focused window class.
/// If the socket goes away the class falls back to empty (desktop mapping).
fn focus_thread(tx: Sender<Msg>, scrub_env: Vec<String>) {
    use std::io::{BufRead, BufReader};
    let (Some(runtime), Some(signature)) = (
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"),
    ) else {
        log!("sem sessão Hyprland no ambiente; passthrough por foco desligado");
        return;
    };
    let path = PathBuf::from(runtime)
        .join("hypr")
        .join(signature)
        .join(".socket2.sock");
    loop {
        if let Ok(stream) = std::os::unix::net::UnixStream::connect(&path) {
            // Connected first, queried second: a change in between is queued.
            let class = focused_class(&scrub_env).unwrap_or_default();
            if tx.send(Msg::Focus(class)).is_err() {
                return;
            }
            let mut reader = BufReader::new(stream);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(n) if n > 0 => {}
                    _ => break,
                }
                let text = String::from_utf8_lossy(&line);
                if let Some(class) = parse_active_window(text.trim_end_matches('\n')) {
                    if tx.send(Msg::Focus(class.to_string())).is_err() {
                        return;
                    }
                }
            }
            if tx.send(Msg::Focus(String::new())).is_err() {
                return;
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

/// Who owns the controller: manual game mode, or a focused passthrough app.
#[derive(Debug, Default)]
struct ModeState {
    game_active: bool,
    passthrough: bool,
    /// Manual chord re-enabled the desktop mapping inside a passthrough app;
    /// lasts until the focus leaves it.
    passthrough_override: bool,
}

impl ModeState {
    fn desktop_enabled(&self) -> bool {
        !self.game_active && (!self.passthrough || self.passthrough_override)
    }

    /// Returns true when the focus change altered the passthrough state.
    fn set_passthrough(&mut self, passthrough: bool) -> bool {
        if self.passthrough == passthrough {
            return false;
        }
        self.passthrough = passthrough;
        self.passthrough_override = false;
        true
    }

    fn toggle(&mut self) {
        if !self.passthrough {
            self.game_active = !self.game_active;
        } else if self.desktop_enabled() {
            self.passthrough_override = false;
        } else {
            self.game_active = false;
            self.passthrough_override = true;
        }
    }
}

/// Pendrives/controles expõem várias interfaces evdev com o mesmo nome
/// (ex.: VADER4: gamepad com eixos ABS + mouse/teclado sem ABS). A enumeração
/// do evdev é a ordem crua do readdir, então escolher a primeira pode pegar a
/// interface errada (controle "conectado" mas sem botões). A interface de
/// controle é a que tem eixos absolutos.
fn looks_like_gamepad(dev: &Device) -> bool {
    dev.supported_absolute_axes()
        .map(|axes| axes.iter().next().is_some())
        .unwrap_or(false)
}

/// Remove e devolve a melhor interface cujo nome contém `want`, preferindo a
/// que parece gamepad (eixos ABS) quando há mais de uma com o mesmo nome.
fn take_controller(found: &mut Vec<(PathBuf, Device)>, want: &str) -> Option<(PathBuf, Device)> {
    let mut best: Option<usize> = None;
    for (i, (_, dev)) in found.iter().enumerate() {
        let matched = dev.name().map(|n| n.contains(want)).unwrap_or(false);
        if !matched {
            continue;
        }
        let gamepad = looks_like_gamepad(dev);
        match best {
            None => best = Some(i),
            Some(b) => {
                let best_gamepad = looks_like_gamepad(&found[b].1);
                if gamepad && !best_gamepad {
                    best = Some(i);
                }
            }
        }
    }
    best.map(|i| found.swap_remove(i))
}

fn collect_physical_devices() -> Vec<(PathBuf, Device)> {
    let mut found: Vec<(PathBuf, Device)> = Vec::new();
    for (path, dev) in evdev::enumerate() {
        // Ignora devices virtuais (uinput): o pad virtual da ponte de rumble
        // tem o mesmo nome do físico e a enumeração não é ordenada — pegá-lo
        // como "físico" travaria a reconexão.
        if is_virtual_input(&path) {
            continue;
        }
        found.push((path, dev));
    }
    found
}

fn find_controller(name_contains: &str) -> Result<Option<(PathBuf, Device)>> {
    let mut found = collect_physical_devices();
    Ok(take_controller(&mut found, name_contains))
}

/// Como `find_controller`, mas tenta cada substring em ordem (primário,
/// depois fallback) e devolve se o achado é o primário. A coleta abre os
/// devices uma vez; o primeiro nome que casar vence (dentro do nome, a
/// interface de gamepad vence a de mouse/teclado).
fn find_controller_any(names: &[&str]) -> Result<Option<(PathBuf, Device, bool)>> {
    let mut found = collect_physical_devices();
    for (idx, want) in names.iter().enumerate() {
        if let Some((path, dev)) = take_controller(&mut found, want) {
            return Ok(Some((path, dev, idx == 0)));
        }
    }
    Ok(None)
}

/// `/dev/input/eventN` de um device uinput aponta para
/// `/sys/devices/virtual/input/inputM`; os físicos, para o caminho USB/PCI.
/// HID por Bluetooth (uhid) também mora sob `/virtual/`, mas em
/// `/virtual/misc/uhid/…` — é hardware real, não pode ser filtrado.
fn is_virtual_input(path: &Path) -> bool {
    let Some(node) = path.file_name() else {
        return false;
    };
    let dev_link = Path::new("/sys/class/input").join(node).join("device");
    std::fs::canonicalize(dev_link)
        .map(|p| p.to_string_lossy().contains("/virtual/input/"))
        .unwrap_or(false)
}

fn controller_thread(
    tx: Sender<Msg>,
    name_contains: String,
    fallback_name_contains: Option<String>,
    code_remap: std::collections::HashMap<u16, u16>,
    rumble_bridge: bool,
    rumble_scale: Arc<AtomicU32>,
    rumble_force: rumble::ForcePulse,
) {
    loop {
        let wanted: Vec<&str> = std::iter::once(name_contains.as_str())
            .chain(fallback_name_contains.as_deref())
            .collect();
        match find_controller_any(&wanted) {
            Ok(Some((path, mut dev, is_primary))) => {
                let name = dev.name().unwrap_or("controller").to_string();
                let _ = tx.send(Msg::ControllerConnected(name, path.display().to_string()));
                // Ponte de rumble (só DInput): pad virtual com FF repassando
                // o físico. Exige grab: sem ele os jogos veriam os dois pads.
                // Se qualquer passo falhar, segue sem ponte (comportamento
                // antigo: físico direto, sem vibração).
                let mut bridge: Option<rumble::BridgeHandle> = None;
                if rumble_bridge && is_primary {
                    match rumble::find_if2_hidraw() {
                        Some(if2) => match rumble::start(
                            &dev,
                            &if2,
                            Arc::clone(&rumble_scale),
                            Arc::clone(&rumble_force),
                        ) {
                            Ok(handle) => match dev.grab() {
                                Ok(()) => {
                                    log!(
                                        "ponte rumble ativa (escala {}%): pad virtual com FF -> {}",
                                        rumble_scale.load(Ordering::Relaxed),
                                        if2.display()
                                    );
                                    bridge = Some(handle);
                                }
                                Err(err) => log!(
                                    "ponte rumble: grab do evdev falhou ({err}); seguindo sem ponte"
                                ),
                            },
                            Err(err) => log!(
                                "ponte rumble: pad virtual falhou ({err:#}); seguindo sem ponte"
                            ),
                        },
                        None => log!(
                            "ponte rumble: hidraw IF2 do Flydigi não encontrada; seguindo sem ponte"
                        ),
                    }
                }
                let _ = dev.set_nonblocking(true);
                let mut last_priority_check = Instant::now();
                loop {
                    if !is_primary && last_priority_check.elapsed() >= Duration::from_secs(1) {
                        last_priority_check = Instant::now();
                        if let Ok(Some(_)) = find_controller(&name_contains) {
                            log!("controle primario apareceu; trocando de dispositivo");
                            break;
                        }
                    }
                    match dev.fetch_events() {
                        Ok(events) => {
                            let mut batch: Vec<InputEvent> = Vec::new();
                            for ev in events {
                                let raw = RawEvent {
                                    event_type: ev.event_type().0,
                                    code: if is_primary {
                                        ev.code()
                                    } else {
                                        code_remap.get(&ev.code()).copied().unwrap_or_else(|| ev.code())
                                    },
                                    value: ev.value(),
                                };
                                if tx.send(Msg::Event(raw)).is_err() {
                                    return;
                                }
                                if bridge.is_some() {
                                    let t = ev.event_type().0;
                                    if t == EventType::KEY.0
                                        || t == EventType::ABSOLUTE.0
                                        || t == EventType::RELATIVE.0
                                    {
                                        batch.push(InputEvent::new(t, ev.code(), ev.value()));
                                    }
                                }
                            }
                            if let Some(b) = &bridge {
                                b.forward(batch);
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(err) => {
                            let _ = tx.send(Msg::ControllerLost(err.to_string()));
                            break;
                        }
                    }
                }
                // Soltar o handle fecha o canal: as threads da ponte zeram
                // os motores e encerram; o grab cai com o drop do device.
                drop(bridge.take());
            }
            Ok(None) => {
                thread::sleep(Duration::from_millis(500));
            }
            Err(err) => {
                let _ = tx.send(Msg::ControllerLost(err.to_string()));
                thread::sleep(Duration::from_millis(1000));
            }
        }
        thread::sleep(Duration::from_millis(700));
    }
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

struct ActiveAction {
    action: CompiledAction,
    next_repeat: Option<Instant>,
}

fn char_to_key(ch: char) -> Option<(KeyCode, bool)> {
    let (name, shift) = match ch {
        'a'..='z' => (ch.to_string(), false),
        'A'..='Z' => (ch.to_ascii_lowercase().to_string(), true),
        '0'..='9' => (ch.to_string(), false),
        '!' => ("1".to_string(), true),
        '@' => ("2".to_string(), true),
        '#' => ("3".to_string(), true),
        '$' => ("4".to_string(), true),
        '%' => ("5".to_string(), true),
        '^' => ("6".to_string(), true),
        '&' => ("7".to_string(), true),
        '*' => ("8".to_string(), true),
        '(' => ("9".to_string(), true),
        ')' => ("0".to_string(), true),
        '[' => ("leftbrace".to_string(), false),
        ']' => ("rightbrace".to_string(), false),
        '{' => ("leftbrace".to_string(), true),
        '}' => ("rightbrace".to_string(), true),
        '\\' => ("backslash".to_string(), false),
        '|' => ("backslash".to_string(), true),
        ';' => ("semicolon".to_string(), false),
        ':' => ("semicolon".to_string(), true),
        '\'' => ("apostrophe".to_string(), false),
        '"' => ("apostrophe".to_string(), true),
        ',' => ("comma".to_string(), false),
        '<' => ("comma".to_string(), true),
        '.' => ("dot".to_string(), false),
        '>' => ("dot".to_string(), true),
        '/' => ("slash".to_string(), false),
        '?' => ("slash".to_string(), true),
        '`' => ("grave".to_string(), false),
        '~' => ("grave".to_string(), true),
        '-' => ("minus".to_string(), false),
        '_' => ("minus".to_string(), true),
        '=' => ("equal".to_string(), false),
        '+' => ("equal".to_string(), true),
        ' ' => ("space".to_string(), false),
        _ => return None,
    };
    Some((key_code_from_name(&name)?, shift))
}

/// Every key the on-screen keyboard and `type_text` can press. The virtual
/// keyboard has to declare them up front: the kernel silently drops any other.
/// Taken from `char_to_key`, so a character mapped there is always declared.
fn typing_keys() -> Vec<KeyCode> {
    let mut keys: Vec<KeyCode> = (' '..='~')
        .filter_map(|ch| char_to_key(ch).map(|(key, _)| key))
        .collect();
    keys.extend([
        KeyCode::KEY_ENTER,
        KeyCode::KEY_TAB,
        KeyCode::KEY_BACKSPACE,
        KeyCode::KEY_LEFTSHIFT,
        KeyCode::KEY_LEFT,
        KeyCode::KEY_RIGHT,
        KeyCode::KEY_UP,
        KeyCode::KEY_DOWN,
    ]);
    keys
}

// Steam-inspired layout. Tokens longer than one char are special keys;
// single-char tokens are emitted through char_to_key (with the symbol
// mapping below applied while LB is held / Shift is active).
const OSK_ROWS: &[&[&str]] = &[
    &[
        "`",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        "0",
        "-",
        "=",
        "Backspace",
    ],
    &[
        "Tab", "q", "w", "e", "r", "t", "y", "u", "i", "o", "p", "[", "]", "\\",
    ],
    &[
        "Caps", "a", "s", "d", "f", "g", "h", "j", "k", "l", ";", "'", "Enter",
    ],
    &[
        "Shift", "z", "x", "c", "v", "b", "n", "m", ",", ".", "/", "Shift",
    ],
    &["Space", "Left", "Right", "Up", "Down", "Close"],
];

fn symbol_of(ch: char) -> char {
    match ch {
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        other => other,
    }
}

fn spawn_detached(command: &[String], scrub_env: &[String]) -> Result<()> {
    if command.is_empty() {
        bail!("ação exec sem comando");
    }
    let mut cmd = ProcessCommand::new("setsid");
    cmd.arg("-f")
        .arg(&command[0])
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A secret held in the daemon's environment (type_text `env` source)
    // must never leak into detached children.
    for name in scrub_env {
        cmd.env_remove(name);
    }
    let child = cmd
        .spawn()
        .with_context(|| format!("executando {}", command.join(" ")))?;
    thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}

fn workspace_target(id: i64, delta: i64, slots: i64) -> i64 {
    let slots = slots.max(1);
    // Omarchy gives every monitor a block of 10 global workspace ids
    // (DP-1: 1-10, HDMI-A-1: 11-20, ...).
    let base = ((id - 1).div_euclid(10)) * 10;
    let slot = (id - base).clamp(1, slots);
    let next_slot = ((slot - 1 + delta).rem_euclid(slots)) + 1;
    base + next_slot
}

struct KeyboardState {
    active: bool,
    row: usize,
    col: usize,
    shift: bool,
    trigger_shift: bool,
    trigger_symbols: bool,
    osk_child: Option<Child>,
}

impl Default for KeyboardState {
    fn default() -> Self {
        Self {
            active: false,
            row: 0,
            col: 0,
            shift: false,
            trigger_shift: false,
            trigger_symbols: false,
            osk_child: None,
        }
    }
}

struct Runtime {
    output: VirtualOutput,
    actions: CompiledActions,
    chords: CompiledChords,
    active_inputs: HashSet<u16>,
    active_actions: HashMap<u16, ActiveAction>,
    chord_codes: HashSet<u16>,
    pending_chord_actions: HashMap<u16, Instant>,
    release_pending: HashSet<u16>,
    axes: HashMap<u16, i32>,
    trigger_threshold: i32,
    mode: ModeState,
    toggle_game_was: bool,
    exec_chord_was: Vec<bool>,
    type_text_was: Vec<bool>,
    hold_was: Vec<bool>,
    /// Hold chords whose keys are down right now.
    hold_down: Vec<bool>,
    /// Escala corrente da ponte de rumble (compartilhada com a ponte;
    /// o chord de ajuste a muda em jogo, sem tocar no config).
    rumble_scale: Arc<AtomicU32>,
    rumble_force: rumble::ForcePulse,
    rumble_up_was: bool,
    rumble_down_was: bool,
    secret_env_names: Vec<String>,
    rt_suppress_until: Option<Instant>,
    rt_key_down: bool,
    rt_axis_down: bool,
    mouse_accum: (f64, f64),
    last_tick: Instant,
    dinput: bool,
    workspace_count: usize,
    keyboard: KeyboardState,
    config: Config,
}

impl Runtime {
    fn new(
        config: &Config,
        output: VirtualOutput,
        actions: CompiledActions,
        chords: CompiledChords,
        rumble_scale: Arc<AtomicU32>,
        rumble_force: rumble::ForcePulse,
    ) -> Self {
        let mut chord_codes = HashSet::new();
        if let Some(codes) = &chords.toggle_game {
            chord_codes.extend(codes.iter().copied());
        }
        if let Some(codes) = &chords.toggle_game_alt {
            chord_codes.extend(codes.iter().copied());
        }
        for ec in &chords.exec_chords {
            chord_codes.extend(ec.codes.iter().copied());
        }
        for tc in &chords.type_text_chords {
            chord_codes.extend(tc.codes.iter().copied());
        }
        for hc in &chords.hold_chords {
            chord_codes.extend(hc.codes.iter().copied());
        }
        chord_codes.extend(chords.rumble_adjust_codes.iter().copied());
        let hold_count = chords.hold_chords.len();
        let exec_count = chords.exec_chords.len();
        let type_text_count = chords.type_text_chords.len();
        let secret_env_names = chords.secret_env_names();
        Self {
            output,
            actions,
            chords,
            active_inputs: HashSet::new(),
            active_actions: HashMap::new(),
            chord_codes,
            pending_chord_actions: HashMap::new(),
            release_pending: HashSet::new(),
            axes: HashMap::new(),
            trigger_threshold: config.desktop.trigger_threshold,
            mode: ModeState::default(),
            toggle_game_was: false,
            exec_chord_was: vec![false; exec_count],
            type_text_was: vec![false; type_text_count],
            hold_was: vec![false; hold_count],
            hold_down: vec![false; hold_count],
            rumble_scale,
            rumble_force,
            rumble_up_was: false,
            rumble_down_was: false,
            secret_env_names,
            rt_suppress_until: None,
            rt_key_down: false,
            rt_axis_down: false,
            mouse_accum: (0.0, 0.0),
            last_tick: Instant::now(),
            dinput: config.controller.is_dinput(),
            workspace_count: config.desktop.workspace_count.max(1),
            keyboard: KeyboardState::default(),
            config: config.clone(),
        }
    }

    fn desktop_enabled(&self) -> bool {
        self.mode.desktop_enabled()
    }

    fn rumble_paddle_held(&self) -> bool {
        !self.chords.rumble_adjust_codes.is_empty()
            && self
                .chords
                .rumble_adjust_codes
                .iter()
                .all(|c| self.active_inputs.contains(c))
    }

    /// Sobe/desce um nível da escala do rumble e confirma com um pulso de
    /// vibração na intensidade nova (400 ms, os dois motores).
    fn on_rumble_step(&mut self, up: bool) {
        let current = self.rumble_scale.load(Ordering::Relaxed);
        let next = rumble::step_rumble_scale(current, up);
        self.rumble_scale.store(next, Ordering::Relaxed);
        let byte = (next.min(100) * 255 / 100) as u8;
        if let Ok(mut force) = self.rumble_force.lock() {
            *force = Some((
                byte,
                byte,
                Instant::now() + Duration::from_millis(400),
            ));
        }
        log!("rumble: escala {next}%");
    }

    /// Ajuste em jogo: com o botão de ajuste segurado, empurrar o analógico
    /// esquerdo para cima/baixo muda a escala um nível por empurrão. Roda
    /// em qualquer modo (como o toggle_game); o ↑/↓ não dispara ação de
    /// desktop enquanto o botão estiver segurado.
    fn tick_rumble_adjust(&mut self) {
        if !self.rumble_paddle_held() {
            self.rumble_up_was = false;
            self.rumble_down_was = false;
            return;
        }
        let deadzone = self.actions.left_deadzone.unwrap_or(0.45);
        let y = self.axis_norm(AXIS_Y);
        let up_now = y < -deadzone;
        let down_now = y > deadzone;
        if up_now && !self.rumble_up_was {
            self.on_rumble_step(true);
        }
        if down_now && !self.rumble_down_was {
            self.on_rumble_step(false);
        }
        self.rumble_up_was = up_now;
        self.rumble_down_was = down_now;
        self.set_input_state(STICK_LEFT_UP, false);
        self.set_input_state(STICK_LEFT_DOWN, false);
    }

    fn exec_chord_allowed(&self, name: &str) -> bool {
        self.desktop_enabled()
            || (!self.mode.game_active
                && self
                    .config
                    .passthrough
                    .allow_exec
                    .iter()
                    .any(|allowed| allowed == name))
    }

    fn on_focus(&mut self, class: &str) {
        let passthrough = self.config.passthrough.matches(class);
        if !self.mode.set_passthrough(passthrough) {
            return;
        }
        self.stop_all_actions();
        if passthrough {
            if self.keyboard.active {
                self.exit_keyboard_mode();
            }
            log!("foco em `{class}` — controle entregue ao app");
        } else {
            log!("foco saiu do app — atalhos de desktop de volta");
        }
    }

    fn stop_all_actions(&mut self) {
        self.pending_chord_actions.clear();
        self.release_pending.clear();
        let keys: Vec<u16> = self.active_actions.keys().copied().collect();
        for code in keys {
            if let Some(active) = self.active_actions.remove(&code) {
                self.emit_release(&active.action);
            }
        }
        for i in 0..self.hold_down.len() {
            self.release_hold(i);
        }
        self.mouse_accum = (0.0, 0.0);
    }

    /// Forget everything the pad was doing, sticks included: a stick left
    /// deflected when the link drops would keep scrolling or moving the mouse.
    fn reset_inputs(&mut self) {
        self.stop_all_actions();
        self.active_inputs.clear();
        self.axes.clear();
        self.toggle_game_was = false;
        self.exec_chord_was.fill(false);
        self.type_text_was.fill(false);
        self.hold_was.fill(false);
        self.rumble_up_was = false;
        self.rumble_down_was = false;
        self.rt_key_down = false;
        self.rt_axis_down = false;
        self.clear_rt_suppression();
        if self.keyboard.trigger_shift || self.keyboard.trigger_symbols {
            self.keyboard.trigger_shift = false;
            self.keyboard.trigger_symbols = false;
            self.write_osk_state();
        }
    }

    fn log_recent_buttons(&self, filter: &filter::GhostFilter, now: Instant) {
        // With the on-screen keyboard open the buttons spell what was typed.
        if !self.keyboard.active {
            log!("últimos botões: {}", filter.history(now));
        }
    }

    fn release_hold(&mut self, i: usize) {
        if std::mem::take(&mut self.hold_down[i]) {
            let _ = self
                .output
                .key_chord(&self.chords.hold_chords[i].keys, false);
        }
    }

    fn emit_release(&mut self, action: &CompiledAction) {
        match action {
            CompiledAction::Key { keys, .. } => {
                let _ = self.output.key_chord(keys, false);
            }
            CompiledAction::MouseButton { button } => {
                let _ = self.output.mouse_button(*button, false);
            }
            _ => {}
        }
    }

    fn start_action(&mut self, code: u16, action: CompiledAction) {
        if matches!(action, CompiledAction::None) {
            return;
        }
        let next_repeat = match &action {
            CompiledAction::Key { repeat, .. } | CompiledAction::Scroll { repeat, .. } => {
                repeat.map(|d| Instant::now() + d)
            }
            _ => None,
        };
        match &action {
            CompiledAction::Key { keys, .. } => {
                let _ = self.output.key_chord(keys, true);
            }
            CompiledAction::MouseButton { button } => {
                let _ = self.output.mouse_button(*button, true);
            }
            CompiledAction::Scroll { up, .. } => {
                let _ = self.output.mouse_wheel(*up);
            }
            CompiledAction::Exec { command } => {
                log!("botão exec -> {}", command.join(" "));
                if let Err(err) = self.spawn_detached_scrubbed(command) {
                    log!("falha ao executar `{}`: {err:#}", command.join(" "));
                }
            }
            _ => {}
        }
        if matches!(action, CompiledAction::Exec { .. }) {
            return;
        }
        self.active_actions.insert(
            code,
            ActiveAction {
                action,
                next_repeat,
            },
        );
    }

    fn execute_input_action(&mut self, code: u16, action: CompiledAction) {
        if matches!(action, CompiledAction::None) {
            return;
        }
        // Diagnóstico de repetição: com RN_PAD_DEBUG_KEYS=1, conta cada
        // execução de ação (flush do grace, tap no release ou press direto).
        if std::env::var_os("RN_PAD_DEBUG_KEYS").is_some() {
            log!("debug keys: execute code={code} action={action:?}");
        }
        match action {
            CompiledAction::Keyboard => self.enter_keyboard_mode(),
            CompiledAction::WorkspacePrev => self.cycle_workspace(-1),
            CompiledAction::WorkspaceNext => self.cycle_workspace(1),
            other => self.start_action(code, other),
        }
    }

    fn set_input_state(&mut self, code: u16, pressed: bool) {
        let changed = if pressed {
            self.active_inputs.insert(code)
        } else {
            self.active_inputs.remove(&code)
        };
        if !changed {
            return;
        }
        if pressed {
            // Chords take precedence over standalone actions, including when
            // the chord uses a button that is also a normal action (R3).
            let chord_fired = self.check_chords();
            if chord_fired {
                self.pending_chord_actions.remove(&code);
                // A fired chord consumes its members: drop their held
                // on-release actions too (e.g. RB held, then A completes
                // RB+A — the Enter fires, no Ctrl+Tab on RB release).
                self.release_pending
                    .retain(|c| !self.chord_codes.contains(c));
                return;
            }
            // On-release keys wait for key-up and never enter the grace
            // flush or the repeat loop: press records, release taps once.
            if self.desktop_enabled() {
                if let Some(CompiledAction::Key {
                    on_release: true, ..
                }) = self.actions.input_actions.get(&code)
                {
                    self.release_pending.insert(code);
                    return;
                }
            }
            if self.chord_codes.contains(&code) {
                if self.desktop_enabled() && self.actions.input_actions.contains_key(&code) {
                    self.pending_chord_actions
                        .insert(code, Instant::now() + CHORD_ACTION_GRACE);
                }
                return;
            }
            if self.desktop_enabled() {
                if let Some(action) = self.actions.input_actions.get(&code).cloned() {
                    self.execute_input_action(code, action);
                }
            }
            return;
        }
        if self.release_pending.remove(&code) {
            // Tap: emit the key chord down and straight back up so a held
            // button can never auto-repeat it.
            if self.desktop_enabled() {
                if let Some(action) = self.actions.input_actions.get(&code).cloned() {
                    self.execute_input_action(code, action);
                    if let Some(active) = self.active_actions.remove(&code) {
                        self.emit_release(&active.action);
                    }
                }
            }
            self.check_chords();
            return;
        }
        let had_pending = self.pending_chord_actions.remove(&code).is_some();
        if had_pending {
            // A quick tap on a chord key (R3) still runs its normal action.
            if self.desktop_enabled() {
                if let Some(action) = self.actions.input_actions.get(&code).cloned() {
                    self.execute_input_action(code, action);
                    // Tap = down and up immediately. Without the release the
                    // key stays held and the OS auto-repeats it forever (X
                    // closing every tab, D-pad rewind running to the start).
                    if let Some(active) = self.active_actions.remove(&code) {
                        self.emit_release(&active.action);
                    }
                }
            }
        } else if let Some(active) = self.active_actions.remove(&code) {
            self.emit_release(&active.action);
        }
        self.check_chords();
    }

    fn check_chords(&mut self) -> bool {
        let mut fired = false;
        // Precedência por especificidade: junta os chords que completaram
        // neste tick; um chord estritamente contido em outro completo é
        // suprimido (ex.: LB+RB+R3 do Bitwarden vence o RB+R3 do game
        // mode alternativo). Os flags `was` são atualizados mesmo nos
        // suprimidos, então o subconjunto não dispara atrasado quando o
        // botão extra é solto.
        let main_all = self
            .chords
            .toggle_game
            .as_ref()
            .map(|chord| !chord.is_empty() && chord.iter().all(|c| self.active_inputs.contains(c)))
            .unwrap_or(false);
        let alt_all = self
            .chords
            .toggle_game_alt
            .as_ref()
            .map(|chord| !chord.is_empty() && chord.iter().all(|c| self.active_inputs.contains(c)))
            .unwrap_or(false);
        let mut complete_sets: Vec<Vec<u16>> = Vec::new();
        if main_all && !self.toggle_game_was {
            if let Some(c) = &self.chords.toggle_game {
                complete_sets.push(c.clone());
            }
        }
        if alt_all && !self.toggle_game_was {
            if let Some(c) = &self.chords.toggle_game_alt {
                complete_sets.push(c.clone());
            }
        }
        for (i, ec) in self.chords.exec_chords.iter().enumerate() {
            let all =
                !ec.codes.is_empty() && ec.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.exec_chord_was[i] {
                complete_sets.push(ec.codes.clone());
            }
        }
        for (i, hc) in self.chords.hold_chords.iter().enumerate() {
            let all = hc.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.hold_was[i] {
                complete_sets.push(hc.codes.clone());
            }
        }
        for (i, tc) in self.chords.type_text_chords.iter().enumerate() {
            let all =
                !tc.codes.is_empty() && tc.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.type_text_was[i] {
                complete_sets.push(tc.codes.clone());
            }
        }
        let suppressed = |set: &[u16]| {
            complete_sets
                .iter()
                .any(|other| other.len() > set.len() && set.iter().all(|c| other.contains(c)))
        };
        {
            let fire_main = main_all
                && !self.toggle_game_was
                && self
                    .chords
                    .toggle_game
                    .as_ref()
                    .map(|c| !suppressed(c))
                    .unwrap_or(false);
            let fire_alt = alt_all
                && !self.toggle_game_was
                && self
                    .chords
                    .toggle_game_alt
                    .as_ref()
                    .map(|c| !suppressed(c))
                    .unwrap_or(false);
            if fire_main || fire_alt {
                self.on_toggle_game_chord();
                fired = true;
            }
            self.toggle_game_was = main_all || alt_all;
        }
        let mut to_fire: Vec<(String, Vec<String>)> = Vec::new();
        for (i, ec) in self.chords.exec_chords.iter().enumerate() {
            let all =
                !ec.codes.is_empty() && ec.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.exec_chord_was[i] && !suppressed(&ec.codes) {
                fired = true;
                to_fire.push((ec.name.clone(), ec.command.clone()));
            }
            self.exec_chord_was[i] = all;
        }
        for (name, command) in to_fire {
            if self.exec_chord_allowed(&name) {
                self.on_exec_chord(&name, &command);
            } else {
                log!("chord exec `{name}` ignorado no modo jogo");
            }
        }
        for i in 0..self.chords.hold_chords.len() {
            let hc = &self.chords.hold_chords[i];
            let all = hc.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.hold_was[i] && !suppressed(&hc.codes) {
                fired = true;
                if self.desktop_enabled() {
                    log!("chord hold `{}`", hc.name);
                    let _ = self.output.key_chord(&hc.keys, true);
                    self.hold_down[i] = true;
                }
            } else if !all {
                self.release_hold(i);
            }
            self.hold_was[i] = all;
        }
        let mut to_type: Vec<(String, SecretSource)> = Vec::new();
        for (i, tc) in self.chords.type_text_chords.iter().enumerate() {
            let all =
                !tc.codes.is_empty() && tc.codes.iter().all(|c| self.active_inputs.contains(c));
            if all && !self.type_text_was[i] && !suppressed(&tc.codes) {
                fired = true;
                to_type.push((tc.name.clone(), tc.source.clone()));
            }
            self.type_text_was[i] = all;
        }
        for (name, source) in to_type {
            if self.desktop_enabled() {
                self.on_type_text_chord(&name, &source);
            } else {
                log!("chord type_text `{name}` ignorado no modo jogo");
            }
        }
        fired
    }

    fn on_type_text_chord(&mut self, name: &str, source: &SecretSource) {
        let Some(secret) = source.resolve() else {
            log!(
                "chord type_text `{name}`: segredo indisponível ({})",
                source.describe()
            );
            return;
        };
        log!("chord type_text `{name}`: digitando segredo");
        self.type_secret(&secret);
    }

    /// Types a secret char by char through the virtual keyboard (US layout,
    /// same mapping as the on-screen keyboard). Unmappable characters are
    /// skipped and only counted — the secret itself is never logged.
    fn type_secret(&mut self, secret: &str) {
        let mut skipped = 0usize;
        for ch in secret.chars() {
            match char_to_key(ch) {
                Some((key, shift)) => {
                    let _ = self.emit_key(key, shift);
                    thread::sleep(Duration::from_millis(2));
                }
                None => skipped += 1,
            }
        }
        if skipped > 0 {
            log!("type_text: {skipped} caractere(s) sem mapeamento ignorado(s)");
        }
    }

    fn on_toggle_game_chord(&mut self) {
        self.mode.toggle();
        self.stop_all_actions();
        if !self.desktop_enabled() {
            log!("modo jogo ATIVADO — atalhos de desktop desligados");
        } else {
            log!("modo jogo DESATIVADO — atalhos de desktop religados");
        }
    }

    fn on_exec_chord(&mut self, name: &str, command: &[String]) {
        log!("chord exec `{name}` -> {}", command.join(" "));
        if let Err(err) = self.spawn_detached_scrubbed(command) {
            log!("falha no chord exec `{name}`: {err:#}");
        }
    }

    fn spawn_detached_scrubbed(&self, command: &[String]) -> Result<()> {
        spawn_detached(command, &self.secret_env_names)
    }

    fn write_osk_state(&self) {
        let path = default_osk_state_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = serde_json::json!({
            "visible": self.keyboard.active,
            "row": self.keyboard.row,
            "col": self.keyboard.col,
            "shift": self.keyboard.trigger_shift,
            "caps": self.keyboard.shift,
            "symbols": self.keyboard.trigger_symbols,
        });
        let _ = std::fs::write(path, payload.to_string());
    }

    fn spawn_osk(&mut self) {
        if self.keyboard.osk_child.is_some() {
            return;
        }
        let path = default_osk_config_path();
        if !path.exists() {
            log!(
                "config do teclado virtual não encontrada em {}",
                path.display()
            );
            return;
        }
        let mut osk_cmd = ProcessCommand::new("qs");
        osk_cmd
            .args(["-p", &path.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for name in &self.secret_env_names {
            osk_cmd.env_remove(name);
        }
        match osk_cmd.spawn() {
            Ok(child) => self.keyboard.osk_child = Some(child),
            Err(err) => log!("falha ao abrir teclado virtual (qs): {err}"),
        }
    }

    fn enter_keyboard_mode(&mut self) {
        if self.keyboard.active {
            return;
        }
        self.stop_all_actions();
        self.active_inputs.clear();
        self.keyboard.active = true;
        // Start near the middle (home row, 'g') instead of the top-left.
        self.keyboard.row = 2;
        self.keyboard.col = 5;
        self.keyboard.shift = false;
        self.keyboard.trigger_shift = false;
        self.keyboard.trigger_symbols = false;
        self.write_osk_state();
        self.spawn_osk();
        log!("teclado virtual ABERTO (A seleciona, Y espaço, X backspace, RT enter, LB símbolos, RB caps, LT shift, L3 ou B fecha, d-pad navega)");
    }

    fn exit_keyboard_mode(&mut self) {
        if !self.keyboard.active {
            return;
        }
        self.keyboard.active = false;
        self.write_osk_state();
        if let Some(mut child) = self.keyboard.osk_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        log!("teclado virtual fechado");
    }

    fn move_osk(&mut self, dx: i32, dy: i32) {
        let row_count = OSK_ROWS.len() as i32;
        if dx != 0 {
            let len = OSK_ROWS[self.keyboard.row].len() as i32;
            self.keyboard.col = ((self.keyboard.col as i32 + dx).rem_euclid(len)) as usize;
        }
        if dy != 0 {
            let next_row = (self.keyboard.row as i32 + dy).clamp(0, row_count - 1);
            self.keyboard.row = next_row as usize;
            let len = OSK_ROWS[self.keyboard.row].len();
            if self.keyboard.col >= len {
                self.keyboard.col = len - 1;
            }
        }
        self.write_osk_state();
    }

    fn emit_key(&mut self, key: KeyCode, shift: bool) -> Result<()> {
        if shift {
            self.output.key_chord(&[KeyCode::KEY_LEFTSHIFT], true)?;
        }
        self.output.key_chord(&[key], true)?;
        self.output.key_chord(&[key], false)?;
        if shift {
            self.output.key_chord(&[KeyCode::KEY_LEFTSHIFT], false)?;
        }
        Ok(())
    }

    fn select_osk_key(&mut self) {
        let token = OSK_ROWS[self.keyboard.row][self.keyboard.col];
        match token {
            "Shift" => {
                self.keyboard.trigger_shift = !self.keyboard.trigger_shift;
                self.write_osk_state();
            }
            "Caps" => {
                self.keyboard.shift = !self.keyboard.shift;
                self.write_osk_state();
            }
            "Tab" => {
                let _ = self.emit_key(KeyCode::KEY_TAB, false);
            }
            "Space" => {
                let _ = self.emit_key(KeyCode::KEY_SPACE, false);
            }
            "Backspace" => {
                let _ = self.emit_key(KeyCode::KEY_BACKSPACE, false);
            }
            "Enter" => {
                let _ = self.emit_key(KeyCode::KEY_ENTER, false);
                self.exit_keyboard_mode();
            }
            "Left" => {
                let _ = self.emit_key(KeyCode::KEY_LEFT, false);
            }
            "Right" => {
                let _ = self.emit_key(KeyCode::KEY_RIGHT, false);
            }
            "Up" => {
                let _ = self.emit_key(KeyCode::KEY_UP, false);
            }
            "Down" => {
                let _ = self.emit_key(KeyCode::KEY_DOWN, false);
            }
            "Close" => self.exit_keyboard_mode(),
            _ => {
                let Some(ch) = token.chars().next() else {
                    return;
                };
                let emit_ch = if self.keyboard.trigger_symbols || self.keyboard.trigger_shift {
                    let mapped = symbol_of(ch);
                    if self.keyboard.trigger_shift && mapped.is_ascii_lowercase() {
                        mapped.to_ascii_uppercase()
                    } else {
                        mapped
                    }
                } else if self.keyboard.shift && ch.is_ascii_lowercase() {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                };
                if let Some((key, needs_shift)) = char_to_key(emit_ch) {
                    let _ = self.emit_key(key, needs_shift);
                }
            }
        }
    }

    fn arm_rt_suppression(&mut self) {
        // After an OSK/picker confirm via the analog trigger, the digital
        // BTN_TR2 event can arrive late and would otherwise act as a fresh
        // RT press in desktop mode (stray click). Ignore RT until released.
        self.rt_suppress_until = Some(Instant::now() + Duration::from_millis(1500));
        self.rt_axis_down = true;
        self.rt_key_down = false;
    }

    fn rt_suppressed(&mut self) -> bool {
        match self.rt_suppress_until {
            Some(until) if Instant::now() < until => true,
            Some(_) => {
                self.rt_suppress_until = None;
                self.rt_key_down = false;
                self.rt_axis_down = false;
                false
            }
            None => false,
        }
    }

    fn clear_rt_suppression(&mut self) {
        self.rt_suppress_until = None;
        self.rt_key_down = false;
        self.rt_axis_down = false;
    }

    fn cycle_workspace(&mut self, delta: i64) {
        let mut hyprctl = ProcessCommand::new("hyprctl");
        hyprctl.args(["-j", "activeworkspace"]);
        for name in &self.secret_env_names {
            hyprctl.env_remove(name);
        }
        let output = match hyprctl.output() {
            Ok(output) if output.status.success() => output,
            _ => return,
        };
        let value: serde_json::Value = match serde_json::from_slice(&output.stdout) {
            Ok(value) => value,
            Err(_) => return,
        };
        let Some(id) = value.get("id").and_then(|v| v.as_i64()) else {
            return;
        };
        let target = workspace_target(id, delta, self.workspace_count.max(1) as i64);
        log!("workspace {id} -> {target}");
        let mut dispatch = ProcessCommand::new("hyprctl");
        dispatch.args([
            "dispatch",
            &format!("hl.dsp.focus({{ workspace = \"{target}\" }})"),
        ]);
        for name in &self.secret_env_names {
            dispatch.env_remove(name);
        }
        let _ = dispatch.output();
    }

    fn handle_raw(&mut self, raw: RawEvent) {
        match raw.event_type {
            t if t == EventType::KEY.0 => {
                let pressed = raw.value != 0;
                if self.keyboard.active {
                    // Steam-style shortcuts while the OSK is open.
                    match raw.code {
                        304 => {
                            if pressed {
                                self.select_osk_key()
                            }
                        } // A: select
                        305 => {
                            if pressed {
                                self.exit_keyboard_mode()
                            }
                        } // B: close
                        307 => {
                            if pressed {
                                let _ = self.emit_key(KeyCode::KEY_BACKSPACE, false);
                            }
                        } // X: backspace
                        308 => {
                            if pressed {
                                let _ = self.emit_key(KeyCode::KEY_SPACE, false);
                            }
                        } // Y: space
                        310 => {
                            // LB held: symbol layer (replaces the old RT hold).
                            if self.keyboard.trigger_symbols != pressed {
                                self.keyboard.trigger_symbols = pressed;
                                self.write_osk_state();
                            }
                        }
                        311 => {
                            if pressed {
                                // RB: caps lock toggle.
                                self.keyboard.shift = !self.keyboard.shift;
                                self.write_osk_state();
                            }
                        }
                        317 => {
                            if pressed {
                                self.exit_keyboard_mode()
                            }
                        } // L3 toggles the keyboard off
                        318 => {
                            // R3: middle mouse button, also while the OSK is open.
                            let _ = self.output.mouse_button(KeyCode::BTN_MIDDLE, pressed);
                        }
                        315 => {
                            if pressed {
                                // Start: Enter / confirm and close.
                                let _ = self.emit_key(KeyCode::KEY_ENTER, false);
                                self.exit_keyboard_mode();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if raw.code == 313 && self.rt_suppressed() {
                    self.rt_key_down = pressed;
                    if !pressed && !self.rt_axis_down {
                        self.clear_rt_suppression();
                    }
                    return;
                }
                if self.dinput {
                    // DInput also exposes the triggers as BTN_TL2/BTN_TR2.
                    match raw.code {
                        312 => {
                            self.set_input_state(BTN_LT, pressed);
                            return;
                        }
                        313 => {
                            self.set_input_state(BTN_RT, pressed);
                            return;
                        }
                        _ => {}
                    }
                }
                self.set_input_state(raw.code, pressed);
            }
            t if t == EventType::ABSOLUTE.0 => {
                let previous = self.axes.insert(raw.code, raw.value);
                if self.keyboard.active {
                    match raw.code {
                        AXIS_HAT0X => {
                            if previous != Some(raw.value) {
                                if raw.value < 0 {
                                    self.move_osk(-1, 0);
                                } else if raw.value > 0 {
                                    self.move_osk(1, 0);
                                }
                            }
                        }
                        AXIS_HAT0Y => {
                            if previous != Some(raw.value) {
                                if raw.value < 0 {
                                    self.move_osk(0, -1);
                                } else if raw.value > 0 {
                                    self.move_osk(0, 1);
                                }
                            }
                        }
                        AXIS_BRAKE => {
                            let held = raw.value >= self.trigger_threshold;
                            if self.keyboard.trigger_shift != held {
                                self.keyboard.trigger_shift = held;
                                self.write_osk_state();
                            }
                        }
                        AXIS_GAS => {
                            // RT: Enter / confirm and close (edge-triggered;
                            // the symbol layer moved to LB hold).
                            let held = raw.value >= self.trigger_threshold;
                            let was_held = previous
                                .map(|p| p >= self.trigger_threshold)
                                .unwrap_or(false);
                            if held && !was_held {
                                let _ = self.emit_key(KeyCode::KEY_ENTER, false);
                                self.exit_keyboard_mode();
                                self.arm_rt_suppression();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                match raw.code {
                    AXIS_HAT0X => {
                        self.set_input_state(BTN_DPAD_LEFT, raw.value < 0);
                        self.set_input_state(BTN_DPAD_RIGHT, raw.value > 0);
                    }
                    AXIS_HAT0Y => {
                        self.set_input_state(BTN_DPAD_UP, raw.value < 0);
                        self.set_input_state(BTN_DPAD_DOWN, raw.value > 0);
                    }
                    AXIS_Z if !self.dinput => {
                        self.set_input_state(BTN_LT, raw.value >= self.trigger_threshold)
                    }
                    AXIS_RZ if !self.dinput => {
                        self.set_input_state(BTN_RT, raw.value >= self.trigger_threshold)
                    }
                    AXIS_BRAKE if self.dinput => {
                        self.set_input_state(BTN_LT, raw.value >= self.trigger_threshold)
                    }
                    AXIS_GAS if self.dinput => {
                        let held = raw.value >= self.trigger_threshold;
                        let was_held = previous
                            .map(|p| p >= self.trigger_threshold)
                            .unwrap_or(false);
                        if self.rt_suppressed() {
                            self.rt_axis_down = held;
                            if !held {
                                self.set_input_state(BTN_RT, false);
                                if !self.rt_key_down {
                                    self.clear_rt_suppression();
                                }
                            }
                        } else {
                            self.set_input_state(BTN_RT, held);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f64().min(0.05);
        self.last_tick = now;

        let due_actions: Vec<u16> = self
            .pending_chord_actions
            .iter()
            .filter_map(|(code, deadline)| (now >= *deadline).then_some(*code))
            .collect();
        for code in due_actions {
            self.pending_chord_actions.remove(&code);
            if self.active_inputs.contains(&code) && self.desktop_enabled() {
                if let Some(action) = self.actions.input_actions.get(&code).cloned() {
                    self.execute_input_action(code, action);
                }
            }
        }

        if self.keyboard.active {
            return;
        }

        // Repeat active key/scroll actions.
        let repeating: Vec<u16> = self
            .active_actions
            .iter()
            .filter_map(|(code, active)| {
                active
                    .next_repeat
                    .filter(|next| now >= *next)
                    .map(|_| *code)
            })
            .collect();
        for code in repeating {
            let Some(active) = self.active_actions.get_mut(&code) else {
                continue;
            };
            let interval = match &active.action {
                CompiledAction::Key { repeat, .. } | CompiledAction::Scroll { repeat, .. } => {
                    *repeat
                }
                _ => None,
            };
            if let Some(interval) = interval {
                active.next_repeat = Some(now + interval);
                match &active.action {
                    CompiledAction::Key { keys, .. } => {
                        let _ = self.output.key_chord(keys, false);
                        let _ = self.output.key_chord(keys, true);
                    }
                    CompiledAction::Scroll { up, .. } => {
                        let _ = self.output.mouse_wheel(*up);
                    }
                    _ => {}
                }
            }
        }

        // Ajuste de rumble em jogo: antes do gate de desktop, para valer no
        // modo jogo e no passthrough também.
        self.tick_rumble_adjust();

        if !self.desktop_enabled() {
            return;
        }

        // Left stick as directions (scroll / arrows / custom actions).
        if let Some(deadzone) = self.actions.left_deadzone {
            let x = self.axis_norm(AXIS_X);
            let y = self.axis_norm(AXIS_Y);
            let adjusting = self.rumble_paddle_held();
            self.set_input_state(STICK_LEFT_UP, !adjusting && y < -deadzone);
            self.set_input_state(STICK_LEFT_DOWN, !adjusting && y > deadzone);
            self.set_input_state(STICK_LEFT_LEFT, x < -deadzone);
            self.set_input_state(STICK_LEFT_RIGHT, x > deadzone);
        }

        // Right stick as relative mouse.
        if let Some(mouse) = self.actions.right_mouse {
            let (axis_x, axis_y) = if self.dinput {
                (AXIS_Z, AXIS_RZ)
            } else {
                (AXIS_RX, AXIS_RY)
            };
            let x = self.axis_norm(axis_x) as f64;
            let y = self.axis_norm(axis_y) as f64;
            let (dx, dy) = mouse_step(x, y, mouse, dt);
            self.mouse_accum.0 += dx;
            self.mouse_accum.1 += dy;
            let ix = self.mouse_accum.0.trunc() as i32;
            let iy = self.mouse_accum.1.trunc() as i32;
            if ix != 0 || iy != 0 {
                self.mouse_accum.0 -= ix as f64;
                self.mouse_accum.1 -= iy as f64;
                let _ = self.output.mouse_move(ix, iy);
            }
        }
    }

    fn axis_norm(&self, axis: u16) -> f32 {
        if self.dinput {
            // DInput HID reports axes in 0..255 centered at 127.
            let value = self.axes.get(&axis).copied().unwrap_or(127) as f32;
            ((value - 127.5) / 127.5).clamp(-1.0, 1.0)
        } else {
            let value = self.axes.get(&axis).copied().unwrap_or(0) as f32;
            (value / 32767.0).clamp(-1.0, 1.0)
        }
    }
}

fn hidraw_keepalive_thread() {
    use std::io::Read;
    let mut known: HashSet<PathBuf> = HashSet::new();
    loop {
        if let Ok(entries) = std::fs::read_dir("/dev/input/by-id") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.contains("Flydigi") && name.contains("hidraw") {
                    let path = entry.path();
                    let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if known.insert(key) {
                        let path = path.clone();
                        thread::spawn(move || {
                            let mut buf = [0u8; 64];
                            loop {
                                if let Ok(mut file) = std::fs::File::open(&path) {
                                    loop {
                                        match file.read(&mut buf) {
                                            Ok(0) => break,
                                            Ok(_) => {}
                                            Err(_) => break,
                                        }
                                    }
                                }
                                thread::sleep(Duration::from_millis(500));
                            }
                        });
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(1000));
    }
}

fn run_daemon(config: Config) -> Result<()> {
    let actions = compile_actions(&config)?;
    let chords = compile_chords(&config);
    let output = VirtualOutput::new(&actions.keyboard_keys)?;
    let mut shortcuts: Vec<HashSet<u16>> = chords
        .toggle_game
        .iter()
        .chain(chords.exec_chords.iter().map(|c| &c.codes))
        .chain(chords.type_text_chords.iter().map(|c| &c.codes))
        .chain(chords.hold_chords.iter().map(|c| &c.codes))
        .map(|codes| codes.iter().copied().collect())
        .collect();
    if !chords.rumble_adjust_codes.is_empty() {
        shortcuts.push(chords.rumble_adjust_codes.iter().copied().collect());
    }
    let exec_buttons: HashSet<u16> = actions
        .input_actions
        .iter()
        .filter(|(_, action)| matches!(action, CompiledAction::Exec { .. }))
        .map(|(code, _)| *code)
        .collect();
    let mut filter =
        filter::GhostFilter::new(Instant::now(), exec_buttons, EXEC_BUTTON_HOLD, shortcuts);
    let rumble_scale = Arc::new(AtomicU32::new(config.controller.rumble_scale.min(100)));
    let rumble_force: rumble::ForcePulse = Arc::new(Mutex::new(None));
    let mut runtime = Runtime::new(
        &config,
        output,
        actions,
        chords,
        Arc::clone(&rumble_scale),
        Arc::clone(&rumble_force),
    );

    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = mpsc::channel();
    thread::spawn(hidraw_keepalive_thread);
    {
        let tx = tx.clone();
        let name_contains = config.controller.name_contains.clone();
        let fallback_name_contains = config.controller.fallback_name_contains.clone();
        let code_remap: std::collections::HashMap<u16, u16> = config
            .controller
            .fallback_code_remap
            .iter()
            .map(|pair| (pair[0], pair[1]))
            .collect();
        let rumble_bridge = config.controller.rumble_bridge && config.controller.is_dinput();
        if config.controller.rumble_bridge && !config.controller.is_dinput() {
            log!("ponte rumble ignorada: só vale para o perfil dinput");
        }
        let thread_rumble_scale = Arc::clone(&rumble_scale);
        let thread_rumble_force = Arc::clone(&rumble_force);
        thread::spawn(move || {
            controller_thread(
                tx,
                name_contains,
                fallback_name_contains,
                code_remap,
                rumble_bridge,
                thread_rumble_scale,
                thread_rumble_force,
            )
        });
    }

    if !config.passthrough.classes.is_empty() {
        let tx = tx.clone();
        let scrub_env = runtime.secret_env_names.clone();
        thread::spawn(move || focus_thread(tx, scrub_env));
    }

    log!(
        "daemon iniciado; procurando controle contendo `{}`",
        config.controller.name_contains,
    );
    if let Some(fallback) = &config.controller.fallback_name_contains {
        log!("controle fallback (sozinho vira principal): `{fallback}`");
    }

    const TICK_INTERVAL: Duration = Duration::from_millis(4);
    let mut next_tick = Instant::now() + TICK_INTERVAL;
    loop {
        let now = Instant::now();
        let timeout = next_tick.saturating_duration_since(now);
        match rx.recv_timeout(timeout) {
            Ok(Msg::Event(raw)) => {
                let now = Instant::now();
                match filter.push(now, raw) {
                    filter::Verdict::Now => runtime.handle_raw(raw),
                    filter::Verdict::Wait => {}
                    filter::Verdict::Ghost => {
                        runtime.reset_inputs();
                        log!("rajada fantasma descartada; atalhos bloqueados até o controle ficar parado");
                        runtime.log_recent_buttons(&filter, now);
                    }
                }
            }
            Ok(Msg::Focus(class)) => runtime.on_focus(&class),
            Ok(Msg::ControllerConnected(name, path)) => {
                // O perfil de eixos segue o dispositivo amarrado: o primário
                // usa o perfil do config (Flydigi dinput: stick direito nos
                // eixos 2/5, gatilhos em 9/10 + digitais); o fallback fala
                // XInput (8BitDo: gatilhos analógicos nos eixos 2/5, sticks
                // em 0/1 e 3/4) — com dinput ele leria os gatilhos como o
                // stick do mouse e os sticks reais não fariam nada.
                let is_primary = name.contains(&runtime.config.controller.name_contains);
                runtime.dinput = runtime.config.controller.is_dinput() && is_primary;
                filter.restart(Instant::now());
                log!(
                    "controle conectado: {name} [{path}] (perfil {})",
                    if runtime.dinput { "dinput" } else { "xinput" }
                );
            }
            Ok(Msg::ControllerLost(reason)) => {
                let now = Instant::now();
                runtime.log_recent_buttons(&filter, now);
                runtime.reset_inputs();
                filter.restart(now);
                log!("controle desconectado/erro: {reason}");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!("threads do daemon terminaram inesperadamente");
            }
        }
        let now = Instant::now();
        for raw in filter.due(now) {
            runtime.handle_raw(raw);
        }
        if now >= next_tick {
            runtime.tick();
            next_tick = now + TICK_INTERVAL;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osk_rows_match_steam_layout_shape() {
        assert_eq!(OSK_ROWS.len(), 5);
        let lens: Vec<usize> = OSK_ROWS.iter().map(|r| r.len()).collect();
        assert_eq!(lens, vec![14, 14, 13, 12, 6]);
        assert_eq!(OSK_ROWS[0][13], "Backspace");
        assert_eq!(OSK_ROWS[1][0], "Tab");
        assert_eq!(OSK_ROWS[2][0], "Caps");
        assert_eq!(OSK_ROWS[2][12], "Enter");
        assert_eq!(OSK_ROWS[3][0], "Shift");
        assert_eq!(OSK_ROWS[4][0], "Space");
    }

    #[test]
    fn osk_chars_map_to_keys() {
        for row in OSK_ROWS {
            for token in *row {
                if token.chars().count() == 1 {
                    let ch = token.chars().next().unwrap();
                    assert!(char_to_key(ch).is_some(), "missing mapping for {ch:?}");
                    assert!(
                        char_to_key(symbol_of(ch)).is_some(),
                        "missing symbol mapping for {ch:?}"
                    );
                }
            }
        }
        assert_eq!(char_to_key('!'), Some((KeyCode::KEY_1, true)));
        assert_eq!(char_to_key('['), Some((KeyCode::KEY_LEFTBRACE, false)));
        assert_eq!(char_to_key('?'), Some((KeyCode::KEY_SLASH, true)));
        assert_eq!(char_to_key('A'), Some((KeyCode::KEY_A, true)));
        assert_eq!(symbol_of('1'), '!');
        assert_eq!(symbol_of('['), '{');
        assert_eq!(symbol_of('/'), '?');
        assert_eq!(symbol_of('q'), 'q');
    }

    #[test]
    fn virtual_keyboard_declares_every_typed_key() {
        let config: Config = serde_json::from_str("{}").unwrap();
        let declared = compile_actions(&config).unwrap().keyboard_keys;
        for ch in ' '..='~' {
            let (key, _) = char_to_key(ch).unwrap_or_else(|| panic!("no key for {ch:?}"));
            assert!(declared.contains(&key), "{ch:?} is not declared");
        }
    }

    #[test]
    fn hold_chord_compiles_and_declares_its_keys() {
        let config: Config = serde_json::from_str(
            r#"{"chords":{"hold":{
                "dictation":{"buttons":["lb","a"],"keys":["rightalt"]},
                "bad":{"buttons":["lb","b"],"keys":["nope"]}}}}"#,
        )
        .unwrap();
        let chords = compile_chords(&config);
        assert_eq!(chords.hold_chords.len(), 1);
        assert_eq!(chords.hold_chords[0].codes, vec![310, 304]);
        assert_eq!(chords.hold_chords[0].keys, vec![KeyCode::KEY_RIGHTALT]);
        let declared = compile_actions(&config).unwrap().keyboard_keys;
        assert!(declared.contains(&KeyCode::KEY_RIGHTALT));
    }

    /// Presses a real (harmless) key through uinput: cargo test -- --ignored
    #[test]
    #[ignore]
    fn quick_tap_on_chord_member_releases_the_key() {
        let config: Config = serde_json::from_str(
            r#"{"desktop":{"buttons":{"dpad_left":{"type":"key","keys":["left"]}}},
                "chords":{"exec":{"theme":{"buttons":["m1","dpad_left"],"command":["true"]}}}}"#,
        )
        .unwrap();
        let actions = compile_actions(&config).unwrap();
        let output = VirtualOutput::new(&actions.keyboard_keys).unwrap();
        let mut rt = Runtime::new(
            &config,
            output,
            actions,
            compile_chords(&config),
            Arc::new(AtomicU32::new(100)),
            Arc::new(Mutex::new(None)),
        );
        let code = BTN_DPAD_LEFT;
        rt.set_input_state(code, true);
        assert!(rt.pending_chord_actions.contains_key(&code), "held in grace");
        rt.set_input_state(code, false);
        assert!(rt.pending_chord_actions.is_empty());
        assert!(
            !rt.active_actions.contains_key(&code),
            "a quick tap must press and release, not leave the key held"
        );
    }

    /// Presses a real (harmless) key through uinput: cargo test -- --ignored
    #[test]
    #[ignore]
    fn hold_chord_follows_buttons_and_game_mode() {
        let config: Config = serde_json::from_str(
            r#"{"chords":{"toggle_game":[319,318],"hold":{
                "x":{"buttons":["lb","a"],"keys":["leftshift"]}}}}"#,
        )
        .unwrap();
        let actions = compile_actions(&config).unwrap();
        let output = VirtualOutput::new(&actions.keyboard_keys).unwrap();
        let mut rt = Runtime::new(
            &config,
            output,
            actions,
            compile_chords(&config),
            Arc::new(AtomicU32::new(100)),
            Arc::new(Mutex::new(None)),
        );
        let mut press = |rt: &mut Runtime, codes: &[u16], down: bool| {
            for code in codes {
                rt.set_input_state(*code, down);
            }
            rt.hold_down[0]
        };
        assert!(press(&mut rt, &[310, 304], true));
        assert!(!press(&mut rt, &[304], false), "releasing A lets go");
        assert!(press(&mut rt, &[304], true));
        // Game mode turned on mid-hold lets go, and keeps the chord off.
        assert!(!press(&mut rt, &[319, 318], true));
        press(&mut rt, &[319, 318, 310, 304], false);
        assert!(!press(&mut rt, &[310, 304], true));
        press(&mut rt, &[310, 304], false);
        press(&mut rt, &[319, 318], true);
        press(&mut rt, &[319, 318], false);
        assert!(press(&mut rt, &[310, 304], true), "back on the desktop");
        press(&mut rt, &[310, 304], false);
    }

    #[test]
    fn mouse_responds_just_above_deadzone() {
        let mouse = RightMouse {
            deadzone: 0.06,
            sensitivity: 1300.0,
            exponent: 1.5,
        };
        let (dx, _) = mouse_step(0.10, 0.0, mouse, 1.0 / 250.0);
        assert!(dx > 0.0, "0.10 deflection should move, got {dx}");
        let (dx_mid, _) = mouse_step(0.50, 0.0, mouse, 1.0 / 250.0);
        assert!(dx_mid > dx, "half deflection should be faster");
        let (dx_center, _) = mouse_step(0.03, 0.0, mouse, 1.0 / 250.0);
        assert_eq!(dx_center, 0.0, "inside deadzone should not move");
        let (dx_max, _) = mouse_step(1.0, 0.0, mouse, 1.0 / 250.0);
        assert!((dx_max - 1300.0 / 250.0).abs() < 1e-6);
    }

    #[test]
    fn workspace_cycles_first_five_slots_and_wraps() {
        assert_eq!(workspace_target(1, 1, 5), 2);
        assert_eq!(workspace_target(5, 1, 5), 1);
        assert_eq!(workspace_target(1, -1, 5), 5);
        assert_eq!(workspace_target(11, -1, 5), 15);
        assert_eq!(workspace_target(15, 1, 5), 11);
        // Omarchy monitor blocks stay 10 workspaces wide; 6..10 are outside
        // the first-five cycle, so next wraps back into slot 1.
        assert_eq!(workspace_target(6, 1, 5), 1);
    }

    #[test]
    fn active_window_event_yields_class() {
        assert_eq!(parse_active_window("activewindow>>kodi,Kodi"), Some("kodi"));
        assert_eq!(
            parse_active_window("activewindow>>mpv,a, b, c"),
            Some("mpv")
        );
        assert_eq!(parse_active_window("activewindow>>,"), Some(""));
        assert_eq!(parse_active_window("activewindowv2>>55d0"), None);
        assert_eq!(parse_active_window("workspace>>2"), None);
    }

    #[test]
    fn passthrough_follows_focus_and_defaults_to_off() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(!config.passthrough.matches("kodi"));
        assert!(!config.passthrough.matches(""));
        let config: Config =
            serde_json::from_str(r#"{"passthrough":{"classes":["kodi"]}}"#).unwrap();
        assert!(config.passthrough.matches("Kodi"));
        assert!(!config.passthrough.matches("mpv"));

        let mut mode = ModeState::default();
        assert!(mode.desktop_enabled());
        assert!(mode.set_passthrough(true));
        assert!(!mode.desktop_enabled());
        assert!(!mode.set_passthrough(true));
        assert!(mode.set_passthrough(false));
        assert!(mode.desktop_enabled());
    }

    #[test]
    fn manual_toggle_overrides_passthrough_until_focus_leaves() {
        let mut mode = ModeState::default();
        mode.set_passthrough(true);
        mode.toggle();
        assert!(mode.desktop_enabled());
        mode.toggle();
        assert!(!mode.desktop_enabled());
        mode.toggle();
        mode.set_passthrough(false);
        mode.set_passthrough(true);
        assert!(!mode.desktop_enabled(), "override não sobrevive ao foco");
    }

    #[test]
    fn manual_game_mode_survives_focus_changes() {
        let mut mode = ModeState::default();
        mode.toggle();
        mode.set_passthrough(true);
        mode.set_passthrough(false);
        assert!(!mode.desktop_enabled());
        mode.toggle();
        assert!(mode.desktop_enabled());
    }

    #[test]
    fn type_text_chord_compiles_names_and_secret_source() {
        let config: Config = serde_json::from_str(
            r#"{"chords":{"type_text":{"bitwarden":{
                "buttons":["lb","rb","r3"],
                "secret_service":"rn-pad","secret_item":"bitwarden"}}}}"#,
        )
        .unwrap();
        let chords = compile_chords(&config);
        assert_eq!(chords.type_text_chords.len(), 1);
        let tc = &chords.type_text_chords[0];
        assert_eq!(tc.name, "bitwarden");
        // LB=310 (BTN_TL), RB=311 (BTN_TR), R3=318 (BTN_THUMBR).
        assert_eq!(tc.codes, vec![310, 311, 318]);
        assert!(matches!(
            &tc.source,
            SecretSource::SecretTool { service, item }
                if service == "rn-pad" && item == "bitwarden"
        ));
        assert!(chords.secret_env_names().is_empty());
    }

    #[test]
    fn type_text_chord_requires_exactly_one_source() {
        for json in [
            // nenhum fonte
            r#"{"chords":{"type_text":{"x":{"buttons":[304]}}}}"#,
            // env + secret ao mesmo tempo
            r#"{"chords":{"type_text":{"x":{"buttons":[304],"env":"FOO","secret_service":"s","secret_item":"i"}}}}"#,
            // secret_service sem item
            r#"{"chords":{"type_text":{"x":{"buttons":[304],"secret_service":"s"}}}}"#,
        ] {
            let config: Config = serde_json::from_str(json).unwrap();
            assert!(
                compile_chords(&config).type_text_chords.is_empty(),
                "deveria desabilitar: {json}"
            );
        }
        // env sozinho compila e entra na lista de scrub.
        let config: Config = serde_json::from_str(
            r#"{"chords":{"type_text":{"x":{"buttons":[304],"env":"RN_PAD_TEST_SECRET"}}}}"#,
        )
        .unwrap();
        let chords = compile_chords(&config);
        assert_eq!(chords.type_text_chords.len(), 1);
        assert_eq!(chords.secret_env_names(), vec!["RN_PAD_TEST_SECRET"]);
    }

    #[test]
    fn env_secret_source_resolves_without_leaking_names() {
        let source = SecretSource::Env("RN_PAD_TEST_SECRET_RESOLVE".to_string());
        std::env::remove_var("RN_PAD_TEST_SECRET_RESOLVE");
        assert_eq!(source.resolve(), None);
        assert!(!source.is_available());
        std::env::set_var("RN_PAD_TEST_SECRET_RESOLVE", "dummy-value");
        assert_eq!(source.resolve().as_deref(), Some("dummy-value"));
        assert!(source.is_available());
        std::env::remove_var("RN_PAD_TEST_SECRET_RESOLVE");
        // A descrição menciona a variável, nunca o valor.
        assert!(source.describe().contains("RN_PAD_TEST_SECRET_RESOLVE"));
    }
}
