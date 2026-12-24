use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, Mutex};

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
/// Windows DIBV5 with straight-alpha BGRA, for image paste into other applications.
pub fn png_dib(png: &[u8]) -> Result<Vec<u8>> {
    let image = tiny_skia::Pixmap::decode_png(png).map_err(|e| e.to_string())?;
    let w = image.width();
    let h = image.height();
    check_size(w, h)?;
    let mut data = vec![0u8; 124];
    data[0..4].copy_from_slice(&124u32.to_le_bytes());
    data[4..8].copy_from_slice(&(w as i32).to_le_bytes());
    data[8..12].copy_from_slice(&(-(h as i32)).to_le_bytes());
    data[12..14].copy_from_slice(&1u16.to_le_bytes());
    data[14..16].copy_from_slice(&32u16.to_le_bytes());
    data[16..20].copy_from_slice(&3u32.to_le_bytes());
    data[20..24].copy_from_slice(&(w * h * 4).to_le_bytes());
    for (i, mask) in [
        0x00ff0000u32,
        0x0000ff00,
        0x000000ff,
        0xff000000,
        0x73524742,
    ]
    .into_iter()
    .enumerate()
    {
        data[40 + i * 4..44 + i * 4].copy_from_slice(&mask.to_le_bytes());
    }
    for px in image.data().chunks_exact(4) {
        let a = u32::from(px[3]);
        let straight = |v: u8| {
            (u32::from(v) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8
        };
        data.extend_from_slice(&[straight(px[2]), straight(px[1]), straight(px[0]), px[3]]);
    }
    Ok(data)
}
fn color(c: u32) -> String {
    format!("#{:06x}", c & 0xffffff)
}
pub(crate) fn png_asset_svg(bytes: &[u8], w: u32, h: u32) -> String {
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><image width='{w}' height='{h}' href='data:image/png;base64,{}'/></svg>",
        STANDARD.encode(bytes)
    )
}
/// A bare full-size bitmap, including the normalized SVG written for imported PNGs.
fn bitmap_href(svg: &str) -> Option<(&str, f64, f64)> {
    if !svg.contains("data:image/png;") && !svg.contains("data:image/jpeg;") {
        return None;
    }
    let xml = roxmltree::Document::parse(svg).ok()?;
    let root = xml.root_element();
    if !root.has_tag_name(("http://www.w3.org/2000/svg", "svg"))
        || root
            .attributes()
            .any(|a| !matches!(a.name(), "width" | "height"))
    {
        return None;
    }
    let mut children = root.children().filter(|n| {
        n.is_element()
            && !(n.has_tag_name("defs")
                && n.attributes().len() == 0
                && !n.children().any(|c| c.is_element()))
    });
    let mut image = children.next()?;
    if children.next().is_some() {
        return None;
    }
    while image.has_tag_name("g") && image.attributes().len() == 0 {
        let mut children = image.children().filter(|n| n.is_element());
        image = children.next()?;
        if children.next().is_some() {
            return None;
        }
    }
    if !image.has_tag_name(("http://www.w3.org/2000/svg", "image"))
        || image
            .attributes()
            .any(|a| !matches!(a.name(), "width" | "height" | "href"))
        || root.attribute("width")? != image.attribute("width")?
        || root.attribute("height")? != image.attribute("height")?
    {
        return None;
    }
    let url = image
        .attribute_node("href")
        .or_else(|| image.attribute_node(("http://www.w3.org/1999/xlink", "href")))?;
    let href = &svg[url.range_value()];
    let data = href
        .strip_prefix("data:image/png;base64,")
        .or_else(|| href.strip_prefix("data:image/jpeg;base64,"))?;
    let width = root.attribute("width")?.parse::<f64>().ok()?;
    let height = root.attribute("height")?.parse::<f64>().ok()?;
    (width.is_finite()
        && width > 0.
        && height.is_finite()
        && height > 0.
        && data.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || matches!(b, b'+' | b'/' | b'=')
        }))
    .then_some((href, width, height))
}

