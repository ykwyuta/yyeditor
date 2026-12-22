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
}
/// 図形・線ごとの前回の SVG（変わっていないものは作り直さない）。
#[derive(Default)]
struct Memo {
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
    text: Option<String>,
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
/// 背景なしで描いた前回の画像（選択表示の前）。表示範囲・倍率が同じなら、
/// 変わった図形・線の範囲だけを描き直す。
struct LastFrame {
    bounds: Rect,
    scale: f64,
    layers: Vec<Piece>,
    pixmap: tiny_skia::Pixmap,
    /// 変わった範囲を描く作業用（同じ大きさにして、線の切り取り方を全体描画とそろえる）
    scratch: Option<tiny_skia::Pixmap>,
}
/// 断片の SVG 文字列ごとの解析結果。編集で変わった図形・線だけを解析し直す。
#[derive(Default)]
struct Parts {
    trees: std::collections::HashMap<String, (Arc<usvg::Tree>, u64)>,
    /// 何回目の描画で使ったか（古いものから捨てる）
    clock: u64,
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
        }
    }
    fn options(&self) -> usvg::Options<'static> {
        let mut o = usvg::Options {
            fontdb: self.fonts.clone(),
            ..Default::default()
        };
        o.image_href_resolver.resolve_string = Box::new(|_, _| None);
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
        let svg = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            if bytes.len() < 24 {
                return Err("不正な PNG です".into());
            }
            let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
            check_size(w, h)?;
            tiny_skia::Pixmap::decode_png(bytes).map_err(|e| e.to_string())?;
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><image width='{w}' height='{h}' href='data:image/png;base64,{}'/></svg>",
                STANDARD.encode(bytes)
            )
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
            draw_layers(&layers, transform, &mut pixmap);
            if incremental {
                *self.last.lock().unwrap() = Some(LastFrame {
                    bounds: options.bounds,
                    scale,
                    layers: layers.clone(),
                    pixmap: pixmap.clone(),
                    scratch: None,
                });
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
    /// 前回と同じ表示範囲・倍率なら、増えた・消えた断片の範囲だけを描き直して
    /// `pixmap` に入れる。使えないときは false（全体を描く）。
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
            f.bounds == options.bounds
                && f.scale == scale
                && f.pixmap.width() == pixmap.width()
                && f.pixmap.height() == pixmap.height()
        }) else {
            return false;
        };
        let key = Piece::key;
        let old: HashSet<_> = frame.layers.iter().map(key).collect();
        let new: HashSet<_> = layers.iter().map(key).collect();
        // 残った断片の重なり順が変わったときは全体を描く
        let kept_old = frame.layers.iter().map(key).filter(|k| new.contains(k));
        let kept_new = layers.iter().map(key).filter(|k| old.contains(k));
        if !kept_old.eq(kept_new) {
            return false;
        }
        let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
        let changed = frame
            .layers
            .iter()
            .filter(|t| !new.contains(&key(t)))
            .chain(layers.iter().filter(|t| !old.contains(&key(t))));
        let mut dirty: Option<tiny_skia::Rect> = None;
        for tree in changed {
            let Some(b) = tree.screen_bounds(transform) else {
                continue;
            };
            dirty = Some(match dirty {
                Some(d) => tiny_skia::Rect::from_ltrb(
                    d.left().min(b.left()),
                    d.top().min(b.top()),
                    d.right().max(b.right()),
                    d.bottom().max(b.bottom()),
                )
                .unwrap_or(d),
                None => b,
            });
        }
        if let Some(d) = dirty {
            // 縁のぼかし分を足して画素の境目にそろえる
            let left = (d.left().floor() - 2.).max(0.);
            let top = (d.top().floor() - 2.).max(0.);
            let right = (d.right().ceil() + 2.).min(w);
            let bottom = (d.bottom().ceil() + 2.).min(h);
            if right > left && bottom > top {
                if (right - left) * (bottom - top) > w * h * 0.5 {
                    return false;
                }
                let region = tiny_skia::IntRect::from_ltrb(
                    left as i32,
                    top as i32,
                    right as i32,
                    bottom as i32,
                )
                .expect("non-empty region");
                // tiny-skia は画像の端で切り取った線のぼかしが少し変わるため、部分画像ではなく
                // 同じ大きさの作業用画像に、範囲に掛かる断片だけを描いてから範囲を写す
                let scratch = match &mut frame.scratch {
                    Some(p) => p,
                    slot => match tiny_skia::Pixmap::new(pixmap.width(), pixmap.height()) {
                        Some(p) => slot.insert(p),
                        None => return false,
                    },
                };
                let area = region.to_rect();
                scratch.fill_rect(
                    area,
                    &tiny_skia::Paint {
                        blend_mode: tiny_skia::BlendMode::Clear,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
                let touching: Vec<_> = layers
                    .iter()
                    .filter(|t| {
                        t.screen_bounds(transform).is_some_and(|b| {
                            b.right() >= area.left()
                                && b.left() <= area.right()
                                && b.bottom() >= area.top()
                                && b.top() <= area.bottom()
                        })
                    })
                    .cloned()
                    .collect();
                draw_layers(&touching, transform, scratch);
                let Some(inner) = scratch.clone_rect(region) else {
                    return false;
                };
                frame.pixmap.draw_pixmap(
                    region.x(),
                    region.y(),
                    inner.as_ref(),
                    &tiny_skia::PixmapPaint {
                        blend_mode: tiny_skia::BlendMode::Source,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
        }
        frame.layers = layers.to_vec();
        pixmap.data_mut().copy_from_slice(frame.pixmap.data());
        true
    }
    /// 文書の断片ごとの解析結果（描く順）。前回までに解析した断片は使い回し、
    /// 新しい断片だけを解析する。
    fn layers(&self, doc: &Document) -> Result<Vec<Piece>> {
        let parts = fragments(doc, Some(&mut self.memo.lock().unwrap()));
        let mut missing: Vec<&String> = {
            let cache = self.parts.lock().unwrap();
            parts
                .iter()
                .map(|p| &p.svg)
                .filter(|p| !cache.trees.contains_key(*p))
                .collect()
        };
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
        let layers = parts
            .iter()
            .map(|p| {
                let entry = cache.trees.get_mut(&p.svg).expect("parsed fragment");
                entry.1 = clock;
                Piece {
                    tree: entry.0.clone(),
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
            || doc.layers.len() > 1
            || doc.layers.iter().any(|l| !l.visible)
            || doc.nodes.iter().any(|n| {
                n.shape != Shape::Icon
                    || !n.label.is_empty()
                    || n.flip_h
                    || n.flip_v
                    || n.text.position != LabelPosition::Auto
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
fn screen_bounds(tree: &usvg::Tree, transform: tiny_skia::Transform) -> Option<tiny_skia::Rect> {
    if !tree.root().has_children() {
        return None;
    }
    tree.root()
        .abs_layer_bounding_box()
        .transform(transform)
        .map(|b| b.to_rect())
}
/// 断片を順に描く。画面外の断片は中を見ずに飛ばす。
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
                        resvg::render(
                            tree,
                            transform.post_translate(-left as f32, -top as f32),
                            &mut icon.as_mut(),
                        );
                        pixmap.draw_pixmap(
                            left,
                            top,
                            icon.as_ref(),
                            &tiny_skia::PixmapPaint::default(),
                            tiny_skia::Transform::identity(),
                            None,
                        );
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
    let mut s = String::new();
    let selected: HashSet<_> = ids.iter().copied().collect();
    let mut groups = std::collections::HashMap::<Id, (usize, usize)>::new();
    for (id, group) in doc
        .nodes
        .iter()
        .map(|n| (n.id, n.group))
        .chain(doc.connectors.iter().map(|c| (c.id, c.group)))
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
        .filter(|n| selected.contains(&n.id) && router::overlap(n.rect.expand(6.), clip))
    {
        let b = n.rect.expand(3.);
        s.push_str(&format!("<rect x='{}' y='{}' width='{}' height='{}' fill='none' stroke='#3974d7' stroke-dasharray='4 3'/>",b.x,b.y,b.w,b.h));
        if single && !n.group.is_some_and(|g| complete.contains(&g)) && !n.locked {
            for handle in editing::Handle::ALL {
                let p = handle.point(n.rect);
                s.push_str(&format!(
                    "<rect x='{}' y='{}' width='7' height='7' fill='white' stroke='#3974d7'/>",
                    p.x - 3.5,
                    p.y - 3.5
                ));
            }
            // 吹き出しのしっぽの先（黄色のひし形）
            if let Some(p) = shapes::tail_point(n) {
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
    }
    let nodes: std::collections::HashMap<_, _> = doc.nodes.iter().map(|n| (n.id, n)).collect();
    let endpoint = |e| match e {
        Endpoint::Free(p) => p,
        Endpoint::Attached { node, side } => nodes
            .get(&node)
            .map_or(Point::default(), |n| ports::point(n, side)),
    };
    for c in doc.connectors.iter().filter(|c| selected.contains(&c.id)) {
        for p in [endpoint(c.start), endpoint(c.end)]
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
    let mut lines: Vec<(usize, Fragment, Option<Fragment>)> =
        Vec::with_capacity(doc.connectors.len());
    let routes = router::Router::new(doc).all();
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
        let points = &points[i];
        // 文字は別の断片にし、中ほどの点を原点に書く（線の形が変わっても解析し直さない）
        let text = text.map(|svg| Fragment {
            svg,
            offset: points[points.len() / 2],
        });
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
    ) -> (String, Option<String>) {
        let path = geometry::path_with(doc, i, &route.points, &route.curve, bridges);
        let mut s = String::new();
        s.push_str(&format!("<g id='line{}'>", c.id));
        let dash = if c.dashed {
            " stroke-dasharray='6 4'"
        } else {
            ""
        };
        s.push_str(&format!(
            "<path d='{path}' fill='none' stroke='{}' stroke-width='{}'{dash}/>",
            color(if route.resolved { c.color } else { 0xc53232 }),
            c.width
        ));
        let points = &route.points;
        if points.len() > 1 {
            if c.arrow_end {
                arrow(
                    &mut s,
                    points[points.len() - 2],
                    points[points.len() - 1],
                    c.color,
                    c.width,
                );
            }
            if c.arrow_start {
                arrow(&mut s, points[1], points[0], c.color, c.width);
            }
        }
        s.push_str("</g>");
        let text = (points.len() > 1 && !c.label.is_empty()).then(|| {
            let mut svg = String::new();
            label::connector_svg(&mut svg, &doc.font_family, c, Point::default());
            svg
        });
        (s, text)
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
        let local = Node {
            rect: Rect {
                x: 0.,
                y: 0.,
                ..n.rect
            },
            ..n.clone()
        };
        let asset = local
            .asset
            .filter(|_| local.shape == Shape::Icon)
            .and_then(|id| assets.get(&id).copied());
        let svg = match memo.as_deref_mut() {
            Some(memo) => match memo.nodes.get(&n.id) {
                Some(m)
                    if m.node == local
                        && m.family == doc.font_family
                        && m.asset.as_deref() == asset.map(|a| a.svg.as_str()) =>
                {
                    m.svg.clone()
                }
                _ => {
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
            None => node_svg(&doc.font_family, asset, &local),
        };
        parts.push(Fragment { svg, offset });
    }
    for (_, line, text) in lines {
        parts.push(line);
        parts.extend(text);
    }
    parts
}
/// 図形 1 つの SVG（文書の座標のまま。呼び出し側で左上を原点にした図形を渡す）。
fn node_svg(family: &str, asset: Option<&Asset>, n: &Node) -> String {
    let mut s = String::new();
    let r = n.rect;
    let x = r.x;
    let y = r.y;
    let w = r.w;
    let h = r.h;
    let attrs = format!(
        "fill='{}' stroke='{}' stroke-width='{}'",
        if matches!(n.shape, Shape::Text | Shape::Frame) {
            "none".into()
        } else {
            color(n.fill)
        },
        color(n.stroke),
        n.line_width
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
        Shape::Icon=>{if let Some(a)=asset{let i=label::icon_image_rect(n);s.push_str(&format!("<image x='{}' y='{}' width='{}' height='{}' preserveAspectRatio='xMidYMid meet' href='data:image/svg+xml;base64,{}'/>",i.x,i.y,i.w,i.h,STANDARD.encode(crate::tint::icon_svg(n,a).as_bytes())));}},
        Shape::Text=>{}
        Shape::Junction=>s.push_str(&format!("<circle cx='{}' cy='{}' r='{}' fill='#243044'/>",x+w/2.,y+h/2.,w.min(h)/2.)),
        _=>{
            let geometry=shapes::node_geometry(n).expect("extended shape geometry");
            s.push_str(&format!("<path d='{}' fill-rule='evenodd' {attrs}/>",geometry.outline.svg(r)));
            s.push_str(&format!("<path d='{}' fill='none' stroke='{}' stroke-width='{}'/>",geometry.detail.svg(r),color(n.stroke),n.line_width));
        },
    }
    if flipped {
        s.push_str("</g>");
    }
    label::node_svg(&mut s, family, n);
    s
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
