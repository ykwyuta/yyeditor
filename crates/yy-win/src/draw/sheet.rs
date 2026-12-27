//! Commands for importing tables and maintaining linked inventory shapes.

use super::*;
use crate::draw_sheet::{self as bridge, RowLink, Source, Table, Target};
use std::collections::{HashMap, HashSet};

const TABLE: u16 = 2100;
const NODES: u16 = 2101;
const EDGES: u16 = 2102;
const SOURCE: u16 = 2103;
const REFRESH: u16 = 2104;
const COPY_NODES: u16 = 2105;
const COPY_EDGES: u16 = 2106;
const DATA_KEY: &str = "行キー";

pub(super) const MENU: &[(u16, &str)] = &[
    (TABLE, "表として貼り付け"),
    (NODES, "一覧から図形を作成…"),
    (EDGES, "接続一覧から線を作成…"),
    (0, ""),
    (SOURCE, "選択した図形の元データを開く"),
    (REFRESH, "元データから図形を更新…"),
    (0, ""),
    (COPY_NODES, "選択範囲の図形一覧をコピー"),
    (COPY_EDGES, "選択範囲の接続一覧をコピー"),
];

pub(super) fn command(hwnd: HWND, id: u16) -> bool {
    if !(TABLE..=COPY_EDGES).contains(&id) {
        return false;
    }
    let result = match id {
        TABLE | NODES | EDGES => import(hwnd, id),
        SOURCE => open_source(),
        REFRESH => refresh(hwnd),
        _ => export(hwnd, id == COPY_EDGES),
    };
    if let Err(e) = result {
        error_box(hwnd, &e);
    }
    true
}

fn selected_node(tab: &Tab) -> std::result::Result<&Node, String> {
    if let [id] = tab.selected.as_slice()
        && let Some(node) = tab.doc.node(*id)
    {
        return Ok(node);
    }
    Err("図形を一つ選択してください".into())
}

fn open_source() -> std::result::Result<(), String> {
    let target = with(|a| {
        let node = selected_node(a.current())?;
        let meta = &node.style.meta;
        if let Some(link) = bridge::row_link(meta) {
            Ok(Target::Row {
                source: link.source,
                key: link.key,
            })
        } else if let Some(link) = bridge::field_link(meta) {
            Ok(Target::Field(link))
        } else {
            Err("選んだ図形に yysheet の元データがありません".to_owned())
        }
    })
    .ok_or("文書がありません")??;
    let path = match &target {
        Target::Row { source, .. } => &source.path,
        Target::Field(link) => &link.path,
    };
    bridge::open_sheet(path, &target)
}

struct Columns {
    header: bool,
    values: Vec<Option<usize>>,
}

