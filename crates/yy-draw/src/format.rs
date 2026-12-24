//! Versioned binary envelope, bounded decoding and atomic replacement.
use crate::*;
use std::{
    io::{Read, Write},
    path::Path,
};
const MAGIC: &[u8; 8] = b"YYDRAW\0\0";
const LIMIT: usize = 64 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub kind: [u8; 4],
    pub flags: u32,
    pub id: u64,
    pub data: Vec<u8>,
}
pub fn encode(doc: &Document) -> Result<Vec<u8>> {
    doc.validate()?;
    let mut model = doc.clone();
    model.assets.clear();
    model.extra_chunks.clear();
    let mut chunks = vec![
        Chunk {
            kind: *b"DOCS",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&model).map_err(|e| e.to_string())?,
        },
        Chunk {
            kind: *b"ASTS",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&doc.assets).map_err(|e| e.to_string())?,
        },
    ];
    let corners: Vec<_> = doc
        .connectors
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.connectors))
        .filter(|c| c.corner_radius > 0.)
        .map(|c| (c.id, c.corner_radius))
        .collect();
    if !corners.is_empty() {
        chunks.push(Chunk {
            kind: *b"CRNR",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&corners).map_err(|e| e.to_string())?,
        });
    }
    let groups: Vec<_> = doc
        .connectors
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.connectors))
        .filter_map(|c| c.group.map(|group| (c.id, group)))
        .collect();
    if !groups.is_empty() {
        chunks.push(Chunk {
            kind: *b"GRPS",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&groups).map_err(|e| e.to_string())?,
        });
    }
    // 反転・吹き出しのしっぽ: (ID, 1=左右 2=上下, しっぽの先)
    let styles: Vec<(Id, u8, Option<Point>)> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .filter(|n| n.flip_h || n.flip_v || n.tail.is_some())
        .map(|n| (n.id, u8::from(n.flip_h) | u8::from(n.flip_v) << 1, n.tail))
        .collect();
    if !styles.is_empty() {
        chunks.push(Chunk {
            kind: *b"NSTY",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&styles).map_err(|e| e.to_string())?,
        });
    }
    // 文字の書式: (ID, 位置, 基準, 色, Markdown)。既定と違う図形・線だけ
    let text_styles: Vec<TextEntry> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .map(|n| (n.id, n.text))
        .chain(
            doc.connectors
                .iter()
                .chain(doc.pages.iter().flat_map(|p| &p.connectors))
                .map(|c| (c.id, c.text)),
        )
        .filter(|(_, t)| *t != TextStyle::default())
        .map(|(id, t)| {
            (
                id,
                t.position.index(),
                t.anchor.index(),
                t.color,
                t.markdown,
            )
        })
        .collect();
    if !text_styles.is_empty() {
        chunks.push(Chunk {
            kind: *b"TSTY",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&text_styles).map_err(|e| e.to_string())?,
        });
    }
    // アイコン画像の色: (ID, 色)
    let icon_colors: Vec<(Id, u32)> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .filter_map(|n| n.icon_color.map(|c| (n.id, c)))
        .collect();
    if !icon_colors.is_empty() {
        chunks.push(Chunk {
            kind: *b"ICOL",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&icon_colors).map_err(|e| e.to_string())?,
        });
    }
    // レイヤー: (一覧, 今のレイヤー, レイヤー 0 以外に置いた図形・線)
    let layered: Vec<(Id, Id)> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .map(|n| (n.id, n.layer))
        .chain(
            doc.connectors
                .iter()
                .chain(doc.pages.iter().flat_map(|p| &p.connectors))
                .map(|c| (c.id, c.layer)),
        )
        .filter(|(_, l)| *l != 0)
        .collect();
    let has_layers = doc.layers != [Layer::base()] || doc.active_layer != 0 || !layered.is_empty();
    if has_layers {
        chunks.push(Chunk {
            kind: *b"LAYR",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&(&doc.layers, doc.active_layer, &layered))
                .map_err(|e| e.to_string())?,
        });
    }
    // 曲線の線の ID
    let curved: Vec<Id> = doc
        .connectors
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.connectors))
        .filter(|c| c.curved)
        .map(|c| c.id)
        .collect();
    if !curved.is_empty() {
        chunks.push(Chunk {
            kind: *b"CURV",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&curved).map_err(|e| e.to_string())?,
        });
    }
    // グループのリンク: 今あるグループで、自分以外へリンクするものだけ
    let groups_in_use: std::collections::HashSet<Id> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .filter_map(|n| n.group)
        .chain(
            doc.connectors
                .iter()
                .chain(doc.pages.iter().flat_map(|p| &p.connectors))
                .filter_map(|c| c.group),
        )
        .chain(doc.live_groups())
        .collect();
    let links: Vec<(Id, Id)> = doc
        .links
        .iter()
        .filter(|(g, l)| g != l && groups_in_use.contains(g))
        .map(|(g, l)| (*g, *l))
        .collect();
    if !links.is_empty() {
        chunks.push(Chunk {
            kind: *b"GLNK",
            flags: 1,
            id: 0,
            data: postcard::to_allocvec(&links).map_err(|e| e.to_string())?,
        });
    }
    let mut push = |kind: &[u8; 4], data: std::result::Result<Vec<u8>, postcard::Error>| {
        chunks.push(Chunk {
            kind: *kind,
            flags: 1,
            id: 0,
            data: data.map_err(|e| e.to_string())?,
        });
        Ok::<_, String>(())
    };
    // 図形・線の追加の書式: (ID, 書式)。既定と違うものだけ
    let node_styles: Vec<(Id, &NodeStyle)> = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .filter(|n| n.style != Styled::default())
        .map(|n| (n.id, &*n.style))
        .collect();
    if !node_styles.is_empty() {
        push(b"NSTX", postcard::to_allocvec(&node_styles))?;
    }
    let line_styles: Vec<(Id, &LineStyle)> = doc
        .connectors
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.connectors))
        .filter(|c| c.style != Styled::default())
        .map(|c| (c.id, &*c.style))
        .collect();
    if !line_styles.is_empty() {
        push(b"LSTX", postcard::to_allocvec(&line_styles))?;
    }
    // ページの背景色: (ページの番号, 色)
    let backgrounds: Vec<(usize, u32)> = doc
        .pages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.background.map(|c| (i, c)))
        .collect();
    if !backgrounds.is_empty() {
        push(b"PGBG", postcard::to_allocvec(&backgrounds))?;
    }
    // グループの親・容器・折りたたみ: (グループ, 情報)。今あるグループだけ
    let nesting: Vec<(Id, &GroupInfo)> = (doc.groups.iter())
        .filter(|(g, _)| groups_in_use.contains(g))
        .map(|(g, i)| (*g, i))
        .collect();
    if !nesting.is_empty() {
        push(b"GTRE", postcard::to_allocvec(&nesting))?;
    }
    // ページごとのレイヤー: (共通のレイヤーの控え, (ページの番号, レイヤー))
    let own_layers: Vec<(usize, &PageLayers)> = (doc.pages.iter().enumerate())
        .filter_map(|(i, p)| Some((i, p.layers.as_ref()?)))
        .collect();
    if !own_layers.is_empty() {
        push(
            b"PLYR",
            postcard::to_allocvec(&(&doc.shared_layers, &own_layers)),
        )?;
    }
    for chunk in &doc.extra_chunks {
        if chunk.flags & 1 != 0
            || (chunk.id == 0
                && matches!(
                    &chunk.kind,
                    b"DOCS"
                        | b"ASTS"
                        | b"CRNR"
                        | b"GRPS"
                        | b"NSTY"
                        | b"TSTY"
                        | b"ICOL"
                        | b"LAYR"
                        | b"CURV"
                        | b"GLNK"
                        | b"NSTX"
                        | b"LSTX"
                        | b"PGBG"
                        | b"GTRE"
                        | b"PLYR"
                ))
        {
            return Err("未知の必須チャンクは保存できません".into());
        }
        chunks.push(chunk.clone());
    }
    if chunks.len() > 10000 {
        return Err("チャンク数が多すぎます".into());
    }
    let directory = 4 + chunks.len() * 64;
    let mut offset = directory;
    let mut body = Vec::new();
    body.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    let mut ids = std::collections::HashSet::new();
    for c in &chunks {
        if !ids.insert((c.kind, c.id)) {
            return Err("チャンクの ID が重複しています".into());
        }
        body.extend_from_slice(&c.kind);
        body.extend_from_slice(&c.flags.to_le_bytes());
        body.extend_from_slice(&c.id.to_le_bytes());
        body.extend_from_slice(&(offset as u64).to_le_bytes());
        body.extend_from_slice(&(c.data.len() as u64).to_le_bytes());
        body.extend_from_slice(blake3::hash(&c.data).as_bytes());
        offset = offset
            .checked_add(c.data.len())
            .ok_or("ファイルが大きすぎます")?;
    }
    for c in chunks {
        body.extend(c.data);
    }
    if body.len() > LIMIT {
        return Err("ファイルは 64 MiB までです".into());
    }
    let mut bytes = Vec::with_capacity(body.len() + 52);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&1u16.to_le_bytes());
    let extended = doc
        .connectors
        .iter()
        .chain(doc.pages.iter().flat_map(|p| p.connectors.iter()))
        .any(|c| {
            [c.start, c.end]
                .iter()
                .any(|e| matches!(e,Endpoint::Attached{side,..} if *side>=4))
        });
    let on_line = (doc.connectors.iter())
        .chain(doc.pages.iter().flat_map(|p| &p.connectors))
        .any(|c| {
            [c.start, c.end]
                .iter()
                .any(|e| matches!(e, Endpoint::OnLine { .. }))
        });
    let new_shapes = doc
        .nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .any(|n| n.shape.is_extended());
    let minor: u16 = if !node_styles.is_empty()
        || !line_styles.is_empty()
        || !backgrounds.is_empty()
        || !nesting.is_empty()
        || !own_layers.is_empty()
        || on_line
    {
        10
    } else if has_layers || !curved.is_empty() || !links.is_empty() {
        9
    } else if !icon_colors.is_empty() {
        8
    } else if !text_styles.is_empty() {
        7
    } else if !styles.is_empty() {
        6
    } else if new_shapes {
        5
    } else if !groups.is_empty() {
        4
    } else if !corners.is_empty() {
        3
    } else if extended {
        2
    } else {
        1
    };
    bytes.extend_from_slice(&minor.to_le_bytes());
    bytes.extend_from_slice(&(body.len() as u64).to_le_bytes());
    bytes.extend_from_slice(blake3::hash(&body).as_bytes());
    bytes.extend(body);
    Ok(bytes)
}
pub fn decode(bytes: &[u8]) -> Result<Document> {
    if bytes.len() < 52 || &bytes[..8] != MAGIC {
        return Err("yydraw 形式ではありません".into());
    }
    if bytes[8..10] != [1, 0] || u16::from_le_bytes(bytes[10..12].try_into().unwrap()) > 10 {
        return Err("未対応のファイル版です".into());
    }
    let len = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
    if len > LIMIT as u64 || len != bytes.len() as u64 - 52 {
        return Err("ファイルの長さが不正です".into());
    }
    if blake3::hash(&bytes[52..]).as_bytes() != &bytes[20..52] {
        return Err("ファイルが破損しています".into());
    }
    let doc = if bytes[10..12] == [0, 0] {
        let legacy: Legacy = postcard::from_bytes(&bytes[52..]).map_err(|e| e.to_string())?;
        legacy.into_document()
    } else {
        decode_chunks(&bytes[52..])?
    };
    doc.validate()?;
    Ok(doc)
}
fn decode_chunks(body: &[u8]) -> Result<Document> {
    if body.len() < 4 {
        return Err("チャンク目次がありません".into());
    }
    let count = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
    if count > 10000 || 4 + count * 64 > body.len() {
        return Err("チャンク目次の長さが不正です".into());
    }
    let directory = 4 + count * 64;
    let mut doc = None;
    let mut assets = None;
    let mut corners = Vec::<(Id, f64)>::new();
    let mut groups = Vec::<(Id, Id)>::new();
    let mut styles_data = Vec::<(Id, u8, Option<Point>)>::new();
    let mut text_data = Vec::<TextEntry>::new();
    let mut icon_data = Vec::<(Id, u32)>::new();
    let mut layer_data: Option<LayerEntry> = None;
    let mut curve_data = Vec::<Id>::new();
    let mut link_data = Vec::<(Id, Id)>::new();
    let mut node_style_data = Vec::<(Id, NodeStyle)>::new();
    let mut line_style_data = Vec::<(Id, LineStyle)>::new();
    let mut background_data = Vec::<(usize, u32)>::new();
    let mut nesting_data = Vec::<(Id, GroupInfo)>::new();
    let mut page_layer_data: (Option<PageLayers>, Vec<(usize, PageLayers)>) = (None, vec![]);
    let mut extras = vec![];
    let mut ranges = vec![];
    let mut ids = std::collections::HashSet::new();
    for entry in body[4..directory].chunks_exact(64) {
        let kind: [u8; 4] = entry[..4].try_into().unwrap();
        let flags = u32::from_le_bytes(entry[4..8].try_into().unwrap());
        let id = u64::from_le_bytes(entry[8..16].try_into().unwrap());
        let offset = u64::from_le_bytes(entry[16..24].try_into().unwrap());
        let len = u64::from_le_bytes(entry[24..32].try_into().unwrap());
        let end = offset.checked_add(len).ok_or("チャンクの範囲が不正です")?;
        if offset < directory as u64 || end > body.len() as u64 || !ids.insert((kind, id)) {
            return Err("チャンクの範囲・ID が不正です".into());
        }
        ranges.push((offset, end));
        let data = &body[offset as usize..end as usize];
        if blake3::hash(data).as_bytes() != &entry[32..64] {
            return Err("チャンクが破損しています".into());
        }
        match (&kind, id) {
            (b"DOCS", 0) => {
                doc = Some(postcard::from_bytes::<Document>(data).map_err(|e| e.to_string())?)
            }
            (b"ASTS", 0) => {
                assets = Some(postcard::from_bytes::<Vec<Asset>>(data).map_err(|e| e.to_string())?)
            }
            (b"CRNR", 0) => {
                corners = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"GRPS", 0) => {
                groups = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"NSTY", 0) => {
                styles_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"TSTY", 0) => {
                text_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"ICOL", 0) => {
                icon_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"LAYR", 0) => {
                layer_data = Some(postcard::from_bytes(data).map_err(|e| e.to_string())?);
            }
            (b"CURV", 0) => {
                curve_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"GLNK", 0) => {
                link_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"NSTX", 0) => {
                node_style_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"LSTX", 0) => {
                line_style_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"PGBG", 0) => {
                background_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"GTRE", 0) => {
                nesting_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            (b"PLYR", 0) => {
                page_layer_data = postcard::from_bytes(data).map_err(|e| e.to_string())?;
            }
            _ => {
                if flags & 1 != 0 {
                    return Err("未知の必須機能を含むファイルです".into());
                }
                extras.push(Chunk {
                    kind,
                    flags,
                    id,
                    data: data.to_vec(),
                });
            }
        }
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|p| p[0].1 > p[1].0) {
        return Err("チャンクの範囲が重複しています".into());
    }
    let mut doc = doc.ok_or("文書チャンクがありません")?;
    if !doc.assets.is_empty() {
        return Err("素材の保存領域が重複しています".into());
    }
    doc.assets = assets.ok_or("素材チャンクがありません")?;
    doc.extra_chunks = extras;
    let mut styles = std::collections::HashMap::new();
    for (id, radius) in corners {
        if !radius.is_finite()
            || !(0.0..=10000.).contains(&radius)
            || styles.insert(id, radius).is_some()
        {
            return Err("接続線の角の設定が不正です".into());
        }
    }
    for c in doc
        .connectors
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
    {
        c.corner_radius = styles.remove(&c.id).unwrap_or(0.);
    }
    if !styles.is_empty() {
        return Err("角の設定に対応する接続線がありません".into());
    }
    let mut group_map = std::collections::HashMap::new();
    for (id, group) in groups {
        if group_map.insert(id, group).is_some() {
            return Err("グループの保存情報が重複しています".into());
        }
    }
    for c in doc
        .connectors
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
    {
        c.group = group_map.remove(&c.id);
    }
    if !group_map.is_empty() {
        return Err("グループ情報に対応する接続線がありません".into());
    }
    let mut node_styles = std::collections::HashMap::new();
    for (id, flags, tail) in styles_data {
        if flags > 3 || node_styles.insert(id, (flags, tail)).is_some() {
            return Err("図形の反転・吹き出しの保存情報が不正です".into());
        }
    }
    for n in doc
        .nodes
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
    {
        if let Some((flags, tail)) = node_styles.remove(&n.id) {
            n.flip_h = flags & 1 != 0;
            n.flip_v = flags & 2 != 0;
            n.tail = tail;
        }
    }
    if !node_styles.is_empty() {
        return Err("反転・吹き出しの情報に対応する図形がありません".into());
    }
    let mut texts = std::collections::HashMap::new();
    for (id, position, anchor, color, markdown) in text_data {
        let style = match (
            LabelPosition::from_index(position),
            Anchor::from_index(anchor),
        ) {
            (Some(position), Some(anchor)) if color <= 0xffffff => TextStyle {
                position,
                anchor,
                color,
                markdown,
            },
            _ => return Err("文字の書式の保存情報が不正です".into()),
        };
        if texts.insert(id, style).is_some() {
            return Err("文字の書式の保存情報が重複しています".into());
        }
    }
    for n in doc
        .nodes
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
    {
        if let Some(t) = texts.remove(&n.id) {
            n.text = t;
        }
    }
    for c in doc
        .connectors
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
    {
        if let Some(t) = texts.remove(&c.id) {
            c.text = t;
        }
    }
    if !texts.is_empty() {
        return Err("文字の書式に対応する図形・線がありません".into());
    }
    let mut icons = std::collections::HashMap::new();
    for (id, color) in icon_data {
        if color > 0xffffff || icons.insert(id, color).is_some() {
            return Err("アイコンの色の保存情報が不正です".into());
        }
    }
    for n in doc
        .nodes
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
    {
        n.icon_color = icons.remove(&n.id);
    }
    if !icons.is_empty() {
        return Err("アイコンの色に対応する図形がありません".into());
    }
    doc.layers = vec![Layer::base()];
    doc.active_layer = 0;
    if let Some((layers, active, assigned)) = layer_data {
        doc.layers = layers;
        doc.active_layer = active;
        let mut map = std::collections::HashMap::new();
        for (id, layer) in assigned {
            if map.insert(id, layer).is_some() {
                return Err("レイヤーの保存情報が重複しています".into());
            }
        }
        for n in doc
            .nodes
            .iter_mut()
            .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
        {
            n.layer = map.remove(&n.id).unwrap_or(0);
        }
        for c in doc
            .connectors
            .iter_mut()
            .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
        {
            c.layer = map.remove(&c.id).unwrap_or(0);
        }
        if !map.is_empty() {
            return Err("レイヤーに対応する図形・線がありません".into());
        }
    }
    let mut curves: std::collections::HashSet<Id> = std::collections::HashSet::new();
    for id in curve_data {
        if !curves.insert(id) {
            return Err("曲線の保存情報が重複しています".into());
        }
    }
    for c in doc
        .connectors
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
    {
        c.curved = curves.remove(&c.id);
    }
    if !curves.is_empty() {
        return Err("曲線に対応する線がありません".into());
    }
    for (group, link) in link_data {
        if doc.links.insert(group, link).is_some() {
            return Err("グループのリンクが重複しています".into());
        }
    }
    let mut node_styles = std::collections::HashMap::new();
    for (id, style) in node_style_data {
        if node_styles.insert(id, style).is_some() {
            return Err("図形の書式の保存情報が重複しています".into());
        }
    }
    for n in doc
        .nodes
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
    {
        n.style = node_styles.remove(&n.id).unwrap_or_default().into();
    }
    let mut line_styles = std::collections::HashMap::new();
    for (id, style) in line_style_data {
        if line_styles.insert(id, style).is_some() {
            return Err("線の書式の保存情報が重複しています".into());
        }
    }
    for c in doc
        .connectors
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.connectors))
    {
        c.style = line_styles.remove(&c.id).unwrap_or_default().into();
    }
    if !node_styles.is_empty() || !line_styles.is_empty() {
        return Err("書式に対応する図形・線がありません".into());
    }
    for (index, color) in background_data {
        let page = doc.pages.get_mut(index).filter(|_| color <= 0xffffff);
        let page = page.ok_or("ページの背景色の保存情報が不正です")?;
        if page.background.replace(color).is_some() {
            return Err("ページの背景色が重複しています".into());
        }
    }
    for (group, info) in nesting_data {
        if doc.groups.insert(group, info).is_some() {
            return Err("グループの情報が重複しています".into());
        }
    }
    doc.shared_layers = page_layer_data.0;
    for (index, layers) in page_layer_data.1 {
        let page = doc.pages.get_mut(index);
        let page = page.ok_or("ページのレイヤーの保存情報が不正です")?;
        if page.layers.replace(layers).is_some() {
            return Err("ページのレイヤーが重複しています".into());
        }
    }
    Ok(doc)
}
/// レイヤーの保存形: (一覧, 今のレイヤー, (図形・線の ID, レイヤー))。
type LayerEntry = (Vec<Layer>, Id, Vec<(Id, Id)>);
/// 文字の書式の保存形: (ID, 位置, 基準, 色, Markdown)。
type TextEntry = (Id, u8, u8, u32, bool);
#[derive(Deserialize)]
struct Legacy {
    nodes: Vec<Node>,
    connectors: Vec<Connector>,
    assets: Vec<Asset>,
    font_family: String,
    font_size: f64,
    grid: f64,
    show_grid: bool,
    snap: bool,
    jumps: bool,
    jump_radius: f64,
    next_id: Id,
}
impl Legacy {
    fn into_document(self) -> Document {
        Document {
            nodes: self.nodes,
            connectors: self.connectors,
            assets: self.assets,
            font_family: self.font_family,
            font_size: self.font_size,
            grid: self.grid,
            show_grid: self.show_grid,
            snap: self.snap,
            jumps: self.jumps,
            jump_radius: self.jump_radius,
            next_id: self.next_id,
            ..Default::default()
        }
    }
}
pub fn load(path: &Path) -> Result<Document> {
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take((LIMIT + 53) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    decode(&bytes)
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_control(path, bytes, &jobs::Control::default())
}
pub fn atomic_write_control(path: &Path, bytes: &[u8], control: &jobs::Control) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    for (i, chunk) in bytes.chunks(65536).enumerate() {
        control.checkpoint(
            75 + (i * 65536 * 20 / bytes.len().max(1)) as u32,
            "ファイルを書き込み中",
        )?;
        temp.write_all(chunk).map_err(|e| e.to_string())?;
    }
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    control.begin_commit()?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn save_control(path: &Path, doc: &Document, control: &jobs::Control) -> Result<()> {
    control.checkpoint(5, "文書を検証・変換中")?;
    let bytes = encode(doc)?;
    control.checkpoint(70, "保存の準備")?;
    atomic_write_control(path, &bytes, control)
}
pub fn save(path: &Path, doc: &Document) -> Result<()> {
    atomic_write(path, &encode(doc)?)
}
