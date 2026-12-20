#!/usr/bin/env python3
"""Short diagnostic capture across all Flydigi DInput interfaces."""

import glob
import os
import re
import select
import struct
import time
from pathlib import Path

BUTTONS = [("A", 4), ("C", 4), ("M1", 4), ("R3", 4)]


def find_paths():
    event_links = glob.glob("/dev/input/by-id/*Flydigi*event-joystick")
    event_dev = os.path.realpath(event_links[0]) if event_links else None
    hids = {}
    for link in glob.glob("/dev/input/by-id/*Flydigi*hidraw"):
        target = os.path.realpath(link)
        name = os.path.basename(target)
        try:
            desc = Path(f"/sys/class/hidraw/{name}/device/report_descriptor").read_bytes()
        except OSError:
            continue
        if desc.startswith(bytes.fromhex("05010905")):
            hids["gamepad"] = target
        elif desc.startswith(bytes.fromhex("05010902")):
            hids["mouse"] = target
        elif desc.startswith(bytes.fromhex("06a0ff")):
            hids["vendor0"] = target
        elif desc.startswith(bytes.fromhex("06eeff")):
            hids["vendor1"] = target
    return event_dev, hids


def main():
    event_dev, hids = find_paths()
    state_home = Path(os.environ.get("XDG_STATE_HOME", str(Path.home() / ".local" / "state")))
    out_dir = state_home / "rn-pad"
    out_dir.mkdir(parents=True, exist_ok=True)
    log_path = out_dir / "dinput-probe.log"

    fds = {}
    if event_dev:
        fds["event27"] = os.open(event_dev, os.O_RDONLY | os.O_NONBLOCK)
    for key, dev in hids.items():
        try:
            fds[f"hidraw_{key}:{dev}"] = os.open(dev, os.O_RDONLY | os.O_NONBLOCK)
        except OSError as e:
            print(f"erro abrindo {key} ({dev}): {e}")

    log = open(log_path, "w")
    log.write(f"event_dev={event_dev} hids={hids}\n")
    start = time.time()
    last_abs = {}
    last_hid = {}
    print(f"Log: {log_path}")
    print("Interfaces:", ", ".join(fds.keys()))

    try:
        for label, duration_s in BUTTONS:
            print(f"\n>>> Aperte e segure {label} agora ({duration_s}s)")
            log.write(f"\n=== PROMPT {label} at {time.time()-start:.3f}s ===\n")
            log.flush()
            deadline = time.time() + duration_s
            while time.time() < deadline:
                r, _, _ = select.select(list(fds.values()), [], [], 0.2)
                for fd in r:
                    key = [k for k, v in fds.items() if v == fd][0]
                    try:
                        data = os.read(fd, 4096)
                    except OSError:
                        continue
                    if not data:
                        continue
                    t = time.time() - start
                    if key == "event27":
                        for i in range(0, len(data) - 23, 24):
                            _s, _u, typ, code, val = struct.unpack("llHHi", data[i : i + 24])
                            if typ == 1:
                                line = f"{t:7.3f} EVENT_KEY code={code} val={val}"
                                print(line)
                                log.write(line + "\n")
                            elif typ == 3:
                                if last_abs.get(code) != val:
                                    last_abs[code] = val
                                    if code == 16 or code == 17 or (code in (2, 5) and (val < 10 or val > 245)):
                                        line = f"{t:7.3f} EVENT_ABS code={code} val={val}"
                                        print(line)
                                        log.write(line + "\n")
                    else:
                        hexdata = data.hex()
                        if key.startswith("hidraw_vendor0"):
                            log.write(f"{t:7.3f} {key} {hexdata}\n")
                        else:
                            if last_hid.get(key) != hexdata:
                                last_hid[key] = hexdata
                                line = f"{t:7.3f} {key} {hexdata}"
                                print(line)
                                log.write(line + "\n")
            print(f"--- fim da janela {label}")
            log.write(f"=== END {label} at {time.time()-start:.3f}s ===\n")
            log.flush()
    finally:
        for fd in fds.values():
            os.close(fd)
        log.close()
    print(f"\nPronto. Log salvo em: {log_path}")


if __name__ == "__main__":
    main()