/// The column list uses the copied header or the first row as a sample.
fn choose_columns(hwnd: HWND, table: &Table, edges: bool) -> Option<Columns> {
    use crate::goto::{CLASS_BUTTON, CLASS_STATIC, Template};
    const FIRST: u16 = 120;
    const HEADER: u16 = 130;
    const COMBO: u16 = 0x85;
    struct Form {
        labels: Vec<String>,
        columns: Columns,
        fields: usize,
    }
    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
        unsafe {
            match msg {
                WM_INITDIALOG => {
                    SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
                    let form = &*(l.0 as *const Form);
                    for (i, col) in form.columns.values.iter().enumerate() {
                        if let Ok(combo) = GetDlgItem(Some(h), i32::from(FIRST) + i as i32) {
                            let choices = std::iter::once("なし")
                                .chain(form.labels.iter().map(String::as_str));
                            for label in choices {
                                let text = HSTRING::from(label);
                                SendMessageW(
                                    combo,
                                    CB_ADDSTRING,
                                    None,
                                    Some(LPARAM(text.as_ptr() as isize)),
                                );
                            }
                            SendMessageW(
                                combo,
                                CB_SETCURSEL,
                                Some(WPARAM(col.map_or(0, |c| c + 1))),
                                None,
                            );
                        }
                    }
                    let check = if form.columns.header {
                        BST_CHECKED
                    } else {
                        BST_UNCHECKED
                    };
                    let _ = CheckDlgButton(h, i32::from(HEADER), check);
                    1
                }
                WM_COMMAND if w.0 as u16 == 1 => {
                    let form = &mut *(GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Form);
                    form.columns.header = IsDlgButtonChecked(h, i32::from(HEADER)) == BST_CHECKED.0;
                    for i in 0..form.fields {
                        let Ok(combo) = GetDlgItem(Some(h), i32::from(FIRST) + i as i32) else {
                            return 0;
                        };
                        let value = SendMessageW(combo, CB_GETCURSEL, None, None).0;
                        form.columns.values[i] = (value > 0).then(|| value as usize - 1);
                    }
                    let _ = EndDialog(h, 1);
                    1
                }
                WM_COMMAND if w.0 as u16 == 2 => {
                    let _ = EndDialog(h, 0);
                    1
                }
                _ => 0,
            }
        }
    }
    let width = table.rows.iter().map(Vec::len).max()?;
    let labels = (0..width)
        .map(|col| {
            let sample: String = table.rows[0]
                .get(col)
                .map_or("", String::as_str)
                .chars()
                .take(34)
                .collect();
            format!(
                "{}列   {}",
                yy_sheet::col_name(col as u32),
                sample.replace(['\r', '\n', '\t', '\0'], " ")
            )
        })
        .collect();
    let fields: &[&str] = if edges {
        &["接続元キー", "接続先キー", "線のラベル"]
    } else {
        &["行キー", "ラベル", "アイコン名", "色・状態"]
    };
    let mut form = Form {
        labels,
        columns: Columns {
            header: table.header,
            values: if edges {
                vec![Some(0), (width > 1).then_some(1), (width > 2).then_some(2)]
            } else {
                vec![Some(0), Some(usize::from(width > 1)), None, None]
            },
        },
        fields: fields.len(),
    };
    let title = if edges {
        "接続一覧から線を作成"
    } else {
        "一覧から図形を作成"
    };
    let mut dialog = Template::dialog(title, 250, 140);
    for (i, name) in fields.iter().enumerate() {
        let y = 9 + i as i16 * 21;
        dialog.item(0, 8, y + 3, 64, 12, 0, CLASS_STATIC, name);
        dialog.item(
            WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32,
            75,
            y,
            165,
            95,
            FIRST + i as u16,
            COMBO,
            "",
        );
    }
    dialog.item(
        WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
        8,
        96,
        160,
        12,
        HEADER,
        CLASS_BUTTON,
        "1 行目を見出しにする",
    );
    dialog.item(
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        128,
        117,
        54,
        14,
        1,
        CLASS_BUTTON,
        "作成",
    );
    dialog.item(
        WS_TABSTOP.0,
        186,
        117,
        54,
        14,
        2,
        CLASS_BUTTON,
        "キャンセル",
    );
    let dialog = dialog.aligned();
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        (DialogBoxIndirectParamW(
            Some(module.into()),
            dialog.as_ptr().cast(),
            Some(hwnd),
            Some(proc),
            LPARAM(&mut form as *mut Form as isize),
        ) == 1)
            .then_some(form.columns)
    }
}

fn import(hwnd: HWND, command: u16) -> std::result::Result<(), String> {
    let table = bridge::paste(hwnd)?;
    let columns = if command == TABLE {
        None
    } else {
        let Some(columns) = choose_columns(hwnd, &table, command == EDGES) else {
            return Ok(());
        };
        Some(columns)
    };
    change(|doc, at| match columns {
        None => paste_table(doc, &table, at),
        Some(columns) if command == NODES => import_nodes(doc, &table, &columns, at),
        Some(columns) => import_edges(doc, &table, &columns),
    })
}

