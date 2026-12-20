use crate::config::{default_tv_client_key_path, Config};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::net::{TcpStream, ToSocketAddrs};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

fn hyprctl(args: &[&str]) -> Result<String> {
    let out = Command::new("hyprctl")
        .args(args)
        .output()
        .with_context(|| format!("executando hyprctl {}", args.join(" ")))?;
    if !out.status.success() {
        bail!(
            "hyprctl {} falhou: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn monitors(all: bool) -> Result<Vec<Value>> {
    let args: &[&str] = if all {
        &["monitors", "all", "-j"]
    } else {
        &["monitors", "-j"]
    };
    let text = hyprctl(args)?;
    let value: Value = serde_json::from_str(&text).context("parseando hyprctl monitors -j")?;
    Ok(value.as_array().cloned().unwrap_or_default())
}

fn monitor_field<'a>(monitor: &'a Value, field: &str) -> Option<&'a str> {
    monitor.get(field).and_then(Value::as_str)
}

fn monitor_disabled(monitor: &Value) -> bool {
    monitor
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn validate_output_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        bail!("nome de saída inválido: {name:?}");
    }
    Ok(())
}

pub fn resolve_outputs(config: &Config) -> Result<(String, String)> {
    let all = monitors(true)?;
    let tv_output = config
        .display
        .tv_output
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            all.iter()
                .find(|m| {
                    monitor_field(m, "description")
                        .map(|d| d.to_ascii_lowercase().contains("lg tv"))
                        .unwrap_or(false)
                })
                .and_then(|m| monitor_field(m, "name"))
                .map(str::to_string)
        })
        .context("não encontrei a saída da TV no Hyprland; defina display.tv_output no config")?;
    let monitor_output = config
        .display
        .monitor_output
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            all.iter()
                .find(|m| {
                    let name = monitor_field(m, "name").unwrap_or("");
                    let desc = monitor_field(m, "description").unwrap_or("");
                    !name.is_empty()
                        && name != "FALLBACK"
                        && name != tv_output
                        && !desc.to_ascii_lowercase().contains("lg tv")
                })
                .and_then(|m| monitor_field(m, "name"))
                .map(str::to_string)
        })
        .context(
            "não encontrei a saída do monitor no Hyprland; defina display.monitor_output no config",
        )?;
    validate_output_name(&tv_output)?;
    validate_output_name(&monitor_output)?;
    Ok((monitor_output, tv_output))
}

fn output_state(output: &str) -> Result<(bool, bool)> {
    let all = monitors(true)?;
    let monitor = all
        .iter()
        .find(|m| monitor_field(m, "name") == Some(output));
    let present = monitor.is_some();
    let active = monitor.map(|m| !monitor_disabled(m)).unwrap_or(false);
    Ok((present, active))
}

pub fn tv_network_reachable(ip: &str, port: u16) -> bool {
    // mDNS resolution of a powered-off TV can block for several seconds;
    // cap the whole probe so chords/WOL stay responsive.
    let (tx, rx) = std::sync::mpsc::channel();
    let host = ip.to_string();
    std::thread::spawn(move || {
        let ok = (host.as_str(), port)
            .to_socket_addrs()
            .map(|iter| {
                let mut addrs: Vec<_> = iter.collect();
                addrs.sort_by_key(|addr| !addr.is_ipv4());
                addrs.into_iter().any(|addr| {
                    TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
                })
            })
            .unwrap_or(false);
        let _ = tx.send(ok);
    });
    rx.recv_timeout(Duration::from_millis(1100))
        .unwrap_or(false)
}

pub fn toggle_tv_power(config: &Config) -> Result<String> {
    let tv = config
        .tv
        .as_ref()
        .context("config sem seção `tv`; configure ip/mac")?;
    if tv_network_reachable(&tv.ip, tv.port) {
        let key_path = default_tv_client_key_path();
        if crate::tv::load_key(&key_path).is_none() {
            bail!(
                "TV ({}) está ligada, mas falta client-key em {}; rode `rn-pad tv pair`",
                tv.ip,
                key_path.display()
            );
        }
        crate::tv::turn_off(&tv.ip, tv.port, &key_path)?;
        Ok(format!("TV ({}) desligada via SSAP", tv.ip))
    } else {
        crate::wol::wake_on_lan(&tv.mac, &tv.broadcast)?;
        Ok(format!(
            "Wake-on-LAN enviado para TV {} ({})",
            tv.ip, tv.mac
        ))
    }
}

pub fn turn_off_tv(config: &Config) -> Result<String> {
    let tv = config
        .tv
        .as_ref()
        .context("config sem seção `tv`; configure ip/mac")?;
    if !tv_network_reachable(&tv.ip, tv.port) {
        return Ok(format!("TV ({}) já está desligada", tv.ip));
    }
    let key_path = default_tv_client_key_path();
    if crate::tv::load_key(&key_path).is_none() {
        bail!(
            "TV ({}) está ligada, mas falta client-key em {}; rode `rn-pad tv pair`",
            tv.ip,
            key_path.display()
        );
    }
    crate::tv::turn_off(&tv.ip, tv.port, &key_path)?;
    Ok(format!("TV ({}) desligada via SSAP", tv.ip))
}

