#!/usr/bin/env python3
"""A mouse for a test session that has none (a headless sway's seat).

    dev/pointer.py WIDTH HEIGHT < commands

Speaks wlr-virtual-pointer to $WAYLAND_DISPLAY and stays plugged in until
stdin ends: a client binds a pointer only while the seat has one. A command
a line: `click X Y [TIMES]`, `move X Y`, in the output's layout pixels.
Standard library only.
"""

import os
import socket
import struct
import sys
import time

LEFT = 0x110
MANAGER = "zwlr_virtual_pointer_manager_v1"
DISPLAY, REGISTRY, SYNC, MANAGER_ID, POINTER = 1, 2, 3, 4, 5

wayland = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
wayland.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))


def send(target, opcode, body=b""):
    wayland.sendall(struct.pack("=II", target, (len(body) + 8) << 16 | opcode) + body)


def uints(*values):
    return struct.pack(f"={len(values)}I", *values)


def string(text):
    raw = text.encode() + b"\0"
    return uints(len(raw)) + raw + b"\0" * (-len(raw) % 4)


def exactly(n):
    data = b""
    while len(data) < n:
        more = wayland.recv(n - len(data))
        if not more:
            sys.exit("pointer: the compositor hung up")
        data += more
    return data


def manager_name():
    """The registry's number for the manager, once every global is told."""
    found = None
    while True:
        sender, size_op = struct.unpack("=II", exactly(8))
        body = exactly((size_op >> 16) - 8)
        if sender == REGISTRY and size_op & 0xFFFF == 0:
            name, length = struct.unpack("=II", body[:8])
            if body[8 : 8 + length - 1].decode() == MANAGER:
                found = name
        elif sender == SYNC:
            return found


def now():
    return int(time.monotonic() * 1000) & 0xFFFFFFFF


def button(state):
    send(POINTER, 2, uints(now(), LEFT, state))
    send(POINTER, 4)


width, height = int(sys.argv[1]), int(sys.argv[2])
send(DISPLAY, 1, uints(REGISTRY))
send(DISPLAY, 0, uints(SYNC))
name = manager_name()
if name is None:
    sys.exit(f"pointer: no {MANAGER} here")
send(REGISTRY, 0, uints(name) + string(MANAGER) + uints(1, MANAGER_ID))
send(MANAGER_ID, 0, uints(0, POINTER))

for line in iter(sys.stdin.readline, ""):
    what, x, y, *times = line.split()
    # Twice, a pixel apart: entering a window is not yet moving over it.
    for px in (int(x) - 1, int(x)):
        send(POINTER, 1, uints(now(), px, int(y), width, height))
        send(POINTER, 4)
        time.sleep(0.05)
    if what == "click":
        for _ in range(int(times[0]) if times else 1):
            button(1)
            time.sleep(0.06)
            button(0)
            time.sleep(0.06)
