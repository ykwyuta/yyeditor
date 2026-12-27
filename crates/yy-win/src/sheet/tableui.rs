//! テーブル（作成・設定・集計行・自動での拡張）と、名前の定義の操作。

use yy_sheet::formula::Formula;
use yy_sheet::style::Rect;
use yy_sheet::tableedit::{self, NameAt, TOTALS};
use yy_sheet::tables::TableStyle;

use super::form::Form;
use super::*;

pub(super) const ID_TABLE: u16 = 740;
pub(super) const ID_TABLE_SET: u16 = 741;
pub(super) const ID_TABLE_TOTALS: u16 = 742;
pub(super) const ID_TABLE_TOTAL: u16 = 743;
pub(super) const ID_TABLE_DROP: u16 = 744;
pub(super) const ID_NAMES: u16 = 745;
pub(super) const ID_NAME_NEW: u16 = 746;
pub(super) const ID_NAMES_FROM: u16 = 747;

pub(super) const MENU: [(u16, &str); 9] = [
    (ID_TABLE, "テーブルを作る(&T)...\tCtrl+T"),
    (ID_TABLE_SET, "テーブルの名前・範囲・見た目(&S)..."),
    (ID_TABLE_TOTALS, "集計行を付ける・外す(&A)\tCtrl+Shift+T"),
    (ID_TABLE_TOTAL, "集計の種類(&K)..."),
    (ID_TABLE_DROP, "ふつうの範囲に戻す(&R)"),
    (0, ""),
    (ID_NAMES, "名前の管理(&N)...\tCtrl+F3"),
    (ID_NAME_NEW, "名前の定義(&D)..."),
    (ID_NAMES_FROM, "見出しから名前を作る(&C)...\tCtrl+Shift+F3"),
];

pub(super) fn area_text(r: &Rect) -> String {
    let cell = |r: u64, c: u32| format!("{}{}", yy_sheet::col_name(c), r + 1);
    format!("{}:{}", cell(r.top, r.left), cell(r.bottom, r.right))
}

pub(super) fn parse_area(text: &str) -> std::result::Result<Rect, String> {
    let t = text.trim().trim_start_matches('=');
    match yy_formula::parse(&format!("={t}")) {
        Ok(yy_formula::Expr::Ref(r))
            if r.sheet.is_none()
                && !matches!(
                    r.area.kind,
                    yy_formula::AreaKind::Cols | yy_formula::AreaKind::Rows
                ) =>
        {
            let a = r.area;
            Ok(Rect::new(a.r0, a.c0, a.r1, a.c1))
        }
        _ => Err(format!(
            "「{text}」は範囲ではありません。A1:C9 のように書きます。"
        )),
    }
}

/// 見た目の名前（ファイルの名前・画面の名前）。
fn looks() -> Vec<(Option<String>, String)> {
    let mut out = vec![(None, "（なし）".to_owned())];
    for (key, name, n) in [
        ("Light", "淡色", 21),
        ("Medium", "中間", 28),
        ("Dark", "濃色", 11),
    ] {
        out.extend((1..=n).map(|i| (Some(format!("TableStyle{key}{i}")), format!("{name} {i}"))));
    }
    out
}

impl App {
    /// 編集して、できなかったら知らせる。
    fn table_edit(
        &mut self,
        f: impl FnOnce(&mut Workbook, &yy_sheet::Context, usize) -> std::io::Result<()>,
    ) -> bool {
        let sheet = self.sheet;
        let r = self.doc.edit(|b, ctx| f(b, ctx, sheet));
        self.compute_layout();
        self.clamp_view();
        self.after_edit();
        if let Err(e) = &r {
            info_box(self.frame, &format!("{e}。"));
        }
        r.is_ok()
    }

    /// アクティブなセルのあるテーブルの番号。
    fn table_here(&self) -> Option<usize> {
        let (r, c) = self.cur_source();
        self.sheet()
            .tables
            .iter()
            .position(|d| d.table.contains(r, c))
    }

