"""yysheet の地図グラフに使う、国の形のファイル（world.bin）を作る。

    python -I generate.py ne_50m_admin_0_countries.zip ../../crates/yy-sheet/src/chart/world.bin

元のデータ: Natural Earth 5.1.1（パブリック ドメイン）
https://naciscdn.org/naturalearth/50m/cultural/ne_50m_admin_0_countries.zip
SHA-256: 5fed433373581fa648920435f937d95f2d3c0200e067409c6478dcdf1b853139

形式（deflate で縮める）: 国の数 u16、国ごとに [番号・名前を | で区切った UTF-8（長さ u16）、輪の数 u16、
輪ごとに点の数と、前の点との差（1/100 度。ジグザグの可変長）]。
"""
import struct
import sys
import zipfile
import zlib

NAMES = ("ADM0_A3", "ISO_A3_EH", "ISO_A2_EH", "ADMIN", "NAME", "NAME_LONG", "NAME_EN", "FORMAL_EN", "NAME_JA")


def rows(b):
    count, head, size = struct.unpack("<IHH", b[4:12])
    fields, p = [], 32
    while b[p] != 13:
        fields.append((b[p : p + 11].split(b"\0")[0].decode(), b[p + 16]))
        p += 32
    for i in range(count):
        q, d = head + i * size + 1, {}
        for name, n in fields:
            d[name] = b[q : q + n].decode("utf-8", "replace").strip(" \0")
            q += n
        yield d


def shapes(b):
    p = 100
    while p < len(b):
        n = struct.unpack(">I", b[p + 4 : p + 8])[0] * 2
        r = b[p + 8 : p + 8 + n]
        p += 8 + n
        parts, points = struct.unpack("<II", r[36:44])
        start = list(struct.unpack(f"<{parts}I", r[44 : 44 + 4 * parts])) + [points]
        xy = struct.unpack(f"<{points * 2}d", r[44 + 4 * parts :])
        yield [[(xy[2 * i], xy[2 * i + 1]) for i in range(a, z)] for a, z in zip(start, start[1:])]


def varint(v, out):
    v = v << 1 if v >= 0 else (-v << 1) - 1
    while v >= 128:
        out.append(v & 127 | 128)
        v >>= 7
    out.append(v)


def pack(ring, out):
    p = []
    for q in ((round(x * 100), round(y * 100)) for x, y in ring):
        if not p or p[-1] != q:
            p.append(q)
    if p[0] == p[-1]:
        p.pop()
    # 穴（反時計回り）は、中の国を上に描くので要らない
    area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(p, p[1:] + p[:1]))
    if len(p) < 3 or area >= 0:
        return False
    varint(len(p), out)
    x = y = 0
    for q in p:
        varint(q[0] - x, out)
        varint(q[1] - y, out)
        x, y = q
    return True


def main():
    z = zipfile.ZipFile(sys.argv[1])
    get = lambda ext: z.read(next(n for n in z.namelist() if n.endswith(ext)))
    out, count, points = bytearray(), 0, 0
    for d, rings in zip(rows(get(".dbf")), shapes(get(".shp"))):
        if d["ADM0_A3"] == "ATA":
            continue  # 南極は、世界全体の図を小さくするので入れない
        names = []
        for k in NAMES:
            if d[k] and d[k] != "-99" and d[k] not in names:
                names.append(d[k])
        body, n = bytearray(), 0
        for r in rings:
            n += pack(r, body)
        text = "|".join(names).encode()
        out += struct.pack("<H", len(text)) + text + struct.pack("<H", n) + body
        count += 1
        print(d["NAME_JA"], end=" ")
        points += n
    c = zlib.compressobj(9, zlib.DEFLATED, -15)
    data = c.compress(struct.pack("<H", count) + bytes(out)) + c.flush()
    open(sys.argv[2], "wb").write(data)
    print(f"\n{count} か国、輪 {points}、{len(out)} → {len(data)} バイト")


main()
