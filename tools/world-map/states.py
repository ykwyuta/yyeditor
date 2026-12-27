"""yysheet の地図グラフに使う、都道府県・州の形のファイル（states.bin）を作る。

    python -I states.py ne_10m_admin_1_states_provinces.zip ../../crates/yy-sheet/src/chart/states.bin

元のデータ: Natural Earth 5.1.1（パブリック ドメイン）
https://naciscdn.org/naturalearth/10m/cultural/ne_10m_admin_1_states_provinces.zip
SHA-256: efc59726337323058f9446210adc96673179cd344e053666ee3d28cb58ba2b05

隣り合う所の境が同じ線になるように、境を共有する線に分けてから点を減らす。

形式: 目次の長さ u32、目次（deflate）、国ごとの形（それぞれ deflate）。
目次: 国の数 u16、国ごとに [番号（長さ u8）、1 目盛りの度 f32、形の長さ u32、場所の数 u16、
場所ごとに番号・名前を | で区切った UTF-8（長さ u16）]。
形: 場所ごとに輪の数 u16、輪ごとに点の数と、前の点との差（ジグザグの可変長）。
"""
import os
import re
import struct
import sys
import unicodedata
import zipfile
import zlib
from collections import Counter, defaultdict

NAMES = ("iso_3166_2", "name", "name_en", "name_ja", "woe_name", "gn_name", "abbrev")
# 2 文字の略号を書く国
SHORT = ("USA", "CAN", "AUS", "BRA", "DEU")
# 同じ国の、より大きい分け方（名前は、もとのデータ・英語・日本語）
GROUPS = {
    "FRA": ("region", """
Auvergne-Rhône-Alpes|オーヴェルニュ＝ローヌ＝アルプ|オーベルニュ・ローヌ・アルプ
Bourgogne-Franche-Comté|ブルゴーニュ＝フランシュ＝コンテ|ブルゴーニュ・フランシュ・コンテ
Bretagne|Brittany|ブルターニュ
Centre-Val de Loire|サントル＝ヴァル・ド・ロワール|サントル・バル・ド・ロワール
Corse|Corsica|コルシカ|コルス
Grand Est|グラン・テスト
Hauts-de-France|オー＝ド＝フランス
Île-de-France|イル＝ド＝フランス
Normandie|Normandy|ノルマンディー
Nouvelle-Aquitaine|ヌーヴェル＝アキテーヌ|ヌーベル・アキテーヌ
Occitanie|Occitania|オクシタニー
Pays de la Loire|ペイ・ド・ラ・ロワール
Provence-Alpes-Côte-d'Azur|Provence-Alpes-Côte d'Azur|プロヴァンス＝アルプ＝コート・ダジュール|プロバンス・アルプ・コートダジュール
"""),
    "ITA": ("region", """
Abruzzo|アブルッツォ
Apulia|Puglia|プーリア
Basilicata|バジリカータ
Calabria|カラブリア
Campania|カンパニア
Emilia-Romagna|エミリア＝ロマーニャ
Friuli-Venezia Giulia|フリウリ＝ヴェネツィア・ジュリア|フリウリ・ベネチア・ジュリア
Lazio|ラツィオ
Liguria|リグーリア
Lombardia|Lombardy|ロンバルディア
Marche|マルケ
Molise|モリーゼ
Piemonte|Piedmont|ピエモンテ
Sardegna|Sardinia|サルデーニャ
Sicily|Sicilia|シチリア
Toscana|Tuscany|トスカーナ
Trentino-Alto Adige|トレンティーノ＝アルト・アディジェ
Umbria|ウンブリア
Valle d'Aosta|Aosta Valley|ヴァッレ・ダオスタ
Veneto|ヴェネト|ベネト
"""),
    "ESP": ("region", """
Andalucía|Andalusia|アンダルシア
Aragón|アラゴン
Asturias|アストゥリアス
Canary Is.|Canary Islands|Canarias|カナリア諸島
Cantabria|カンタブリア
Castilla y León|Castile and León|カスティーリャ・イ・レオン
Castilla-La Mancha|Castile-La Mancha|カスティーリャ＝ラ・マンチャ
Cataluña|Catalonia|カタルーニャ
Extremadura|エストレマドゥーラ
Foral de Navarra|Navarra|Navarre|ナバラ
Galicia|ガリシア
Islas Baleares|Balearic Islands|Baleares|バレアレス諸島
La Rioja|ラ・リオハ
Madrid|Community of Madrid|マドリード
Murcia|Region of Murcia|ムルシア
País Vasco|Basque Country|バスク
Valenciana|Valencian Community|Valencia|バレンシア
Ceuta|セウタ
Melilla|メリリャ
"""),
    "GBR": ("geonunit", """
England|イングランド
Scotland|スコットランド
Wales|ウェールズ
Northern Ireland|北アイルランド
"""),
}
TAIL_JA = re.compile(r"(?<=.{2})(特別行政区|特別自治道|特別自治市|自治州|自治区|自由州|準州|連邦直轄区|連邦直轄領|特別地域|特別市|広域市|直轄市|都|府|県|州|省|道|市|区)$")
TAIL_EN = re.compile(r" (Prefecture|Province|State|Region|County|Department|Governorate|District|Oblast|Krai|Canton|-?do|-?ken|-?fu|-?to)$", re.I)