    /// 入力のあと、テーブルを広げる・列の式を埋める。元に戻すと、広げる前に戻る。
    pub(super) fn table_follow(&mut self, area: Rect, formula: bool) {
        if self.sheet().tables.is_empty() {
            return;
        }
        let sheet = self.sheet;
        // 何もしないときは誤りにして、編集として残さない
        let mut run =
            |f: &mut dyn FnMut(&mut Workbook, &yy_sheet::Context) -> std::io::Result<bool>| {
                let r = self.doc.edit(|b, ctx| match f(b, ctx)? {
                    true => Ok(()),
                    false => Err(std::io::Error::other("")),
                });
                r.is_ok()
            };
        let grew = run(&mut |b, ctx| tableedit::grow(b, ctx, sheet, &area));
        let filled = formula
            && run(&mut |b, ctx| tableedit::fill_column(b, ctx, sheet, (area.top, area.left)));
        if grew || filled {
            self.after_edit();
            set_status(if filled {
                "列全体に式を入れました（やめるなら Ctrl+Z）"
            } else {
                "テーブルを広げました（やめるなら Ctrl+Z）"
            });
        }
    }

    /// テーブルの右下のセルでの Tab は、行を足す。足したら `true`。
    pub(super) fn table_tab(&mut self) -> bool {
        let Some(i) = self.table_here() else {
            return false;
        };
        let s = self.sheet();
        let t = s.tables[i].table.clone();
        let at = self.cur_source();
        if s.view.rows.is_some()
            || at != (t.data().1, t.c1())
            || self.locked((at.0 + 1, t.c0, at.0 + 1, t.c1()))
        {
            return false;
        }
        let row = at.0 + 1;
        let done = self.table_edit(|b, ctx, sheet| {
            let s = &b.sheets[sheet];
            let free = !t.totals
                && (t.c0..=t.c1()).all(|c| {
                    s.get(ctx, row, c).is_ok_and(|v| v.is_empty()) && s.formula_at(row, c).is_none()
                });
            if !free {
                b.edit_rows_cols(ctx, sheet, yy_formula::Edit::InsertRows(row, 1))?;
            }
            tableedit::add_row(b, ctx, sheet, i, row)
        });
        if done {
            self.move_to(row, t.c0, false);
        }
        done
    }
}

fn create() {
    let Some((frame, area, head)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let (t, l, b, r) = a.selection();
        let area = if (t, l) == (b, r) || a.whole != (false, false) {
            a.sheet().region(&a.ctx, a.cur_source().0, a.cur.1)
        } else {
            Rect::new(t, l, b, r)
        };
        let s = a.sheet();
        let head = (area.left..=area.right)
            .all(|c| matches!(s.get_source(&a.ctx, area.top, c), Ok(Value::Text(_))));
        (a.frame, area, head)
    }) else {
        return;
    };
    if with(|a| a.table_here().is_some()) == Some(true) {
        return settings();
    }
    let looks = looks();
    let names: Vec<&str> = looks.iter().map(|l| l.1.as_str()).collect();
    let mut f = Form::new("テーブルを作る");
    let place = f.text("範囲:", &area_text(&area));
    let head = f.check("1 行目は見出し", head);
    let at = looks
        .iter()
        .position(|l| l.0.as_deref() == Some("TableStyleMedium2"));
    let look = f.choice("見た目:", &names, at.unwrap_or(0));
    f.note(
        "絞り込みのボタンが付き、すぐ下やすぐ右に入力すると自動で広がります。式では「テーブル1[金額]」のように列の名前で書けます。",
        3,
    );
    let Some(ans) = f.show(frame, &|a| parse_area(a.text(place)).map(|_| ())) else {
        return;
    };
    let Ok(area) = parse_area(ans.text(place)) else {
        return;
    };
    let look = looks[ans.pick(look)].0.clone();
    with(|a| {
        if a.table_edit(|b, ctx, s| {
            tableedit::create_table(b, ctx, s, area, ans.on(head), look.as_deref())
        }) {
            set_status("テーブルを作りました");
        }
    });
}

fn no_table() {
    if let Some(f) = with(|a| a.frame) {
        info_box(f, "テーブルの中のセルを選んでから行ってください。");
    }
}

