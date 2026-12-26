"""usage: make_swf.py <Test.abc> <test.swf>   Adds a timeline to the compiled code of the test."""
import struct
import sys


def bits(*fields):
    """Packs pairs of a value and its number of bits."""
    s = "".join(format(v & (1 << n) - 1, f"0{n}b") if n else "" for v, n in fields)
    s += "0" * (-len(s) % 8)
    return bytes(int(s[i:i + 8], 2) for i in range(0, len(s), 8))


def rect(width, height):
    return bits((15, 5), (0, 15), (width * 20, 15), (0, 15), (height * 20, 15))


def tag(code, body=b""):
    return struct.pack("<HI", code << 6 | 0x3F, len(body)) + body


def shape(id, size):
    n = 15
    edges = [(size * 20, 0), (0, size * 20), (-size * 20, 0), (0, -size * 20)]
    fields = [(1, 4), (0, 4), (0, 1), (0b00010, 5), (1, 1)]
    for dx, dy in edges:
        fields += [(1, 1), (1, 1), (n - 2, 4), (1, 1), (dx, n), (dy, n)]
    fields.append((0, 6))
    fill = b"\x01\x00" + bytes([200, 50, 50])
    return tag(2, struct.pack("<H", id) + rect(size, size) + fill + b"\x00" + bits(*fields))


def place(id, x=0, replace=False):
    matrix = bits((0, 1), (0, 1), (15, 5), (x * 20, 15), (0, 15))
    return tag(26, bytes([0b110 | replace]) + struct.pack("<HH", 1, id) + matrix)


REMOVE = tag(28, struct.pack("<H", 1))
SHOW_FRAME = tag(1)

abc = open(sys.argv[1], "rb").read()
body = rect(100, 100) + struct.pack("<HH", 40 << 8, 4)
body += tag(69, struct.pack("<I", 8)) + shape(1, 10) + shape(2, 20) + shape(3, 30)
body += tag(82, struct.pack("<I", 1) + b"\0" + abc) + tag(76, struct.pack("<HH", 1, 0) + b"Test\0")
body += place(1) + SHOW_FRAME
body += place(2, replace=True) + SHOW_FRAME
body += place(3, x=7, replace=True) + SHOW_FRAME
body += REMOVE + place(1) + SHOW_FRAME
body += tag(0)
open(sys.argv[2], "wb").write(b"FWS" + bytes([15]) + struct.pack("<I", len(body) + 8) + body)