def lib(path):
    """generate.py と同じ読み方・書き方"""
    here = {}
    exec(open(path, encoding="utf8").read().split("def pack(")[0], here)
    return here


def names_of(d, a3):
    out = []

    def add(t):
        t = unicodedata.normalize("NFC", t).strip()
        ok = t and not re.search(r"[\x00-\x1f\x7f-\xbf|]", t)
        if ok and len(t.encode()) < 100 and t not in out:
            out.append(t)

    for k in NAMES:
        add(d[k])
    for t in re.split(r"[|]", d["name_alt"]):
        # ほかの所と同じ名前になりやすい古い呼び名は、2 文字の略号だけにする
        if a3 in SHORT and len(t) == 2:
            add(t)
    if a3 in SHORT:
        add(d["postal"])
    if d["iso_3166_2"][:3] == "CN-" or a3 in ("JPN", "TWN", "KOR"):
        add(d["name_local"].split("|")[0])
    for t in list(out)[1:]:
        if t != "北海道":
            add(TAIL_JA.sub("", t))
        add(TAIL_EN.sub("", t))
    for t in list(out)[1:]:
        # 記号の付かない書き方
        if t.isascii() or re.search(r"[\u3000-\uffff]", t):
            continue
        s = unicodedata.normalize("NFKD", t)
        add("".join(c for c in s if not unicodedata.combining(c)))
    return out


def distinct(all_):
    """番号と主な名前のほかは、同じ国の 2 か所以上に合う名前を省く（「新竹」は新竹市か新竹県か決められない）。"""
    count = Counter(n.casefold() for l in all_ for n in {x.casefold() for x in l})
    main = {l[1].casefold() for l in all_ if len(l) > 1}
    keep = lambda l, i, n: i < 2 or count[n.casefold()] == 1 or (n.casefold() in main and n.casefold() == l[1].casefold())
    return [[n for i, n in enumerate(l) if keep(l, i, n)] for l in all_]


def area2(r):
    return sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(r, r[1:] + r[:1]))


def thin(line, tol):
    """端を残して点を減らす（Douglas-Peucker）。"""
    keep, todo = {0, len(line) - 1}, [(0, len(line) - 1)]
    while todo:
        a, b = todo.pop()
        if b - a < 2:
            continue
        (x0, y0), (x1, y1) = line[a], line[b]
        dx, dy = x1 - x0, y1 - y0
        n = dx * dx + dy * dy
        best, at = tol * tol, None
        for i in range(a + 1, b):
            px, py = line[i][0] - x0, line[i][1] - y0
            t = min(max((px * dx + py * dy) / n, 0), 1) if n else 0
            q = (px - t * dx) ** 2 + (py - t * dy) ** 2
            if q > best:
                best, at = q, i
        if at is not None:
            keep.add(at)
            todo += [(a, at), (at, b)]
    return [line[i] for i in sorted(keep)]


def extent(shapes):
    """本土の大きさ（一番広い輪と、その近くの輪）。"""
    boxes = []
    for r in (r for s in shapes for r in s):
        xs, ys = [p[0] for p in r], [p[1] for p in r]
        boxes.append((min(xs), min(ys), max(xs), max(ys)))
    m = max(boxes, key=lambda b: (b[2] - b[0]) * (b[3] - b[1]))
    near = [b for b in boxes if b[0] < m[2] + 5 and b[2] > m[0] - 5 and b[1] < m[3] + 5 and b[3] > m[1] - 5]
    return max(max(b[2] for b in near) - min(b[0] for b in near), max(b[3] for b in near) - min(b[1] for b in near))


def merge(shapes, groups):
    """同じ組の中の境を消す。"""
    out = []
    for g in groups:
        edges = defaultdict(list)
        for i in g:
            for r in shapes[i]:
                for a, b in zip(r, r[1:] + r[:1]):
                    if a in edges.get(b, ()):
                        edges[b].remove(a)
                    else:
                        edges[a].append(b)
        rings = []
        for a in list(edges):
            while edges[a]:
                r, p = [a], edges[a].pop()
                while p != a and edges.get(p):
                    r.append(p)
                    p = edges[p].pop()
                if p == a and len(r) > 2:
                    rings.append(r)
        out.append(rings)
    return out