fn settings() {
    let Some((frame, i, d)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let i = a.table_here()?;
        Some((a.frame, i, a.sheet().tables[i].clone()))
    })
    .flatten() else {
        return no_table();
    };
    let t = &d.table;
    let area = Rect::new(t.r0, t.c0, t.r1, t.c1());
    let mut looks = looks();
    if let Some(n) = &d.style.name
        && !looks.iter().any(|l| l.0.as_ref() == Some(n))
    {
        looks.push((Some(n.clone()), n.clone()));
    }
    let names: Vec<&str> = looks.iter().map(|l| l.1.as_str()).collect();
    let mut f = Form::new("テーブルの設定");
    let name = f.text("名前:", &t.name);
    let place = f.text("範囲:", &area_text(&area));
    let look = f.choice(
        "見た目:",
        &names,
        looks.iter().position(|l| l.0 == d.style.name).unwrap_or(0),
    );
    let rows = f.check("行を縞模様にする", d.style.row_stripes);
    let cols = f.check("列を縞模様にする", d.style.col_stripes);
    let first = f.check("最初の列を強調する", d.style.first_col);
    let last = f.check("最後の列を強調する", d.style.last_col);
    let totals = f.check("集計行", t.totals);
    let buttons = t
        .header
        .then(|| f.check("見出しに絞り込みのボタンを出す", d.filter));
    let Some(ans) = f.show(frame, &|a| {
        let r = parse_area(a.text(place))?;
        if (r.top, r.left) != (area.top, area.left) {
            return Err("左上のセルは変えられません。右下を変えてください。".into());
        }
        if r.bottom != area.bottom && a.on(totals) && t.totals {
            return Err("行の数を変えるときは、集計行を外してください。".into());
        }
        tableedit::valid_name(a.text(name).trim())
    }) else {
        return;
    };
    let Ok(new) = parse_area(ans.text(place)) else {
        return;
    };
    let look = looks[ans.pick(look)].0.clone();
    with(|a| {
        a.table_edit(|b, ctx, s| {
            if !ans.on(totals) && t.totals {
                tableedit::set_totals(b, ctx, s, i, false)?;
            }
            // 集計行を外した分は、範囲から除いて比べる
            let now = &b.sheets[s].tables[i].table;
            let bottom = if new.bottom == area.bottom {
                now.r1
            } else {
                new.bottom
            };
            if (bottom, new.right) != (now.r1, now.c1()) {
                tableedit::resize_table(b, s, i, bottom, new.right)?;
            }
            if ans.on(totals) && !t.totals {
                tableedit::set_totals(b, ctx, s, i, true)?;
            }
            let to = ans.text(name).trim();
            if *to != *t.name {
                tableedit::rename_table(b, s, i, to)?;
            }
            let d = &mut Arc::make_mut(&mut b.sheets[s].tables)[i];
            d.style = TableStyle {
                name: look,
                first_col: ans.on(first),
                last_col: ans.on(last),
                row_stripes: ans.on(rows),
                col_stripes: ans.on(cols),
            };
            let on = buttons.is_some_and(|k| ans.on(k));
            if d.filter && !on {
                d.tests.clear();
                d.sort.clear();
            }
            d.filter = on;
            yy_sheet::autofilter::apply(b, ctx, s);
            Ok(())
        });
    });
}

fn toggle_totals() {
    let done = with(|a| {
        a.end_edit(true);
        let i = a.table_here()?;
        let on = !a.sheet().tables[i].table.totals;
        a.table_edit(|b, ctx, s| tableedit::set_totals(b, ctx, s, i, on));
        Some(())
    });
    if done.flatten().is_none() {
        no_table();
    }
}

fn choose_total() {
    let Some((frame, at, now)) = with(|a| {
        a.end_edit(true);
        let at = a.cur_source();
        let d = &a.sheet().tables[a.table_here()?];
        let kind = d.info[(at.1 - d.table.c0) as usize].total.clone();
        (d.table.totals && at.0 == d.table.r1).then_some((a.frame, at, kind))
    })
    .flatten() else {
        if let Some(f) = with(|a| a.frame) {
            info_box(f, "テーブルの集計行のセルを選んでから行ってください。");
        }
        return;
    };
    let mut names = vec!["（なし）"];
    names.extend(TOTALS.iter().map(|t| t.1));
    let mut f = Form::new("集計の種類");
    let i = TOTALS.iter().position(|t| Some(t.0) == now.as_deref());
    let k = f.choice("種類:", &names, i.map_or(0, |i| i + 1));
    let Some(ans) = f.show(frame, &|_| Ok(())) else {
        return;
    };
    let kind = ans.pick(k).checked_sub(1).map(|i| TOTALS[i].0);
    with(|a| a.table_edit(|b, ctx, s| tableedit::set_total(b, ctx, s, at, kind)));
}

fn drop_table() {
    let done = with(|a| {
        a.end_edit(true);
        let i = a.table_here()?;
        a.table_edit(|b, ctx, s| {
            tableedit::drop_table(b, ctx, s, i);
            Ok(())
        });
        set_status("ふつうの範囲に戻しました（テーブルの見た目は外れます）");
        Some(())
    });
    if done.flatten().is_none() {
        no_table();
    }
}

