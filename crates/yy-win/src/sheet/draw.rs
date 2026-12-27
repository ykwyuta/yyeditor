//! Sheet-side commands for the yydraw connection.

use super::*;
use crate::draw_sheet::{self as bridge, FieldLink, Table, Target};
use yy_draw::{Document as DrawingDoc, Point, Rect, Shape};
use yy_sheet::draw_link::Drawing;

const COPY: u16 = 2100;
const PASTE: u16 = 2101;
const SHOW_ROW: u16 = 2102;
const ATTACH: u16 = 2103;
const PREVIEW: u16 = 2104;
const DETACH: u16 = 2105;
const COBOL: u16 = 2106;

pub(super) const MENU: &[(u16, &str)] = &[
    (COPY, "選択範囲を yydraw 連携用にコピー"),
    (PASTE, "yydraw の一覧を文字列として貼り付け"),
    (SHOW_ROW, "選択行・項目を図で表示…"),
    (0, ""),
    (ATTACH, "シートに図のプレビューを登録…"),
    (PREVIEW, "登録した図をプレビュー"),
    (DETACH, "図のプレビュー登録を解除"),
    (0, ""),
    (COBOL, "COBOL レコード構造図を作成…"),
];

pub(super) fn command(id: u16) -> bool {
    if !(COPY..=COBOL).contains(&id) {
        return false;
    }
    let Some(frame) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        a.frame
    }) else {
        return true;
    };
    let result = match id {
        COPY => copy(frame),
        PASTE => paste(frame),
        SHOW_ROW => show_in_drawing(frame),
        ATTACH => attach(frame),
        PREVIEW => preview(frame),
        DETACH => set_drawing(None),
        _ => cobol(frame),
    };
    if let Err(e) = result {
        error_box(frame, &e);
    }
    true
}

fn workbook_path(app: &App) -> Option<PathBuf> {
    let path = app.doc.path.as_ref()?;
    if !matches!(app.origin, Origin::Yys) || app.remote_files.contains_key(path) {
        return None;
    }
    std::path::absolute(path).ok()
}

