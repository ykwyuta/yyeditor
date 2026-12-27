//! Spreadsheet tools using source A1 addresses and the workbook's undo history.

use super::*;
use crate::mcp as api;
use serde::Deserialize;
use serde_json::{Value as Json, json};

const READ_CELLS: u64 = 4096;
const WRITE_CELLS: u64 = 10_000;
const COLS: u32 = 16_384;

pub(super) fn tools() -> Vec<Json> {
    let mut tools = api::document_tools(".yys, .csv, .tsv, or .txt", ".yys");
    let sheet = json!({"type":"string","description":"Sheet name. Defaults to the active sheet."});
    let range = json!({"type":"string","description":"Source A1 range, for example A1:D20. Uses the row numbers before filtering and sorting."});
    let revision = json!({"type":"string"});
    let cell = json!({"anyOf":[{"type":"string"},{"type":"number"},{"type":"boolean"},{"type":"null"},
        api::schema(json!({"formula":{"type":"string","description":"Formula beginning with =."}}), &["formula"])]});
    let block = api::schema(
        json!({"start":{"type":"string","description":"Top-left source A1 address."},
        "rows":{"type":"array","minItems":1,"items":{"type":"array","minItems":1,"items":cell}}}),
        &["start", "rows"],
    );
    let style = api::schema(
        json!({"range":range,"fill":{"type":"integer","minimum":0,"maximum":0xFFFFFF},
        "color":{"type":"integer","minimum":0,"maximum":0xFFFFFF},"bold":{"type":"boolean"},"italic":{"type":"boolean"},
        "alignment":{"enum":["General","Left","Center","Right"]},"number_format":{"type":"string","description":"Excel-style format such as #,##0.00 or yyyy/m/d."}}),
        &["range"],
    );
    tools.extend([
        api::tool("sheet_read", "Read values, formulas and errors for up to 4096 cells in a source A1 range. Formulas are returned separately from their calculated values.", api::schema(json!({"sheet":sheet,"range":range}), &["range"]), true),
        api::tool("sheet_write", "Write cell blocks and/or style ranges as one undo step, up to 10000 written cells. Use null to clear a cell, strings for literal text, and {formula} for a formula. Selects the first affected range when visible.", api::schema(json!({"sheet":sheet,"if_revision":revision,"blocks":{"type":"array","maxItems":256,"items":block},"styles":{"type":"array","maxItems":256,"items":style}}), &[]), false),
        api::tool("sheet_focus", "Show a sheet and select a source A1 cell or range in the grid. A filtered-out row cannot be selected.", api::schema(json!({"sheet":sheet,"range":range,"if_revision":revision}), &["range"]), false),
        api::tool("sheet_add", "Add and display a blank sheet in the current workbook.", api::schema(json!({"name":{"type":"string"},"if_revision":revision}), &["name"]), false),
    ]);
    tools
}

pub(super) fn call(name: &str, input: Json, _: &api::Reply) -> Option<api::ToolResult> {
    Some(call_tool(name, input))
}

