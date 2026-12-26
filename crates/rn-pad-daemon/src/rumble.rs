//! Ponte de rumble para o Flydigi em modo DInput.
//!
//! Em DInput o kernel expõe o pad sem force feedback (`capabilities/ff`
//! vazio): o driver genérico não conhece o protocolo de vibração da
//! Flydigi. Esta ponte cria um gamepad virtual via uinput idêntico ao físico
//! (mesmo nome/VID:PID/botões/eixos) com FF_RUMBLE, repassa os eventos do
//! evdev físico (que o daemon captura com grab) e traduz upload/play/stop de
//! efeitos para o comando de vibração `0x0F` da interface HID vendor (IF2),
//! no formato `[5, 0x0F, motor_forte, motor_fraco, 0…]` (32 bytes), com
//! refresh de 15 ms enquanto houver efeito tocando — o mesmo protocolo que
//! SDL/HIDAPI e o Space Station usam.

use anyhow::{Context, Result};
use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, Device, EventSummary, EventType, FFEffectCode,
    FFEffectKind, InputEvent, UInputCode, UinputAbsSetup,
};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Pulso forçado de confirmação (motores + até quando vale), compartilhado
/// entre o Runtime (chord de ajuste) e a thread de FF da ponte: enquanto
/// ativo, ele substitui os efeitos na saída dos motores.
pub type ForcePulse = Arc<Mutex<Option<(u8, u8, Instant)>>>;

/// Níveis do ajuste em jogo pelo chord (0–100% de 20 em 20; em 0 a ponte
/// não vibra — o silêncio confirma o nível).
pub const RUMBLE_LEVELS: [u32; 6] = [0, 20, 40, 60, 80, 100];

/// Próximo nível ao subir/descer a partir de `current` (fora da grade, sobe
/// para o primeiro nível acima; satura nas pontas).
pub fn step_rumble_scale(current: u32, up: bool) -> u32 {
    if up {
        RUMBLE_LEVELS
            .iter()
            .copied()
            .find(|l| *l > current)
            .unwrap_or(100)
    } else {
        RUMBLE_LEVELS
            .iter()
            .rev()
            .copied()
            .find(|l| *l < current)
            .unwrap_or(0)
    }
}

fn log_rumble(msg: String) {
    eprintln!(
        "{} rn-pad rumble: {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        msg
    );
}

/// Localiza a hidraw da interface 2 (vendor `0xFFA0`) do Flydigi conectado.
pub fn find_if2_hidraw() -> Option<PathBuf> {
    let entries = std::fs::read_dir("/dev/input/by-id").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("Flydigi") && name.contains("if02-hidraw") {
            let path = entry.path();
            return Some(std::fs::canonicalize(&path).unwrap_or(path));
        }
    }
    None
}

/// Escala um valor de efeito FF (0..=65535) para um byte de motor (0..=255).
fn scale(value: u16) -> u8 {
    ((value as u32 * 255 + 32767) / 65535) as u8
}

/// Combina os efeitos ativos: cada motor fica com o maior valor entre eles,
/// reduzido pela escala global (`scale_percent`, 0–100).
fn combine<'a>(effects: impl Iterator<Item = (u16, u16, bool)>, scale_percent: u32) -> (u8, u8) {
    let percent = scale_percent.min(100) as u32;
    let apply = |value: u16| (scale(value) as u32 * percent / 100) as u8;
    let (mut left, mut right) = (0u16, 0u16);
    for (strong, weak, active) in effects {
        if active {
            left = left.max(strong);
            right = right.max(weak);
        }
    }
    (apply(left), apply(right))
}

/// Report de saída da IF2: report 5, comando 0x0F (haptic), motores, resto 0.
fn rumble_report(left: u8, right: u8) -> [u8; 32] {
    let mut report = [0u8; 32];
    report[0] = 5;
    report[1] = 0x0F;
    report[2] = left;
    report[3] = right;
    report
}

#[derive(Clone, Copy)]
struct StoredEffect {
    strong: u16,
    weak: u16,
    length_ms: u32,
    delay_ms: u32,
    active_from: Option<Instant>,
    active_until: Option<Instant>,
}

impl StoredEffect {
    fn play(&mut self, plays: i32) {
        if plays <= 0 {
            self.active_from = None;
            self.active_until = None;
            return;
        }
        let now = Instant::now();
        let from = now + Duration::from_millis(self.delay_ms as u64);
        let until = if self.length_ms == 0 {
            // Sem duração no replay: toca até receber stop (limite prático).
            now + Duration::from_secs(86_400)
        } else {
            from + Duration::from_millis(self.length_ms as u64) * plays as u32
        };
        self.active_from = Some(from);
        self.active_until = Some(until);
    }

    fn is_active(&self, now: Instant) -> bool {
        matches!(self.active_from, Some(from) if from <= now)
            && matches!(self.active_until, Some(until) if until > now)
    }
}

pub struct BridgeHandle {
    tx: Sender<Vec<InputEvent>>,
}