fn focus_monitor(output: &str) -> Result<()> {
    validate_output_name(output)?;
    let expr = format!("hl.dsp.focus({{ monitor = \"{output}\" }})");
    hyprctl(&["dispatch", &expr]).map(|_| ())
}

fn focus_workspace(id: i64) -> Result<()> {
    let expr = format!("hl.dsp.focus({{ workspace = \"{id}\" }})");
    hyprctl(&["dispatch", &expr]).map(|_| ())
}

fn workspaces() -> Result<Vec<Value>> {
    let text = hyprctl(&["-j", "workspaces"])?;
    let value: Value = serde_json::from_str(&text).context("parseando hyprctl workspaces -j")?;
    Ok(value.as_array().cloned().unwrap_or_default())
}

fn active_workspace_on(output: &str) -> Option<i64> {
    let all = monitors(true).ok()?;
    let monitor = all
        .iter()
        .find(|m| monitor_field(m, "name") == Some(output))?;
    monitor
        .get("activeWorkspace")
        .and_then(|w| w.get("id"))
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
}

fn move_workspace_to_monitor(id: i64, monitor: &str) -> Result<()> {
    validate_output_name(monitor)?;
    let expr =
        format!("hl.dsp.workspace.move({{ workspace = \"{id}\", monitor = \"{monitor}\" }})");
    hyprctl(&["dispatch", &expr]).map(|_| ())
}

fn change_workspace_id(old: i64, new: i64) -> Result<()> {
    let expr = format!("hl.dsp.workspace.change_id({{ workspace = \"{old}\", id = {new} }})");
    hyprctl(&["dispatch", &expr]).map(|_| ())
}

// Migrate every workspace of `from` to `to`, keeping its slot inside the
// monitor's Omarchy block of ten. The target block is freed first so the IDs
// can be reused without Hyprland/Omarchy renumbering anything.
fn migrate_workspaces(from: &str, to: &str, active_from: i64) -> Result<i64> {
    let slot_of = |id: i64| (id - 1).rem_euclid(10) + 1;
    let base_of = |id: i64| (id - 1).div_euclid(10) * 10;
    let source_base = base_of(active_from);
    let target_base = if source_base == 0 { 10 } else { 0 };
    let target_active = target_base + slot_of(active_from);

    let mut occupied_targets: Vec<i64> = Vec::new();
    let mut dest_entries: Vec<(i64, i64)> = workspaces()?
        .into_iter()
        .filter(|w| monitor_field(w, "monitor") == Some(to))
        .filter_map(|w| {
            let id = w.get("id").and_then(Value::as_i64)?;
            if id <= 0 {
                return None;
            }
            let windows = w.get("windows").and_then(Value::as_i64).unwrap_or(0);
            Some((id, windows))
        })
        .collect();
    dest_entries.sort_unstable();
    for (id, windows) in dest_entries {
        if base_of(id) == target_base {
            if windows > 0 {
                occupied_targets.push(id);
            } else {
                let temp = 1000 + slot_of(id);
                if id != temp {
                    change_workspace_id(id, temp)?;
                }
            }
        }
    }

    let mut source_ids: Vec<i64> = workspaces()?
        .into_iter()
        .filter(|w| monitor_field(w, "monitor") == Some(from))
        .filter_map(|w| w.get("id").and_then(Value::as_i64))
        .filter(|id| *id > 0)
        .collect();
    if !source_ids.contains(&active_from) {
        source_ids.push(active_from);
    }
    source_ids.sort_unstable();
    source_ids.dedup();

    for old in source_ids {
        let target = target_base + slot_of(old);
        if occupied_targets.contains(&target) {
            continue;
        }
        move_workspace_to_monitor(old, to)?;
        if old != target {
            change_workspace_id(old, target)?;
        }
    }

    focus_monitor(to)?;
    focus_workspace(target_active)?;
    Ok(target_active)
}

fn set_output_disabled(output: &str, disabled: bool) -> Result<()> {
    validate_output_name(output)?;
    let expr = format!("hl.monitor({{ output = \"{output}\", disabled = {disabled} }})");
    hyprctl(&["eval", &expr]).map(|_| ())
}