fn change(
    edit: impl FnOnce(&mut Document, Point) -> std::result::Result<Vec<Id>, String>,
) -> std::result::Result<(), String> {
    with(|a| {
        if a.busy() {
            return Ok(());
        }
        let tab = a.current();
        if tab.editing.is_some() {
            return Err("グループの編集を終えてから連携してください".into());
        }
        if !tab
            .doc
            .layers
            .iter()
            .any(|l| l.id == tab.doc.active_layer && l.visible)
        {
            return Err("表示中のレイヤーを選んでください".into());
        }
        let mut next = tab.doc.clone();
        let at = Point::new(tab.origin.x + 56. / tab.zoom, tab.origin.y + 56. / tab.zoom);
        let selected = edit(&mut next, at)?;
        next.validate()?;
        let before = std::mem::replace(&mut tab.doc, next);
        tab.history.commit(before, &tab.doc);
        let count = selected.len();
        tab.selected = selected;
        a.properties();
        a.rebuild_palette();
        a.refresh_tabs();
        a.invalidate();
        a.status(&format!("連携を反映しました（選択 {count} 要素）"));
        Ok(())
    })
    .ok_or("文書がありません")?
}

fn paste_table(
    doc: &mut Document,
    table: &Table,
    at: Point,
) -> std::result::Result<Vec<Id>, String> {
    let cols = table.rows.iter().map(Vec::len).max().unwrap_or_default();
    if table.rows.len() * cols > 4_000 {
        return Err("図として貼り付けられる表は 4,000 セルまでです".into());
    }
    let widths: Vec<_> = (0..cols)
        .map(|col| {
            let max = table
                .rows
                .iter()
                .filter_map(|row| row.get(col))
                .flat_map(|s| s.lines())
                .map(|line| {
                    line.chars()
                        .map(|c| if c.is_ascii() { 8 } else { 14 })
                        .sum::<usize>()
                })
                .max()
                .unwrap_or(0);
            (max + 20).clamp(64, 520) as f64
        })
        .collect();
    let mut ids = Vec::new();
    let mut y = at.y;
    for (r, row) in table.rows.iter().enumerate() {
        let lines = row
            .iter()
            .map(|s| s.lines().count())
            .max()
            .unwrap_or(1)
            .clamp(1, 20);
        let height = (lines * 19 + 12) as f64;
        let mut x = at.x;
        for (c, &w) in widths.iter().enumerate() {
            let rect = Rect { x, y, w, h: height };
            let node = add_node(doc, Shape::Rectangle, rect, None);
            node.label = value(row, c).into();
            node.fill = match (table.header && r == 0, r % 2) {
                (true, _) => 0xdbe8fa,
                (false, 0) => 0xffffff,
                (false, _) => 0xf4f8fd,
            };
            node.stroke = 0xa1b5cc;
            node.line_width = 0.8;
            ids.push(node.id);
            x += w;
        }
        y += height;
    }
    if ids.len() > 1 {
        doc.group_objects(&ids)?;
    }
    Ok(ids)
}

fn add_node(doc: &mut Document, shape: Shape, rect: Rect, asset: Option<Id>) -> &mut Node {
    doc.add_node(shape, Point::new(rect.x, rect.y), asset);
    let node = doc.nodes.last_mut().unwrap();
    node.rect = rect;
    node.text.markdown = false;
    node
}

fn value(row: &[String], col: usize) -> &str {
    row.get(col).map_or("", String::as_str)
}

#[derive(Clone)]
struct Row {
    key: String,
    label: String,
    icon: String,
    color: String,
    details: Vec<(String, String)>,
}