impl BridgeHandle {
    /// Repassa um lote de eventos do controle físico para o pad virtual.
    pub fn forward(&self, batch: Vec<InputEvent>) {
        if !batch.is_empty() {
            let _ = self.tx.send(batch);
        }
    }
}

/// Cria o pad virtual com FF e sobe as threads da ponte. O chamador deve dar
/// grab no evdev físico logo depois; ao soltar o handle, o canal fecha, as
/// threads encerram, os motores são zerados e o device virtual some.
pub fn start(
    physical: &Device,
    hidraw_if2: &Path,
    scale: Arc<AtomicU32>,
    force: ForcePulse,
) -> Result<BridgeHandle> {
    let name = physical
        .name()
        .unwrap_or("Flydigi Flydigi VADER4")
        .to_string();

    let mut ff = AttributeSet::<FFEffectCode>::new();
    ff.insert(FFEffectCode::FF_RUMBLE);

    // AbsInfo de todos os eixos de uma vez (configuração + valor atual).
    let absinfos: Vec<(AbsoluteAxisCode, AbsInfo)> = physical
        .get_absinfo()
        .map(|it| it.collect())
        .unwrap_or_default();
    let absinfo_of = |axis: AbsoluteAxisCode| -> Option<AbsInfo> {
        absinfos.iter().find(|(c, _)| *c == axis).map(|(_, i)| *i)
    };

    let mut builder = VirtualDevice::builder()
        .context("abrindo /dev/uinput para o pad virtual de rumble")?
        .name(&name)
        .input_id(physical.input_id())
        .with_ff(&ff)
        .context("configurando FF do pad virtual")?
        .with_ff_effects_max(16);
    if let Some(keys) = physical.supported_keys() {
        builder = builder
            .with_keys(keys)
            .context("configurando botões do pad virtual")?;
    }
    if let Some(axes) = physical.supported_absolute_axes() {
        for axis in axes.iter() {
            if let Some(info) = absinfo_of(axis) {
                builder = builder
                    .with_absolute_axis(&UinputAbsSetup::new(axis, info))
                    .context("configurando eixo do pad virtual")?;
            }
        }
    }
    if let Some(rel) = physical.supported_relative_axes() {
        builder = builder
            .with_relative_axes(rel)
            .context("configurando eixos relativos do pad virtual")?;
    }
    let mut vdev = builder
        .build()
        .context("criando pad virtual de rumble via uinput")?;

    // Estado inicial: eixos e teclas já pressionadas/evdev no momento da
    // conexão, para o virtual não nascer com analógico fora do centro.
    let mut initial: Vec<InputEvent> = Vec::new();
    if let Some(axes) = physical.supported_absolute_axes() {
        for axis in axes.iter() {
            if let Some(info) = absinfo_of(axis) {
                initial.push(InputEvent::new(
                    EventType::ABSOLUTE.0,
                    axis.0,
                    info.value(),
                ));
            }
        }
    }
    if let Ok(keys) = physical.get_key_state() {
        for key in keys.iter() {
            initial.push(InputEvent::new(EventType::KEY.0, key.code(), 1));
        }
    }
    if !initial.is_empty() {
        vdev.emit(&initial)
            .context("emitindo estado inicial no pad virtual")?;
    }

    // A thread de FF lê o fd sem bloquear (upload/play chegam por ele).
    unsafe {
        let fd = vdev.as_raw_fd();
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }

    let hidraw = OpenOptions::new()
        .read(true)
        .write(true)
        .open(hidraw_if2)
        .with_context(|| format!("abrindo {} para escrita", hidraw_if2.display()))?;

    let motors: Arc<Mutex<(u8, u8)>> = Arc::new(Mutex::new((0, 0)));
    let done = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel::<Vec<InputEvent>>();

    {
        let motors = Arc::clone(&motors);
        let done = Arc::clone(&done);
        thread::spawn(move || ff_loop(vdev, rx, motors, done, scale, force));
    }
    {
        let motors = Arc::clone(&motors);
        thread::spawn(move || writer_loop(hidraw, motors, done));
    }

    Ok(BridgeHandle { tx })
}

