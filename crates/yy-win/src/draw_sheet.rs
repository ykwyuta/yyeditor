//! Clipboard and file references shared by the diagram and sheet windows.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::{Foundation::HWND, System::Ole::CF_UNICODETEXT};
use yy_draw::{Document, Id, Meta};
use yy_sheet::draw_link::{relative_to, resolve};
use yy_sheet::{Context, Sheet};

pub const MAX_ROWS: usize = 1_001;
pub const MAX_COLS: usize = 48;
const MAX_RECORDS: usize = MAX_ROWS - 1;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const CLIP_FORMAT: &str = "YYSheet.Table.1";
const ROW_ATTRIBUTE: &str = "yyeditor.sheet.row.v1";
const FIELD_ATTRIBUTE: &str = "yyeditor.sheet.field.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Table {
    pub rows: Vec<Vec<String>>,
    pub origin: Option<Origin>,
    pub header: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub path: PathBuf,
    pub sheet: String,
    pub first_col: u32,
    pub first_data_row: u64,
    pub includes_first_row: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub path: PathBuf,
    pub sheet: String,
    pub first_data_row: u64,
    pub key_col: u32,
    pub label_col: u32,
    pub icon_col: Option<u32>,
    pub color_col: Option<u32>,
    pub detail_cols: Vec<(u32, String)>,
    pub headers: Vec<(u32, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RowLink {
    pub source: Source,
    pub key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldLink {
    pub path: PathBuf,
    pub sheet: String,
    pub layout: Option<String>,
    pub field: usize,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Target {
    Row { source: Source, key: String },
    Field(FieldLink),
}

pub fn attribute(meta: &Meta, name: &str) -> Option<String> {
    meta.attributes
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

pub fn set_attribute(meta: &mut Meta, name: &str, value: String) {
    if let Some((_, old)) = meta.attributes.iter_mut().find(|(k, _)| k == name) {
        *old = value;
    } else {
        meta.attributes.push((name.into(), value));
    }
}

pub fn row_link(meta: &Meta) -> Option<RowLink> {
    serde_json::from_str(&attribute(meta, ROW_ATTRIBUTE)?).ok()
}

pub fn field_link(meta: &Meta) -> Option<FieldLink> {
    serde_json::from_str(&attribute(meta, FIELD_ATTRIBUTE)?).ok()
}

fn serialized(value: &impl Serialize) -> Result<String, String> {
    let value = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if value.len() > 65536 {
        return Err("連携情報が長すぎます".into());
    }
    Ok(value)
}

pub fn set_row_link(meta: &mut Meta, link: &RowLink) -> Result<(), String> {
    set_attribute(meta, ROW_ATTRIBUTE, serialized(link)?);
    Ok(())
}

pub fn set_field_link(meta: &mut Meta, link: &FieldLink) -> Result<(), String> {
    set_attribute(meta, FIELD_ATTRIBUTE, serialized(link)?);
    Ok(())
}

pub fn has_links(doc: &Document) -> bool {
    doc.nodes
        .iter()
        .chain(doc.pages.iter().flat_map(|p| &p.nodes))
        .any(|n| {
            n.style
                .meta
                .attributes
                .iter()
                .any(|(name, _)| matches!(name.as_str(), ROW_ATTRIBUTE | FIELD_ATTRIBUTE))
        })
}

fn map_paths(doc: &mut Document, map: impl Fn(&Path) -> PathBuf) -> Result<(), String> {
    for node in doc
        .nodes
        .iter_mut()
        .chain(doc.pages.iter_mut().flat_map(|p| &mut p.nodes))
    {
        let meta = &mut node.style.meta;
        if let Some(mut link) = row_link(meta) {
            link.source.path = map(&link.source.path);
            set_row_link(meta, &link)?;
        }
        if let Some(mut link) = field_link(meta) {
            link.path = map(&link.path);
            set_field_link(meta, &link)?;
        }
    }
    Ok(())
}

pub fn portable_paths(doc: &mut Document, destination: &Path) -> Result<(), String> {
    let destination = std::path::absolute(destination).map_err(|e| e.to_string())?;
    map_paths(doc, |path| relative_to(path, &destination))
}

pub fn local_paths(doc: &mut Document, document: &Path) -> Result<(), String> {
    map_paths(doc, |path| resolve(path, document))
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

pub fn validate_table(rows: &[Vec<String>]) -> Result<(), String> {
    if rows.is_empty() || rows.iter().all(Vec::is_empty) {
        return Err("表がありません".into());
    }
    let max_columns = MAX_COLS + 5;
    if rows.len() > MAX_ROWS || rows.iter().any(|r| r.len() > max_columns) {
        return Err(format!(
            "連携できるのは {MAX_ROWS} 行 × {max_columns} 列までです"
        ));
    }
    if rows.iter().flatten().any(|s| s.len() > 16_384) {
        return Err("長すぎるセルがあります（16 KiB まで）".into());
    }
    Ok(())
}

pub fn tsv(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for row in rows {
        for (col, cell) in row.iter().enumerate() {
            if col != 0 {
                out.push('\t');
            }
            if cell.contains(['\t', '\n', '\r', '"']) {
                out.push('"');
                out.push_str(&cell.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
        out.push_str("\r\n");
    }
    out
}

pub fn copy(owner: HWND, table: &Table) -> Result<(), String> {
    validate_table(&table.rows)?;
    let mut data = serde_json::to_vec(table).map_err(|e| e.to_string())?;
    if data.len() >= MAX_BYTES {
        return Err("連携用のコピーは 8 MiB までです".into());
    }
    data.push(0);
    let text = tsv(&table.rows);
    let text = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    if !crate::clipboard::set_formats(
        owner,
        &[
            (crate::clipboard::named_format(CLIP_FORMAT), data),
            (CF_UNICODETEXT.0 as u32, text),
        ],
    ) {
        return Err("クリップボードにコピーできませんでした".into());
    }
    Ok(())
}

pub fn paste(owner: HWND) -> Result<Table, String> {
    let table = if let Some(data) = crate::clipboard::get_data(
        owner,
        crate::clipboard::named_format(CLIP_FORMAT),
        MAX_BYTES,
    ) {
        let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
        serde_json::from_slice(&data[..end])
            .map_err(|e| format!("連携用の表が壊れています。{e}"))?
    } else {
        let (text, _) = crate::clipboard::get_text(owner).ok_or("表をコピーしてください")?;
        if text.len() > MAX_BYTES {
            return Err("連携用の貼り付けは 8 MiB までです".into());
        }
        Table {
            rows: crate::sheet::parse_tsv(&text),
            origin: None,
            header: false,
        }
    };
    validate_table(&table.rows)?;
    Ok(table)
}

pub fn sheet_index(sheets: &[Sheet], name: &str) -> Result<usize, String> {
    let mut matches = sheets.iter().enumerate().filter(|(_, s)| &*s.name == name);
    match (matches.next(), matches.next()) {
        (Some((i, _)), None) => Ok(i),
        (None, _) => Err(format!("シート「{name}」が見つかりません")),
        _ => Err(format!("シート名「{name}」が重複しています")),
    }
}

pub fn verify_headers(ctx: &Context, sheet: &Sheet, source: &Source) -> Result<(), String> {
    for (col, expected) in &source.headers {
        if cell(ctx, sheet, 0, *col)? != *expected {
            return Err(format!(
                "{}列の見出しが変わりました。列の割り当てを確認してください",
                yy_sheet::col_name(*col)
            ));
        }
    }
    Ok(())
}

pub fn cell(ctx: &Context, sheet: &Sheet, row: u64, col: u32) -> Result<String, String> {
    sheet
        .get_source(ctx, row, col)
        .map(|v| v.general_text())
        .map_err(|e| e.to_string())
}

pub fn key_rows(
    ctx: &Context,
    sheet: &Sheet,
    source: &Source,
    check: impl Fn() -> Result<(), String>,
) -> Result<Vec<(String, u64)>, String> {
    check()?;
    verify_headers(ctx, sheet, source)?;
    let mut keys = HashSet::new();
    let mut result = Vec::new();
    for row in source.first_data_row..sheet.source_extent().0 {
        if row % 256 == 0 {
            check()?;
        }
        let key = cell(ctx, sheet, row, source.key_col)?;
        if key.trim().is_empty() {
            continue;
        }
        if !keys.insert(key.clone()) {
            return Err(format!("行キー「{key}」が重複しています"));
        }
        result.push((key, row));
        if result.len() > MAX_RECORDS {
            return Err(format!("連携できるデータは {MAX_RECORDS} 行までです"));
        }
    }
    check()?;
    Ok(result)
}

pub fn find_key(
    ctx: &Context,
    sheet: &Sheet,
    source: &Source,
    key: &str,
    check: impl Fn() -> Result<(), String>,
) -> Result<u64, String> {
    check()?;
    verify_headers(ctx, sheet, source)?;
    if key.trim().is_empty() {
        return Err("行キーが空です".into());
    }
    let mut found = None;
    for row in source.first_data_row..sheet.source_extent().0 {
        if row % 256 == 0 {
            check()?;
        }
        if cell(ctx, sheet, row, source.key_col)? == key && found.replace(row).is_some() {
            return Err(format!("行キー「{key}」が重複しています"));
        }
    }
    check()?;
    found.ok_or_else(|| format!("行キー「{key}」が見つかりません"))
}

pub fn page_index(doc: &Document, name: &str) -> Result<usize, String> {
    let mut pages = doc.pages.iter().enumerate().filter(|(_, p)| p.name == name);
    match (pages.next(), pages.next()) {
        (Some((i, _)), None) => Ok(i),
        (None, _) => Err(format!("ページ「{name}」が見つかりません")),
        _ => Err(format!("ページ名「{name}」が重複しています")),
    }
}

pub fn open_draw(path: &Path, page: usize, id: Option<Id>) -> Result<(), String> {
    launch(
        "yydraw.exe",
        path,
        &[
            "--yy-sheet-page",
            &page.to_string(),
            &id.unwrap_or_default().to_string(),
        ],
    )
}

pub fn open_sheet(path: &Path, target: &Target) -> Result<(), String> {
    launch(
        "yysheet.exe",
        path,
        &["--yy-draw-target", &serialized(target)?],
    )
}

fn launch(exe: &str, path: &Path, args: &[&str]) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let sibling = current.with_file_name(exe);
    std::process::Command::new(&sibling)
        .arg(path)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{} を起動できません。{e}", sibling.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_key_finds_reordered_row_and_rejects_duplicates() {
        let ctx = Context::with_defaults();
        let mut sheet = Sheet::new("機器一覧");
        for (row, key) in ["ID", "009", "003"].into_iter().enumerate() {
            sheet
                .set(&ctx, row as u64, 0, yy_sheet::Value::text(key))
                .unwrap();
        }
        let source = Source {
            path: "台帳.yys".into(),
            sheet: "機器一覧".into(),
            first_data_row: 1,
            key_col: 0,
            label_col: 1,
            icon_col: None,
            color_col: None,
            detail_cols: vec![],
            headers: vec![(0, "ID".into())],
        };
        assert_eq!(
            find_key(&ctx, &sheet, &source, "003", || Ok(())).unwrap(),
            2
        );
        sheet.insert_rows(&ctx, 1, 1).unwrap();
        assert_eq!(
            find_key(&ctx, &sheet, &source, "003", || Ok(())).unwrap(),
            3
        );
        sheet.set(&ctx, 1, 0, yy_sheet::Value::text("003")).unwrap();
        assert!(
            find_key(&ctx, &sheet, &source, "003", || Ok(()))
                .unwrap_err()
                .contains("重複")
        );
    }

    #[test]
    fn tsv_preserves_quoted_cells() {
        let rows = vec![vec![
            "001".into(),
            "名前\t\"機器\"\r\n詳細".into(),
            "".into(),
        ]];
        assert_eq!(crate::sheet::parse_tsv(&tsv(&rows)), rows);
    }
}
