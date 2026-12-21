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


def _left(line, i, channels):
    return line[i - channels] if i >= channels else 0


def _filter_sub(line, channels):
    for i in range(channels, len(line)):
        line[i] = (line[i] + line[i - channels]) & 0xFF


def _filter_up(line, prev):
    for i in range(len(line)):
        line[i] = (line[i] + prev[i]) & 0xFF


def _filter_average(line, prev, channels):
    for i in range(len(line)):
        line[i] = (line[i] + ((_left(line, i, channels) + prev[i]) >> 1)) & 0xFF


def _filter_paeth(line, prev, channels):
    for i in range(len(line)):
        a = _left(line, i, channels)
        c = prev[i - channels] if i >= channels else 0
        line[i] = (line[i] + _paeth(a, prev[i], c)) & 0xFF


def _unfilter(line, prev, channels, filt, path):
    """Разфильтровка одной строки PNG (фильтры 0..4) на месте."""
    if filt == 0:
        return
    if filt == 1:
        _filter_sub(line, channels)
    elif filt == 2:
        _filter_up(line, prev)
    elif filt == 3:
        _filter_average(line, prev, channels)
    elif filt == 4:
        _filter_paeth(line, prev, channels)
    else:
        raise ValueError(f"{path}: неизвестный фильтр строки {filt}")


def _rgba_from_rgb(px, i):
    return px[i * 3], px[i * 3 + 1], px[i * 3 + 2], 255


def _rgba_from_gray(px, i):
    v = px[i]
    return v, v, v, 255


def _rgba_from_palette(px, i, palette):
    idx = px[i] * 3
    return palette[idx], palette[idx + 1], palette[idx + 2], 255


def _rgba_from_gray_alpha(px, i):
    return px[i * 2], px[i * 2], px[i * 2], px[i * 2 + 1]


def to_rgba(width, height, channels, palette, px):
    converters = {
        4: lambda i: (px[i * 4], px[i * 4 + 1], px[i * 4 + 2], px[i * 4 + 3]),
        3: lambda i: _rgba_from_rgb(px, i),
        2: lambda i: _rgba_from_gray_alpha(px, i),
    }
    if channels == 1 and palette is not None:
        converters[1] = lambda i: _rgba_from_palette(px, i, palette)
    elif channels == 1:
        converters[1] = lambda i: _rgba_from_gray(px, i)
    convert = converters[channels]
    out = bytearray(width * height * 4)
    for i in range(width * height):
        out[i * 4 : i * 4 + 4] = bytes(convert(i))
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


def profile(path, axis, index):
    """Срез-«профиль» через край карточки (#2937 S1, Low-ревью плана):
    значения зелёного канала вдоль строки/столбца — ореол mint виден
    именно по нему. Печатает `i:value` через запятую."""
    w, h, c, pal, raw = read_png(path)
    rgba = to_rgba(w, h, c, pal, raw)
    out = []
    if axis == "row":
        if not 0 <= index < h:
            raise ValueError(f"строка {index} вне высоты {h}")
        for x in range(w):
            out.append(f"{x}:{rgba[(index * w + x) * 4 + 1]}")
    else:
        if not 0 <= index < w:
            raise ValueError(f"столбец {index} вне ширины {w}")
        for y in range(h):
            out.append(f"{y}:{rgba[(y * w + index) * 4 + 1]}")
    return ",".join(out)


def main(argv):
    if len(argv) == 4 and argv[1] in ("--row", "--col"):
        print(profile(argv[3], argv[1][2:], int(argv[2])))
        return 0
    if len(argv) != 3:
        print("usage: snapshot_delta.py <было.png> <стало.png>", file=sys.stderr)
        print("       snapshot_delta.py --row|--col <индекс> <файл.png>", file=sys.stderr)
        return 2
    pct, mean = delta(argv[1], argv[2])
    print(f"различающихся пикселей: {pct:.4f}%  средний модуль разницы: {mean:.4f}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