fn copy(frame: HWND) -> std::result::Result<(), String> {
    let table = with(|a| {
        let (top, left, bottom, right) = a.selection();
        if bottom - top >= bridge::MAX_ROWS as u64 || right - left >= bridge::MAX_COLS as u32 {
            return Err(format!(
                "連携用にコピーできるのは {} 行 × {} 列までです",
                bridge::MAX_ROWS,
                bridge::MAX_COLS
            ));
        }
        let sheet = a.sheet();
        let rows = (top..=bottom)
            .map(|r| {
                (left..=right)
                    .map(|c| {
                        sheet
                            .get(&a.ctx, r, c)
                            .map(|v| v.general_text())
                            .map_err(|e| e.to_string())
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let origin = workbook_path(a)
            .filter(|_| !a.doc.dirty)
            .map(|path| bridge::Origin {
                path,
                sheet: sheet.name.to_string(),
                first_col: left,
                first_data_row: u64::from(sheet.table.header),
                includes_first_row: top == 0 && sheet.source_row(top) == 0,
            });
        Ok(Table {
            rows,
            origin,
            header: top == 0 && sheet.table.header,
        })
    })
    .ok_or("シートがありません")??;
    bridge::copy(frame, &table)?;
    set_status(if table.origin.is_some() {
        "元データの情報付きでコピーしました。yydraw の「連携」から貼り付けられます。"
    } else {
        "表をコピーしました。行と図形を連携するには、ローカルに .yys を保存してコピーします。"
    });
    Ok(())
}

fn paste(frame: HWND) -> std::result::Result<(), String> {
    let table = bridge::paste(frame)?;
    with(|a| {
        if a.sheet().fixed.is_some() {
            return Err("一覧の貼り付け先には通常のシートを選んでください".into());
        }
        let (r0, c0, _, _) = a.selection();
        let width = table.rows.iter().map(Vec::len).max().unwrap_or_default() as u32;
        if c0 + width > 16_384 {
            return Err("貼り付ける一覧がシートの右端を越えます".into());
        }
        let index = a.sheet;
        a.doc
            .edit(|b, ctx| {
                let sheet = &mut b.sheets[index];
                for (r, row) in table.rows.iter().enumerate() {
                    for (c, v) in row.iter().enumerate() {
                        let cell = if v.is_empty() {
                            Value::Empty
                        } else {
                            Value::text(v)
                        };
                        sheet.set(ctx, r0 + r as u64, c0 + c as u32, cell)?;
                    }
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        a.after_edit();
        set_status("一覧を文字列として貼り付けました");
        Ok(())
    })
    .ok_or("シートがありません")?
}

fn choose_path(frame: HWND, save: bool) -> Option<PathBuf> {
    crate::draw::choose(
        frame,
        save,
        &[("yydraw (*.yyd)", "yyd")],
        false,
        if save { "レコード構造図" } else { "" },
    )
}

fn load_drawing(path: &Path) -> std::result::Result<DrawingDoc, String> {
    let path = path.to_owned();
    set_status("図を読み込んでいます…");
    crate::remote::wait(&set_status, move |work| {
        let doc = read_drawing(&path)?;
        if work.cancelled() {
            return Err("図の読み込みを取り消しました".into());
        }
        Ok(doc)
    })
}

fn read_drawing(path: &Path) -> std::result::Result<DrawingDoc, String> {
    let mut doc = yy_draw::format::load(path)?;
    bridge::local_paths(&mut doc, path)?;
    Ok(doc)
}

fn attach(frame: HWND) -> std::result::Result<(), String> {
    if with(|a| workbook_path(a).is_none()).unwrap_or(true) {
        return Err("先にシートをローカルの .yys で保存してください".into());
    }
    let Some(path) = choose_path(frame, false) else {
        return Ok(());
    };
    let doc = load_drawing(&path)?;
    let page = if doc.pages.len() == 1 {
        doc.pages[0].name.clone()
    } else {
        let page_names = doc
            .pages
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        info_box(frame, &format!("図のページ\n\n{page_names}"));
        let Some(name) = crate::goto::prompt_text(
            frame,
            "図のプレビューを登録",
            "プレビューに使うページの名前",
            &doc.pages[doc.active_page].name,
        ) else {
            return Ok(());
        };
        name
    };
    bridge::page_index(&doc, &page)?;
    set_drawing(Some(Drawing { path, page }))?;
    preview(frame)
}

fn set_drawing(drawing: Option<Drawing>) -> std::result::Result<(), String> {
    with(|a| {
        if a.sheet().drawing == drawing {
            return Ok(());
        }
        let i = a.sheet;
        let attached = drawing.is_some();
        a.doc
            .edit(|b, _| {
                b.sheets[i].drawing = drawing;
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        a.after_edit();
        set_status(if attached {
            "図のプレビューを登録しました。Ctrl+S で保存します。"
        } else {
            "図のプレビュー登録を解除しました"
        });
        Ok(())
    })
    .ok_or("シートがありません")?
}

fn show_in_drawing(frame: HWND) -> std::result::Result<(), String> {
    let (path, name, sheet, ctx, row, col, attachment) = with(|a| {
        let sheet = a.sheet();
        let path = workbook_path(a).ok_or("先にシートをローカルの .yys で保存してください")?;
        Ok::<_, String>((
            path,
            sheet.name.to_string(),
            sheet.clone(),
            a.ctx.clone(),
            sheet.source_row(a.cur.0),
            a.cur.1,
            sheet.drawing.clone(),
        ))
    })
    .ok_or("シートがありません")??;
    let drawing = match &attachment {
        Some(link) => link.path.clone(),
        None => {
            let Some(path) = choose_path(frame, false) else {
                return Ok(());
            };
            path
        }
    };
    let input = drawing.clone();
    set_status("図に対応する項目を検索しています…");
    let (page, id) =
        crate::remote::wait(&set_status, move |wait| -> std::result::Result<_, String> {
            let doc = read_drawing(&input)?;
            let preferred = attachment
                .as_ref()
                .and_then(|link| bridge::page_index(&doc, &link.page).ok());
            let pages = preferred
                .into_iter()
                .chain((0..doc.pages.len()).filter(|p| Some(*p) != preferred));
            let field = sheet
                .table
                .columns
                .get(col as usize)
                .and_then(|c| c.field)
                .map(|f| f as usize);
            let mut matches = Vec::new();
            let mut sources = Vec::<(bridge::Source, String)>::new();
            let check = || {
                if wait.cancelled() {
                    Err("図の検索を取り消しました".to_owned())
                } else {
                    Ok(())
                }
            };
            for page in pages {
                check()?;
                let nodes = if page == doc.active_page {
                    &doc.nodes
                } else {
                    &doc.pages[page].nodes
                };
                for node in nodes {
                    if let Some(link) = bridge::row_link(&node.style.meta)
                        && link.source.sheet == name
                        && bridge::same_path(&path, &link.source.path)
                        && row >= link.source.first_data_row
                    {
                        let key = if let Some((_, key)) =
                            sources.iter().find(|(source, _)| source == &link.source)
                        {
                            key
                        } else {
                            let key = bridge::cell(&ctx, &sheet, row, link.source.key_col)?;
                            if !key.trim().is_empty() {
                                bridge::find_key(&ctx, &sheet, &link.source, &key, check)?;
                            }
                            sources.push((link.source.clone(), key));
                            &sources.last().unwrap().1
                        };
                        if *key == link.key {
                            matches.push((page, node.id));
                        }
                    } else if let Some(link) = bridge::field_link(&node.style.meta)
                        && link.sheet == name
                        && bridge::same_path(&path, &link.path)
                        && field == Some(link.field)
                        && field_matches(&ctx, &sheet, row, &link)
                    {
                        // The strip and the legend describe the same field. Focus its strip.
                        if !matches.iter().any(|(p, _)| *p == page) {
                            matches.push((page, node.id));
                        }
                    }
                }
                if Some(page) == preferred && !matches.is_empty() {
                    break;
                }
            }
            let &[(page, id)] = matches.as_slice() else {
                return Err(if matches.is_empty() {
                    "選択した行・項目に対応する図形が見つかりません"
                } else {
                    "選択した行に対応する図形が複数あります"
                }
                .into());
            };
            Ok((page, id))
        })?;
    bridge::open_draw(&drawing, page, Some(id))?;
    set_status("対応する図形を yydraw で開きました");
    Ok(())
}

fn field_matches(ctx: &SheetCtx, sheet: &yy_sheet::Sheet, row: u64, link: &FieldLink) -> bool {
    use yy_sheet::fixed::RowLayout;
    let Some(spec) = sheet.fixed.as_ref() else {
        return false;
    };
    let layout = match yy_sheet::fixed::row_layout(ctx, sheet, row) {
        RowLayout::NotMulti if link.layout.is_none() => &spec.layout,
        RowLayout::Known(layout) if Some(&*layout.name) == link.layout.as_deref() => &layout.layout,
        _ => return false,
    };
    layout
        .fields
        .get(link.field)
        .is_some_and(|f| f.name == link.name)
}

pub(super) fn go_to_target(frame: HWND, path: &Path, target: &str) {
    let result: std::result::Result<(), String> = (|| {
        let target: Target =
            serde_json::from_str(target).map_err(|e| format!("連携情報を読めません。{e}"))?;
        let (index, sheet, ctx) = with(|a| {
            if !a
                .doc
                .path
                .as_deref()
                .is_some_and(|p| bridge::same_path(p, path))
            {
                return Err("元のブックを開けませんでした".to_owned());
            }
            let name = match &target {
                Target::Row { source, .. } => &source.sheet,
                Target::Field(f) => &f.sheet,
            };
            let index = bridge::sheet_index(&a.doc.book.sheets, name)?;
            Ok((index, a.doc.book.sheets[index].clone(), a.ctx.clone()))
        })
        .ok_or("シートがありません")??;
        set_status("連携先のセルを検索しています…");
        let (source_row, col) = crate::remote::wait(&set_status, move |wait| {
            let check = || {
                if wait.cancelled() {
                    Err("検索を取り消しました".to_owned())
                } else {
                    Ok(())
                }
            };
            match target {
                Target::Row { source, key } => Ok((
                    bridge::find_key(&ctx, &sheet, &source, &key, check)?,
                    source.key_col,
                )),
                Target::Field(link) => {
                    let col = sheet
                        .table
                        .columns
                        .iter()
                        .position(|c| c.field == u32::try_from(link.field).ok())
                        .ok_or("コピーブックの項目に対応する列がありません")?
                        as u32;
                    let start = u64::from(sheet.table.header);
                    for row in start..sheet.table.grid_rows() {
                        if row % 256 == 0 {
                            check()?;
                        }
                        if field_matches(&ctx, &sheet, row, &link) {
                            return Ok((row, col));
                        }
                    }
                    Err("コピーブックの項目に対応するデータ行がありません".to_owned())
                }
            }
        })?;
        let mut visible = with(|a| {
            a.switch_sheet(index);
            a.refresh_tabs();
            visible_row(a.sheet(), source_row)
        })
        .flatten();
        if visible.is_none() {
            let answer = unsafe {
                MessageBoxW(
                    Some(frame),
                    w!("行が絞り込みで隠れています。絞り込みを解除しますか？"),
                    w!("連携先のセルを表示"),
                    MB_YESNO | MB_ICONQUESTION,
                )
            };
            if answer != IDYES {
                set_status("連携先の行は絞り込みで隠れています");
                return Ok(());
            }
            view::clear();
            visible = Some(source_row);
        }
        with(|a| a.move_to(visible.unwrap_or(source_row), col, false));
        set_status("連携先のセルを表示しました");
        Ok(())
    })();
    if let Err(e) = result {
        error_box(frame, &e);
    }
}

pub(super) fn visible_row(sheet: &yy_sheet::Sheet, source: u64) -> Option<u64> {
    let header = u64::from(sheet.table.header);
    let Some(rows) = &sheet.view.rows else {
        return Some(source);
    };
    if source < header {
        return Some(source);
    }
    if source >= sheet.table.grid_rows() {
        return Some(source - sheet.table.grid_rows() + sheet.table_grid_rows());
    }
    rows.iter()
        .position(|&r| u64::from(r) == source - header)
        .map(|r| r as u64 + header)
}

fn cobol(frame: HWND) -> std::result::Result<(), String> {
    let (spec, path, sheet) = with(|a| {
        let sheet = a.sheet();
        Ok::<_, String>((
            sheet
                .fixed
                .clone()
                .ok_or("固定長のレイアウトを持つシートを選んでください")?,
            workbook_path(a).filter(|_| !a.doc.dirty),
            sheet.name.to_string(),
        ))
    })
    .ok_or("シートがありません")??;
    let Some(output) = choose_path(frame, true) else {
        return Ok(());
    };
    let target = output.clone();
    crate::remote::wait(&set_status, move |wait| {
        let mut doc = structure(&spec, path.as_deref(), &sheet)?;
        bridge::portable_paths(&mut doc, &target)?;
        if wait.cancelled() {
            return Err("構造図の作成を取り消しました".into());
        }
        yy_draw::format::save(&target, &doc)
    })?;
    set_status(&format!(
        "レコード構造図を保存しました。{}",
        output.display()
    ));
    bridge::open_draw(&output, 0, None)
}

fn structure(
    spec: &yy_sheet::fixed::FixedSpec,
    path: Option<&Path>,
    sheet: &str,
) -> std::result::Result<DrawingDoc, String> {
    let mut doc = DrawingDoc {
        show_grid: false,
        snap: false,
        ..DrawingDoc::default()
    };
    let layouts: Vec<_> = if spec.multi.is_empty() {
        vec![(None, spec.layout.as_ref())]
    } else {
        spec.multi
            .iter()
            .map(|l| (Some(l.name.as_ref()), l.layout.as_ref()))
            .collect()
    };
    for (page, (name, layout)) in layouts.into_iter().enumerate() {
        let title = name.unwrap_or(&layout.record);
        if page == 0 {
            doc.pages[0].name = title.into();
        } else {
            doc.add_page(title.into())?;
        }
        let unit = 980. / spec.data_len.max(1) as f64;
        let mut ends = Vec::new();
        let mut legend = Vec::new();
        let palette = [0xdceafd, 0xd9f1e2, 0xffedc7, 0xece4fa, 0xfbdfe5];
        structure_node(
            &mut doc,
            Shape::Text,
            Rect {
                x: 24.,
                y: 12.,
                w: 980.,
                h: 36.,
            },
            format!("{title}    レコード長 {} バイト", spec.data_len),
            0xffffff,
            None,
        )?;
        structure_node(
            &mut doc,
            Shape::Rectangle,
            Rect {
                x: 24.,
                y: 62.,
                w: 980.,
                h: 30.,
            },
            String::new(),
            0xe7ebf0,
            None,
        )?;
        for (i, field) in layout.fields.iter().enumerate() {
            let end = field.offset.saturating_add(field.len);
            let lane = ends
                .iter()
                .position(|&e| e <= field.offset)
                .unwrap_or(ends.len());
            if lane == ends.len() {
                ends.push(end);
            } else {
                ends[lane] = end;
            }
            let color = palette[i % palette.len()];
            let width = (field.len as f64 * unit).max(1.);
            let link = path.map(|p| FieldLink {
                path: p.to_owned(),
                sheet: sheet.into(),
                layout: name.map(str::to_owned),
                field: i,
                name: field.name.clone(),
            });
            let label = if width < 64. {
                String::new()
            } else {
                field.name.clone()
            };
            let detail = format!(
                "{}–{}    {} B    {}    {}",
                field.offset,
                end.saturating_sub(1),
                field.len,
                field.name,
                field.describe
            );
            let rect = Rect {
                x: 24. + field.offset as f64 * unit,
                y: 62. + lane as f64 * 31.,
                w: width,
                h: 30.,
            };
            structure_node(
                &mut doc,
                Shape::Rectangle,
                rect,
                label,
                color,
                link.as_ref(),
            )?;
            doc.nodes.last_mut().unwrap().style.meta.tooltip = detail.clone();
            legend.push((detail, color, link));
        }
        let y = 82. + ends.len().max(1) as f64 * 31.;
        structure_node(
            &mut doc,
            Shape::Text,
            Rect {
                x: 24.,
                y,
                w: 980.,
                h: 28.,
            },
            "開始–終了（0 起点のバイト位置）    長さ    項目名    COBOL の型".into(),
            0xffffff,
            None,
        )?;
        for (i, (text, color, link)) in legend.into_iter().enumerate() {
            structure_node(
                &mut doc,
                Shape::Rectangle,
                Rect {
                    x: 24.,
                    y: y + 30. + i as f64 * 27.,
                    w: 980.,
                    h: 26.,
                },
                text,
                color,
                link.as_ref(),
            )?;
        }
    }
    doc.switch_page(0)?;
    Ok(doc)
}

fn structure_node(
    doc: &mut DrawingDoc,
    shape: Shape,
    rect: Rect,
    label: String,
    fill: u32,
    link: Option<&FieldLink>,
) -> std::result::Result<(), String> {
    doc.add_node(shape, Point::new(rect.x, rect.y), None);
    let node = doc.nodes.last_mut().unwrap();
    node.rect = rect;
    node.label = label;
    node.fill = fill;
    node.stroke = 0x8197ae;
    node.line_width = 0.75;
    node.text.markdown = false;
    if let Some(link) = link {
        bridge::set_field_link(&mut node.style.meta, link)?;
    }
    Ok(())
}

fn preview(frame: HWND) -> std::result::Result<(), String> {
    let drawing = with(|a| a.sheet().drawing.clone())
        .flatten()
        .ok_or("シートに図のプレビューを登録してください")?;
    let mut doc = load_drawing(&drawing.path)?;
    let page = bridge::page_index(&doc, &drawing.page)?;
    doc.switch_page(page)?;
    set_status("プレビューを描画しています…");
    let image = crate::remote::wait(&set_status, move |wait| {
        let renderer = yy_draw::render::Renderer::new(Some(crate::font::BUNDLED_FONT));
        let bounds = doc.bounds();
        let scale = (1400. / bounds.w).min(1000. / bounds.h).min(2.);
        let img = renderer.raster(
            &doc,
            &yy_draw::render::Export {
                bounds,
                background: Some(doc.pages[page].background.unwrap_or(0xffffff)),
                grid: false,
                text: true,
                selected: vec![],
            },
            scale,
        )?;
        if wait.cancelled() {
            return Err("プレビューを取り消しました".to_owned());
        }
        let size = (img.width() as i32, img.height() as i32);
        let mut pixels = img.take();
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        Ok(Preview { size, pixels })
    })?;
    set_status("図をプレビューしました");
    if image.show(frame, &drawing.page) {
        bridge::open_draw(&drawing.path, page, None)?;
    }
    Ok(())
}

struct Preview {
    size: (i32, i32),
    pixels: Vec<u8>,
}

impl Preview {
    fn show(&self, frame: HWND, page: &str) -> bool {
        use crate::goto::{CLASS_BUTTON, Template};
        let mut dialog = Template::dialog(&format!("図のプレビュー — {page}"), 350, 245);
        dialog.item(
            WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
            210,
            224,
            76,
            14,
            1,
            CLASS_BUTTON,
            "yydraw で開く",
        );
        dialog.item(WS_TABSTOP.0, 290, 224, 52, 14, 2, CLASS_BUTTON, "閉じる");
        let dialog = dialog.aligned();
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return false;
            };
            DialogBoxIndirectParamW(
                Some(module.into()),
                dialog.as_ptr().cast(),
                Some(frame),
                Some(Self::proc),
                LPARAM(self as *const _ as isize),
            ) == 1
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
        use windows::Win32::Graphics::Gdi::*;
        unsafe {
            match msg {
                WM_INITDIALOG => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                    1
                }
                WM_COMMAND if matches!(wparam.0 as u16, 1 | 2) => {
                    let _ = EndDialog(hwnd, isize::from(wparam.0 as u16 == 1));
                    1
                }
                WM_PAINT => {
                    let Some(image) =
                        (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Self).as_ref()
                    else {
                        return 0;
                    };
                    let mut area = RECT {
                        left: 8,
                        top: 8,
                        right: 342,
                        bottom: 216,
                    };
                    let _ = MapDialogRect(hwnd, &mut area);
                    let (w, h) = image.size;
                    let scale = (f64::from(area.right - area.left) / f64::from(w))
                        .min(f64::from(area.bottom - area.top) / f64::from(h));
                    let (width, height) =
                        ((f64::from(w) * scale) as i32, (f64::from(h) * scale) as i32);
                    let x = (area.left + area.right - width) / 2;
                    let y = (area.top + area.bottom - height) / 2;
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    let info = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w,
                            biHeight: -h,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    SetStretchBltMode(dc, HALFTONE);
                    StretchDIBits(
                        dc,
                        x,
                        y,
                        width,
                        height,
                        0,
                        0,
                        w,
                        h,
                        Some(image.pixels.as_ptr().cast()),
                        &info,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                    let _ = EndPaint(hwnd, &paint);
                    1
                }
                _ => 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copybook_structure_keeps_byte_proportions_and_field_links() {
        let spec = yy_sheet::fixed::FixedSpec::new(
            "       01 REC.\n          05 IDENT PIC X(2).\n          05 VALUE-1 PIC X(4).\n",
            yy_cobol::Codec {
                charset: yy_cobol::Charset::Ms932,
                little_endian: false,
            },
            yy_sheet::fixed::RecordSep::None,
        )
        .unwrap();
        let workbook = Path::new("記録.yys");
        let doc = structure(&spec, Some(workbook), "記録").unwrap();
        doc.validate().unwrap();
        let a = &doc.nodes[2];
        let b = &doc.nodes[3];
        assert_eq!(a.rect.x + a.rect.w, b.rect.x);
        assert_eq!(a.rect.w * 2., b.rect.w);
        let link = bridge::field_link(&b.style.meta).unwrap();
        assert_eq!(link.field, 1);
        assert_eq!(link.name, "VALUE-1");
        assert_eq!(link.path, workbook);
        assert!(b.style.meta.tooltip.starts_with("2–5"));
    }
}