pub(crate) fn icon_image(n: &Node, asset: &Asset, rect: Rect) -> String {
    let bitmap = bitmap_href(&asset.svg);
    let href = bitmap.map_or_else(
        || {
            format!(
                "data:image/svg+xml;base64,{}",
                STANDARD.encode(crate::tint::icon_svg(n, asset).as_bytes())
            )
            .into()
        },
        |(href, _, _)| std::borrow::Cow::Borrowed(href),
    );
    let rect = bitmap.map_or(rect, |(_, width, height)| {
        let scale = (rect.w / width).min(rect.h / height);
        let (w, h) = (width * scale, height * scale);
        Rect {
            x: rect.x + (rect.w - w) / 2.,
            y: rect.y + (rect.h - h) / 2.,
            w,
            h,
        }
    });
    let image = format!(
        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid meet\" href=\"{href}\"/>",
        rect.x, rect.y, rect.w, rect.h
    );
    match (bitmap, n.icon_color) {
        (Some(_), Some(color)) => {
            crate::tint::color_filter(&format!("yy-icon-tint-{}", n.id), color, &image)
        }
        _ => image,
    }
}
pub fn validate_svg(svg: &str) -> Result<()> {
    if svg.len() > 8 * 1024 * 1024 {
        return Err("SVG は 8 MiB までです".into());
    }
    let xml = roxmltree::Document::parse(svg).map_err(|e| e.to_string())?;
    if xml.root_element().tag_name().name() != "svg" {
        return Err("SVG ではありません".into());
    }
    if xml.descendants().count() > 100_000 {
        return Err("SVG の要素数が多すぎます".into());
    }
    for n in xml.descendants().filter(|n| n.is_element()) {
        if matches!(
            n.tag_name().name(),
            "script" | "foreignObject" | "animate" | "animateTransform" | "set"
        ) {
            return Err("動的な SVG は使用できません".into());
        }
        for a in n.attributes() {
            let v = a.value().trim();
            if a.name().starts_with("on")
                || a.name() == "href"
                    && !(v.starts_with('#')
                        || v.starts_with("data:image/png;base64,")
                        || v.starts_with("data:image/jpeg;base64,"))
            {
                return Err("SVG の外部参照・イベントは使用できません".into());
            }
        }
        let text = n.text().unwrap_or("");
        if text.contains("@import") || text.contains("url(http") || text.contains("url(file:") {
            return Err("SVG の外部スタイルは使用できません".into());
        }
    }
    Ok(())
}
#[derive(Clone)]
pub struct Renderer {
    fonts: Arc<usvg::fontdb::Database>,
    cache: Arc<Mutex<Option<Prepared>>>,
    parts: Arc<Mutex<Parts>>,
    last: Arc<Mutex<Option<LastFrame>>>,
    /// 素材と色ごとの解析済み SVG。
    symbols: Arc<Mutex<Symbols>>,
    /// 図形ごとの前回の SVG（変わっていない図形は作り直さない）
    memo: Arc<Mutex<Memo>>,
    /// 字体にない文字ごとに選んだ代わりの字体
    fallback: Arc<Mutex<Fallback>>,
    /// 断片ごとに描いた画像
    sprites: Arc<Mutex<Sprites>>,
}
/// 図形・線ごとの前回の SVG（変わっていないものは作り直さない）。
#[derive(Default)]
struct Memo {
    /// 変わり得ない線の経路を使い回す経路計算
    routing: router::Incremental,
    nodes: std::collections::HashMap<Id, NodeMemo>,
    lines: std::collections::HashMap<Id, LineMemo>,
}
/// 線の SVG と文字の SVG、作ったときの線・経路・アーチ・字体。
struct LineMemo {
    connector: Connector,
    route: router::Route,
    bridges: Vec<(usize, Vec<f64>)>,
    family: String,
    line: String,
    text: Vec<(String, Point)>,
}
/// 図形の SVG と、作ったときの図形（左上を原点にしたもの）・字体・素材。
struct NodeMemo {
    node: Node,
    family: String,
    asset: Option<String>,
    svg: String,
}
/// 素材 ID とアイコンの色ごとの解析済み SVG。
type Symbols = std::collections::HashMap<(Id, Option<u32>), CachedSymbol>;
/// 文書の描く順に並べた断片の SVG。図形は自分の左上、線の文字は中ほどの点を原点に書き、
/// `offset` の位置へずらして描く。動かしただけの図形は同じ文字列になり、解析結果を使い回せる。
pub(crate) struct Fragment {
    svg: String,
    offset: Point,
}
/// 解析した断片と、描く位置のずれ。
#[derive(Clone)]
struct Piece {
    tree: Arc<usvg::Tree>,
    offset: Point,
}
impl Piece {
    fn transform(&self, base: tiny_skia::Transform) -> tiny_skia::Transform {
        base.pre_translate(self.offset.x as f32, self.offset.y as f32)
    }
    /// 前回と同じ断片か（解析結果と位置が同じ）
    fn key(&self) -> (usize, u64, u64) {
        (
            Arc::as_ptr(&self.tree) as usize,
            self.offset.x.to_bits(),
            self.offset.y.to_bits(),
        )
    }
    fn screen_bounds(&self, base: tiny_skia::Transform) -> Option<tiny_skia::Rect> {
        screen_bounds(&self.tree, self.transform(base))
    }
}
struct CachedSymbol {
    source: String,
    tree: Arc<usvg::Tree>,
    raster: Option<((u64, u32, u32), tiny_skia::Pixmap)>,
}
struct Prepared {
    doc: Document,
    layers: Vec<Piece>,
}
/// 背景なしで描いた前回の画像（選択表示の前）。倍率・大きさが同じなら、変わった図形・線の範囲と
/// 表示の移動で新しく見えた帯だけを描き直す。
struct LastFrame {
    bounds: Rect,
    scale: f64,
    layers: Vec<Piece>,
    pixmap: tiny_skia::Pixmap,
}
/// 断片の SVG 文字列ごとの解析結果。編集で変わった図形・線だけを解析し直す。
#[derive(Default)]
struct Parts {
    trees: std::collections::HashMap<String, (Arc<usvg::Tree>, u64)>,
    /// 何回目の描画で使ったか（古いものから捨てる）
    clock: u64,
}
/// 断片ごとに描いた画像。図形を整数の画素だけ動かしたときは、描き直さずに重ねるだけにする。
/// 断片・倍率・回転と、位置の画素未満の端数が同じなら同じ画像になる。
#[derive(Default)]
struct Sprites {
    images: std::collections::HashMap<SpriteKey, Sprite>,
    /// 一度だけ描いた断片。二度目に画像を作る（拡大・縮小の途中のように一度しか使わない
    /// 倍率で画像を作らないため）
    seen: std::collections::HashSet<SpriteKey>,
    /// 覚えない断片を描く作業領域
    spare: Vec<u8>,
    bytes: usize,
    clock: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SpriteKey {
    tree: usize,
    /// 変換の拡大・傾きと、移動の画素未満の端数
    transform: [u32; 6],
    /// 分けて描く大きな断片の、何番目の升目か（分けないなら None）
    tile: Option<(i32, i32)>,
}
struct Sprite {
    /// 同じ断片を指していることを保つ（アドレスの再利用を防ぐ）
    _tree: Arc<usvg::Tree>,
    image: tiny_skia::Pixmap,
    used: u64,
}
impl Sprites {
    /// 一枚の画像にする断片の大きさの上限（画素）。大きな断片（長い線・容器など）は升目に分ける
    const MAX_PIXELS: f32 = 512. * 512.;
    /// 大きな断片を分ける升目の一辺（画素）
    const TILE: i32 = 256;
    /// 覚えておく画像の合計（バイト）
    const BUDGET: usize = 96 << 20;
    /// 断片の画像を（なければ作って）、`clip` の範囲だけに重ねる。`clip` は互いに重ならないこと。
    /// 画像は断片の左上から決めた範囲に描くので、表示範囲の端に掛かっていても、表示を画素単位で
    /// 移動した前後で同じ画素になる（tiny-skia は画像の端で切った図形を少し違う形に塗る）。
    fn draw(
        &mut self,
        piece: &Piece,
        transform: tiny_skia::Transform,
        clip: &[tiny_skia::IntRect],
        pixmap: &mut tiny_skia::Pixmap,
    ) {
        // 移動の端数は 1/256 画素にそろえる（遠くの図形では f32 の誤差で毎回変わるため）
        let whole = |v: f32| ((v * 256.).round() / 256.).floor();
        let (fx, fy) = (whole(transform.tx), whole(transform.ty));
        let part = |v: f32, floor: f32| (v * 256.).round() / 256. - floor;
        let local = tiny_skia::Transform {
            tx: part(transform.tx, fx),
            ty: part(transform.ty, fy),
            ..transform
        };
        let at = (fx as i32, fy as i32);
        let Some(bounds) = screen_bounds(&piece.tree, local) else {
            return;
        };
        let mut key = SpriteKey {
            tree: Arc::as_ptr(&piece.tree) as usize,
            transform: [
                local.sx.to_bits(),
                local.kx.to_bits(),
                local.ky.to_bits(),
                local.sy.to_bits(),
                local.tx.to_bits(),
                local.ty.to_bits(),
            ],
            tile: None,
        };
        if bounds.width() * bounds.height() <= Self::MAX_PIXELS {
            if let Some(area) = padded(bounds) {
                self.draw_area(piece, key, local, area, at, clip, pixmap);
            }
            return;
        }
        // 塗る範囲に掛かる升目だけを、その範囲に切り詰めて描く（長い線の画像を細く保つ）
        let parts: Vec<_> = screen_parts(&piece.tree, local)
            .into_iter()
            .filter_map(padded)
            .collect();
        let Some(seen) = (clip.iter())
            .filter_map(|c| {
                tiny_skia::IntRect::from_ltrb(
                    c.left() - at.0,
                    c.top() - at.1,
                    c.right() - at.0,
                    c.bottom() - at.1,
                )
            })
            .reduce(union)
            .and_then(|c| intersect(&c, &padded(bounds)?))
        else {
            return;
        };
        let tile = |v: i32| v.div_euclid(Self::TILE);
        for row in tile(seen.top())..=tile(seen.bottom() - 1) {
            for col in tile(seen.left())..=tile(seen.right() - 1) {
                let (x, y) = (col * Self::TILE, row * Self::TILE);
                let area =
                    tiny_skia::IntRect::from_xywh(x, y, Self::TILE as u32, Self::TILE as u32)
                        .and_then(|cell| {
                            (parts.iter())
                                .filter_map(|p| intersect(p, &cell))
                                .reduce(union)
                        });
                if let Some(area) = area {
                    key.tile = Some((col, row));
                    self.draw_area(piece, key, local, area, at, clip, pixmap);
                }
            }
        }
    }
    /// 断片の `area` の部分（`at` から見た位置）を重ねる。
    #[expect(clippy::too_many_arguments)]
    fn draw_area(
        &mut self,
        piece: &Piece,
        key: SpriteKey,
        local: tiny_skia::Transform,
        area: tiny_skia::IntRect,
        at: (i32, i32),
        clip: &[tiny_skia::IntRect],
        pixmap: &mut tiny_skia::Pixmap,
    ) {
        let at = (at.0 + area.left(), at.1 + area.top());
        let size = (area.width(), area.height());
        let Some(place) = tiny_skia::IntRect::from_xywh(at.0, at.1, size.0, size.1) else {
            return;
        };
        let mut clip = clip.iter().filter(|c| intersect(c, &place).is_some());
        let Some(first) = clip.next() else {
            return;
        };
        let clip = std::iter::once(first).chain(clip);
        let local = local.post_translate(-area.left() as f32, -area.top() as f32);
        let clock = self.clock;
        if !self.images.contains_key(&key) {
            if self.seen.len() > 100_000 {
                self.seen.clear();
            }
            if self.seen.insert(key) {
                // 初めての断片（拡大・縮小の途中など一度しか使わないことが多い）は覚えずに、
                // 使い回す作業領域へ同じように描いて重ねる（覚えた画像と同じ画素になる）
                let len = size.0 as usize * size.1 as usize * 4;
                if self.spare.len() < len {
                    self.spare.resize(len, 0);
                }
                let area = &mut self.spare[..len];
                area.fill(0);
                let Some(mut image) = tiny_skia::PixmapMut::from_bytes(area, size.0, size.1) else {
                    return;
                };
                render_visible(
                    piece.tree.root(),
                    local,
                    tiny_skia::Transform::identity(),
                    &mut image,
                );
                for c in clip {
                    blend_within(&self.spare[..len], size, at, &mut pixmap.as_mut(), c);
                }
                return;
            }
            let Some(mut image) = tiny_skia::Pixmap::new(size.0, size.1) else {
                return;
            };
            render_visible(
                piece.tree.root(),
                local,
                tiny_skia::Transform::identity(),
                &mut image.as_mut(),
            );
            self.seen.remove(&key);
            self.bytes += image.data().len();
            self.images.insert(
                key,
                Sprite {
                    _tree: piece.tree.clone(),
                    image,
                    used: clock,
                },
            );
            self.evict();
        }
        let Some(sprite) = self.images.get_mut(&key) else {
            return;
        };
        sprite.used = clock;
        for c in clip {
            blend_within(sprite.image.data(), size, at, &mut pixmap.as_mut(), c);
        }
    }
    /// 合計が上限を超えたら、長く使っていない画像から捨てる（今回の描画で使ったものは残す）。
    fn evict(&mut self) {
        if self.bytes <= Self::BUDGET {
            return;
        }
        let mut order: Vec<_> = self
            .images
            .iter()
            .filter(|(_, s)| s.used < self.clock)
            .map(|(k, s)| (s.used, *k))
            .collect();
        order.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in order {
            if self.bytes <= Self::BUDGET * 3 / 4 {
                break;
            }
            if let Some(s) = self.images.remove(&key) {
                self.bytes -= s.image.data().len();
            }
        }
    }
}
/// 乗算済みの画像を `at` の位置に重ねる（source-over）。画像の外は切り捨てる。
fn blend_over(data: &[u8], size: (u32, u32), at: (i32, i32), dst: &mut tiny_skia::PixmapMut<'_>) {
    if let Some(all) = tiny_skia::IntRect::from_xywh(0, 0, dst.width(), dst.height()) {
        blend_within(data, size, at, dst, &all);
    }
}
/// `blend_over` を `clip` の範囲だけに行う。
fn blend_within(
    data: &[u8],
    size: (u32, u32),
    at: (i32, i32),
    dst: &mut tiny_skia::PixmapMut<'_>,
    clip: &tiny_skia::IntRect,
) {
    let (sw, sh) = (size.0 as i32, size.1 as i32);
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let x0 = at.0.max(clip.left()).max(0);
    let x1 = (at.0 + sw).min(clip.right()).min(dw);
    let y0 = at.1.max(clip.top()).max(0);
    let y1 = (at.1 + sh).min(clip.bottom()).min(dh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let out = dst.data_mut();
    for y in y0..y1 {
        let s_row = ((y - at.1) * sw + (x0 - at.0)) as usize * 4;
        let d_row = (y * dw + x0) as usize * 4;
        let n = (x1 - x0) as usize * 4;
        let s = &data[s_row..s_row + n];
        let d = &mut out[d_row..d_row + n];
        // 図形の中と外は同じ濃さの画素が続くので、8 画素ずつまとめて写すか飛ばす
        const RUN: usize = 32;
        for (s, d) in s.chunks(RUN).zip(d.chunks_mut(RUN)) {
            let (all, any) =
                (s.chunks_exact(4)).fold((255, 0), |(all, any), p| (all & p[3], any | p[3]));
            if any == 0 {
                continue;
            }
            if all == 255 {
                d.copy_from_slice(s);
                continue;
            }
            for (s, d) in s.chunks_exact(4).zip(d.chunks_exact_mut(4)) {
                blend_pixel(s, d);
            }
        }
    }
}
/// 乗算済みの 1 画素を重ねる。
#[inline(always)]
fn blend_pixel(s: &[u8], d: &mut [u8]) {
    let a = s[3];
    if a == 0 {
        return;
    }
    if a == 255 {
        d.copy_from_slice(s);
        return;
    }
    let inv = 255 - a;
    for i in 0..4 {
        d[i] = s[i].saturating_add(scaled(d[i], inv));
    }
}
/// `v × by ÷ 255`（四捨五入）。
#[inline(always)]
fn scaled(v: u8, by: u8) -> u8 {
    let v = u16::from(v) * u16::from(by) + 128;
    ((v + (v >> 8)) >> 8) as u8
}
/// 縁のぼかし分を足して画素の境目にそろえた範囲。
fn padded(r: tiny_skia::Rect) -> Option<tiny_skia::IntRect> {
    tiny_skia::IntRect::from_ltrb(
        r.left().floor() as i32 - 2,
        r.top().floor() as i32 - 2,
        r.right().ceil() as i32 + 2,
        r.bottom().ceil() as i32 + 2,
    )
}
fn intersect(a: &tiny_skia::IntRect, b: &tiny_skia::IntRect) -> Option<tiny_skia::IntRect> {
    tiny_skia::IntRect::from_ltrb(
        a.left().max(b.left()),
        a.top().max(b.top()),
        a.right().min(b.right()),
        a.bottom().min(b.bottom()),
    )
}
/// 両方を囲む範囲。
fn union(a: tiny_skia::IntRect, b: tiny_skia::IntRect) -> tiny_skia::IntRect {
    tiny_skia::IntRect::from_ltrb(
        a.left().min(b.left()),
        a.top().min(b.top()),
        a.right().max(b.right()),
        a.bottom().max(b.bottom()),
    )
    .unwrap_or(a)
}
/// 字体にない文字の代わりの字体の選び方の記録。
#[derive(Default)]
struct Fallback {
    /// 選んだ字体をメモリに読み込んだ後の字体の集まり（なければ最初の集まり）
    fonts: Option<Arc<usvg::fontdb::Database>>,
    /// 文字と使用済みの字体ごとに選んだ字体
    chosen: std::collections::HashMap<(char, Vec<usvg::fontdb::ID>), Option<usvg::fontdb::ID>>,
    /// ファイルの字体と、メモリに読み込んだ同じ字体
    resident: std::collections::HashMap<usvg::fontdb::ID, usvg::fontdb::ID>,
}
impl Fallback {
    /// ファイルの字体なら一度だけメモリに読み込み、その字体を返す。読めなければそのまま。
    fn resident(
        &mut self,
        id: usvg::fontdb::ID,
        fonts: &mut Arc<usvg::fontdb::Database>,
    ) -> usvg::fontdb::ID {
        if let Some(found) = self.resident.get(&id) {
            return *found;
        }
        let Some(face) = fonts.face(id) else {
            return id;
        };
        let (path, index) = match &face.source {
            usvg::fontdb::Source::Binary(_) => return id,
            usvg::fontdb::Source::File(path) | usvg::fontdb::Source::SharedFile(path, _) => {
                (path.clone(), face.index)
            }
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return id;
        };
        let added =
            Arc::make_mut(fonts).load_font_source(usvg::fontdb::Source::Binary(Arc::new(bytes)));
        // 同じファイルの他の字体（字体集）も、読み込んだものへ対応付ける
        let same_file: Vec<_> = fonts
            .faces()
            .filter(|f| match &f.source {
                usvg::fontdb::Source::File(p) | usvg::fontdb::Source::SharedFile(p, _) => {
                    *p == path
                }
                usvg::fontdb::Source::Binary(_) => false,
            })
            .map(|f| (f.id, f.index))
            .collect();
        for (old, i) in same_file {
            if let Some(new) = added.get(i as usize) {
                self.resident.insert(old, *new);
            }
        }
        self.fonts = Some(fonts.clone());
        match (self.resident.get(&id), added.get(index as usize)) {
            (Some(found), _) => *found,
            _ => id,
        }
    }
}
impl Renderer {
    pub fn new(bundled_font: Option<&[u8]>) -> Self {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        if let Some(bytes) = bundled_font {
            fonts.load_font_data(bytes.to_vec());
        }
        Self {
            fonts: Arc::new(fonts),
            cache: Arc::new(Mutex::new(None)),
            parts: Arc::new(Mutex::new(Parts::default())),
            last: Arc::new(Mutex::new(None)),
            symbols: Arc::new(Mutex::new(std::collections::HashMap::new())),
            memo: Arc::new(Mutex::new(Memo::default())),
            fallback: Arc::default(),
            sprites: Arc::default(),
        }
    }
    fn options(&self) -> usvg::Options<'static> {
        let mut o = usvg::Options {
            fontdb: self
                .fallback
                .lock()
                .unwrap()
                .fonts
                .clone()
                .unwrap_or_else(|| self.fonts.clone()),
            ..Default::default()
        };
        o.image_href_resolver.resolve_string = Box::new(|_, _| None);
        // 字体にない文字の代わりの字体は、既定ではすべての字体を順に開いて調べて選び、
        // 使うたびにファイルを開き直す。選んだ結果を覚え、選んだ字体はメモリに読み込む
        let fallback = self.fallback.clone();
        let select = usvg::FontResolver::default_fallback_selector();
        o.font_resolver.select_fallback = Box::new(move |c, used, fonts| {
            let mut state = fallback.lock().unwrap();
            if let Some(db) = &state.fonts {
                // 字体を足すだけなので、読み込み済みの集まりは今の集まりを含む
                if !Arc::ptr_eq(db, fonts) {
                    *fonts = db.clone();
                }
            }
            let key = (c, used.to_vec());
            if let Some(found) = state.chosen.get(&key) {
                return *found;
            }
            let found = select(c, used, fonts).map(|id| state.resident(id, fonts));
            state.chosen.insert(key, found);
            found
        });
        o
    }
    pub fn thumbnail(&self, svg: &str, size: u32) -> Result<tiny_skia::Pixmap> {
        check_size(size, size)?;
        let tree = usvg::Tree::from_str(svg, &self.options()).map_err(|e| e.to_string())?;
        let mut image = tiny_skia::Pixmap::new(size, size).ok_or("画像のメモリを確保できません")?;
        let scale = (size as f32 / tree.size().width()).min(size as f32 / tree.size().height());
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
            (size as f32 - tree.size().width() * scale) / 2.,
            (size as f32 - tree.size().height() * scale) / 2.,
        );
        resvg::render(&tree, transform, &mut image.as_mut());
        Ok(image)
    }
    /// GIF・WebP の最初のコマの PNG。
    fn still(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let (w, h, kind) = if bytes.starts_with(b"GIF8") {
            let side = |i: usize| {
                bytes
                    .get(i..i + 2)
                    .map(|b| u32::from(b[0]) | u32::from(b[1]) << 8)
            };
            (side(6), side(8), "gif")
        } else {
            let (w, h) = webp_size(bytes).unzip();
            (w, h, "webp")
        };
        let (Some(w @ 1..), Some(h @ 1..)) = (w, h) else {
            return Err("不正な画像です".into());
        };
        check_size(w, h)?;
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><image width='{w}' height='{h}' href='data:image/{kind};base64,{}'/></svg>",
            STANDARD.encode(bytes)
        );
        let tree = usvg::Tree::from_str(&svg, &self.options()).map_err(|e| e.to_string())?;
        if tree.root().children().is_empty() {
            return Err("読み込めない画像です".into());
        }
        let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("画像のメモリを確保できません")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        pixmap.encode_png().map_err(|e| e.to_string())
    }
    pub fn normalize_asset(
        &self,
        bytes: &[u8],
        name: String,
        source: String,
        id: Id,
    ) -> Result<Asset> {
        if bytes.len() > 8 * 1024 * 1024 {
            return Err("素材は 8 MiB までです".into());
        }
        let converted;
        let bytes = if bytes.starts_with(b"GIF8") || bytes.starts_with(b"RIFF") {
            converted = self.still(bytes)?;
            &converted
        } else {
            bytes
        };
        let svg = if bytes.starts_with(&[0xff, 0xd8]) {
            jpeg_svg(bytes).ok_or("不正な JPEG です")?
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            if bytes.len() < 24 {
                return Err("不正な PNG です".into());
            }
            let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
            check_size(w, h)?;
            tiny_skia::Pixmap::decode_png(bytes).map_err(|e| e.to_string())?;
            png_asset_svg(bytes, w, h)
        } else {
            let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            validate_svg(s)?;
            s.to_owned()
        };
        let tree = usvg::Tree::from_str(&svg, &self.options()).map_err(|e| e.to_string())?;
        let svg = tree.to_string(&usvg::WriteOptions::default());
        Ok(Asset {
            id,
            name,
            source,
            svg,
        })
    }
    pub fn svg(&self, doc: &Document, options: &Export) -> Result<String> {
        let src = scene(doc, options);
        let tree = usvg::Tree::from_str(&src, &self.options()).map_err(|e| e.to_string())?;
        Ok(tree.to_string(&usvg::WriteOptions {
            preserve_text: options.text,
            ..Default::default()
        }))
    }
    pub fn raster(
        &self,
        doc: &Document,
        options: &Export,
        scale: f64,
    ) -> Result<tiny_skia::Pixmap> {
        if !scale.is_finite() || scale <= 0. {
            return Err("出力倍率が不正です".into());
        }
        let w = (options.bounds.w * scale).ceil();
        let h = (options.bounds.h * scale).ceil();
        if w > 32768. || h > 32768. {
            return Err("画像の最大辺は 32768 px です".into());
        }
        check_size(w as u32, h as u32)?;
        let mut pixmap =
            tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("画像のメモリを確保できません")?;
        let cached = {
            let cache = self.cache.lock().unwrap();
            cache
                .as_ref()
                .filter(|p| p.doc == *doc)
                .map(|p| p.layers.clone())
        };
        let layers = if let Some(v) = cached {
            v
        } else {
            let layers = self.layers(doc)?;
            *self.cache.lock().unwrap() = Some(Prepared {
                doc: doc.clone(),
                layers: layers.clone(),
            });
            layers
        };
        let scale_transform = tiny_skia::Transform::from_scale(scale as f32, scale as f32);
        if options.grid || options.background.is_some() {
            let empty = Document {
                grid: doc.grid,
                ..Default::default()
            };
            let src = scene(
                &empty,
                &Export {
                    selected: vec![],
                    ..options.clone()
                },
            );
            let bg = usvg::Tree::from_str(&src, &self.options()).map_err(|e| e.to_string())?;
            resvg::render(&bg, scale_transform, &mut pixmap.as_mut());
        }
        let transform = scale_transform.post_translate(
            (-options.bounds.x * scale) as f32,
            (-options.bounds.y * scale) as f32,
        );
        let incremental = options.background.is_none() && !options.grid;
        let reused = if incremental {
            self.redraw_changes(options, scale, &layers, transform, &mut pixmap)
        } else {
            false
        };
        if !reused {
            // 画面用（背景なし）は断片ごとの画像を使い回す。書き出しは直接描く
            if incremental {
                let all = tiny_skia::IntRect::from_xywh(0, 0, pixmap.width(), pixmap.height());
                let mut sprites = self.sprites.lock().unwrap();
                draw_sprites(
                    &layers,
                    transform,
                    all.as_slice(),
                    &mut pixmap,
                    &mut sprites,
                );
                drop(sprites);
                *self.last.lock().unwrap() = Some(LastFrame {
                    bounds: options.bounds,
                    scale,
                    layers: layers.clone(),
                    pixmap: pixmap.clone(),
                });
            } else {
                draw_layers(&layers, transform, &mut pixmap);
            }
        }
        if !options.selected.is_empty() {
            let overlay = selection_svg(doc, options);
            let overlay =
                usvg::Tree::from_str(&overlay, &self.options()).map_err(|e| e.to_string())?;
            resvg::render(&overlay, scale_transform, &mut pixmap.as_mut());
        }
        Ok(pixmap)
    }
    /// 前回と同じ倍率・大きさなら、前回の画像を使い、変わったところだけを描き直して
    /// `pixmap` に入れる。表示範囲が画素単位でずれただけなら、前回の画像をずらして
    /// 新しく見えた帯だけを描く。使えないときは false（全体を描く）。
    fn redraw_changes(
        &self,
        options: &Export,
        scale: f64,
        layers: &[Piece],
        transform: tiny_skia::Transform,
        pixmap: &mut tiny_skia::Pixmap,
    ) -> bool {
        let mut last = self.last.lock().unwrap();
        let Some(frame) = last.as_mut().filter(|f| {
            f.scale == scale
                && f.pixmap.width() == pixmap.width()
                && f.pixmap.height() == pixmap.height()
        }) else {
            return false;
        };
        let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
        // 表示範囲のずれ（画素）。整数の画素でなければ全体を描く
        let shift = |d: f64| {
            let px = d * scale;
            ((px - px.round()).abs() < 1e-3).then_some(px.round() as i64)
        };
        let (Some(dx), Some(dy)) = (
            shift(options.bounds.x - frame.bounds.x),
            shift(options.bounds.y - frame.bounds.y),
        ) else {
            return false;
        };
        if dx.unsigned_abs() as f64 >= w as f64 * 0.5 || dy.unsigned_abs() as f64 >= h as f64 * 0.5
        {
            return false;
        }
        let (dx, dy) = (dx as i32, dy as i32);
        let key = Piece::key;
        let old: HashSet<_> = frame.layers.iter().map(key).collect();
        let new: HashSet<_> = layers.iter().map(key).collect();
        // 残った断片の重なり順が変わったときは全体を描く
        let kept_old = frame.layers.iter().map(key).filter(|k| new.contains(k));
        let kept_new = layers.iter().map(key).filter(|k| old.contains(k));
        if !kept_old.eq(kept_new) {
            return false;
        }
        let mut regions: Vec<tiny_skia::IntRect> = vec![];
        let mut add = |l: f32, t: f32, r: f32, b: f32| {
            // 縁のぼかし分を足して画素の境目にそろえる
            let l = (l.floor() as i32 - 2).max(0);
            let t = (t.floor() as i32 - 2).max(0);
            let r = (r.ceil() as i32 + 2).min(w);
            let b = (b.ceil() as i32 + 2).min(h);
            if let Some(rect) = tiny_skia::IntRect::from_ltrb(l, t, r, b) {
                regions.push(rect);
            }
        };
        if dx != 0 || dy != 0 {
            // 新しく見えた帯
            let (wf, hf) = (w as f32, h as f32);
            if dx > 0 {
                add((w - dx) as f32, 0., wf, hf);
            } else if dx < 0 {
                add(0., 0., (-dx) as f32, hf);
            }
            if dy > 0 {
                add(0., (h - dy) as f32, wf, hf);
            } else if dy < 0 {
                add(0., 0., wf, (-dy) as f32);
            }
        }
        // 増えた・消えた断片の範囲（消えた断片も今の表示範囲の座標で求める）
        let changed = frame
            .layers
            .iter()
            .filter(|t| !new.contains(&key(t)))
            .chain(layers.iter().filter(|t| !old.contains(&key(t))));
        for piece in changed {
            for b in screen_parts(&piece.tree, piece.transform(transform)) {
                add(b.left(), b.top(), b.right(), b.bottom());
            }
        }
        let regions = tile_regions(&regions, w, h);
        let area: i64 = regions
            .iter()
            .map(|r| i64::from(r.width()) * i64::from(r.height()))
            .sum();
        if area * 2 > i64::from(w) * i64::from(h) {
            return false;
        }
        if dx != 0 || dy != 0 {
            shift_pixels(&mut frame.pixmap, dx, dy);
        }
        // 範囲を空にしてから、掛かる断片を順に、範囲の中だけに重ねる
        for region in &regions {
            clear_pixels(&mut frame.pixmap, region);
        }
        draw_sprites(
            layers,
            transform,
            &regions,
            &mut frame.pixmap,
            &mut self.sprites.lock().unwrap(),
        );
        frame.bounds = options.bounds;
        frame.layers = layers.to_vec();
        pixmap.data_mut().copy_from_slice(frame.pixmap.data());
        true
    }
    fn layers(&self, doc: &Document) -> Result<Vec<Piece>> {
        let parts = fragments(doc, Some(&mut self.memo.lock().unwrap()));
        // 解析の間はロックを外す。ほかの描画が先に捨てても困らないよう、今あるものは持っておく
        let known: Vec<Option<Arc<usvg::Tree>>> = {
            let cache = self.parts.lock().unwrap();
            (parts.iter())
                .map(|p| cache.trees.get(&p.svg).map(|(tree, _)| tree.clone()))
                .collect()
        };
        let mut missing: Vec<&String> = (parts.iter().zip(&known))
            .filter(|(_, tree)| tree.is_none())
            .map(|(p, _)| &p.svg)
            .collect();
        missing.sort_unstable();
        missing.dedup();
        let options = self.options();
        let parsed = missing
            .iter()
            .map(|part| {
                // 幅・高さ 1 と viewBox 0 0 1 1 で、断片の座標をそのまま使う（変換なし）
                let src = format!(
                    "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='1' height='1' viewBox='0 0 1 1'>{part}</svg>"
                );
                usvg::Tree::from_str(&src, &options).map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>>>()?;
        let mut cache = self.parts.lock().unwrap();
        cache.clock += 1;
        let clock = cache.clock;
        for (part, tree) in missing.into_iter().zip(parsed) {
            cache.trees.insert(part.clone(), (Arc::new(tree), clock));
        }
        let layers = (parts.iter().zip(known))
            .map(|(p, known)| {
                let tree = match cache.trees.get_mut(&p.svg) {
                    Some(entry) => {
                        entry.1 = clock;
                        entry.0.clone()
                    }
                    None => {
                        let tree = known.expect("parsed above under the same lock");
                        cache.trees.insert(p.svg.clone(), (tree.clone(), clock));
                        tree
                    }
                };
                Piece {
                    tree,
                    offset: p.offset,
                }
            })
            .collect();
        // 直近の数回の描画で使っていない断片を捨てる（ドラッグ中の途中の形など）
        if cache.trees.len() > parts.len() * 2 + 256 {
            cache.trees.retain(|_, (_, used)| *used + 4 > clock);
        }
        Ok(layers)
    }
    pub fn png(&self, doc: &Document, options: &Export, scale: f64) -> Result<Vec<u8>> {
        self.raster(doc, options, scale)?
            .encode_png()
            .map_err(|e| e.to_string())
    }
    /// Flat diagram viewport: reuse independently parsed icon SVGs while geometry moves.
    /// Other shapes, routed/rounded/arrows/dashed lines and grid use the general renderer.
    /// This preserves the full SVG/PNG export path and its document-level semantics.
    pub fn raster_flat_icons(
        &self,
        doc: &Document,
        options: &Export,
        scale: f64,
    ) -> Result<tiny_skia::Pixmap> {
        if options.grid
            || doc.groups.values().any(|g| g.folded)
            || doc.layers.len() > 1
            || doc.layers.iter().any(|l| !l.visible)
            || doc.nodes.iter().any(|n| {
                n.shape != Shape::Icon
                    || !n.label.is_empty()
                    || n.flip_h
                    || n.flip_v
                    || n.text.position != LabelPosition::Auto
                    || n.style != Styled::default()
            })
            || doc.connectors.iter().any(|c| {
                c.orthogonal
                    || c.curved
                    || c.arrow_start
                    || c.arrow_end
                    || c.dashed
                    || c.corner_radius != 0.
                    || c.jump != Jump::Never
                    || !c.label.is_empty()
                    || c.style != Styled::default()
                    || !matches!(c.start, Endpoint::Free(_))
                    || !matches!(c.end, Endpoint::Free(_))
            })
        {
            return self.raster(doc, options, scale);
        }
        if !scale.is_finite() || scale <= 0. {
            return Err("出力倍率が不正です".into());
        }
        let w = (options.bounds.w * scale).ceil();
        let h = (options.bounds.h * scale).ceil();
        if w > 32768. || h > 32768. {
            return Err("画像の最大辺は 32768 px です".into());
        }
        check_size(w as u32, h as u32)?;
        let mut pixmap =
            tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("画像のメモリを確保できません")?;
        if let Some(bg) = options.background {
            pixmap.fill(tiny_skia::Color::from_rgba8(
                (bg >> 16) as u8,
                (bg >> 8) as u8,
                bg as u8,
                255,
            ));
        }
        let transform = tiny_skia::Transform::from_scale(scale as f32, scale as f32)
            .post_translate(
                (-options.bounds.x * scale) as f32,
                (-options.bounds.y * scale) as f32,
            );
        let mut paint = tiny_skia::Paint::default();
        let clip = options.bounds.expand(8. / scale);
        let assets = doc
            .assets
            .iter()
            .map(|a| (a.id, a))
            .collect::<std::collections::HashMap<_, _>>();
        let mut cache = self.symbols.lock().unwrap();
        cache.retain(|(id, _), _| assets.contains_key(id));
        for n in doc.nodes.iter().filter(|n| router::overlap(n.rect, clip)) {
            let Some(asset) = n.asset.and_then(|id| assets.get(&id)) else {
                continue;
            };
            let key = (asset.id, n.icon_color);
            if cache
                .get(&key)
                .is_none_or(|entry| entry.source != asset.svg)
            {
                let tree = usvg::Tree::from_str(&crate::tint::icon_svg(n, asset), &self.options())
                    .map_err(|e| e.to_string())?;
                cache.insert(
                    key,
                    CachedSymbol {
                        source: asset.svg.clone(),
                        tree: Arc::new(tree),
                        raster: None,
                    },
                );
            }
            let tree = cache[&key].tree.clone();
            let tw = tree.size().width() as f64;
            let th = tree.size().height() as f64;
            let height = (n.rect.h - 24.).max(8.);
            let fit = (n.rect.w / tw).min(height / th);
            let x = (n.rect.x - options.bounds.x + (n.rect.w - tw * fit) / 2.) * scale;
            let y = (n.rect.y - options.bounds.y + (height - th * fit) / 2.) * scale;
            let t = tiny_skia::Transform::from_scale((fit * scale) as f32, (fit * scale) as f32)
                .post_translate(x as f32, y as f32);
            let raster_scale = fit * scale;
            // Tiny-skia snaps translated bitmap patterns to integer pixels. Rasterize
            // the fractional phase into the cached symbol, then blit at integer pixels.
            let phase_x = (x - x.floor()) as f32;
            let phase_y = (y - y.floor()) as f32;
            let raster_key = (raster_scale.to_bits(), phase_x.to_bits(), phase_y.to_bits());
            let rw = (tw * raster_scale).ceil();
            let rh = (th * raster_scale).ceil();
            // Bound the bitmap cache to 64 MiB. Oversized table cards use vectors.
            let bytes = (rw + 2.) * (rh + 2.) * 4.;
            let cached = cache[&key]
                .raster
                .as_ref()
                .is_some_and(|(key, _)| *key == raster_key);
            if !cached
                && rw > 0.
                && rh > 0.
                && rw <= 8192.
                && rh <= 8192.
                && bytes <= 16. * 1024. * 1024.
            {
                let used = cache
                    .values()
                    .filter_map(|v| v.raster.as_ref())
                    .map(|(_, p)| p.data().len())
                    .sum::<usize>();
                if used + bytes as usize > 64 * 1024 * 1024 {
                    for v in cache.values_mut() {
                        v.raster = None;
                    }
                }
                if let Some(mut symbol) = tiny_skia::Pixmap::new(rw as u32 + 2, rh as u32 + 2) {
                    resvg::render(
                        &tree,
                        tiny_skia::Transform::from_scale(raster_scale as f32, raster_scale as f32)
                            .post_translate(1. + phase_x, 1. + phase_y),
                        &mut symbol.as_mut(),
                    );
                    cache.get_mut(&key).unwrap().raster = Some((raster_key, symbol));
                }
            }
            if let Some((_, image)) = cache[&key]
                .raster
                .as_ref()
                .filter(|(key, _)| *key == raster_key)
            {
                let paint = tiny_skia::PixmapPaint {
                    quality: tiny_skia::FilterQuality::Nearest,
                    ..Default::default()
                };
                pixmap.draw_pixmap(
                    x.floor() as i32 - 1,
                    y.floor() as i32 - 1,
                    image.as_ref(),
                    &paint,
                    tiny_skia::Transform::identity(),
                    None,
                );
            } else {
                resvg::render(&tree, t, &mut pixmap.as_mut());
            }
        }
        // 接続線は図形の上（render::fragments と同じ順）
        drop(cache);
        for c in &doc.connectors {
            let (Endpoint::Free(start), Endpoint::Free(end)) = (c.start, c.end) else {
                unreachable!()
            };
            let points = std::iter::once(start)
                .chain(c.waypoints.iter().copied())
                .chain(std::iter::once(end));
            let mut builder = tiny_skia::PathBuilder::new();
            builder.move_to(start.x as f32, start.y as f32);
            let mut visible = false;
            let mut last = start;
            for p in points.skip(1) {
                visible |= router::overlap(
                    Rect {
                        x: last.x.min(p.x),
                        y: last.y.min(p.y),
                        w: (last.x - p.x).abs().max(1.),
                        h: (last.y - p.y).abs().max(1.),
                    },
                    clip,
                );
                builder.line_to(p.x as f32, p.y as f32);
                last = p;
            }
            if !visible {
                continue;
            }
            if let Some(path) = builder.finish() {
                paint.set_color_rgba8(
                    (c.color >> 16) as u8,
                    (c.color >> 8) as u8,
                    c.color as u8,
                    255,
                );
                let stroke = tiny_skia::Stroke {
                    width: c.width as f32,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, transform, None);
            }
        }
        if !options.selected.is_empty() {
            let overlay = usvg::Tree::from_str(&selection_svg(doc, options), &self.options())
                .map_err(|e| e.to_string())?;
            resvg::render(
                &overlay,
                tiny_skia::Transform::from_scale(scale as f32, scale as f32),
                &mut pixmap.as_mut(),
            );
        }
        Ok(pixmap)
    }
}
/// 断片の画面上の範囲（線の太さ・文字を含む）。何も描かない断片は None。
/// 群の中の各要素が塗る範囲を足す。塗る範囲を広げる効果（フィルター）や画像があれば false。
fn node_parts(
    group: &usvg::Group,
    transform: tiny_skia::Transform,
    out: &mut Vec<tiny_skia::Rect>,
) -> bool {
    if !group.filters().is_empty() {
        return false;
    }
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => {
                if !node_parts(g, transform, out) {
                    return false;
                }
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                if path.fill().is_some() || path.stroke().is_none() {
                    // 塗りつぶす図形は中も塗るので外接矩形
                    if let Some(r) = path.abs_stroke_bounding_box().transform(transform) {
                        out.push(r);
                    }
                    continue;
                }
                // 線の太さの半分（角の尖りを含む）だけ区間ごとの矩形を広げる
                let pad = path
                    .stroke()
                    .map_or(0., |s| s.width().get() / 2. * s.miterlimit().get().max(1.));
                let ts = transform.pre_concat(path.abs_transform());
                let mut last = tiny_skia::Point::zero();
                let mut start = last;
                for segment in path.data().segments() {
                    use tiny_skia::PathSegment as S;
                    let points: Vec<tiny_skia::Point> = match segment {
                        S::MoveTo(p) => {
                            last = p;
                            start = p;
                            continue;
                        }
                        S::LineTo(p) => vec![last, p],
                        S::QuadTo(a, p) => vec![last, a, p],
                        S::CubicTo(a, b, p) => vec![last, a, b, p],
                        S::Close => vec![last, start],
                    };
                    last = *points.last().unwrap();
                    let Some(rect) = tiny_skia::Rect::from_points(&points) else {
                        continue;
                    };
                    let Some(rect) = tiny_skia::Rect::from_ltrb(
                        rect.left() - pad,
                        rect.top() - pad,
                        rect.right() + pad,
                        rect.bottom() + pad,
                    ) else {
                        continue;
                    };
                    if let Some(r) = rect.transform(ts) {
                        out.push(r);
                    }
                }
            }
            // 画像（アイコン）の範囲は usvg が小さく返すことがあるので、断片全体の矩形にする
            usvg::Node::Image(_) => return false,
            usvg::Node::Text(text) => {
                if let Some(r) = text.abs_stroke_bounding_box().transform(transform) {
                    out.push(r);
                }
            }
        }
    }
    true
}
/// 断片が塗る範囲を、線の区間・図形ごとの細かい矩形で返す（長い線の外接矩形全体を
/// 描き直さないため）。細かくできないときは外接矩形一つ。
fn screen_parts(tree: &usvg::Tree, transform: tiny_skia::Transform) -> Vec<tiny_skia::Rect> {
    let mut parts = vec![];
    if !node_parts(tree.root(), transform, &mut parts) || parts.len() > 256 {
        parts.clear();
        parts.extend(screen_bounds(tree, transform));
    }
    parts
}
fn screen_bounds(tree: &usvg::Tree, transform: tiny_skia::Transform) -> Option<tiny_skia::Rect> {
    if !tree.root().has_children() {
        return None;
    }
    tree.root()
        .abs_layer_bounding_box()
        .transform(transform)
        .map(|b| b.to_rect())
}
/// 描き直す範囲を 16 画素の升目にそろえ、印の付いた升目を横に続くものと、同じ幅で縦に続くものとで
/// まとめた矩形にする（重ならない）。細い線の範囲が多くても数が増えすぎず、離れた範囲を一つに囲んで
/// 間まで描くこともない。
fn tile_regions(regions: &[tiny_skia::IntRect], w: i32, h: i32) -> Vec<tiny_skia::IntRect> {
    const TILE: i32 = 16;
    let (cols, rows) = ((w + TILE - 1) / TILE, (h + TILE - 1) / TILE);
    if cols <= 0 || rows <= 0 {
        return vec![];
    }
    let mut marked = vec![false; (cols * rows) as usize];
    for r in regions {
        let (c0, c1) = (r.left() / TILE, ((r.right() - 1) / TILE).min(cols - 1));
        let (r0, r1) = (r.top() / TILE, ((r.bottom() - 1) / TILE).min(rows - 1));
        for row in r0.max(0)..=r1 {
            marked[(row * cols + c0.max(0)) as usize..=(row * cols + c1) as usize].fill(true);
        }
    }
    let rect = |c0: i32, c1: i32, r0: i32, r1: i32| {
        tiny_skia::IntRect::from_ltrb(c0 * TILE, r0 * TILE, (c1 * TILE).min(w), (r1 * TILE).min(h))
    };
    let mut out = vec![];
    // 横に続く升目 (始まり, 終わり) と、それが始まった行
    let mut open: Vec<(i32, i32, i32)> = vec![];
    for row in 0..=rows {
        let mut runs = vec![];
        if row < rows {
            let line = &marked[(row * cols) as usize..((row + 1) * cols) as usize];
            let mut c = 0;
            while c < cols {
                if line[c as usize] {
                    let start = c;
                    while c < cols && line[c as usize] {
                        c += 1;
                    }
                    runs.push((start, c));
                } else {
                    c += 1;
                }
            }
        }
        let mut next = vec![];
        for (c0, c1, top) in open {
            if let Some(i) = runs.iter().position(|r| *r == (c0, c1)) {
                runs.swap_remove(i);
                next.push((c0, c1, top));
            } else {
                out.extend(rect(c0, c1, top, row));
            }
        }
        next.extend(runs.into_iter().map(|(c0, c1)| (c0, c1, row)));
        open = next;
    }
    out
}
/// 画像の (dx, dy) の画素が左上に来るように、画像の中でずらす。見えていなかった部分は元のまま残る。
fn shift_pixels(pixmap: &mut tiny_skia::Pixmap, dx: i32, dy: i32) {
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let n = (w - dx.abs()).max(0) as usize * 4;
    let rows = (h - dy.abs()).max(0);
    let data = pixmap.data_mut();
    let mut row = |y: i32| {
        // 今の画像の y 行目へ、前回の y + dy 行目を写す
        let from = ((y + dy) * w + dx.max(0)) as usize * 4;
        let to = (y * w + (-dx).max(0)) as usize * 4;
        data.copy_within(from..from + n, to);
    };
    // まだ読んでいない行を上書きしない向きに進める
    if dy >= 0 {
        (0..rows).for_each(&mut row);
    } else {
        (-dy..h).rev().for_each(&mut row);
    }
}
/// 範囲の画素を透明にする。
fn clear_pixels(pixmap: &mut tiny_skia::Pixmap, region: &tiny_skia::IntRect) {
    let stride = pixmap.width() as usize * 4;
    let (x, y) = (region.x() as usize, region.y() as usize);
    let (w, h) = (region.width() as usize, region.height() as usize);
    let data = pixmap.data_mut();
    for row in y..y + h {
        data[row * stride + x * 4..row * stride + (x + w) * 4].fill(0);
    }
}
/// 断片を順に描く（書き出し用）。画面外の断片は中を見ずに飛ばす。
fn draw_layers(layers: &[Piece], transform: tiny_skia::Transform, pixmap: &mut tiny_skia::Pixmap) {
    let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
    for piece in layers {
        let Some(b) = piece.screen_bounds(transform) else {
            continue;
        };
        if b.right() < -2. || b.bottom() < -2. || b.x() > w + 2. || b.y() > h + 2. {
            continue;
        }
        render_visible(
            piece.tree.root(),
            piece.transform(transform),
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
    }
}
/// 断片ごとの画像を（作って覚えながら）順に、`clip` の範囲だけに重ねる（画面用）。
fn draw_sprites(
    layers: &[Piece],
    transform: tiny_skia::Transform,
    clip: &[tiny_skia::IntRect],
    pixmap: &mut tiny_skia::Pixmap,
    sprites: &mut Sprites,
) {
    sprites.clock += 1;
    for piece in layers {
        let Some(b) = piece.screen_bounds(transform) else {
            continue;
        };
        let near = |c: &tiny_skia::IntRect| {
            b.right() + 3. >= c.left() as f32
                && b.left() - 3. <= c.right() as f32
                && b.bottom() + 3. >= c.top() as f32
                && b.top() - 3. <= c.bottom() as f32
        };
        if clip.iter().any(near) {
            sprites.draw(piece, piece.transform(transform), clip, pixmap);
        }
    }
}
// Resvg visits every path, including offscreen paths. Keep compositing groups intact,
// but skip invisible leaves before rasterizing large documents.
fn render_visible(
    group: &usvg::Group,
    root: tiny_skia::Transform,
    parent: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut<'_>,
) {
    for node in group.children() {
        if let usvg::Node::Image(image) = node
            && let usvg::ImageKind::SVG(tree) = image.kind()
        {
            // Resvg normally allocates a canvas-sized intermediate for every SVG
            // image. Rasterize only the transformed icon viewport instead.
            if !image.is_visible() {
                continue;
            }
            let transform = root.pre_concat(parent);
            if let Some(r) =
                tiny_skia::Rect::from_xywh(0., 0., tree.size().width(), tree.size().height())
                    .and_then(|r| r.transform(transform))
            {
                let left = (r.left().floor() - 2.).max(-2.) as i32;
                let top = (r.top().floor() - 2.).max(-2.) as i32;
                let right = (r.right().ceil() + 2.).min(pixmap.width() as f32 + 2.) as i32;
                let bottom = (r.bottom().ceil() + 2.).min(pixmap.height() as f32 + 2.) as i32;
                if right > left && bottom > top {
                    if let Some(mut icon) =
                        tiny_skia::Pixmap::new((right - left) as u32, (bottom - top) as u32)
                    {
                        let place = transform.post_translate(-left as f32, -top as f32);
                        // グラデーションで塗る輪郭の図形は、下の `gradient_path` で速く描く
                        let shaded = |n: &usvg::Node| {
                            matches!(n, usvg::Node::Path(p)
                                if p.fill().is_some_and(|f| !matches!(f.paint(), usvg::Paint::Color(_))))
                        };
                        let nodes = tree.root().children();
                        if nodes.iter().all(|n| matches!(n, usvg::Node::Path(_)))
                            && nodes.iter().any(shaded)
                        {
                            let identity = tiny_skia::Transform::identity();
                            render_visible(tree.root(), place, identity, &mut icon.as_mut());
                        } else {
                            resvg::render(tree, place, &mut icon.as_mut());
                        }
                        let size = (icon.width(), icon.height());
                        blend_over(icon.data(), size, (left, top), pixmap);
                    }
                }
            }
            continue;
        }
        let Some(bounds) = node.abs_layer_bounding_box() else {
            continue;
        };
        let cull_bounds = if matches!(node, usvg::Node::Path(_) | usvg::Node::Text(_)) {
            node.abs_stroke_bounding_box()
                .to_non_zero_rect()
                .unwrap_or(bounds)
        } else {
            bounds
        };
        let Some(screen) = cull_bounds.transform(root) else {
            continue;
        };
        if matches!(node, usvg::Node::Path(_) | usvg::Node::Text(_))
            && (screen.right() < -2.
                || screen.bottom() < -2.
                || screen.x() > pixmap.width() as f32 + 2.
                || screen.y() > pixmap.height() as f32 + 2.)
        {
            continue;
        }
        if let usvg::Node::Group(child) = node {
            if child
                .children()
                .iter()
                .all(|n| matches!(n, usvg::Node::Path(_) | usvg::Node::Text(_)))
                && (screen.right() < -2.
                    || screen.bottom() < -2.
                    || screen.x() > pixmap.width() as f32 + 2.
                    || screen.y() > pixmap.height() as f32 + 2.)
            {
                continue;
            }
            if !child.should_isolate()
                && child
                    .children()
                    .iter()
                    .all(|n| n.abs_layer_bounding_box().is_some())
            {
                render_visible(child, root, parent.pre_concat(child.transform()), pixmap);
                continue;
            }
            if faded_group(child, screen.to_rect(), root, parent, pixmap) {
                continue;
            }
        }
        if let usvg::Node::Path(path) = node
            && gradient_path(path, screen.to_rect(), root.pre_concat(parent), pixmap)
        {
            continue;
        }
        // render_node normally relocates the node to its bounding-box origin.
        // Cancel that relocation, preserving the document and ancestor transforms.
        resvg::render_node(
            node,
            root.pre_concat(parent)
                .pre_translate(bounds.x(), bounds.y()),
            pixmap,
        );
    }
}
/// グラデーションの色の表の細かさ（1 段の色の差が 8 ビットの丸めより小さくなる数）。
const SHADES: usize = 1024;
/// グラデーションの、0〜1 の位置ごとの乗算済みの色。位置の間は tiny-skia と同じく乗算前の色で補う。
fn shades(stops: &[usvg::Stop], opacity: usvg::Opacity) -> Vec<[u8; 4]> {
    let color = |s: &usvg::Stop| {
        let c = s.color();
        let a = (s.opacity() * opacity).to_u8();
        [c.red, c.green, c.blue, a].map(f32::from)
    };
    (0..=SHADES)
        .map(|i| {
            let t = i as f32 / SHADES as f32;
            let next = stops.partition_point(|s| s.offset().get() <= t);
            let (a, b) = (
                &stops[next.saturating_sub(1)],
                &stops[next.min(stops.len() - 1)],
            );
            let span = b.offset().get() - a.offset().get();
            let k = if span > 0. {
                (t - a.offset().get()) / span
            } else {
                0.
            };
            let (a, b) = (color(a), color(b));
            let mix = |i: usize| a[i] + (b[i] - a[i]) * k;
            let alpha = mix(3) / 255.;
            [mix(0) * alpha, mix(1) * alpha, mix(2) * alpha, mix(3)].map(|v| (v + 0.5) as u8)
        })
        .collect()
}
/// グラデーションで塗る図形を描く。tiny-skia のグラデーションは 1 画素ずつの一般の計算になって
/// 遅いので、塗る範囲だけを tiny-skia で求め、色は表から引く。扱わない書き方なら false。
fn gradient_path(
    path: &usvg::Path,
    screen: tiny_skia::Rect,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut<'_>,
) -> bool {
    let Some(fill) = path.fill() else {
        return false;
    };
    // 画素の中心 → 線形なら (位置, 0)、放射状なら中心からの (横, 縦)。長さが 0〜1 の位置になる
    let (base, unit, radial): (&usvg::BaseGradient, _, _) = match fill.paint() {
        usvg::Paint::LinearGradient(g) => {
            let (dx, dy) = (g.x2() - g.x1(), g.y2() - g.y1());
            let n = dx * dx + dy * dy;
            let from = -(g.x1() * dx + g.y1() * dy) / n;
            let unit = tiny_skia::Transform::from_row(dx / n, 0., dy / n, 0., from, 0.);
            (g, unit, false)
        }
        usvg::Paint::RadialGradient(g) if g.fx() == g.cx() && g.fy() == g.cy() => {
            let k = 1. / g.r().get();
            let unit = tiny_skia::Transform::from_row(k, 0., 0., k, -g.cx() * k, -g.cy() * k);
            (g, unit, true)
        }
        _ => return false,
    };
    let bounds = path.data().bounds();
    let Some(back) = transform.pre_concat(base.transform()).invert() else {
        return false;
    };
    let unit = back.post_concat(unit);
    if base.spread_method() != usvg::SpreadMethod::Pad
        || base.stops().is_empty()
        || !unit.is_finite()
        || !path.is_visible()
        || !path.rendering_mode().use_shape_antialiasing()
        || bounds.width() == 0.
        || bounds.height() == 0.
        || path.paint_order() != usvg::PaintOrder::FillAndStroke
        || (path.stroke()).is_some_and(|s| !matches!(s.paint(), usvg::Paint::Color(_)))
    {
        return false;
    }
    let all = tiny_skia::IntRect::from_xywh(0, 0, pixmap.width(), pixmap.height());
    let Some(area) = all.and_then(|all| intersect(&all, &padded(screen)?)) else {
        return true;
    };
    let Some(mut cover) = tiny_skia::Mask::new(area.width(), area.height()) else {
        return false;
    };
    cover.fill_path(
        path.data(),
        match fill.rule() {
            usvg::FillRule::NonZero => tiny_skia::FillRule::Winding,
            usvg::FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
        },
        true,
        transform.post_translate(-area.left() as f32, -area.top() as f32),
    );
    let shades = shades(base.stops(), fill.opacity());
    let (stride, width) = (pixmap.width() as usize * 4, area.width() as usize);
    let data = pixmap.data_mut();
    for (row, cover) in cover.data().chunks_exact(width).enumerate() {
        let y = area.top() + row as i32;
        let start = y as usize * stride + area.left() as usize * 4;
        let (cx, cy) = (area.left() as f32 + 0.5, y as f32 + 0.5);
        let u = unit.sx * cx + unit.kx * cy + unit.tx;
        let v = unit.ky * cx + unit.sy * cy + unit.ty;
        let out = data[start..start + width * 4].chunks_exact_mut(4);
        for (x, (cover, d)) in cover.iter().zip(out).enumerate() {
            if *cover == 0 {
                continue;
            }
            let u = u + unit.sx * x as f32;
            let t = if radial {
                let v = v + unit.ky * x as f32;
                (u * u + v * v).sqrt()
            } else {
                u
            };
            let shade = shades[(t.clamp(0., 1.) * SHADES as f32 + 0.5) as usize];
            if *cover == 255 {
                blend_pixel(&shade, d);
            } else {
                blend_pixel(&shade.map(|v| scaled(v, *cover)), d);
            }
        }
    }
    if let Some(stroke) = path.stroke()
        && let usvg::Paint::Color(c) = stroke.paint()
    {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(c.red, c.green, c.blue, stroke.opacity().to_u8());
        pixmap.stroke_path(path.data(), &paint, &stroke.to_tiny_skia(), transform, None);
    }
    true
}
/// 不透明度だけの群（影・半透明の図形）を描く。Resvg の画像の重ね合わせは 1 画素ずつの一般の
/// 計算になって遅いので、別の画像に描いてから `blend_over` で重ねる。使えない群なら false。
fn faded_group(
    group: &usvg::Group,
    screen: tiny_skia::Rect,
    root: tiny_skia::Transform,
    parent: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut<'_>,
) -> bool {
    /// 作業用の画像の大きさの上限（画素）
    const MAX_PIXELS: f32 = 2048. * 2048.;
    if !group.filters().is_empty()
        || group.clip_path().is_some()
        || group.mask().is_some()
        || group.blend_mode() != usvg::BlendMode::Normal
        || (screen.width() + 5.) * (screen.height() + 5.) > MAX_PIXELS
        || (group.children().iter()).any(|n| n.abs_layer_bounding_box().is_none())
    {
        return false;
    }
    let (left, top) = (
        screen.left().floor() as i32 - 2,
        screen.top().floor() as i32 - 2,
    );
    let (right, bottom) = (
        screen.right().ceil() as i32 + 2,
        screen.bottom().ceil() as i32 + 2,
    );
    let size = ((right - left) as u32, (bottom - top) as u32);
    let Some(mut layer) = tiny_skia::Pixmap::new(size.0, size.1) else {
        return false;
    };
    render_visible(
        group,
        root.post_translate(-left as f32, -top as f32),
        parent.pre_concat(group.transform()),
        &mut layer.as_mut(),
    );
    let opacity = u16::from(group.opacity().to_u8());
    if opacity < 255 {
        for v in layer.data_mut() {
            let x = u16::from(*v) * opacity + 128;
            *v = ((x + (x >> 8)) >> 8) as u8;
        }
    }
    blend_over(layer.data(), size, (left, top), pixmap);
    true
}
fn selection_svg(doc: &Document, options: &Export) -> String {
    let r = options.bounds;
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{}' height='{}' viewBox='{} {} {} {}'>",
        r.w, r.h, r.x, r.y, r.w, r.h
    );
    s.push_str(&selection_elements(doc, &options.selected, options.bounds));
    s.push_str("</svg>");
    s
}
fn selection_elements(doc: &Document, ids: &[Id], clip: Rect) -> String {
    let shown = doc.shown();
    let doc = &*shown;
    let mut s = String::new();
    let selected: HashSet<_> = ids.iter().copied().collect();
    let mut groups = std::collections::HashMap::<Id, (usize, usize)>::new();
    let tree = doc.tree();
    for (id, group) in doc
        .nodes
        .iter()
        .map(|n| (n.id, tree.unit(n.group, None)))
        .chain((doc.connectors.iter()).map(|c| (c.id, tree.unit(c.group, None))))
    {
        if let Some(group) = group {
            let count = groups.entry(group).or_default();
            count.0 += 1;
            count.1 += usize::from(selected.contains(&id));
        }
    }
    let complete: HashSet<_> = groups
        .into_iter()
        .filter_map(|(g, (all, count))| (all == count && count > 1).then_some(g))
        .collect();
    if !complete.is_empty() {
        for u in doc
            .layout_units(ids)
            .into_iter()
            .filter(|u| u.group.is_some_and(|g| complete.contains(&g)))
        {
            let b = u.bounds.expand(5.);
            if !router::overlap(b, clip) {
                continue;
            }
            s.push_str(&format!("<rect x='{}' y='{}' width='{}' height='{}' fill='none' stroke='#3974d7' stroke-width='1.5' stroke-dasharray='6 3'/>",b.x,b.y,b.w,b.h));
        }
    }
    // サイズ変更の■と尻尾のひし形は、操作できる1個だけを選んだときに出す。
    let single = doc
        .nodes
        .iter()
        .filter(|n| selected.contains(&n.id))
        .count()
        == 1;
    for n in doc
        .nodes
        .iter()
        .filter(|n| selected.contains(&n.id) && router::overlap(n.frame().expand(30.), clip))
    {
        let b = n.rect.expand(3.);
        let turned = n.style.rotation != 0.;
        if turned {
            let c = n.rect.center();
            s.push_str(&format!(
                "<g transform='rotate({} {} {})'>",
                n.style.rotation, c.x, c.y
            ));
        }
        s.push_str(&format!("<rect x='{}' y='{}' width='{}' height='{}' fill='none' stroke='#3974d7' stroke-dasharray='4 3'/>",b.x,b.y,b.w,b.h));
        if single
            && !tree
                .unit(n.group, None)
                .is_some_and(|g| complete.contains(&g))
            && !n.locked
        {
            for handle in editing::Handle::ALL {
                let p = handle.point(n.rect);
                s.push_str(&format!(
                    "<rect x='{}' y='{}' width='7' height='7' fill='white' stroke='#3974d7'/>",
                    p.x - 3.5,
                    p.y - 3.5
                ));
            }
            // 回転のつまみ（上辺の外の丸）
            let p = editing::rotation_handle(n.rect);
            s.push_str(&format!(
                "<path d='M {} {} V {}' stroke='#3974d7' fill='none'/><circle cx='{}' cy='{}' r='4.5' fill='#e6f6e6' stroke='#2f8f4e' stroke-width='1.5'/>",
                p.x, n.rect.y - 3., p.y + 4.5, p.x, p.y
            ));
            // 吹き出しのしっぽの先（黄色のひし形）
            if let Some(p) = shapes::tail_point(n).map(|p| n.unturned(p)) {
                s.push_str(&format!(
                    "<path d='M {} {} L {} {} L {} {} L {} {} Z' fill='#ffd84a' stroke='#8a6d00'/>",
                    p.x,
                    p.y - 5.,
                    p.x + 5.,
                    p.y,
                    p.x,
                    p.y + 5.,
                    p.x - 5.,
                    p.y
                ));
            }
        }
        if turned {
            s.push_str("</g>");
        }
    }
    let nodes: std::collections::HashMap<_, _> = doc.nodes.iter().map(|n| (n.id, n)).collect();
    // 線につながる端の位置には全体の索引が要るので、1 度だけ作る
    let index = std::cell::OnceCell::new();
    let endpoint = |c: &Connector, end: bool| match if end { c.end } else { c.start } {
        Endpoint::Free(p) => p,
        Endpoint::Attached { node, side } => nodes
            .get(&node)
            .map_or(Point::default(), |n| c.end_on(n, end, side)),
        Endpoint::OnLine { .. } => index
            .get_or_init(|| router::Index::new(doc))
            .endpoint(c, end),
    };
    for c in doc.connectors.iter().filter(|c| selected.contains(&c.id)) {
        for p in [endpoint(c, false), endpoint(c, true)]
            .into_iter()
            .chain(c.waypoints.iter().copied())
        {
            if !clip.expand(5.).contains(p) {
                continue;
            }
            s.push_str(&format!(
                "<circle cx='{}' cy='{}' r='4' fill='white' stroke='#3974d7'/>",
                p.x, p.y
            ));
        }
    }
    // 区間をつかむハンドル（線を 1 本だけ選んだとき）。ドラッグで折れる位置を調整する
    let lines: Vec<_> = doc
        .connectors
        .iter()
        .filter(|c| selected.contains(&c.id))
        .collect();
    if let [c] = lines.as_slice() {
        for (_, p) in editing::segment_handles(doc, c) {
            if !clip.expand(5.).contains(p) {
                continue;
            }
            s.push_str(&format!(
                "<rect x='{}' y='{}' width='8' height='8' rx='1.5' fill='#3974d7' stroke='white'/>",
                p.x - 4.,
                p.y - 4.
            ));
        }
    }
    s
}
fn check_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 || w > 32768 || h > 32768 || u64::from(w) * u64::from(h) > 64 * 1024 * 1024
    {
        Err("画像サイズの上限を超えています".into())
    } else {
        Ok(())
    }
}
#[derive(Clone)]
pub struct Export {
    pub bounds: Rect,
    pub background: Option<u32>,
    pub grid: bool,
    pub text: bool,
    pub selected: Vec<Id>,
}
impl Export {
    pub fn document(doc: &Document) -> Self {
        Self {
            bounds: doc.bounds(),
            background: None,
            grid: false,
            text: false,
            selected: vec![],
        }
    }
}
pub fn scene(doc: &Document, options: &Export) -> String {
    let r = options.bounds;
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='{}' height='{}' viewBox='{} {} {} {}'>",
        r.w, r.h, r.x, r.y, r.w, r.h
    );
    if let Some(bg) = options.background {
        s.push_str(&format!(
            "<rect x='{}' y='{}' width='{}' height='{}' fill='{}'/>",
            r.x,
            r.y,
            r.w,
            r.h,
            color(bg)
        ));
    }
    if options.grid {
        let mut step = doc.grid;
        while r.w / step + r.h / step > 1000. {
            step *= 5.;
        }
        let major = step * 5.;
        for (spacing, color, width) in [(step, "#e4e9ef", 0.5), (major, "#cdd8e4", 0.7)] {
            let mut path = String::new();
            let first = (r.x / spacing).floor() as i64;
            let last = ((r.x + r.w) / spacing).ceil() as i64;
            for i in first..=last {
                let x = i as f64 * spacing;
                path.push_str(&format!("M {x} {} V {} ", r.y, r.y + r.h));
            }
            let first = (r.y / spacing).floor() as i64;
            let last = ((r.y + r.h) / spacing).ceil() as i64;
            for i in first..=last {
                let y = i as f64 * spacing;
                path.push_str(&format!("M {} {y} H {} ", r.x, r.x + r.w));
            }
            s.push_str(&format!(
                "<path d='{path}' fill='none' stroke='{color}' stroke-width='{width}'/>"
            ));
        }
    }
    for part in fragments(doc, None) {
        if part.offset == Point::default() {
            s.push_str(&part.svg);
        } else {
            s.push_str(&format!(
                "<g transform='translate({} {})'>{}</g>",
                part.offset.x, part.offset.y, part.svg
            ));
        }
    }
    if !options.selected.is_empty() {
        s.push_str(&selection_elements(doc, &options.selected, options.bounds));
    }
    s.push_str("</svg>");
    s
}
/// 文書を描く順（線、図形）に分けた SVG 断片。断片ごとに解析結果を使い回せるよう、
/// 一つの断片はほかの断片を参照せず、文書の座標のまま描く。
fn fragments(doc: &Document, mut memo: Option<&mut Memo>) -> Vec<Fragment> {
    let shown = doc.shown();
    let doc = &*shown;
    let mut parts = Vec::with_capacity(doc.connectors.len() + doc.nodes.len());
    let assets: std::collections::HashMap<Id, &Asset> =
        doc.assets.iter().map(|a| (a.id, a)).collect();
    if let Some(memo) = memo.as_deref_mut() {
        let ids: HashSet<Id> = doc.nodes.iter().map(|n| n.id).collect();
        memo.nodes.retain(|id, _| ids.contains(id));
        let ids: HashSet<Id> = doc.connectors.iter().map(|c| c.id).collect();
        memo.lines.retain(|id, _| ids.contains(id));
    }
    // レイヤーの奥から順に描き、同じレイヤーでは接続線を図形の上に描く（背面の図形に
    // 矢印が隠れないように）。非表示のレイヤーは描かない。
    let mut lines: Vec<(usize, Fragment, Vec<Fragment>)> = Vec::with_capacity(doc.connectors.len());
    let routes = match memo.as_deref_mut() {
        Some(memo) => memo.routing.all(doc),
        None => router::Router::new(doc).all(),
    };
    let points = routes.iter().map(|r| r.points.clone()).collect::<Vec<_>>();
    let bridges = geometry::bridges(doc, &points);
    // 線ごとのアーチ（区間の番号順）。前回と同じ線・経路・アーチなら SVG を作り直さない
    let mut own: std::collections::HashMap<usize, Vec<(usize, Vec<f64>)>> =
        std::collections::HashMap::new();
    for ((line, segment), at) in &bridges {
        own.entry(*line).or_default().push((*segment, at.clone()));
    }
    for v in own.values_mut() {
        v.sort_by_key(|(segment, _)| *segment);
    }
    for i in doc.connector_order() {
        let c = &doc.connectors[i];
        let mine = own.remove(&i).unwrap_or_default();
        let reuse = memo
            .as_deref()
            .and_then(|m| m.lines.get(&c.id))
            .filter(|m| {
                m.connector == *c
                    && m.route == routes[i]
                    && m.bridges == mine
                    && m.family == doc.font_family
            });
        let (line, text) = match reuse {
            Some(m) => (m.line.clone(), m.text.clone()),
            None => {
                let (line, text) = line_svg(doc, c, i, &routes[i], &bridges);
                if let Some(memo) = memo.as_deref_mut() {
                    memo.lines.insert(
                        c.id,
                        LineMemo {
                            connector: c.clone(),
                            route: routes[i].clone(),
                            bridges: mine,
                            family: doc.font_family.clone(),
                            line: line.clone(),
                            text: text.clone(),
                        },
                    );
                }
                (line, text)
            }
        };
        // 文字は別の断片にし、文字の中心を原点に書く（線の形が変わっても解析し直さない）
        let text = text
            .into_iter()
            .map(|(svg, offset)| Fragment { svg, offset })
            .collect();
        lines.push((
            doc.layer_rank(c.layer),
            Fragment {
                svg: line,
                offset: Point::default(),
            },
            text,
        ));
    }
    fn line_svg(
        doc: &Document,
        c: &Connector,
        i: usize,
        route: &router::Route,
        bridges: &geometry::Bridges,
    ) -> (String, Vec<(String, Point)>) {
        let style = &c.style;
        let color_of = if route.resolved { c.color } else { 0xc53232 };
        let mut s = String::new();
        let opacity = if style.opacity < 100 {
            format!(" opacity='{}'", f64::from(style.opacity) / 100.)
        } else {
            String::new()
        };
        s.push_str(&format!("<g id='line{}'{opacity}>", c.id));
        let dash = if !c.dashed {
            String::new()
        } else if style.dash.is_empty() {
            style::dash_attr(style::LINE_DASH)
        } else {
            style::dash_attr(&style.dash)
        };
        // 二重線に矢じりは付かない
        let plain = !style.double && style.wide.is_none();
        let head = |on: bool, head| (on && plain).then_some(head);
        let heads = [
            head(c.arrow_start, style.start),
            head(c.arrow_end, style.end),
        ];
        let [start, end] = heads.map(|h| h.map_or(0., |h| style::trim(h, c.width)));
        let paths = if let Some(wide) = &style.wide {
            let points = geometry::rounded_points(&route.points, c.corner_radius);
            let points = wide.outline(&points, [c.arrow_start, c.arrow_end], c.width);
            vec![if points.is_empty() {
                String::new()
            } else {
                polyline(&points) + " Z"
            }]
        } else if style.double {
            let gap = (style::DOUBLE_GAP + (c.width - 1.).max(0.)) / 2.;
            let points = geometry::rounded_points(&route.points, c.corner_radius);
            [gap, -gap]
                .map(|d| polyline(&geometry::parallel(&points, d)))
                .to_vec()
        } else if start > 0. || end > 0. {
            // 白抜きの矢じりの中に線が見えないよう、矢じりの分だけ短くする
            let points = geometry::trimmed(&route.points, start, end);
            let mut own = geometry::Bridges::new();
            for (k, moved) in points.iter().enumerate() {
                if let Some(at) = bridges.get(&(i, k)) {
                    let cut = route.points[k].distance(*moved);
                    own.insert((i, k), at.iter().map(|t| t - cut).collect());
                }
            }
            vec![geometry::path_with(doc, i, &points, &[], &own)]
        } else {
            vec![geometry::path_with(
                doc,
                i,
                &route.points,
                &route.curve,
                bridges,
            )]
        };
        let path = paths.join(" ");
        let fill = style.wide.as_ref().and_then(|w| w.fill);
        if style.shadow {
            s.push_str(&format!(
                "<path d='{path}' transform='translate({} {})' fill='{}' fill-opacity='{}' stroke='{}' stroke-opacity='{}' stroke-width='{}'{dash}/>",
                style::SHADOW.0,
                style::SHADOW.1,
                fill.map_or("none".into(), |_| color(style::SHADOW_COLOR)),
                style::SHADOW_OPACITY,
                color(style::SHADOW_COLOR),
                style::SHADOW_OPACITY,
                c.width
            ));
        }
        s.push_str(&format!(
            "<path d='{path}' fill='{}' stroke='{}' stroke-width='{}'{dash}/>",
            fill.map_or("none".into(), color),
            color(color_of),
            c.width
        ));
        let points = &route.points;
        if points.len() > 1 {
            let n = points.len();
            for (head, end, from, tip) in [
                (heads[1], true, points[n - 2], points[n - 1]),
                (heads[0], false, points[1], points[0]),
            ] {
                match head {
                    Some(h) if h == Head::default() => {
                        arrow(&mut s, from, tip, c.color, c.width);
                    }
                    Some(h) => style::head_svg(&mut s, h, end, (from, tip), c.color, c.width),
                    None => {}
                }
            }
        }
        s.push_str("</g>");
        (s, label::connector_svgs(&doc.font_family, c, points))
    }
    let mut lines = lines.into_iter().peekable();
    for n in doc.node_order().into_iter().map(|i| &doc.nodes[i]) {
        let rank = doc.layer_rank(n.layer);
        // 奥のレイヤーの線は、手前のレイヤーの図形より先に描く
        while let Some((_, line, text)) = lines.next_if(|(r, _, _)| *r < rank) {
            parts.push(line);
            parts.extend(text);
        }
        // 図形は自分の左上を原点に書く
        let offset = Point::new(n.rect.x, n.rect.y);
        let local = || Node {
            rect: Rect {
                x: 0.,
                y: 0.,
                ..n.rect
            },
            ..n.clone()
        };
        let asset = n
            .asset
            .filter(|_| n.shape == Shape::Icon)
            .and_then(|id| assets.get(&id).copied());
        let svg = match memo.as_deref_mut() {
            Some(memo) => match memo.nodes.get(&n.id) {
                Some(m)
                    if same_but_place(&m.node, n)
                        && m.family == doc.font_family
                        && m.asset.as_deref() == asset.map(|a| a.svg.as_str()) =>
                {
                    m.svg.clone()
                }
                _ => {
                    let local = local();
                    let svg = node_svg(&doc.font_family, asset, &local);
                    memo.nodes.insert(
                        n.id,
                        NodeMemo {
                            family: doc.font_family.clone(),
                            asset: asset.map(|a| a.svg.clone()),
                            svg: svg.clone(),
                            node: local,
                        },
                    );
                    svg
                }
            },
            None => node_svg(&doc.font_family, asset, &local()),
        };
        parts.push(Fragment { svg, offset });
    }
    for (_, line, text) in lines {
        parts.push(line);
        parts.extend(text);
    }
    parts
}
/// 位置のほかは同じ図形か。変わっていない図形を写さずに比べる（項目を足したら、ここも変える）。
fn same_but_place(a: &Node, b: &Node) -> bool {
    let Node {
        id,
        shape,
        rect,
        label,
        fill,
        stroke,
        line_width,
        font_size,
        asset,
        group,
        locked,
        flip_h,
        flip_v,
        tail,
        text,
        icon_color,
        layer,
        style,
    } = a;
    *id == b.id
        && *shape == b.shape
        && (rect.w, rect.h) == (b.rect.w, b.rect.h)
        && *label == b.label
        && (*fill, *stroke) == (b.fill, b.stroke)
        && (*line_width, *font_size) == (b.line_width, b.font_size)
        && (*asset, *group, *locked) == (b.asset, b.group, b.locked)
        && (*flip_h, *flip_v, *tail) == (b.flip_h, b.flip_v, b.tail)
        && *text == b.text
        && (*icon_color, *layer) == (b.icon_color, b.layer)
        && *style == b.style
}
/// WebP の大きさ。
fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| b.get(i).copied().map(u32::from);
    let data = b.get(20..)?;
    match b.get(8..16)? {
        b"WEBPVP8X" => {
            let side = |i| Some((at(i)? | at(i + 1)? << 8 | at(i + 2)? << 16) + 1);
            Some((side(24)?, side(27)?))
        }
        b"WEBPVP8L" if data.first() == Some(&0x2f) => {
            let v = at(21)? | at(22)? << 8 | at(23)? << 16 | at(24)? << 24;
            Some(((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1))
        }
        b"WEBPVP8 " if data.get(3..6) == Some(&[0x9d, 1, 0x2a]) => {
            let side = |i| Some((at(i)? | at(i + 1)? << 8) & 0x3fff);
            Some((side(26)?, side(28)?))
        }
        _ => None,
    }
}
/// JPEG を 1 枚入れた SVG。大きさは SOF から読む。
fn jpeg_svg(bytes: &[u8]) -> Option<String> {
    let mut i = 2;
    let (w, h) = loop {
        if *bytes.get(i)? != 0xff {
            return None;
        }
        let marker = *bytes.get(i + 1)?;
        if marker == 0xff {
            i += 1;
            continue;
        }
        let be =
            |at: usize| Some(usize::from(*bytes.get(at)?) << 8 | usize::from(*bytes.get(at + 1)?));
        let length = be(i + 2)?;
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            break (be(i + 7)?, be(i + 5)?);
        }
        i += 2 + length;
    };
    if w == 0 || h == 0 || w * h > 64_000_000 {
        return None;
    }
    Some(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><image width='{w}' height='{h}' href='data:image/jpeg;base64,{}'/></svg>",
        STANDARD.encode(bytes)
    ))
}
fn polyline(points: &[Point]) -> String {
    let points: Vec<_> = points.iter().map(|p| format!("{} {}", p.x, p.y)).collect();
    format!("M {}", points.join(" L "))
}
/// 図形 1 つの SVG（文書の座標のまま。呼び出し側で左上を原点にした図形を渡す）。
fn node_svg(family: &str, asset: Option<&Asset>, n: &Node) -> String {
    let style = &n.style;
    let mut s = String::new();
    let c = n.rect.center();
    let turn = (style.rotation != 0.)
        .then(|| format!("<g transform='rotate({} {} {})'>", style.rotation, c.x, c.y));
    let open = |s: &mut String| s.extend(turn.as_deref());
    let close = |s: &mut String| {
        if turn.is_some() {
            s.push_str("</g>");
        }
    };
    if style.opacity < 100 {
        s.push_str(&format!(
            "<g opacity='{}'>",
            f64::from(style.opacity) / 100.
        ));
    }
    // 画像・テキストには影を付けない
    if style.shadow && (style.outline || !matches!(n.shape, Shape::Icon | Shape::Text)) {
        let mut shade = n.clone();
        shade.style.gradient = None;
        (shade.fill, shade.stroke) = (style::SHADOW_COLOR, style::SHADOW_COLOR);
        s.push_str(&format!(
            "<g transform='translate({} {})' opacity='{}'>",
            style::SHADOW.0,
            style::SHADOW.1,
            style::SHADOW_OPACITY
        ));
        open(&mut s);
        body_svg(&mut s, asset.filter(|_| style.outline), &shade);
        close(&mut s);
        s.push_str("</g>");
    }
    open(&mut s);
    body_svg(&mut s, asset, n);
    if style.opacity < 100 {
        close(&mut s);
        s.push_str("</g>");
        open(&mut s);
    }
    label::node_svg(&mut s, family, n);
    close(&mut s);
    s
}
/// 図形の塗りと線（回転・透明度・影・文字を除く）。
fn body_svg(s: &mut String, asset: Option<&Asset>, n: &Node) {
    let r = n.rect;
    let x = r.x;
    let y = r.y;
    let w = r.w;
    let h = r.h;
    let hollow = n.style.no_fill || matches!(n.shape, Shape::Text | Shape::Frame);
    let fill = match n.style.gradient {
        _ if hollow => "none".to_owned(),
        Some((end, 4)) if !matches!(n.shape, Shape::Icon | Shape::Junction) => {
            s.push_str(&format!(
                "<defs><radialGradient id='fill{}'><stop offset='0' stop-color='{}'/><stop offset='1' stop-color='{}'/></radialGradient></defs>",
                n.id,
                color(n.fill),
                color(end)
            ));
            format!("url(#fill{})", n.id)
        }
        Some((end, direction)) if !matches!(n.shape, Shape::Icon | Shape::Junction) => {
            // 雲は 100×80 の座標で描いてから伸ばす
            let b = if n.shape == Shape::Cloud {
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 100.,
                    h: 80.,
                }
            } else {
                r
            };
            let (left, top, right, bottom) = (b.x, b.y, b.x + b.w, b.y + b.h);
            let [x1, y1, x2, y2] = match direction {
                1 => [left, top, right, top],
                2 => [left, bottom, left, top],
                3 => [right, top, left, top],
                _ => [left, top, left, bottom],
            };
            s.push_str(&format!(
                "<defs><linearGradient id='fill{}' gradientUnits='userSpaceOnUse' x1='{x1}' y1='{y1}' x2='{x2}' y2='{y2}'><stop offset='0' stop-color='{}'/><stop offset='1' stop-color='{}'/></linearGradient></defs>",
                n.id,
                color(n.fill),
                color(end)
            ));
            format!("url(#fill{})", n.id)
        }
        _ => color(n.fill),
    };
    let line = format!(
        "stroke='{}' stroke-width='{}'{}{}",
        if n.style.no_stroke {
            "none".into()
        } else {
            color(n.stroke)
        },
        n.line_width,
        style::dash_attr(&n.style.dash),
        style::opacity_attr("stroke", n.style.stroke_opacity)
    );
    let attrs = format!(
        "fill='{fill}'{} {line}",
        style::opacity_attr("fill", n.style.fill_opacity)
    );
    // 反転は図形だけに掛け、文字は反転しない
    let flipped = (n.flip_h || n.flip_v) && shapes::geometry(n.shape).is_none();
    if flipped {
        let c = r.center();
        s.push_str(&format!(
            "<g transform='translate({} {}) scale({} {}) translate({} {})'>",
            c.x,
            c.y,
            if n.flip_h { -1 } else { 1 },
            if n.flip_v { -1 } else { 1 },
            -c.x,
            -c.y
        ));
    }
    if !n.style.picture.is_empty() {
        // 取り込んでいない画像の印
        let side = w.min(h).min(48.) * 0.5;
        let (cx, cy) = (x + w / 2., y + h / 2.);
        let (l, t) = (cx - side / 2., cy - side * 0.4);
        s.push_str(&format!(
            "<g fill='none' stroke='#a0a0a0' stroke-width='1'><rect x='{l}' y='{t}' width='{side}' height='{}'/><circle cx='{}' cy='{}' r='{}'/><path d='M {l} {} L {} {} L {} {} L {} {} L {} {}'/></g>",
            side * 0.8,
            l + side * 0.28, t + side * 0.24, side * 0.09,
            t + side * 0.7, l + side * 0.32, t + side * 0.45, l + side * 0.5, t + side * 0.62,
            l + side * 0.7, t + side * 0.35, l + side, t + side * 0.65,
        ));
    }
    match n.shape{
        Shape::Rectangle|Shape::Rounded|Shape::Frame=>s.push_str(&format!("<rect x='{x}' y='{y}' width='{w}' height='{h}' rx='{}' {attrs}/>",if n.shape==Shape::Rounded{12.}else{0.})),
        Shape::Ellipse=>s.push_str(&format!("<ellipse cx='{}' cy='{}' rx='{}' ry='{}' {attrs}/>",x+w/2.,y+h/2.,w/2.,h/2.)),
        Shape::Diamond=>s.push_str(&format!("<path d='M {} {y} L {} {} L {} {} L {x} {} Z' {attrs}/>",x+w/2.,x+w,y+h/2.,x+w/2.,y+h,y+h/2.)),
        Shape::Triangle=>s.push_str(&format!("<path d='M {} {y} L {} {} H {x} Z' {attrs}/>",x+w/2.,x+w,y+h)),
        Shape::Cylinder=>{
            let ry=(h/6.).min(w/4.);
            s.push_str(&format!("<path d='M {x} {} V {} A {} {ry} 0 0 0 {} {} V {} Z' {attrs}/><ellipse cx='{}' cy='{}' rx='{}' ry='{ry}' {attrs}/>",y+ry,y+h-ry,w/2.,x+w,y+h-ry,y+ry,x+w/2.,y+ry,w/2.));
        },
        Shape::Cloud=>s.push_str(&format!("<path transform='translate({x} {y}) scale({} {})' d='M 18 65 C -5 65 -5 30 18 30 C 12 0 55 -8 62 15 C 88 0 105 25 90 38 C 115 55 96 80 78 70 H 20 Z' {attrs}/>",w/100.,h/80.)),
        Shape::Icon if n.style.outline=>{if let Some(a)=asset{let (svg,o)=crate::tint::outline(n,a);s.push_str(&format!("<image x='{}' y='{}' width='{}' height='{}' preserveAspectRatio='none' href='data:image/svg+xml;base64,{}'/>",o.x,o.y,o.w,o.h,STANDARD.encode(svg.as_bytes())));}},
        Shape::Icon=>{if let Some(a)=asset{s.push_str(&icon_image(n,a,label::icon_image_rect(n)));}},
        Shape::Text=>{}
        Shape::Junction=>s.push_str(&format!("<circle cx='{}' cy='{}' r='{}' fill='#243044'/>",x+w/2.,y+h/2.,w.min(h)/2.)),
        _=>{
            let geometry=shapes::node_geometry(n).expect("extended shape geometry");
            s.push_str(&format!("<path d='{}' fill-rule='evenodd' {attrs}/>",geometry.outline.svg(r)));
            s.push_str(&format!("<path d='{}' fill='none' {line}/>",geometry.detail.svg(r)));
        },
    }
    if flipped {
        s.push_str("</g>");
    }
}
fn arrow(s: &mut String, a: Point, b: Point, c: u32, width: f64) {
    let l = a.distance(b);
    if l < 0.01 {
        return;
    }
    let ux = (b.x - a.x) / l;
    let uy = (b.y - a.y) / l;
    let size = 8. + width;
    s.push_str(&format!(
        "<path d='M {} {} L {} {} L {} {} Z' fill='{}'/>",
        b.x,
        b.y,
        b.x - ux * size - uy * size / 2.,
        b.y - uy * size + ux * size / 2.,
        b.x - ux * size + uy * size / 2.,
        b.y - uy * size - ux * size / 2.,
        color(c)
    ));
}
#[cfg(test)]
mod flat_tests {
    use super::*;
    #[test]
    fn icon_cache_handles_motion_source_changes_zoom_and_offscreen_assets() {
        let renderer = Renderer::new(None);
        let mut doc = Document {
            snap: false,
            jumps: false,
            ..Default::default()
        };
        doc.assets.push(Asset{id:1,name:"square".into(),source:String::new(),svg:"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><rect width='20' height='20' fill='red'/></svg>".into()});
        doc.next_id = 2;
        doc.add_node(Shape::Icon, Point::new(10., 10.), Some(1));
        doc.nodes[0].label.clear();
        doc.nodes[0].rect.w = 20.;
        doc.nodes[0].rect.h = 44.;
        let options = Export {
            bounds: Rect {
                x: 0.,
                y: 0.,
                w: 120.,
                h: 80.,
            },
            background: Some(0xffffff),
            grid: false,
            text: false,
            selected: vec![],
        };
        let image = renderer.raster_flat_icons(&doc, &options, 1.).unwrap();
        assert_eq!(image.pixel(15, 15).unwrap().red(), 255);
        assert_eq!(image.pixel(15, 15).unwrap().green(), 0);
        doc.nodes[0].rect.x = 80.;
        doc.assets[0].svg = doc.assets[0].svg.replace("red", "blue");
        let moved = renderer.raster_flat_icons(&doc, &options, 1.).unwrap();
        assert_eq!(moved.pixel(15, 15).unwrap().green(), 255);
        assert_eq!(moved.pixel(85, 15).unwrap().blue(), 255);
        assert_eq!(moved.pixel(85, 15).unwrap().red(), 0);
        for scale in [0.5, 1.25, 2.] {
            let flat = renderer.raster_flat_icons(&doc, &options, scale).unwrap();
            let full = renderer.raster(&doc, &options, scale).unwrap();
            // Fractional transforms can round an antialiased edge by one channel level.
            let difference = flat
                .data()
                .iter()
                .zip(full.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                difference <= 1,
                "scale {scale}: maximum channel difference {difference}; {:?}",
                flat.data()
                    .chunks_exact(4)
                    .zip(full.data().chunks_exact(4))
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .take(6)
                    .map(|(i, (a, b))| (i % flat.width() as usize, i / flat.width() as usize, a, b))
                    .collect::<Vec<_>>()
            );
        }
        doc.assets.push(Asset {
            id: 3,
            name: "unseen".into(),
            source: String::new(),
            svg: "invalid SVG".into(),
        });
        doc.next_id = 4;
        doc.add_node(Shape::Icon, Point::new(10000., 10000.), Some(3));
        doc.nodes[1].label.clear();
        assert!(renderer.raster_flat_icons(&doc, &options, 1.).is_ok());
        let pan = Export {
            bounds: Rect {
                x: 9990.,
                y: 9990.,
                w: 120.,
                h: 80.,
            },
            ..options.clone()
        };
        assert!(renderer.raster_flat_icons(&doc, &pan, 1.).is_err());
        doc.nodes.pop();
        doc.nodes[0].shape = Shape::Rectangle;
        let fallback = renderer.raster_flat_icons(&doc, &options, 1.).unwrap();
        assert_eq!(
            fallback.data(),
            renderer.raster(&doc, &options, 1.).unwrap().data()
        );
    }
}
