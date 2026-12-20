use anyhow::{bail, Context, Result};
use std::net::UdpSocket;

pub fn magic_packet(mac: &str) -> Result<Vec<u8>> {
    let hex: String = mac.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        bail!("invalid MAC address: {mac}");
    }
    let mut bytes = Vec::with_capacity(6);
    for i in 0..6 {
        bytes.push(
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .with_context(|| format!("invalid MAC address: {mac}"))?,
        );
    }
    let mut packet = vec![0xffu8; 6];
    for _ in 0..16 {
        packet.extend_from_slice(&bytes);
    }
    Ok(packet)
}

pub fn wake_on_lan(mac: &str, broadcast: &str) -> Result<()> {
    let packet = magic_packet(mac)?;
    let socket = UdpSocket::bind("0.0.0.0:0").context("binding UDP socket for WoL")?;
    socket
        .set_broadcast(true)
        .context("enabling UDP broadcast")?;
    for port in [9u16, 7u16] {
        for _ in 0..2 {
            socket
                .send_to(&packet, (broadcast, port))
                .with_context(|| format!("sending WoL packet to {broadcast}:{port}"))?;
        }
    }
    Ok(())
}