fn import_nodes(
    doc: &mut Document,
    table: &Table,
    cols: &Columns,
    at: Point,
) -> std::result::Result<Vec<Id>, String> {
    let [Some(key), Some(label), icon, color] = cols.values.as_slice() else {
        return Err("行キーとラベルの列を選んでください".into());
    };
    let width = table.rows.iter().map(Vec::len).max().unwrap_or_default();
    if width > bridge::MAX_COLS || table.rows.len() - usize::from(cols.header) >= bridge::MAX_ROWS {
        return Err(format!(
            "図形にできるのは {} 行 × {} 列までです（見出しを除く）",
            bridge::MAX_ROWS - 1,
            bridge::MAX_COLS
        ));
    }
    let name = |c| {
        let header = if cols.header {
            value(&table.rows[0], c)
        } else {
            ""
        };
        format!(
            "{}列{}",
            yy_sheet::col_name(c as u32),
            if header.is_empty() {
                String::new()
            } else {
                format!(" {header}")
            }
        )
    };
    let names: Vec<_> = (0..width).map(name).collect();
    if names.iter().any(|n| n.len() > 1024) {
        return Err("列の見出しが長すぎます".into());
    }
    let start = usize::from(cols.header);
    let source = table.origin.as_ref().map(|o| {
        let index = |c: usize| o.first_col.saturating_add(c as u32);
        let first_data_row = if cols.header && o.includes_first_row {
            1
        } else {
            o.first_data_row
        };
        Source {
            path: o.path.clone(),
            sheet: o.sheet.clone(),
            first_data_row,
            key_col: index(*key),
            label_col: index(*label),
            icon_col: icon.map(index),
            color_col: color.map(index),
            detail_cols: names
                .iter()
                .enumerate()
                .map(|(c, h)| (index(c), h.clone()))
                .collect(),
            headers: if o.includes_first_row && cols.header {
                (0..width)
                    .map(|c| (index(c), value(&table.rows[0], c).to_owned()))
                    .collect()
            } else {
                Vec::new()
            },
        }
    });
    let mut keys = HashSet::new();
    let mut ids = Vec::new();
    for (i, row) in table.rows.iter().enumerate().skip(start) {
        if row.iter().all(|v| v.is_empty()) {
            continue;
        }
        let k = value(row, *key);
        if k.trim().is_empty() || !keys.insert(k) {
            return Err(format!(
                "{} 行目の行キーが空、または重複しています（{k}）",
                i + 1
            ));
        }
        let row = Row {
            key: k.into(),
            label: value(row, *label).into(),
            icon: icon.map_or("", |c| value(row, c)).into(),
            color: color.map_or("", |c| value(row, c)).into(),
            details: names
                .iter()
                .enumerate()
                .map(|(c, h)| (h.clone(), value(row, c).into()))
                .collect(),
        };
        ids.push(create_row(
            doc,
            &row,
            source.as_ref(),
            color.is_some(),
            at,
            ids.len(),
        )?);
    }
    if ids.is_empty() {
        return Err("図形にするデータ行がありません".into());
    }
    Ok(ids)
}

fn row_color(value: &str) -> std::result::Result<u32, String> {
    let value = value.trim();
    match value.to_ascii_lowercase().as_str() {
        "" => Ok(0xf0f6ff),
        "稼働" | "正常" | "完了" | "ok" | "green" => Ok(0xd4f2db),
        "注意" | "保守" | "進行中" | "warning" | "yellow" => Ok(0xffedb1),
        "停止" | "異常" | "障害" | "down" | "red" => Ok(0xffd7d7),
        "未着手" | "gray" | "grey" => Ok(0xe8ebef),
        _ => value.strip_prefix('#').filter(|s| s.len() == 6)
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| format!("「{value}」の色・状態を解釈できません。#RRGGBB または 稼働・注意・停止 などを指定してください")),
    }
}

fn row_icon(doc: &mut Document, name: &str) -> std::result::Result<Option<Id>, String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let mut matches = yy_draw::catalog::all()
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.name.eq_ignore_ascii_case(name)
                || format!("{} / {} / {}", entry.vendor, entry.category, entry.name)
                    .eq_ignore_ascii_case(name)
        });
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => yy_draw::catalog::place(doc, index).map(Some),
        (None, _) => Err(format!("アイコン「{name}」が見つかりません")),
        _ => Err(format!(
            "アイコン「{name}」が重複しています。ベンダー / カテゴリ / 名前で指定してください"
        )),
    }
}