def simplify(shapes, tol):
    near = defaultdict(set)
    for r in (r for s in shapes for r in s):
        for a, b in zip(r, r[1:] + r[:1]):
            near[a].add(b)
            near[b].add(a)
    # 3 本以上の線が集まる点で切る
    knots = {p for p, n in near.items() if len(n) > 2}
    done, out = {}, []
    for s in shapes:
        rings = []
        for r in s:
            start = next((i for i, p in enumerate(r) if p in knots), None)
            if start is None:
                # 島や、1 つの国に囲まれた所: 向きによらない 2 点で切る
                a = min(range(len(r)), key=lambda i: r[i])
                b = max(range(len(r)), key=lambda i: r[i])
                cut, start = {r[a], r[b]}, a
            else:
                cut = knots
            r = r[start:] + r[:start] + [r[start]]
            new, line = [], [r[0]]
            for p in r[1:]:
                line.append(p)
                if p in cut:
                    back = (line[-1], line[-2]) < (line[0], line[1])
                    key = tuple(line[::-1] if back else line)
                    if key not in done:
                        done[key] = thin(key, tol)
                    new += (done[key][::-1] if back else done[key])[:-1]
                    line = [p]
            rings.append(new)
        out.append(rings)
    return out


def main():
    g = lib(os.path.join(os.path.dirname(os.path.abspath(__file__)), "generate.py"))
    varint = g["varint"]
    z = zipfile.ZipFile(sys.argv[1])
    get = lambda ext: z.read(next(n for n in z.namelist() if n.endswith(ext)))
    lands = defaultdict(list)
    for d, rings in zip(g["rows"](get(".dbf")), g["shapes"](get(".shp"))):
        if d["adm0_a3"] != "ATA":
            lands[d["adm0_a3"]].append((d, rings))
    sets = []
    for a3, list_ in lands.items():
        # 180 度をまたぐ国は、つながるようにずらす
        xs = [p[0] for _, s in list_ for r in s for p in r]
        if min(xs) < -170 and max(xs) > 170:
            east = sum(x > 0 for x in xs) * 2 > len(xs)
            move = (lambda x: x + 360 if x < -20 else x) if east else (lambda x: x - 360 if x > 20 else x)
        else:
            move = lambda x: x
        shapes = [[[(round(move(x), 5), round(y, 5)) for x, y in r] for r in s] for _, s in list_]
        size = extent(shapes)
        unit = max(size / 6000, 0.0001)
        cut = []
        for s in shapes:
            rings = []
            for r in s:
                q = []
                for x, y in r:
                    p = (round(x / unit), round(y / unit))
                    if not q or q[-1] != p:
                        q.append(p)
                while len(q) > 1 and q[0] == q[-1]:
                    q.pop()
                if len(q) > 2:
                    rings.append(q)
            cut.append(rings)
        names = distinct([names_of(d, a3) for d, _ in list_])
        if len(list_) > 1:
            sets.append((a3, unit, names, cut))
        if a3 in GROUPS:
            key, text = GROUPS[a3]
            rows = [l.split("|") for l in text.strip().splitlines()]
            seen = {d[key] for d, _ in list_}
            print(a3, "使わない分け方:", seen - {r[0] for r in rows}, "ない:", {r[0] for r in rows} - seen)
            at = [[i for i, (d, _) in enumerate(list_) if d[key] == r[0]] for r in rows]
            sets.append((a3 + "+", unit, [[f"{a3}+{i}", *r] for i, r in enumerate(rows)], merge(cut, at)))
    order = ["JPN", "USA", "FRA+", "ITA+", "ESP+", "GBR+"]
    sets.sort(key=lambda s: (order.index(s[0]) if s[0] in order else 9, s[0]))
    index, blocks, points = bytearray(struct.pack("<H", len(sets))), bytearray(), 0
    for a3, unit, names, shapes in sets:
        body = bytearray()
        for s in simplify(shapes, 2.0):
            # 見分けられない小さい島は省く。穴（反時計回り）は、中の所を上に描くので要らない
            rings = sorted((r for r in s if len(r) > 2 and area2(r) < 0), key=area2)
            rings = [r for i, r in enumerate(rings) if i == 0 or area2(r) < -24]
            body += struct.pack("<H", len(rings))
            for r in rings:
                varint(len(r), body)
                x = y = 0
                for p in r:
                    varint(p[0] - x, body)
                    varint(p[1] - y, body)
                    x, y = p
                points += len(r)
        block = deflate(bytes(body))
        index += bytes([len(a3)]) + a3.encode() + struct.pack("<fIH", unit, len(block), len(names))
        for n in names:
            t = "|".join(n).encode()
            index += struct.pack("<H", len(t)) + t
        blocks += block
    head = deflate(bytes(index))
    data = struct.pack("<I", len(head)) + head + blocks
    open(sys.argv[2], "wb").write(data)
    print(f"{len(sets)} 組、{sum(len(s[2]) for s in sets)} か所、点 {points}、目次 {len(head)}、全体 {len(data)} バイト")


def deflate(b):
    c = zlib.compressobj(9, zlib.DEFLATED, -15)
    return c.compress(b) + c.flush()


main()
