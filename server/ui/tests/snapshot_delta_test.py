#!/usr/bin/env python3
"""Тесты декодера/дельты snapshot_delta.py (#2508, срез S0).

Синтетические PNG с фильтрами строк 0–4 кодируются независимым
прямым фильтром (оракул), декодер обязан вернуть исходные пиксели.
Запуск: python3 server/ui/tests/snapshot_delta_test.py
"""

import os
import struct
import sys
import tempfile
import unittest
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import snapshot_delta


def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _forward_filter(row, prev, channels, filt):
    out = bytearray(len(row))
    for i, v in enumerate(row):
        left = row[i - channels] if i >= channels else 0
        up = prev[i]
        up_left = prev[i - channels] if i >= channels else 0
        if filt == 0:
            pred = 0
        elif filt == 1:
            pred = left
        elif filt == 2:
            pred = up
        elif filt == 3:
            pred = (left + up) >> 1
        else:
            pred = _paeth(left, up, up_left)
        out[i] = (v - pred) & 0xFF
    return bytes([filt]) + bytes(out)


def encode_png(width, height, channels, rows, filt, palette=None):
    color_type = {1: 0, 2: 4, 3: 2, 4: 6}[channels]
    if palette is not None:
        color_type = 3
    raw = bytearray()
    prev = bytes(width * channels)
    for row in rows:
        raw.extend(_forward_filter(row, prev, channels, filt))
        prev = row
    chunks = []
    ihdr = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    chunks.append(struct.pack(">I", len(ihdr)) + b"IHDR" + ihdr + b"\x00\x00\x00\x00")
    if palette is not None:
        chunks.append(struct.pack(">I", len(palette)) + b"PLTE" + palette + b"\x00\x00\x00\x00")
    idat = zlib.compress(bytes(raw))
    chunks.append(struct.pack(">I", len(idat)) + b"IDAT" + idat + b"\x00\x00\x00\x00")
    chunks.append(struct.pack(">I", 0) + b"IEND" + b"\x00\x00\x00\x00")
    return b"\x89PNG\r\n\x1a\n" + b"".join(chunks)


def sample_rows(width, height, channels):
    rows = []
    v = 7
    for _ in range(height):
        row = bytearray()
        for _ in range(width * channels):
            v = (v * 37 + 11) & 0xFF
            row.append(v)
        rows.append(bytes(row))
    return rows


class DeltaDecodeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, name, data):
        path = os.path.join(self.tmp.name, name)
        with open(path, "wb") as f:
            f.write(data)
        return path

    def test_each_filter_roundtrips_rgb_rows(self):
        rows = sample_rows(5, 4, 3)
        for filt in range(5):
            with self.subTest(filter=filt):
                path = self.write(f"f{filt}.png", encode_png(5, 4, 3, rows, filt))
                w, h, ch, _pal, px = snapshot_delta.read_png(path)
                self.assertEqual((w, h, ch), (5, 4, 3))
                self.assertEqual(px, b"".join(rows))

    def test_rgb_expands_to_rgba_exactly(self):
        # Точный порядок каналов: перестановка в _rgba_from_rgb ловится
        # только прямым сравнением, симметричная дельта её не видит.
        rows = [bytes([10, 20, 30, 40, 50, 60])]
        path = self.write("rgb.png", encode_png(2, 1, 3, rows, 0))
        w, h, ch, pal, px = snapshot_delta.read_png(path)
        rgba = snapshot_delta.to_rgba(w, h, ch, pal, px)
        self.assertEqual(rgba, bytes([10, 20, 30, 255, 40, 50, 60, 255]))

    def test_rgba_identity_exactly(self):
        rows = [bytes([1, 2, 3, 4, 250, 128, 0, 99])]
        path = self.write("rgba_exact.png", encode_png(2, 1, 4, rows, 0))
        w, h, ch, pal, px = snapshot_delta.read_png(path)
        self.assertEqual(snapshot_delta.to_rgba(w, h, ch, pal, px), rows[0])

    def test_paeth_roundtrips_rgba_rows(self):
        rows = sample_rows(4, 3, 4)
        path = self.write("rgba.png", encode_png(4, 3, 4, rows, 4))
        _w, _h, ch, _pal, px = snapshot_delta.read_png(path)
        self.assertEqual(ch, 4)
        self.assertEqual(px, b"".join(rows))

    def test_unknown_filter_is_rejected(self):
        rows = sample_rows(2, 1, 3)
        # собираем PNG с фильтром 5 вручную
        raw = bytes([5]) + rows[0]
        idat = zlib.compress(raw)
        ihdr = struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0)
        png = (
            b"\x89PNG\r\n\x1a\n"
            + struct.pack(">I", len(ihdr)) + b"IHDR" + ihdr + b"\x00\x00\x00\x00"
            + struct.pack(">I", len(idat)) + b"IDAT" + idat + b"\x00\x00\x00\x00"
            + struct.pack(">I", 0) + b"IEND" + b"\x00\x00\x00\x00"
        )
        path = self.write("bad_filter.png", png)
        with self.assertRaises(ValueError):
            snapshot_delta.read_png(path)

    def test_palette_image_expands_to_rgba(self):
        palette = bytes([255, 0, 0, 0, 255, 0])
        rows = [bytes([0, 1, 1, 0])]
        path = self.write("pal.png", encode_png(4, 1, 1, rows, 0, palette=palette))
        w, h, ch, pal, px = snapshot_delta.read_png(path)
        rgba = snapshot_delta.to_rgba(w, h, ch, pal, px)
        self.assertEqual(rgba, bytes([255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255]))

    def test_delta_identical_is_zero_and_one_pixel_counts(self):
        rows_a = [bytes([10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120])]
        rows_b = [bytes([10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 121])]
        pa = self.write("a.png", encode_png(4, 1, 3, rows_a, 4))
        pb = self.write("b.png", encode_png(4, 1, 3, rows_b, 4))
        self.assertEqual(snapshot_delta.delta(pa, pa), (0.0, 0.0))
        pct, mean = snapshot_delta.delta(pa, pb)
        self.assertAlmostEqual(pct, 25.0)
        self.assertAlmostEqual(mean, 1.0 / 16.0)

    def test_grayscale_image_expands_to_rgba(self):
        rows = [bytes([9, 200])]
        path = self.write("gray.png", encode_png(2, 1, 1, rows, 1))
        w, h, ch, pal, px = snapshot_delta.read_png(path)
        rgba = snapshot_delta.to_rgba(w, h, ch, pal, px)
        self.assertEqual(rgba, bytes([9, 9, 9, 255, 200, 200, 200, 255]))

    def test_gray_alpha_image_expands_to_rgba(self):
        rows = [bytes([9, 128, 200, 255])]
        path = self.write("gray_alpha.png", encode_png(2, 1, 2, rows, 2))
        w, h, ch, pal, px = snapshot_delta.read_png(path)
        rgba = snapshot_delta.to_rgba(w, h, ch, pal, px)
        self.assertEqual(rgba, bytes([9, 9, 9, 128, 200, 200, 200, 255]))

    def test_non_png_is_rejected(self):
        path = self.write("x.png", b"not a png at all")
        with self.assertRaises(ValueError):
            snapshot_delta.read_png(path)


if __name__ == "__main__":
    unittest.main(verbosity=2)
