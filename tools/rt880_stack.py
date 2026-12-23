"""The RT-880's stack high-water mark (v0.44, DEBUG 0x7E 18): the deepest the stack has reached since power-on, a
measurement from stack painting (Ferrite's SBAR-23), against the room it has. Use the radio hard first (scope,
transmit, the editor, Console), then read it.

  python tools/rt880_stack.py PORT
"""
import struct
import sys

from rt880_link import Link

if len(sys.argv) != 2:
    sys.exit(__doc__)
port = sys.argv[1]
st, b = Link(port).ask(0x7E, bytes([0x18]))
peak, room = struct.unpack("<II", b[:8])
print(f"stack peak {peak} bytes ({peak / 1024:.2f} KB) of {room} ({room / 1024:.1f} KB): {100 * peak / room:.1f} %, {room - peak} free")
