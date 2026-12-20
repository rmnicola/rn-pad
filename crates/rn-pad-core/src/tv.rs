use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use tungstenite::client::client;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

fn connect_ws(ip: &str, port: u16, timeout: Duration) -> Result<WebSocket<TcpStream>> {
    let mut addrs: Vec<_> = (ip, port)
        .to_socket_addrs()
        .with_context(|| format!("resolving TV address {ip}:{port}"))?
        .collect();
    addrs.sort_by_key(|addr| !addr.is_ipv4());
    let mut last_err = None;
    let mut stream = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout.min(Duration::from_secs(10))) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }
    let stream = match stream {
        Some(s) => s,
        None => {
            return Err(last_err
                .map(anyhow::Error::from)
                .unwrap_or_else(|| anyhow::anyhow!("no address for {ip}:{port}")))
            .with_context(|| format!("connecting to TV websocket at {ip}:{port}"));
        }
    };
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let url = format!("ws://{ip}:{port}/");
    let (socket, _response) =
        client(url, stream).with_context(|| format!("opening SSAP websocket at {ip}:{port}"))?;
    Ok(socket)
}

fn register_payload(client_key: Option<&str>) -> Value {
    let permissions = [
        "CONTROL_POWER",
        "CONTROL_DISPLAY",
        "CONTROL_AUDIO",
        "CONTROL_INPUT_TV",
        "READ_TV_CURRENT_CHANNEL",
        "READ_POWER_STATE",
        "READ_CURRENT_CHANNEL",
        "TEST_SECURE",
        "CONTROL_INPUT_JOYSTICK",
        "CONTROL_INPUT_MEDIA_RECORDING",
        "CONTROL_INPUT_MEDIA_PLAYBACK",
        "READ_INSTALLED_APPS",
        "LAUNCH",
        "LAUNCH_WEBAPP",
        "APP_TO_APP",
        "CONTROL_INPUT_TEXT",
        "CONTROL_MOUSE_AND_KEYBOARD",
        "READ_UPDATE_INFO",
    ];
    let mut payload = json!({
        "forcePairing": false,
        "pairingType": "PROMPT",
        "manifest": {
            "manifestVersion": 1,
            "permissions": permissions,
        }
    });
    if let Some(key) = client_key {
        payload["client-key"] = Value::String(key.to_string());
    }
    json!({
        "id": "register_0",
        "type": "register",
        "payload": payload,
    })
}

fn read_json(socket: &mut WebSocket<TcpStream>) -> Result<Value> {
    loop {
        let msg = socket.read().context("reading SSAP message from TV")?;
        match msg {
            Message::Text(text) => {
                return serde_json::from_str(&text)
                    .with_context(|| format!("invalid JSON from TV: {text}"));
            }
            Message::Ping(data) => {
                let _ = socket.send(Message::Pong(data));
            }
            Message::Pong(_) => {}
            Message::Close(frame) => {
                bail!("TV closed SSAP websocket: {frame:?}");
            }
            Message::Binary(_) | Message::Frame(_) => {}
        }
    }
}

fn register(
    socket: &mut WebSocket<TcpStream>,
    client_key: Option<&str>,
    prompt: bool,
) -> Result<String> {
    socket
        .send(Message::Text(register_payload(client_key).to_string()))
        .context("sending SSAP register request")?;

    loop {
        let msg = read_json(socket)?;
        match msg.get("type").and_then(Value::as_str) {
            Some("registered") => {
                let key = msg
                    .get("payload")
                    .and_then(|p| p.get("client-key"))
                    .and_then(Value::as_str)
                    .or(client_key)
                    .context("TV registered but returned no client-key")?;
                return Ok(key.to_string());
            }
            Some("error") => {
                bail!(
                    "TV rejected SSAP registration: {}",
                    msg.get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                );
            }
            Some("response") => {
                let pairing_type = msg
                    .get("payload")
                    .and_then(|p| p.get("pairingType"))
                    .and_then(Value::as_str);
                if prompt && pairing_type == Some("PROMPT") {
                    eprintln!("Accept the pairing prompt on the TV screen...");
                }
            }
            _ => {}
        }
    }
}

fn save_key(path: &Path, key: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating state directory {}", parent.display()))?;
    }
    fs::write(path, format!("{key}\n"))
        .with_context(|| format!("writing TV client key to {}", path.display()))?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(())
}

pub fn load_key(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn pair(ip: &str, port: u16, key_path: &Path) -> Result<String> {
    let existing = load_key(key_path);
    let mut socket = connect_ws(ip, port, Duration::from_secs(60))?;
    // Sending an existing key lets an already-paired TV answer without prompting.
    socket
        .send(Message::Text(
            register_payload(existing.as_deref()).to_string(),
        ))
        .context("sending SSAP register request")?;
    eprintln!("Pareamento enviado; aceite o prompt na TV (aguardando até 60s)...");
    let key = loop {
        let msg = read_json(&mut socket)?;
        match msg.get("type").and_then(Value::as_str) {
            Some("registered") => {
                let key = msg
                    .get("payload")
                    .and_then(|p| p.get("client-key"))
                    .and_then(Value::as_str)
                    .or(existing.as_deref())
                    .context("TV registered but returned no client-key")?;
                break key.to_string();
            }
            Some("error") => {
                bail!(
                    "TV rejected SSAP registration: {}",
                    msg.get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                );
            }
            Some("response") => {
                if msg
                    .get("payload")
                    .and_then(|p| p.get("pairingType"))
                    .and_then(Value::as_str)
                    == Some("PROMPT")
                {
                    eprintln!("Accept the pairing prompt on the TV screen...");
                }
            }
            _ => {}
        }
    };
    save_key(key_path, &key)?;
    Ok(key)
}

pub fn turn_off(ip: &str, port: u16, key_path: &Path) -> Result<()> {
    let key = load_key(key_path).with_context(|| {
        format!(
            "no TV client key at {}; run `rn-pad tv pair` first",
            key_path.display()
        )
    })?;
    let mut socket = connect_ws(ip, port, Duration::from_secs(10))?;
    let registered = register(&mut socket, Some(&key), false)?;
    if registered != key {
        save_key(key_path, &registered)?;
    }
    let request = json!({
        "type": "request",
        "id": "cmd_1",
        "uri": "ssap://system/turnOff",
    });
    socket
        .send(Message::Text(request.to_string()))
        .context("sending SSAP turnOff request")?;
    // The TV often closes the connection without a reply for turnOff.
    Ok(())
}

#[allow(dead_code)]
fn _assert_stream_type(_: MaybeTlsStream<TcpStream>) {}