fn display_row(node: &mut Node, row: &Row, fill: Option<u32>) {
    node.label = if row.label.is_empty() {
        row.key.clone()
    } else {
        row.label.clone()
    };
    if let Some(fill) = fill {
        node.fill = fill;
        if node.shape == Shape::Icon {
            // Icons use a label background, because their artwork has no geometric fill.
            node.style.label_background = Some(fill);
            node.text.color = yy_draw::TEXT_COLOR;
        }
    }
    let meta = &mut node.style.meta;
    bridge::set_attribute(meta, DATA_KEY, row.key.clone());
    for (name, val) in &row.details {
        bridge::set_attribute(meta, name, val.clone());
    }
}

fn create_row(
    doc: &mut Document,
    row: &Row,
    source: Option<&Source>,
    map_color: bool,
    at: Point,
    index: usize,
) -> std::result::Result<Id, String> {
    let asset = row_icon(doc, &row.icon)?;
    let shape = if asset.is_some() {
        Shape::Icon
    } else {
        Shape::Rounded
    };
    let rect = Rect {
        x: at.x + (index % 4) as f64 * 216.,
        y: at.y + (index / 4) as f64 * 128.,
        w: 168.,
        h: 74.,
    };
    let fill = map_color.then(|| row_color(&row.color)).transpose()?;
    let node = add_node(doc, shape, rect, asset);
    display_row(node, row, fill);
    if let Some(source) = source {
        bridge::set_row_link(
            &mut node.style.meta,
            &RowLink {
                source: source.clone(),
                key: row.key.clone(),
            },
        )?;
    }
    Ok(node.id)
}

fn import_edges(
    doc: &mut Document,
    table: &Table,
    cols: &Columns,
) -> std::result::Result<Vec<Id>, String> {
    let [Some(start), Some(end), label] = cols.values.as_slice() else {
        return Err("接続元と接続先の列を選んでください".into());
    };
    let mut nodes = HashMap::new();
    let mut ambiguous = HashSet::new();
    for n in &doc.nodes {
        if nodes.insert(node_key(n), n.id).is_some() {
            ambiguous.insert(node_key(n));
        }
    }
    let mut lines = Vec::new();
    for (i, row) in table.rows.iter().enumerate().skip(usize::from(cols.header)) {
        if row.iter().all(String::is_empty) {
            continue;
        }
        let find = |c| {
            let key = value(row, c);
            if ambiguous.contains(key) {
                return Err(format!("{} 行目の接続先「{key}」が複数あります", i + 1));
            }
            nodes
                .get(key)
                .copied()
                .ok_or_else(|| format!("{} 行目の接続先「{key}」が見つかりません", i + 1))
        };
        let (a, b) = (find(*start)?, find(*end)?);
        let label = label.map_or("", |c| value(row, c));
        if let Some(line) = doc.connectors.iter().find(|line| {
            matches!((line.start, line.end), (Endpoint::Attached { node: from, .. }, Endpoint::Attached { node: to, .. }) if from == a && to == b)
                && line.label == label
        }) {
            if !lines.contains(&line.id) {
                lines.push(line.id);
            }
            continue;
        }
        let from = doc.node(a).unwrap().rect.center();
        let to = doc.node(b).unwrap().rect.center();
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let side = if a == b {
            (1, 0)
        } else if dx.abs() >= dy.abs() {
            if dx >= 0. { (1, 3) } else { (3, 1) }
        } else if dy >= 0. {
            (2, 0)
        } else {
            (0, 2)
        };
        let id = doc.connect(
            Endpoint::Attached {
                node: a,
                side: side.0,
            },
            Endpoint::Attached {
                node: b,
                side: side.1,
            },
            true,
        );
        let line = doc.connectors.last_mut().unwrap();
        line.label = label.into();
        line.text.markdown = false;
        lines.push(id);
    }
    if lines.is_empty() {
        return Err("接続線にするデータ行がありません".into());
    }
    Ok(lines)
}