fn wait_until<F>(timeout: Duration, mut condition: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn wait_output_state(output: &str, want_active: bool, timeout: Duration) -> Result<bool> {
    let mut ok = false;
    wait_until(timeout, || match output_state(output) {
        Ok((_present, active)) => {
            if active == want_active {
                ok = true;
                true
            } else {
                false
            }
        }
        Err(_) => false,
    });
    Ok(ok)
}

fn ensure_output_active(output: &str, label: &str) -> Result<()> {
    let (present, active) = output_state(output)?;
    if !present {
        bail!("saída {label} ({output}) não aparece no Hyprland");
    }
    if !active {
        set_output_disabled(output, false)
            .with_context(|| format!("ativando saída {label} ({output})"))?;
        if !wait_output_state(output, true, Duration::from_secs(5))? {
            bail!("saída {label} ({output}) não ativou em 5s");
        }
    }
    Ok(())
}

fn enable_tv_output(output: &str, scale: f32) -> Result<()> {
    validate_output_name(output)?;
    let expr = format!(
        "hl.monitor({{ output = \"{output}\", disabled = false, mode = \"3840x2160@120\", position = \"auto\", scale = {scale}, bitdepth = 10, cm = \"srgb\" }})"
    );
    hyprctl(&["eval", &expr]).map(|_| ())?;
    if !wait_output_state(output, true, Duration::from_secs(8))? {
        bail!("saída da TV ({output}) não ativou em 8s");
    }
    Ok(())
}

pub fn switch_to_tv(config: &Config) -> Result<String> {
    let tv = config
        .tv
        .as_ref()
        .context("config sem seção `tv`; configure ip/mac")?;
    let (monitor_output, tv_output) = resolve_outputs(config)?;
    let tv_scale = config.display.tv_scale.unwrap_or(2.0);

    if !tv_network_reachable(&tv.ip, tv.port) {
        bail!(
            "TV ({}) não está ligada (sem resposta em {}:{}); ligue a TV antes de trocar",
            tv.ip,
            tv.ip,
            tv.port
        );
    }

    let (present, _active) = output_state(&tv_output)?;
    if !present {
        bail!(
            "saída da TV ({tv_output}) não está disponível no Hyprland; verifique o HDMI/entrada da TV"
        );
    }

    let active_monitor = active_workspace_on(&monitor_output)
        .context("não consegui descobrir a workspace ativa do monitor")?;
    if !output_state(&tv_output)?.1 {
        enable_tv_output(&tv_output, tv_scale)
            .with_context(|| format!("ativando saída da TV ({tv_output})"))?;
        // Let Omarchy's monitor.added reconcile settle before moving workspaces.
        thread::sleep(Duration::from_millis(250));
    }

    let target = migrate_workspaces(&monitor_output, &tv_output, active_monitor)?;
    thread::sleep(Duration::from_millis(80));
    set_output_disabled(&monitor_output, true)
        .with_context(|| format!("desativando monitor ({monitor_output})"))?;
    if !wait_output_state(&monitor_output, false, Duration::from_secs(5))? {
        bail!("monitor ({monitor_output}) não desativou em 5s");
    }
    thread::sleep(Duration::from_millis(120));
    Ok(format!(
        "display agora só na TV ({tv_output}, scale {tv_scale}, SDR, workspace {target}); monitor {monitor_output} desativado"
    ))
}

pub fn switch_to_monitor(config: &Config) -> Result<String> {
    let (monitor_output, tv_output) = resolve_outputs(config)?;
    let (present, _active) = output_state(&monitor_output)?;
    if !present {
        bail!(
            "monitor ({monitor_output}) não está ligado/disponível no Hyprland; mantive a TV ligada"
        );
    }

    let active_tv = active_workspace_on(&tv_output).unwrap_or(11);
    ensure_output_active(&monitor_output, "monitor")?;
    thread::sleep(Duration::from_millis(250));
    let target = migrate_workspaces(&tv_output, &monitor_output, active_tv)?;
    thread::sleep(Duration::from_millis(80));
    set_output_disabled(&tv_output, true)
        .with_context(|| format!("desativando TV ({tv_output})"))?;
    if !wait_output_state(&tv_output, false, Duration::from_secs(5))? {
        bail!("TV ({tv_output}) não desativou em 5s");
    }
    thread::sleep(Duration::from_millis(120));
    Ok(format!(
        "display agora só no monitor ({monitor_output}, workspace {target}); TV {tv_output} em standby (continua ligada)"
    ))
}

fn tv_is_available(config: &Config) -> bool {
    let Some(tv) = config.tv.as_ref() else {
        return false;
    };
    if !tv_network_reachable(&tv.ip, tv.port) {
        return false;
    }
    resolve_outputs(config)
        .and_then(|(_, tv_output)| output_state(&tv_output))
        .map(|(present, _active)| present)
        .unwrap_or(false)
}

pub fn toggle(config: &Config) -> Result<String> {
    let (monitor_output, tv_output) = resolve_outputs(config)?;
    let (_present, monitor_active) = output_state(&monitor_output)?;
    let (_present, tv_active) = output_state(&tv_output)?;
    if tv_active && !monitor_active {
        switch_to_monitor(config)
    } else {
        if !tv_is_available(config) {
            let tv = config
                .tv
                .as_ref()
                .context("config sem seção `tv`; configure ip/mac")?;
            crate::wol::wake_on_lan(&tv.mac, &tv.broadcast)
                .with_context(|| format!("ligando TV {} via Wake-on-LAN", tv.ip))?;
            // The TV takes roughly 10-12s to boot webOS and expose HDMI/SSAP.
            // Wait the requested 10s, then give it a conservative extra
            // margin to finish booting so the same button press still
            // switches cleanly even on a slow first wake.
            thread::sleep(Duration::from_secs(10));
            let grace = Instant::now() + Duration::from_secs(15);
            while !tv_is_available(config) && Instant::now() < grace {
                thread::sleep(Duration::from_millis(500));
            }
        }
        switch_to_tv(config)
    }
}