fn ff_loop(
    mut vdev: VirtualDevice,
    rx: Receiver<Vec<InputEvent>>,
    motors: Arc<Mutex<(u8, u8)>>,
    done: Arc<AtomicBool>,
    scale: Arc<AtomicU32>,
    force: ForcePulse,
) {
    let mut effects: HashMap<i16, StoredEffect> = HashMap::new();
    loop {
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(batch) => {
                    let _ = vdev.emit(&batch);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        let fetched: std::io::Result<Vec<InputEvent>> =
            vdev.fetch_events().map(|it| it.collect());
        match fetched {
            Ok(events) => {
                for ev in events {
                    match ev.destructure() {
                        EventSummary::UInput(uiev, UInputCode::UI_FF_UPLOAD, _) => {
                            match vdev.process_ff_upload(uiev) {
                                Ok(mut upload) => {
                                    let requested = upload.effect_id();
                                    let id = if requested < 0 {
                                        (0..i16::MAX)
                                            .find(|c| !effects.contains_key(c))
                                            .unwrap_or(0)
                                    } else {
                                        requested
                                    };
                                    upload.set_effect_id(id);
                                    let data = upload.effect();
                                    let (strong, weak) = match data.kind {
                                        FFEffectKind::Rumble {
                                            strong_magnitude,
                                            weak_magnitude,
                                        } => (strong_magnitude, weak_magnitude),
                                        _ => (0, 0),
                                    };
                                    effects.insert(
                                        id,
                                        StoredEffect {
                                            strong,
                                            weak,
                                            length_ms: data.replay.length as u32,
                                            delay_ms: data.replay.delay as u32,
                                            active_from: None,
                                            active_until: None,
                                        },
                                    );
                                    drop(upload);
                                }
                                Err(err) => {
                                    log_rumble(format!("upload de efeito FF falhou: {err}"))
                                }
                            }
                        }
                        EventSummary::UInput(uiev, UInputCode::UI_FF_ERASE, _) => {
                            match vdev.process_ff_erase(uiev) {
                                Ok(erase) => {
                                    effects.remove(&(erase.effect_id() as i16));
                                    drop(erase);
                                }
                                Err(err) => {
                                    log_rumble(format!("erase de efeito FF falhou: {err}"))
                                }
                            }
                        }
                        EventSummary::UInput(_, _, _) => {}
                        _ if ev.event_type().0 == EventType::FORCEFEEDBACK.0 => {
                            // EV_FF: code = id do efeito, value = nº de plays
                            // (0 = parar).
                            if let Some(effect) = effects.get_mut(&(ev.code() as i16)) {
                                effect.play(ev.value());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => {}
        }

        let now = Instant::now();
        let forced = force
            .lock()
            .ok()
            .and_then(|g| *g)
            .filter(|(_, _, until)| *until > now)
            .map(|(left, right, _)| (left, right));
        let current = forced.unwrap_or_else(|| {
            combine(
                effects
                    .values()
                    .map(|e| (e.strong, e.weak, e.is_active(now))),
                scale.load(Ordering::Relaxed),
            )
        });
        if let Ok(mut guard) = motors.lock() {
            *guard = current;
        }

        if disconnected {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }

    if let Ok(mut guard) = motors.lock() {
        *guard = (0, 0);
    }
    done.store(true, Ordering::SeqCst);
    log_rumble("ponte encerrada (controle desconectado)".to_string());
}

fn writer_loop(mut hidraw: std::fs::File, motors: Arc<Mutex<(u8, u8)>>, done: Arc<AtomicBool>) {
    let mut sent_nonzero = false;
    loop {
        let (left, right) = motors.lock().map(|g| *g).unwrap_or((0, 0));
        if (left, right) != (0, 0) {
            let _ = hidraw.write_all(&rumble_report(left, right));
            let _ = hidraw.flush();
            sent_nonzero = true;
        } else if sent_nonzero {
            let _ = hidraw.write_all(&rumble_report(0, 0));
            let _ = hidraw.flush();
            sent_nonzero = false;
        }
        if done.load(Ordering::SeqCst) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_extremes() {
        assert_eq!(scale(0), 0);
        assert_eq!(scale(65535), 255);
        assert_eq!(scale(32768), 128);
    }

    #[test]
    fn report_layout() {
        let report = rumble_report(10, 20);
        assert_eq!(report.len(), 32);
        assert_eq!(&report[..4], &[5, 0x0F, 10, 20]);
        assert!(report[4..].iter().all(|b| *b == 0));
    }

    #[test]
    fn combine_takes_max_of_active_only() {
        let effects = [
            (1000u16, 2000u16, true),
            (60000u16, 0u16, false),
            (0u16, 40000u16, true),
        ];
        assert_eq!(
            combine(effects.into_iter(), 100),
            (scale(1000), scale(40000))
        );
        assert_eq!(combine(std::iter::empty(), 100), (0, 0));
    }

    #[test]
    fn step_rumble_scale_walks_the_grid() {
        assert_eq!(step_rumble_scale(100, true), 100);
        assert_eq!(step_rumble_scale(100, false), 80);
        assert_eq!(step_rumble_scale(60, false), 40);
        assert_eq!(step_rumble_scale(20, false), 0);
        assert_eq!(step_rumble_scale(0, false), 0);
        assert_eq!(step_rumble_scale(20, true), 40);
        assert_eq!(step_rumble_scale(70, true), 80);
        assert_eq!(step_rumble_scale(70, false), 60);
        assert_eq!(step_rumble_scale(0, true), 20);
    }

    #[test]
    fn combine_applies_global_scale() {
        let effects = [(65535u16, 32768u16, true)];
        assert_eq!(combine(effects.into_iter(), 50), (127, 64));
        assert_eq!(combine(effects.into_iter(), 0), (0, 0));
        assert_eq!(combine(effects.into_iter(), 250), (255, 128));
    }
}