fn call_tool(name: &str, input: Json) -> api::ToolResult {
    match name {
        "get_state" => {
            api::args::<Empty>(input)?;
            current_state()
        }
        "open_document" => open(api::args(input)?),
        "save_document" => save(api::args(input)?),
        "sheet_read" => {
            let args: Read = api::args(input)?;
            recalc_in_background();
            app(|a| read(a, args))
        }
        "sheet_write" => write(api::args(input)?),
        "sheet_focus" => focus(api::args(input)?),
        "sheet_add" => add(api::args(input)?),
        "undo" | "redo" => {
            let input: api::Revision = api::args(input)?;
            app(|a| ready(a, input.if_revision.as_deref()))?;
            let changed = app(|a| {
                Ok(if name == "undo" {
                    a.doc.can_undo()
                } else {
                    a.doc.can_redo()
                })
            })?;
            if changed {
                command(if name == "undo" { ID_UNDO } else { ID_REDO });
                recalc_in_background();
            }
            Ok(json!({"changed":changed,"state":current_state()?}))
        }
        _ => Err("Unknown spreadsheet tool".into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn app<T>(
    f: impl FnOnce(&mut App) -> std::result::Result<T, String>,
) -> std::result::Result<T, String> {
    with(f).ok_or("The spreadsheet window is unavailable")?
}

fn revision(a: &App) -> String {
    format!("{}:{}:{}", a.document_id, a.doc.generation(), a.sheet)
}

pub(super) fn manual_edit(a: &App) -> bool {
    a.editor.is_some()
        || a.drag.is_some()
        || a.point.is_some()
        || (unsafe { GetFocus() } == a.formula
            && window_text(a.formula) != a.cell_edit_text(a.cur.0, a.cur.1))
}

fn ready(a: &App, expected: Option<&str>) -> std::result::Result<(), String> {
    api::check_revision(expected, &revision(a))?;
    if manual_edit(a) {
        return Err("Finish the ongoing cell edit or drag in the window first".into());
    }
    Ok(())
}

fn current_state() -> api::ToolResult {
    app(|a| {
        let sheets: Vec<_> = a.doc.book.sheets.iter().map(|s| {
            let (rows, cols) = s.source_extent();
            json!({"name":s.name.as_ref(),"rows":rows,"columns":cols,"filtered_or_sorted":s.view.rows.is_some(),"fixed_length":s.fixed.is_some()})
        }).collect();
        let (top, left, bottom, right) = a.selection();
        let sheet = a.sheet();
        Ok(
            json!({"path":a.doc.path,"revision":revision(a),"dirty":a.doc.dirty,"editing":manual_edit(a),
            "active_sheet":sheet.name.as_ref(),"sheets":sheets,"active_cell":address(sheet.source_row(a.cur.0),a.cur.1),
            "selection":{"first_visible_row":top+1,"last_visible_row":bottom+1,"first_column":left+1,"last_column":right+1},
            "can_undo":a.doc.can_undo(),"can_redo":a.doc.can_redo(),"recalc_pending":a.doc.recalc_pending}),
        )
    })
}

fn sheet_index(a: &App, name: Option<&str>) -> std::result::Result<usize, String> {
    name.map_or(Ok(a.sheet), |name| {
        crate::draw_sheet::sheet_index(&a.doc.book.sheets, name)
    })
}

fn open(input: api::Open) -> api::ToolResult {
    let path = api::local_path(&input.path)?;
    let (ctx, token) = app(|a| {
        ready(a, None)?;
        if a.doc.dirty {
            return Err("Save the current workbook before opening another one".into());
        }
        Ok((a.ctx.clone(), revision(a)))
    })?;
    let (doc, origin) = crate::remote::wait(
        &set_status,
        move |w| -> std::result::Result<_, String> {
            if is_csv_path(&path) {
                let options = yy_sheet::csv::preview(&path)
                    .map_err(|e| e.to_string())?
                    .options;
                let sheet = yy_sheet::csv::import(&ctx, &path, &options, &|done, total| {
                    w.report(format!("MCP: インポート中 {}%", done * 100 / total.max(1)));
                    !w.cancelled()
                })
                .map_err(|e| e.to_string())?;
                let mut doc = Document::with_book(
                    ctx,
                    Workbook {
                        sheets: vec![sheet],
                        ..Workbook::default()
                    },
                );
                doc.path = Some(path);
                Ok((doc, Origin::Csv(options)))
            } else if api::extension(&path, "yys") || looks_like_yys(&path) {
                let doc = yys::open(ctx, &path).map_err(|e| e.to_string())?;
                if w.cancelled() {
                    return Err("Opening the workbook was cancelled".into());
                }
                Ok((doc, Origin::Yys))
            } else {
                Err("Choose a .yys, .csv, .tsv, or .txt file. Open raw fixed-length files using the layout dialog in the window.".into())
            }
        },
    )?;
    app(|a| {
        ready(a, Some(&token))?;
        a.set_document(doc, origin);
        Ok(())
    })?;
    view::apply_saved();
    current_state()
}

fn save(input: api::Save) -> api::ToolResult {
    let (book, snapshot, target, doc_id, generation) = app(|a| {
        ready(a, input.if_revision.as_deref())?;
        let current = a
            .doc
            .path
            .as_deref()
            .filter(|p| !a.remote_files.contains_key(*p));
        let target = api::save_path(&input, current, "yys")?;
        if a.remote_files
            .keys()
            .any(|p| crate::draw_sheet::same_path(p, &target.path))
        {
            return Err("Use a local destination for MCP saves".into());
        }
        Ok((
            a.doc.book.clone(),
            a.doc.save_state(),
            target,
            a.document_id,
            a.doc.generation(),
        ))
    })?;
    let output = target.path.clone();
    let saved = crate::remote::wait(&set_status, move |w| {
        api::write_destination(&output, target.create_new, |staged| {
            yys::save_book(&book, snapshot, staged, &mut |done, total| {
                w.report(format!("MCP: 保存中 {}%", done * 100 / total.max(1)));
                !w.cancelled()
            })
        })
        .map(|saved| saved.moved_to(output))
    })
    .map_err(|e| e.to_string())?;
    let active = app(|a| {
        if a.document_id != doc_id {
            return Ok(false);
        }
        let edited_while_saving = a.doc.generation() != generation;
        a.doc.saved(saved);
        a.doc.dirty = edited_while_saving;
        a.origin = Origin::Yys;
        a.update_title();
        Ok(true)
    })?;
    Ok(json!({"saved_path":target.path,"active":active,"state":current_state()?}))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    first: (u64, u32),
    last: (u64, u32),
}

impl Range {
    fn parse(text: &str) -> std::result::Result<Self, String> {
        let (a, b) = text.split_once(':').unwrap_or((text, text));
        let (ar, ac) = parse_cell(a)?;
        let (br, bc) = parse_cell(b)?;
        Ok(Self {
            first: (ar.min(br), ac.min(bc)),
            last: (ar.max(br), ac.max(bc)),
        })
    }

    fn size(self) -> u64 {
        (self.last.0 - self.first.0 + 1).saturating_mul(u64::from(self.last.1 - self.first.1 + 1))
    }

    fn cells(self) -> impl Iterator<Item = (u64, u32)> {
        (self.first.0..=self.last.0)
            .flat_map(move |r| (self.first.1..=self.last.1).map(move |c| (r, c)))
    }
}

fn parse_cell(text: &str) -> std::result::Result<(u64, u32), String> {
    let text = text.trim();
    let text = text.strip_prefix('$').unwrap_or(text);
    let split = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (col, row) = text.split_at(split);
    let invalid = || format!("Invalid source cell address '{text}'. Use A1 notation.");
    let col = yy_sheet::parse_col(col)
        .filter(|&c| c < COLS)
        .ok_or_else(invalid)?;
    let row = row.strip_prefix('$').unwrap_or(row);
    if !row.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let row = row
        .parse::<u64>()
        .ok()
        .filter(|&r| r > 0 && r < u64::MAX)
        .ok_or_else(invalid)?;
    Ok((row - 1, col))
}

fn address(row: u64, col: u32) -> String {
    format!("{}{}", yy_sheet::col_name(col), row + 1)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    sheet: Option<String>,
    range: String,
}

fn read(a: &App, args: Read) -> api::ToolResult {
    let i = sheet_index(a, args.sheet.as_deref())?;
    let sheet = &a.doc.book.sheets[i];
    let range = Range::parse(&args.range)?;
    if range.size() > READ_CELLS {
        return Err(format!("Read at most {READ_CELLS} cells per call"));
    }
    let mut rows = Vec::new();
    let mut formulas = serde_json::Map::new();
    let mut errors = serde_json::Map::new();
    let width = (range.last.1 - range.first.1 + 1) as usize;
    let mut bytes = 0;
    for (row, col) in range.cells() {
        if col == range.first.1 {
            rows.push(Vec::with_capacity(width));
        }
        if let Some(f) = sheet.formula_source(row, col) {
            bytes += f.text.len();
            formulas.insert(address(row, col), json!(f.text.as_ref()));
        }
        let value = match sheet
            .get_source(&a.ctx, row, col)
            .map_err(|e| e.to_string())?
        {
            Value::Empty => Json::Null,
            Value::Text(s) => {
                bytes += s.len();
                json!(s.as_ref())
            }
            Value::Number(n) => json!(n),
            Value::Bool(b) => json!(b),
            Value::Error(e) => {
                errors.insert(address(row, col), json!(e.text()));
                Json::Null
            }
        };
        if bytes > 2 * 1024 * 1024 {
            return Err("Request a smaller range to read large cell values".into());
        }
        rows.last_mut().unwrap().push(value);
    }
    Ok(
        json!({"sheet":sheet.name.as_ref(),"revision":revision(a),"start":address(range.first.0,range.first.1),"rows":rows,"formulas":formulas,"errors":errors}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Block {
    start: String,
    rows: Vec<Vec<Json>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    sheet: Option<String>,
    if_revision: Option<String>,
    #[serde(default)]
    blocks: Vec<Block>,
    #[serde(default)]
    styles: Vec<StyleEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StyleEdit {
    range: String,
    fill: Option<u32>,
    color: Option<u32>,
    bold: Option<bool>,
    italic: Option<bool>,
    alignment: Option<HAlign>,
    number_format: Option<String>,
}

impl StyleEdit {
    fn parse(&self) -> std::result::Result<(Range, yy_sheet::style::Style), String> {
        if [self.fill, self.color]
            .into_iter()
            .flatten()
            .any(|rgb| rgb > 0xFFFFFF)
        {
            return Err("Style colors must be RGB integers from 0 to 16777215".into());
        }
        if self
            .number_format
            .as_ref()
            .is_some_and(|format| format.is_empty() || format.len() > 256)
        {
            return Err("Number formats must be 1–256 bytes".into());
        }
        let style = yy_sheet::style::Style {
            fill: self.fill,
            color: self.color,
            bold: self.bold,
            italic: self.italic,
            align: self.alignment,
            num_fmt: self.number_format.as_deref().map(Arc::from),
            ..Default::default()
        };
        if style.is_empty() {
            return Err("Provide at least one style property".into());
        }
        Ok((Range::parse(&self.range)?, style))
    }
}

fn write(args: Write) -> api::ToolResult {
    if (args.blocks.is_empty() && args.styles.is_empty())
        || args.blocks.len() > 256
        || args.styles.len() > 256
    {
        return Err("Provide at least one block or style range, with at most 256 of each".into());
    }
    let styles = args
        .styles
        .iter()
        .map(StyleEdit::parse)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (index, first, cells, has_view) = app(|a| {
        ready(a, args.if_revision.as_deref())?;
        let index = sheet_index(a, args.sheet.as_deref())?;
        let (first, cells) = write_blocks(&mut a.doc, index, &args.blocks, styles)?;
        if a.sheet != index {
            a.switch_sheet(index);
            a.refresh_tabs();
        }
        let has_view = !a.sheet().view.is_empty();
        a.after_edit();
        Ok((index, first, cells, has_view))
    })?;
    recalc_in_background();
    if cells > 0 && has_view && with(|a| a.sheet) == Some(index) {
        view::reapply();
    }
    let focused = app(|a| {
        if a.sheet != index {
            return Ok(false);
        }
        if let Ok(range) = visible_range(a.sheet(), first) {
            select(a, range);
            return Ok(true);
        }
        if let Some(row) =
            (first.first.0..=first.last.0).find_map(|r| super::draw::visible_row(a.sheet(), r))
        {
            a.move_to(row, first.first.1, false);
            return Ok(true);
        }
        Ok(false)
    })?;
    Ok(
        json!({"written_cells":cells,"formatted_ranges":args.styles.len(),"focused":focused,"state":current_state()?}),
    )
}

fn write_blocks(
    doc: &mut Document,
    index: usize,
    blocks: &[Block],
    styles: Vec<(Range, yy_sheet::style::Style)>,
) -> std::result::Result<(Range, u64), String> {
    let mut parts = Vec::with_capacity(blocks.len());
    let mut count = 0;
    for block in blocks {
        let first = parse_cell(&block.start)?;
        if block.rows.is_empty() || block.rows.iter().any(Vec::is_empty) {
            return Err("Blocks and their rows must contain at least one cell".into());
        }
        let width = block.rows.iter().map(Vec::len).max().unwrap_or_default() as u32;
        let last_row = first
            .0
            .checked_add(block.rows.len() as u64 - 1)
            .filter(|&r| r < u64::MAX - 1)
            .ok_or("Row number overflow")?;
        let last_col = first.1 + width - 1;
        if last_col >= COLS {
            return Err("The block extends beyond column XFD".into());
        }
        count += block.rows.iter().map(|r| r.len() as u64).sum::<u64>();
        if count > WRITE_CELLS {
            return Err(format!("Write at most {WRITE_CELLS} cells per call"));
        }
        parts.push((
            Range {
                first,
                last: (last_row, last_col),
            },
            &block.rows,
        ));
    }
    let first = parts
        .first()
        .map(|part| part.0)
        .or_else(|| styles.first().map(|part| part.0))
        .ok_or("Provide a block or style range")?;
    doc.edit(|book, ctx| {
        let sheet = &mut book.sheets[index];
        // Addresses are independent of the current view. Restore it before publishing the edit.
        let visible = sheet.view.rows.take();
        let result = parts.iter().try_for_each(|(range, rows)| {
            rows.iter().enumerate().try_for_each(|(r, row)| {
                row.iter().enumerate().try_for_each(|(c, value)| {
                    let (r, c) = (range.first.0 + r as u64, range.first.1 + c as u32);
                    write_cell(ctx, sheet, r, c, value)
                        .map_err(|e| std::io::Error::other(format!("{}: {e}", address(r, c))))
                })
            })
        });
        sheet.view.rows = visible;
        result?;
        for (r, style) in styles {
            let rect = yy_sheet::style::Rect::new(r.first.0, r.first.1, r.last.0, r.last.1);
            sheet.styles.set(rect, style);
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok((first, count))
}

fn write_cell(
    ctx: &SheetCtx,
    sheet: &mut yy_sheet::Sheet,
    row: u64,
    col: u32,
    value: &Json,
) -> std::result::Result<(), String> {
    if let Some(object) = value.as_object() {
        let Some(formula) = object
            .get("formula")
            .and_then(Json::as_str)
            .filter(|s| is_formula(s) && object.len() == 1)
        else {
            return Err("Use {\"formula\":\"=...\"} to enter a formula".into());
        };
        return sheet.set_formula(ctx, row, col, formula);
    }
    if !value.is_null()
        && (is_layout_cell(sheet, row, col)
            || yy_sheet::fixed::field_at(ctx, sheet, row, col).is_some())
    {
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        if is_layout_cell(sheet, row, col) {
            return yy_sheet::fixed::set_row_layout(ctx, sheet, row, &text).map(|_| ());
        }
        if let Some((spec, field)) = yy_sheet::fixed::field_at(ctx, sheet, row, col) {
            let v = yy_sheet::fixed::entry_value(spec, field, &text)?;
            return sheet.set(ctx, row, col, v).map_err(|e| e.to_string());
        }
    }
    let value = match value {
        Json::Null => Value::Empty,
        Json::String(v) => Value::text(v),
        Json::Number(v) => Value::Number(
            v.as_f64()
                .filter(|n| n.is_finite())
                .ok_or("Invalid number")?,
        ),
        Json::Bool(v) => Value::Bool(*v),
        _ => return Err("Use text, a number, a boolean, null, or a formula object".into()),
    };
    sheet.set(ctx, row, col, value).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    sheet: Option<String>,
    range: String,
    if_revision: Option<String>,
}

fn focus(args: Focus) -> api::ToolResult {
    let range = Range::parse(&args.range)?;
    app(|a| {
        ready(a, args.if_revision.as_deref())?;
        let index = sheet_index(a, args.sheet.as_deref())?;
        let range = visible_range(&a.doc.book.sheets[index], range)?;
        if a.sheet != index {
            a.switch_sheet(index);
            a.refresh_tabs();
        }
        select(a, range);
        Ok(())
    })?;
    current_state()
}

fn visible_range(sheet: &yy_sheet::Sheet, range: Range) -> std::result::Result<Range, String> {
    let visible =
        |r| super::draw::visible_row(sheet, r).ok_or("At least one source row is filtered out");
    let first = visible(range.first.0)?;
    let last = visible(range.last.0)?;
    if last.checked_sub(first) != Some(range.last.0 - range.first.0) {
        return Err("The source range is not contiguous in the current view".into());
    }
    if sheet.view.rows.is_some()
        && (first..=last.min(sheet.table_grid_rows()))
            .any(|r| sheet.source_row(r) != range.first.0 + (r - first))
    {
        return Err("The source range is not contiguous in the current view".into());
    }
    Ok(Range {
        first: (first, range.first.1),
        last: (last, range.last.1),
    })
}

fn select(a: &mut App, range: Range) {
    a.move_to(range.first.0, range.first.1, false);
    a.anchor = range.last;
    a.invalidate();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    name: String,
    if_revision: Option<String>,
}

fn add(args: Add) -> api::ToolResult {
    let name = args.name.trim();
    if name.is_empty() || name.len() > 256 {
        return Err("A sheet name must be 1–256 bytes".into());
    }
    app(|a| {
        ready(a, args.if_revision.as_deref())?;
        if a.doc
            .book
            .sheets
            .iter()
            .any(|s| s.name.to_lowercase() == name.to_lowercase())
        {
            return Err(format!("A sheet named '{name}' already exists"));
        }
        let index = a.doc.book.sheets.len();
        a.doc
            .edit(|book, _| {
                book.sheets.push(yy_sheet::Sheet::new(name));
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        a.switch_sheet(index);
        a.refresh_tabs();
        a.after_edit();
        Ok(())
    })?;
    current_state()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_sheet_batch_keeps_literal_ids_and_undoes_values_formulas_and_styles_together() {
        let ctx = SheetCtx::with_defaults();
        let mut doc = Document::new(ctx.clone());
        let args: Write = api::args(json!({"blocks":[{"start":"$A$1","rows":[["001",2],["=literal",3],[null,{"formula":"=SUM(B1:B2)"}]]}],
            "styles":[{"range":"A1:B1","bold":true,"fill":16772165}]})).unwrap();
        let styles = args
            .styles
            .iter()
            .map(StyleEdit::parse)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            write_blocks(&mut doc, 0, &args.blocks, styles).unwrap().1,
            6
        );
        let sheet = &doc.book.sheets[0];
        assert_eq!(sheet.get_source(&ctx, 0, 0).unwrap(), Value::text("001"));
        assert_eq!(
            sheet.get_source(&ctx, 1, 0).unwrap(),
            Value::text("=literal")
        );
        assert_eq!(sheet.get_source(&ctx, 2, 1).unwrap(), Value::Number(5.));
        assert_eq!(&*sheet.formula_source(2, 1).unwrap().text, "=SUM(B1:B2)");
        assert_eq!(sheet.styles.at(0, 0).bold, Some(true));
        assert!(doc.undo());
        let sheet = &doc.book.sheets[0];
        assert!(sheet.get_source(&ctx, 0, 0).unwrap().is_empty());
        assert!(sheet.formula_source(2, 1).is_none());
        assert!(sheet.styles.at(0, 0).is_empty());
        assert!(!doc.can_undo());
    }

    #[test]
    fn mcp_sheet_bad_formula_does_not_commit_preceding_cells() {
        let ctx = SheetCtx::with_defaults();
        let mut doc = Document::new(ctx.clone());
        let input: Write =
            api::args(json!({"blocks":[{"start":"A1","rows":[[20,{"formula":"=SUM("}]]}]}))
                .unwrap();
        assert!(
            write_blocks(&mut doc, 0, &input.blocks, vec![])
                .unwrap_err()
                .contains("B1")
        );
        assert!(
            doc.book.sheets[0]
                .get_source(&ctx, 0, 0)
                .unwrap()
                .is_empty()
        );
        assert!(!doc.can_undo());
        assert!(!doc.dirty);
    }
}