fn node_key(node: &Node) -> String {
    bridge::attribute(&node.style.meta, DATA_KEY).unwrap_or_else(|| node.id.to_string())
}

fn export(hwnd: HWND, edges: bool) -> std::result::Result<(), String> {
    let rows = with(|a| {
        let tab = a.current();
        let ids: HashSet<_> = tab.doc.with_contents(&tab.selected).into_iter().collect();
        let mut rows = Vec::new();
        if edges {
            rows.push(["接続元キー", "接続先キー", "ラベル", "線ID"].map(str::to_owned).to_vec());
            let endpoint = |e| match e {
                Endpoint::Attached { node, .. } => tab.doc.node(node).map_or_else(String::new, node_key),
                Endpoint::OnLine { line, .. } => format!("線 {line}"),
                Endpoint::Free(_) => String::new(),
            };
            for l in &tab.doc.connectors {
                if ids.contains(&l.id) || matches!((l.start, l.end), (Endpoint::Attached { node: a, .. }, Endpoint::Attached { node: b, .. }) if ids.contains(&a) && ids.contains(&b)) {
                    rows.push(vec![endpoint(l.start), endpoint(l.end), l.label.clone(), l.id.to_string()]);
                }
            }
        } else {
            let nodes: Vec<_> = tab.doc.nodes.iter().filter(|n| ids.contains(&n.id)).collect();
            let mut headers = vec!["行キー".into(), "ラベル".into(), "図形ID".into(), "種類".into(), "アイコン名".into()];
            for n in &nodes {
                for (name, _) in &n.style.meta.attributes {
                    if !name.starts_with("yyeditor.sheet.") && !headers.contains(name) {
                        headers.push(name.clone());
                    }
                }
            }
            for n in &nodes {
                let icon = n.asset.and_then(|id| tab.doc.assets.iter().find(|a| a.id == id)).map_or("", |a| &a.name);
                let shape = SHAPES.iter().find(|(s, _)| *s == n.shape).map_or("アイコン", |(_, s)| s);
                let mut row = vec![node_key(n), n.label.clone(), n.id.to_string(), shape.into(), icon.into()];
                row.extend(headers.iter().skip(5).map(|h| bridge::attribute(&n.style.meta, h).unwrap_or_default()));
                rows.push(row);
            }
            rows.insert(0, headers);
        }
        rows
    }).ok_or("文書がありません")?;
    if rows.len() <= 1 {
        return Err("一覧にする図形・接続線を選択してください".into());
    }
    bridge::copy(
        hwnd,
        &Table {
            rows,
            origin: None,
            header: true,
        },
    )?;
    with(|a| a.status("一覧をコピーしました。yysheet で貼り付けられます"));
    Ok(())
}

