#!/usr/bin/env python3
"""Попксельная дельта двух PNG-снимков (#2508, срез S0).

Только стандартная библиотека: PNG декодируется вручную (zlib +
разфильтровка строк), поэтому инструмент работает без Pillow.
Вывод: процент различающихся пикселей и средний модуль разницы
каналов. Запуск:

    python3 server/ui/tests/snapshot_delta.py <было.png> <стало.png>
"""

import struct
import sys
import zlib


def read_png(path):
    data = open(path, "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: не PNG")
    pos = 8
    idat = bytearray()
    palette = None
    width = height = bit_depth = color_type = None
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        kind = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 8 + length + 4
        if kind == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
        elif kind == b"PLTE":
            palette = chunk
        elif kind == b"IDAT":
            idat.extend(chunk)
        elif kind == b"IEND":
            break
    if bit_depth != 8:
        raise ValueError(f"{path}: только битовая глубина 8, есть {bit_depth}")
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color_type]
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    out = bytearray(height * stride)
    prev = bytearray(stride)
    p = 0
    for y in range(height):
        filt = raw[p]
        p += 1
        line = bytearray(raw[p : p + stride])
        p += stride
        _unfilter(line, prev, channels, filt, path)
        out[y * stride : (y + 1) * stride] = line
        prev = line
    return width, height, channels, palette, bytes(out)


def _paeth(a, b, c):
    pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _unfilter(line, prev, channels, filt, path):
    """Разфильтровка одной строки PNG (фильтры 0..4) на месте."""
    stride = len(line)
    if filt == 1:
        for i in range(channels, stride):
            line[i] = (line[i] + line[i - channels]) & 0xFF
    elif filt == 2:
        for i in range(stride):
            line[i] = (line[i] + prev[i]) & 0xFF
    elif filt == 3:
        for i in range(stride):
            left = line[i - channels] if i >= channels else 0
            line[i] = (line[i] + ((left + prev[i]) >> 1)) & 0xFF
    elif filt == 4:
        for i in range(stride):
            a = line[i - channels] if i >= channels else 0
            b = prev[i]
            c = prev[i - channels] if i >= channels else 0
            line[i] = (line[i] + _paeth(a, b, c)) & 0xFF
    elif filt != 0:
        raise ValueError(f"{path}: неизвестный фильтр строки {filt}")


def to_rgba(width, height, channels, palette, px):
    if channels == 4:
        return px
    out = bytearray(width * height * 4)
    for i in range(width * height):
        dst = i * 4
        if channels == 3:
            out[dst : dst + 3] = px[i * 3 : i * 3 + 3]
            out[dst + 3] = 255
        elif channels == 1 and palette is None:
            v = px[i]
            out[dst] = out[dst + 1] = out[dst + 2] = v
            out[dst + 3] = 255
        elif channels == 1:
            idx = px[i] * 3
            out[dst : dst + 3] = palette[idx : idx + 3]
            out[dst + 3] = 255
        elif channels == 2:
            v = px[i * 2]
            out[dst] = out[dst + 1] = out[dst + 2] = v
            out[dst + 3] = px[i * 2 + 1]
    return bytes(out)


def delta(path_a, path_b):
    wa, ha, ca, pa, raw_a = read_png(path_a)
    wb, hb, cb, pb, raw_b = read_png(path_b)
    if (wa, ha) != (wb, hb):
        print(f"размер различается: {wa}x{ha} vs {wb}x{hb}")
    a = to_rgba(wa, ha, ca, pa, raw_a)
    b = to_rgba(wb, hb, cb, pb, raw_b)
    w, h = min(wa, wb), min(ha, hb)
    total = w * h
    diff_px = 0
    diff_sum = 0
    for y in range(h):
        row_a = y * wa * 4
        row_b = y * wb * 4
        for x in range(w):
            ia = row_a + x * 4
            ib = row_b + x * 4
            d = 0
            for c in range(4):
                d += abs(a[ia + c] - b[ib + c])
            if d:
                diff_px += 1
                diff_sum += d
    pct = 100.0 * diff_px / total if total else 0.0
    mean = diff_sum / (total * 4) if total else 0.0
    return pct, mean


def main(argv):
    if len(argv) != 3:
        print("usage: snapshot_delta.py <было.png> <стало.png>", file=sys.stderr)
        return 2
    pct, mean = delta(argv[1], argv[2])
    print(f"различающихся пикселей: {pct:.4f}%  средний модуль разницы: {mean:.4f}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