// ---- 名前 --------------------------------------------------------------------------------

/// 名前を作る・変える画面。変えたら `true`。
fn name_dialog(old: Option<NameAt>) -> bool {
    let Some((frame, home, sheets, now, area)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let sheets: Vec<String> = a
            .doc
            .book
            .sheets
            .iter()
            .map(|s| s.name.to_string())
            .collect();
        let (t, l, b, r) = a.selection();
        let s = a.sheet();
        let area = Rect::new(s.source_row(t), l, s.source_row(b), r);
        let now = old.and_then(|n| a.doc.book.name_at(n)).cloned();
        (a.frame, a.sheet, sheets, now, area)
    }) else {
        return false;
    };
    let mut scopes = vec!["ブック".to_owned()];
    scopes.extend(sheets.iter().cloned());
    let place = match &now {
        Some(n) => n.formula.text.to_string(),
        None => {
            let abs = |r: u64, c: u32| format!("${}${}", yy_sheet::col_name(c), r + 1);
            let mut t = format!(
                "={}{}",
                yy_formula::sheet_prefix(&sheets[home]),
                abs(area.top, area.left)
            );
            if (area.top, area.left) != (area.bottom, area.right) {
                t += &format!(":{}", abs(area.bottom, area.right));
            }
            t
        }
    };
    let mut f = Form::new(if old.is_some() {
        "名前の編集"
    } else {
        "名前の定義"
    });
    let name = f.text("名前:", now.as_ref().map_or("", |n| &n.name));
    let scope = f.choice(
        "使える所:",
        &scopes,
        old.and_then(|o| o.sheet).map_or(0, |s| s + 1),
    );
    let text = f.text("指すもの:", &place);
    f.note(
        "範囲（=Sheet1!$A$1:$A$9）のほか、値（=0.1）や式も書けます。",
        2,
    );
    f.focus(name);
    let Some(ans) = f.show(frame, &|a| {
        tableedit::valid_name(a.text(name).trim())?;
        formula_of(a.text(text)).map(|_| ())
    }) else {
        return false;
    };
    let Ok(formula) = formula_of(ans.text(text)) else {
        return false;
    };
    with(|a| {
        a.table_edit(|b, _, _| {
            let scope = ans.pick(scope).checked_sub(1);
            b.define_name(old, scope, ans.text(name).trim(), formula, home)
        })
    }) == Some(true)
}

fn formula_of(text: &str) -> std::result::Result<Formula, String> {
    let t = text.trim();
    if t.trim_start_matches('=').is_empty() {
        return Err("指すものを入れてください。".into());
    }
    Formula::parse(&if t.starts_with('=') {
        t.to_owned()
    } else {
        format!("={t}")
    })
}

/// 名前の一覧。閉じるまで、作る・変える・消すを続けられる。
fn manager() {
    let mut at = 0;
    loop {
        let Some((frame, list, rows)) = with(|a| {
            a.end_edit(true);
            let b = &a.doc.book;
            let list = b.name_list();
            let rows: Vec<String> = list
                .iter()
                .filter_map(|n| {
                    let x = b.name_at(*n)?;
                    let place = n.sheet.map_or("ブック", |s| &b.sheets[s].name);
                    Some(format!("{}  （{place}）  {}", x.name, x.formula.text))
                })
                .collect();
            (a.frame, list, rows)
        }) else {
            return;
        };
        let mut f = Form::new("名前の管理");
        let k = f.list("", &rows, at.min(rows.len().saturating_sub(1)), 14);
        let new = f.button("新しく作る");
        let edit = f.button("変える");
        let gone = f.button("消す");
        let go = f.button("移る");
        f.only_close();
        let Some(ans) = f.show(frame, &|_| Ok(())) else {
            return;
        };
        at = ans.pick(k);
        let one = list.get(at).copied();
        match (ans.button, one) {
            (None, _) => return,
            (b, _) if b == Some(new) => {
                name_dialog(None);
            }
            (b, Some(n)) if b == Some(edit) => {
                name_dialog(Some(n));
            }
            (b, Some(n)) if b == Some(gone) => {
                with(|a| {
                    a.table_edit(|b, _, _| {
                        b.remove_name(n);
                        Ok(())
                    })
                });
            }
            (b, Some(n)) if b == Some(go) => {
                let text = with(|a| a.doc.book.name_at(n).map(|x| x.formula.text.to_string()));
                if let Some(t) = text.flatten()
                    && with(|a| a.go_to(t.trim_start_matches('='))) == Some(true)
                {
                    return;
                }
                info_box(frame, "この名前は、移れる範囲を指していません。");
            }
            _ => {}
        }
    }
}

