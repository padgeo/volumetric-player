#!/usr/bin/env python3
"""Writes 90 numbered 512x512 RGB frames to stdout. Every video in these tests uses them.
Top row: 8 black/white blocks holding the frame number, highest bit first.
Bottom row: red, green, blue, white, to catch flipped pictures and swapped colours."""
import sys
S, B = 512, 64
K, W = b'\0\0\0', b'\xff\xff\xff'
corner = b''.join(c * (S // 4) for c in (b'\xff\0\0', b'\0\xff\0', b'\0\0\xff', W))
for n in range(90):
    bits = b''.join((W if n >> (7 - i) & 1 else K) * B for i in range(8))
    sys.stdout.buffer.write(bits * B + b'\x80\x80\x80' * S * (S - 2 * B) + corner * B)
