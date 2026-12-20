#!/usr/bin/env python3
"""Continuous RN-pad button capture.

Keeps all Flydigi hidraw interfaces open (the DInput firmware needs them) and
prints live any EV_KEY from event27 and any button-bit change from the gamepad
hidraw report. Writes JSON to $XDG_STATE_HOME/rn-pad/button-capture.json.
"""

import glob
import json
import os
import re
import select
import struct
import sys
import time
from pathlib import Path

ORDER = "C, Z, M1, M2, M3, M4, L3, R3, A, B, X, Y, Fn, Home, Select, Start"
DURATION_SECONDS = 60
REPORT_LEN = 9
BUTTON_USAGES = [
    0x14, 0x13, 0x12, 0x11, 0x10, 0x0F, 0x0E,
    0x0C, 0x0B, 0x0A, 0x09, 0x08, 0x07, 0x06,
    0x05, 0x04, 0x03, 0x02, 0x01,
]


def load_names():
    names = {}
    header = Path("/usr/include/linux/input-event-codes.h")
    if not header.exists():
        return names
    for line in header.read_text().splitlines():
        m = re.match(r"#define (KEY|BTN)_([A-Z0-9_]+)\s+(0x[0-9a-fA-F]+|\d+)", line)
        if m:
            code = int(m.group(3), 0)
            names.setdefault(code, []).append(m.group(1) + "_" + m.group(2))
    return names


def button_mask(report):
    if len(report) < 7:
        return None
    value = report[4] | (report[5] << 8) | (report[6] << 16)
    return (value >> 5) & ((1 << 19) - 1)


def find_devices():
    event_links = glob.glob("/dev/input/by-id/*Flydigi*event-joystick")
    event_dev = os.path.realpath(event_links[0]) if event_links else None
    gamepad_hid = None
    hids = []
    for link in glob.glob("/dev/input/by-id/*Flydigi*hidraw"):
        target = os.path.realpath(link)
        hids.append(target)
        try:
            desc = Path(
                f"/sys/class/hidraw/{os.path.basename(target)}/device/report_descriptor"
            ).read_bytes()
        except OSError:
            continue
        if desc.startswith(bytes.fromhex("05010905")):
            gamepad_hid = target
    return event_dev, gamepad_hid, sorted(set(hids))


def main():
    names = load_names()
    event_dev, gamepad_hid, hids = find_devices()
    print(f"Event: {event_dev or 'não encontrado'} | Gamepad HID: {gamepad_hid or 'não encontrado'}", flush=True)
    if not event_dev and not gamepad_hid:
        print("Controle Flydigi não encontrado em /dev/input.", file=sys.stderr, flush=True)
        return 1
    print(f"Pressione na ordem: {ORDER}", flush=True)
    print(f"Monitorando por {DURATION_SECONDS}s. Ctrl+C encerra e salva o log.\n", flush=True)

    fds = {}
    if event_dev:
        fds["event"] = os.open(event_dev, os.O_RDONLY | os.O_NONBLOCK)
    for hid in hids:
        try:
            fds[f"hid:{hid}"] = os.open(hid, os.O_RDONLY | os.O_NONBLOCK)
        except OSError as e:
            print(f"aviso: não abriu {hid}: {e}", flush=True)

    start = time.time()
    end = start + DURATION_SECONDS
    events = []
    last_gamepad_mask = 0
    try:
        while time.time() < end:
            r, _, _ = select.select(list(fds.values()), [], [], 0.2)
            for fd in r:
                key = [k for k, v in fds.items() if v == fd][0]
                try:
                    data = os.read(fd, 4096)
                except (BlockingIOError, OSError):
                    continue
                if not data:
                    continue
                t = round(time.time() - start, 3)
                if key == "event":
                    for i in range(0, len(data) - 23, 24):
                        _sec, _usec, typ, code, value = struct.unpack("llHHi", data[i : i + 24])
                        if typ == 1 and value == 1:
                            name = "/".join(names.get(code, [str(code)]))
                            print(f"{t:6.2f}s  EVDEV   code={code:<4} {name}", flush=True)
                            events.append({"t": t, "source": "evdev", "code": code, "name": name})
                elif gamepad_hid and key.endswith(gamepad_hid):
                    for i in range(0, len(data) - REPORT_LEN + 1, REPORT_LEN):
                        report = data[i : i + REPORT_LEN]
                        mask = button_mask(report)
                        if mask is None:
                            continue
                        new_bits = mask & ~last_gamepad_mask
                        if new_bits:
                            for bit in range(19):
                                if (new_bits >> bit) & 1:
                                    usage = BUTTON_USAGES[bit]
                                    line = f"{t:6.2f}s  HIDRAW8 bit={bit:<2} usage=0x{usage:02x} raw={report.hex()}"
                                    print(line, flush=True)
                                    events.append({
                                        "t": t,
                                        "source": "hidraw8",
                                        "bit": bit,
                                        "usage": usage,
                                        "raw": report.hex(),
                                    })
                        last_gamepad_mask = mask
    except KeyboardInterrupt:
        print("\nInterrompido pelo usuário.", flush=True)
    finally:
        for fd in fds.values():
            os.close(fd)

    state_home = Path(os.environ.get("XDG_STATE_HOME", str(Path.home() / ".local" / "state")))
    out_dir = state_home / "rn-pad"
    out_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_dir / "button-capture.json"
    payload = {
        "event_dev": event_dev,
        "gamepad_hid": gamepad_hid,
        "observed": {
            "started": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            "duration_s": round(time.time() - start, 1),
        },
        "order": ORDER,
        "events": events,
    }
    out_path.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n")
    print(f"\n{len(events)} eventos salvos em: {out_path}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