/// 見出しの文字を、名前にできる形にする。
fn name_from(text: &str) -> Option<String> {
    let mut t: String = text
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if t.is_empty() {
        return None;
    }
    if tableedit::valid_name(&t).is_err() {
        t.insert(0, '_');
    }
    tableedit::valid_name(&t).is_ok().then_some(t)
}

fn names_from() {
    let Some((frame, area)) = with(|a| {
        a.end_edit(true);
        let (t, l, b, r) = a.selection();
        let s = a.sheet();
        (a.frame, Rect::new(s.source_row(t), l, s.source_row(b), r))
    }) else {
        return;
    };
    if (area.top, area.left) == (area.bottom, area.right) {
        info_box(frame, "見出しと値を含む範囲を選んでから行ってください。");
        return;
    }
    let mut f = Form::new("見出しから名前を作る");
    let sides = [
        f.check("上端の行", area.bottom > area.top),
        f.check("左端の列", area.bottom == area.top),
        f.check("下端の行", false),
        f.check("右端の列", false),
    ];
    let Some(ans) = f.show(frame, &|a| {
        let [t, l, b, r] = sides.map(|k| a.on(k));
        let rows = area.bottom - area.top + 1 > u64::from(t) + u64::from(b);
        let cols = area.right - area.left + 1 > u32::from(l) + u32::from(r);
        if !(t || l || b || r) {
            Err("見出しのある所を選んでください。".into())
        } else if !rows || !cols {
            Err("値の行・列が残りません。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    let on = sides.map(|k| ans.on(k));
    let body = Rect::new(
        area.top + u64::from(on[0]),
        area.left + u32::from(on[1]),
        area.bottom - u64::from(on[2]),
        area.right - u32::from(on[3]),
    );
    // 多すぎる行を名前にしない
    if (on[1] || on[3]) && body.bottom - body.top >= 10_000 {
        info_box(frame, "行が多すぎます。10,000 行までにしてください。");
        return;
    }
    let mut made = 0;
    let mut skipped = 0;
    with(|a| {
        a.table_edit(|b, ctx, sheet| {
            let mut list = Vec::new();
            let s = &b.sheets[sheet];
            for (k, row) in [(0, area.top), (2, area.bottom)] {
                if on[k] {
                    for c in body.left..=body.right {
                        let v = s.get_source(ctx, row, c)?;
                        list.push((v, Rect::new(body.top, c, body.bottom, c)));
                    }
                }
            }
            for (k, col) in [(1, area.left), (3, area.right)] {
                if on[k] {
                    for r in body.top..=body.bottom {
                        let v = s.get_source(ctx, r, col)?;
                        list.push((v, Rect::new(r, body.left, r, body.right)));
                    }
                }
            }
            for (v, r) in list {
                let Some(name) = name_from(&v.general_text()) else {
                    continue;
                };
                let f = Formula::parse(&format!("={}", area_text(&r)))
                    .map_err(std::io::Error::other)?;
                match b.define_name(None, None, &name, f, sheet) {
                    Ok(()) => made += 1,
                    Err(_) => skipped += 1,
                }
            }
            Ok(())
        })
    });
    set_status(&if skipped > 0 {
        format!("{made} 個の名前を作りました（すでにある {skipped} 個はそのままです）")
    } else {
        format!("{made} 個の名前を作りました")
    });
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_TABLE => create(),
        ID_TABLE_SET => settings(),
        ID_TABLE_TOTALS => toggle_totals(),
        ID_TABLE_TOTAL => choose_total(),
        ID_TABLE_DROP => drop_table(),
        ID_NAMES => manager(),
        ID_NAME_NEW => {
            name_dialog(None);
        }
        ID_NAMES_FROM => names_from(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_areas_and_headings() {
        assert_eq!(parse_area("=$A$1:C3"), Ok(Rect::new(0, 0, 2, 2)));
        assert!(parse_area("A:B").is_err() && parse_area("x").is_err());
        assert_eq!(name_from("売上 合計").as_deref(), Some("売上_合計"));
        assert_eq!(name_from("2024").as_deref(), Some("_2024"));
        assert_eq!(name_from("A1").as_deref(), Some("_A1"));
        assert_eq!(name_from(" "), None);
        assert_eq!(looks().len(), 61);
    }
}