fn refresh(hwnd: HWND) -> std::result::Result<(), String> {
    let Some(plan) = with(|a| {
        if a.busy() {
            return Ok(None);
        }
        let tab = a.current();
        let source = bridge::row_link(&selected_node(tab)?.style.meta)
            .ok_or("台帳に連携した図形を選んでください")?
            .source;
        let mut existing = HashMap::new();
        for node in &tab.doc.nodes {
            if let Some(link) = bridge::row_link(&node.style.meta)
                && link.source == source
                && existing.insert(link.key.clone(), node.id).is_some()
            {
                return Err(format!("同じ行キーの図形が複数あります（{}）", link.key));
            }
        }
        Ok(Some((source, tab.uid, tab.doc.active_page, existing)))
    })
    .ok_or("文書がありません")??
    else {
        return Ok(());
    };
    let (source, uid, page, existing) = plan;
    with(|a| a.status("台帳を読み込んでいます…"));
    let input = source.clone();
    let rows = crate::remote::wait_on(
        hwnd,
        &|s| {
            with(|a| a.status(s));
        },
        move |wait| {
            let ctx = yy_sheet::Context::new(128 * 1024 * 1024, std::env::temp_dir());
            let doc = yy_sheet::yys::open(ctx.clone(), &input.path).map_err(|e| e.to_string())?;
            let i = bridge::sheet_index(&doc.book.sheets, &input.sheet)?;
            let sheet = &doc.book.sheets[i];
            bridge::key_rows(&ctx, sheet, &input, || {
                if wait.cancelled() {
                    Err("更新を取り消しました".into())
                } else {
                    Ok(())
                }
            })?
            .into_iter()
            .map(|(key, r)| {
                let get = |c| bridge::cell(&ctx, sheet, r, c);
                let optional =
                    |c: Option<u32>| c.map(get).transpose().map(Option::unwrap_or_default);
                let details = input
                    .detail_cols
                    .iter()
                    .map(|(c, h)| Ok((h.clone(), get(*c)?)))
                    .collect::<std::result::Result<_, String>>()?;
                Ok(Row {
                    key,
                    label: get(input.label_col)?,
                    icon: optional(input.icon_col)?,
                    color: optional(input.color_col)?,
                    details,
                })
            })
            .collect::<std::result::Result<Vec<_>, String>>()
        },
    )?;
    let current: HashSet<_> = rows.iter().map(|r| r.key.as_str()).collect();
    let mut missing: Vec<_> = existing
        .keys()
        .filter(|k| !current.contains(k.as_str()))
        .map(String::as_str)
        .collect();
    missing.sort_unstable();
    let added: Vec<_> = rows
        .iter()
        .filter(|r| !existing.contains_key(&r.key))
        .map(|r| r.key.as_str())
        .collect();
    let apply_members = if missing.is_empty() && added.is_empty() {
        false
    } else {
        let summary = |keys: &[&str]| {
            keys.iter()
                .take(10)
                .map(|k| k.chars().take(48).collect::<String>())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let prompt = HSTRING::from(format!(
            "追加候補 {} 件\n{}\n\n削除候補 {} 件\n{}\n\nはい　更新・追加・削除\nいいえ　既存図形の値だけ更新\nキャンセル　反映しない",
            added.len(),
            summary(&added),
            missing.len(),
            summary(&missing)
        ));
        match unsafe {
            MessageBoxW(
                Some(hwnd),
                &prompt,
                w!("元データから図形を更新"),
                MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        } {
            IDYES => true,
            IDNO => false,
            _ => return Ok(()),
        }
    };
    if with(|a| {
        let tab = a.current();
        (tab.uid, tab.doc.active_page)
    }) != Some((uid, page))
    {
        return Err("編集中の文書が変わりました。もう一度実行してください".into());
    }
    let removed = if apply_members {
        missing.iter().map(|key| existing[*key]).collect()
    } else {
        Vec::new()
    };
    change(|doc, at| update_rows(doc, at, &source, &rows, &existing, apply_members, &removed))
}

fn update_rows(
    doc: &mut Document,
    at: Point,
    source: &Source,
    rows: &[Row],
    existing: &HashMap<String, Id>,
    add: bool,
    removed: &[Id],
) -> std::result::Result<Vec<Id>, String> {
    let mut selected = Vec::new();
    let start = doc
        .nodes
        .iter()
        .map(|n| n.rect.y + n.rect.h)
        .reduce(f64::max)
        .map_or(at.y, |y| y + 48.);
    let mut created = 0;
    for row in rows {
        if let Some(id) = existing.get(&row.key) {
            let fill = source
                .color_col
                .map(|_| row_color(&row.color))
                .transpose()?;
            let asset = source
                .icon_col
                .map(|_| row_icon(doc, &row.icon))
                .transpose()?;
            let n = doc
                .nodes
                .iter_mut()
                .find(|n| n.id == *id)
                .ok_or("図形が見つかりません")?;
            if let Some(asset) = asset {
                n.asset = asset;
                if asset.is_some() {
                    n.shape = Shape::Icon;
                } else if n.shape == Shape::Icon {
                    n.shape = Shape::Rounded;
                }
            }
            display_row(n, row, fill);
            selected.push(*id);
        } else if add {
            selected.push(create_row(
                doc,
                row,
                Some(source),
                source.color_col.is_some(),
                Point::new(at.x, start),
                created,
            )?);
            created += 1;
        }
    }
    if !removed.is_empty() {
        doc.delete(removed);
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_round_trip_and_refresh_keep_layout_and_connections() {
        let temp = tempfile::tempdir().unwrap();
        let books = temp.path().join("台帳");
        let drawings = temp.path().join("設計");
        std::fs::create_dir_all(&books).unwrap();
        std::fs::create_dir_all(&drawings).unwrap();
        let path = drawings.join("構成 図.yyd");
        let workbook = books.join("機器.yys");
        std::fs::write(&workbook, b"test fixture").unwrap();
        let table = Table {
            rows: vec![
                vec!["機器ID".into(), "名前".into(), "状態".into()],
                vec!["001".into(), "ルーター".into(), "稼働".into()],
                vec!["002".into(), "スイッチ".into(), "注意".into()],
            ],
            origin: Some(bridge::Origin {
                path: workbook.clone(),
                sheet: "構成機器".into(),
                first_col: 0,
                first_data_row: 0,
                includes_first_row: true,
            }),
            header: true,
        };
        let mut doc = Document::default();
        let at = Point::new(20., 20.);
        let nodes = import_nodes(
            &mut doc,
            &table,
            &Columns {
                header: true,
                values: vec![Some(0), Some(1), None, Some(2)],
            },
            at,
        )
        .unwrap();
        let edges = Table {
            rows: vec![vec!["001".into(), "002".into(), "上り".into()]],
            origin: None,
            header: false,
        };
        let mapping = Columns {
            header: false,
            values: vec![Some(0), Some(1), Some(2)],
        };
        let lines = import_edges(&mut doc, &edges, &mapping).unwrap();
        assert_eq!(import_edges(&mut doc, &edges, &mapping).unwrap(), lines);
        assert_eq!(doc.connectors.len(), 1);
        doc.translate(&nodes[..1], 35., 74.);
        let position = doc.nodes[0].rect;
        let wiring = doc.connectors[0].clone();

        bridge::portable_paths(&mut doc, &path).unwrap();
        let bytes = yy_draw::format::encode(&doc).unwrap();
        let mut doc = yy_draw::format::decode(&bytes).unwrap();
        let link = bridge::row_link(&doc.nodes[0].style.meta).unwrap();
        assert!(link.source.path.is_relative());
        bridge::local_paths(&mut doc, &path).unwrap();
        let link = bridge::row_link(&doc.nodes[0].style.meta).unwrap();
        assert!(bridge::same_path(&link.source.path, &workbook));
        assert_eq!(link.key, "001");

        let rows = vec![Row {
            key: "001".into(),
            label: "ルーターA".into(),
            icon: String::new(),
            color: "停止".into(),
            details: vec![],
        }];
        let existing = HashMap::from([("001".into(), nodes[0]), ("002".into(), nodes[1])]);
        update_rows(&mut doc, at, &link.source, &rows, &existing, false, &[]).unwrap();
        assert_eq!(doc.nodes[0].label, "ルーターA");
        assert_eq!(doc.nodes[0].fill, 0xffd7d7);
        assert_eq!(doc.nodes[0].rect, position);
        assert_eq!(doc.connectors[0], wiring);
        assert_eq!(doc.nodes.len(), 2);
        doc.validate().unwrap();
    }
}
