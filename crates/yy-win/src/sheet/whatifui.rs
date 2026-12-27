//! What-If 分析: データ テーブル・シナリオと、反復計算の設定。

use yy_sheet::formula::Iterate;
use yy_sheet::style::Rect;
use yy_sheet::whatif::{At, DataTable, Scenario};

use super::form::Form;
use super::tableui::{area_text, parse_area};
use super::*;

pub(super) const ID_DATA_TABLE: u16 = 876;
pub(super) const ID_SCENARIOS: u16 = 877;
pub(super) const ID_CALC: u16 = 878;

pub(super) const MENU: [(u16, &str); 4] = [
    (ID_DATA_TABLE, "データ テーブル(&T)..."),
    (ID_SCENARIOS, "シナリオ(&S)..."),
    (0, ""),
    (ID_CALC, "計算の設定（反復計算）(&I)..."),
];

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_DATA_TABLE => data_table(),
        ID_SCENARIOS => scenarios(),
        ID_CALC => calc(),
        _ => return false,
    }
    true
}

fn cell_name((r, c): At) -> String {
    format!("{}{}", yy_sheet::col_name(c), r + 1)
}

/// 1 つのセルの名前を読む（空なら `None`）。
fn cell(text: &str) -> std::result::Result<Option<At>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let a = parse_area(text).map_err(|_| format!("「{text}」はセルの番地ではありません。"))?;
    if (a.top, a.left) != (a.bottom, a.right) {
        return Err(format!("「{text}」には、1 つのセルを指定してください。"));
    }
    Ok(Some((a.top, a.left)))
}

fn data_table() {
    let Some((frame, whole, now)) = with(|a| {
        let (t, l, b, r) = a.selection();
        let s = a.sheet();
        let area = Rect::new(s.source_row(t), l, s.source_row(b), r);
        match s.data_table_at(area.top, area.left) {
            Some(t) => (a.frame, t.whole(), Some(*t)),
            None => (a.frame, area, None),
        }
    }) else {
        return;
    };
    let mut f = Form::new("データ テーブル");
    f.note(
        "式の入力の値をいろいろに替えた結果を、表にします。上の行と左の列に、値と式を先に入れておきます（1 つの値を替えるなら、値を 1 列か 1 行に並べ、もう一方に式。2 つの値を替えるなら、左上の角に式）。",
        5,
    );
    let area = f.text("範囲（値と式も含む）(&A):", &area_text(&whole));
    let name = |x: Option<At>| x.map_or(String::new(), cell_name);
    let row = f.text(
        "上の行の値を入れるセル(&R):",
        &name(now.and_then(|t| t.row)),
    );
    let col = f.text(
        "左の列の値を入れるセル(&C):",
        &name(now.and_then(|t| t.col)),
    );
    f.focus(row);
    let drop = now.map(|_| f.button("ふつうの値にする"));
    let read = |a: &form::Answers| {
        let whole = parse_area(a.text(area))?;
        DataTable::new(whole, cell(a.text(row))?, cell(a.text(col))?).map_err(|e| format!("{e}。"))
    };
    let Some(a) = f.show(frame, &|a| read(a).map(|_| ())) else {
        return;
    };
    let unlink = drop.is_some() && a.button == drop;
    let new = if unlink { None } else { read(&a).ok() };
    with(|a| {
        if let Some(t) = &new {
            let r = &t.area;
            let s = a.sheet();
            let used = s.extra.pivots.iter().any(|p| p.whole().intersects(r));
            if used || s.extra.protect.as_ref().is_some_and(|p| p.on) {
                info_box(
                    a.frame,
                    "保護されたシートや、ピボットテーブルに重なる所には作れません。",
                );
                return;
            }
        }
        let sheet = a.sheet;
        let r = a.doc.edit(|b, ctx| {
            let s = &mut b.sheets[sheet];
            if let Some(old) = now {
                Arc::make_mut(&mut s.extra).tables.retain(|t| *t != old);
            }
            if let Some(t) = new {
                let r = t.area;
                s.clear_source(ctx, &r)?;
                s.add_data_table(t);
            }
            Ok(())
        });
        if let Err(e) = r {
            error_box(a.frame, &e.to_string());
        }
        a.after_edit();
        set_status(match (new, now) {
            (None, _) => "データ テーブルを、ふつうの値にしました",
            (_, Some(_)) => "データ テーブルを変えました",
            _ => "データ テーブルを作りました",
        });
    });
}

/// 値を、シナリオの値の欄の 1 行にする。
fn line(at: At, v: &str) -> String {
    format!("{} = {v}", cell_name(at))
}

/// `B1 = 0.05` の並びを読む。
fn cells(text: &str) -> std::result::Result<Vec<(At, String)>, String> {
    let mut out: Vec<(At, String)> = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let (k, v) = l
            .split_once('=')
            .ok_or_else(|| format!("「{}」は「B1 = 0.05」のように書いてください。", l.trim()))?;
        let Some(at) = cell(k)? else {
            return Err(format!("「{}」にセルの番地がありません。", l.trim()));
        };
        if out.iter().any(|x| x.0 == at) {
            return Err(format!("{} が 2 つあります。", cell_name(at)));
        }
        out.push((at, v.trim().to_owned()));
    }
    if out.is_empty() {
        return Err("値を入れるセルを、1 つ以上書いてください。".into());
    }
    if out.len() > Scenario::MAX_CELLS {
        return Err(format!("セルは {} 個までです。", Scenario::MAX_CELLS));
    }
    Ok(out)
}

/// シナリオを尋ねる。
fn ask(frame: HWND, now: &Scenario, others: &[String], title: &str) -> Option<Scenario> {
    let mut f = Form::new(title);
    let name = f.text("名前(&N):", &now.name);
    let text: Vec<String> = now.cells.iter().map(|c| line(c.0, &c.1)).collect();
    f.note(
        "セルと値を、1 行に 1 つずつ「B1 = 0.05」のように書きます。",
        1,
    );
    let list = f.lines("値(&V):", &text.join("\r\n"), 8);
    let comment = f.text("コメント(&C):", &now.comment);
    let read = |a: &form::Answers| {
        let name = a.text(name).trim();
        if name.is_empty() {
            return Err("名前を入れてください。".to_owned());
        }
        if others.iter().any(|o| yy_formula::eq_text(o, name)) {
            return Err(format!("「{name}」という名前のシナリオは、もうあります。"));
        }
        Ok(Scenario {
            name: name.to_owned(),
            cells: cells(a.text(list))?,
            comment: a.text(comment).trim().to_owned(),
            ..now.clone()
        })
    };
    let a = f.show(frame, &|a| read(a).map(|_| ()))?;
    read(&a).ok()
}

/// 選んでいるセルの今の値で、新しいシナリオを始める。
fn fresh(a: &App) -> Scenario {
    let (t, l, b, r) = a.selection();
    let s = a.sheet();
    let all = (t..=b).flat_map(|r0| (l..=r).map(move |c| (r0, c)));
    let cells = all.take(Scenario::MAX_CELLS).map(|(r0, c)| {
        let at = (s.source_row(r0), c);
        let v = s.get_source(&a.ctx, at.0, at.1).unwrap_or_default();
        (at, v.general_text())
    });
    Scenario {
        cells: cells.collect(),
        locked: true,
        ..Scenario::default()
    }
}

/// シナリオの文字を、セルに入れる値にする。
fn value(t: &str) -> Value {
    match yy_numfmt::parse_input(t, yy_numfmt::DateSystem::D1900) {
        _ if t.is_empty() => Value::Empty,
        yy_numfmt::Parsed::Number(n, _) => Value::Number(n),
        _ if t.eq_ignore_ascii_case("true") => Value::Bool(true),
        _ if t.eq_ignore_ascii_case("false") => Value::Bool(false),
        _ => Value::text(t),
    }
}

fn scenarios() {
    let mut at = 0;
    loop {
        let Some((frame, list)) = with(|a| (a.frame, a.sheet().extra.scenarios.clone())) else {
            return;
        };
        let names: Vec<String> = list.iter().map(|s| s.name.clone()).collect();
        let others = |i: Option<usize>| -> Vec<String> {
            let all = names.iter().enumerate().filter(|x| Some(x.0) != i);
            all.map(|x| x.1.clone()).collect()
        };
        let add = |frame| {
            let now = with(|a| fresh(a)).unwrap_or_default();
            ask(frame, &now, &others(None), "シナリオの追加")
        };
        let set = |f: &dyn Fn(&mut Vec<Scenario>)| {
            with(|a| a.extra_edit(|x| f(&mut x.scenarios)));
        };
        if list.is_empty() {
            // 選んだセルから、すぐに 1 つ目を作る
            match add(frame) {
                Some(s) => set(&|l| l.push(s.clone())),
                None => return,
            }
            continue;
        }
        let rows: Vec<String> = list
            .iter()
            .map(|s| {
                let v: Vec<String> = s.cells.iter().map(|c| line(c.0, &c.1)).collect();
                let more = if s.comment.is_empty() {
                    String::new()
                } else {
                    format!("  ※{}", s.comment)
                };
                format!("{}（{}）{more}", s.name, v.join("、"))
            })
            .collect();
        let mut f = Form::new("シナリオ");
        f.note(
            "選んだシナリオの値を、セルに入れます（元に戻すで戻せます）。",
            1,
        );
        let pick = f.list("シナリオ(&L):", &rows, at.min(rows.len() - 1), 10);
        let (new, edit, del) = (f.button("追加..."), f.button("変更..."), f.button("削除"));
        f.ok("表示");
        let Some(a) = f.show(frame, &|_| Ok(())) else {
            return;
        };
        at = a.pick(pick);
        match a.button {
            Some(b) if b == new => {
                if let Some(s) = add(frame) {
                    set(&|l| l.push(s.clone()));
                    at = list.len();
                }
            }
            Some(b) if b == edit => {
                if let Some(s) = ask(frame, &list[at], &others(Some(at)), "シナリオの変更") {
                    set(&|l| l[at] = s.clone());
                }
            }
            Some(b) if b == del => set(&|l| {
                l.remove(at);
            }),
            _ => {
                show(&list[at]);
                return;
            }
        }
    }
}

fn show(s: &Scenario) {
    with(|a| {
        let sheet = a.sheet();
        // 絞り込みで隠れた行もあるので、もとの位置で確かめる
        let shut = s.cells.iter().any(|((r, c), _)| {
            let at = Rect::new(*r, *c, *r, *c);
            sheet.cuts_data_table(&at)
                || sheet.extra.pivots.iter().any(|p| p.whole().intersects(&at))
                || sheet.extra.protect.as_ref().is_some_and(|p| p.on)
                    && sheet.styles.at(*r, *c).more.unlocked != Some(true)
        });
        if shut {
            info_box(
                a.frame,
                "保護されたセルや、ピボットテーブル・データ テーブルの中のセルには、値を入れられません。",
            );
            return;
        }
        let i = a.sheet;
        let r = a.doc.edit(|b, ctx| {
            for ((r, c), v) in &s.cells {
                b.sheets[i].put_source(ctx, *r, *c, value(v))?;
            }
            Ok(())
        });
        if let Err(e) = r {
            error_box(a.frame, &e.to_string());
        }
        a.after_edit();
        set_status(&format!("シナリオ「{}」の値を入れました", s.name));
    });
}

fn calc() {
    let Some((frame, now)) = with(|a| (a.frame, a.doc.book.iterate.unwrap_or_default())) else {
        return;
    };
    let mut f = Form::new("計算の設定");
    let on = f.check(
        "反復計算をする（循環する式を、繰り返し計算する）(&I)",
        now.on,
    );
    let count = f.text("繰り返す回数の上限(&N):", &now.count.to_string());
    let change = f.text("変化の最大値(&C):", &now.change.to_string());
    f.note(
        "変化が「変化の最大値」より小さくなったら、回数の途中でも止めます。切っていると、循環する式は #CALC! になります。この設定はブックに保存します。循環する式は、どこかを変えるたびに続きから計算します。",
        4,
    );
    let read = |a: &form::Answers| {
        let n = a.number(count, "回数")?.unwrap_or(100.0);
        if !(1.0..=f64::from(Iterate::MAX_COUNT)).contains(&n) || n.fract() != 0.0 {
            return Err(format!(
                "回数は 1～{} の整数にしてください。",
                Iterate::MAX_COUNT
            ));
        }
        let change = a.number(change, "変化の大きさ")?.unwrap_or(0.001);
        if change < 0.0 {
            return Err("変化の大きさは 0 以上にしてください。".to_owned());
        }
        Ok(Iterate {
            on: a.on(on),
            count: n as u32,
            change,
        })
    };
    let Some(a) = f.show(frame, &|a| read(a).map(|_| ())) else {
        return;
    };
    let Ok(new) = read(&a) else { return };
    if new == now {
        return;
    }
    with(|a| {
        let _ = a.doc.edit(|b, _| {
            b.iterate = (new != Iterate::default()).then_some(new);
            if new.on != now.on {
                b.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
            }
            Ok(())
        });
        a.after_edit();
        set_status("計算の設定を変えました");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scenario_lines() {
        let l = cells("B1 = 0.05\r\n\r\n$C$2=a=b\n").unwrap();
        assert_eq!(l, [((0, 1), "0.05".into()), ((1, 2), "a=b".into())]);
        for t in ["", "B1", "B1:B2 = 3", "= 5", "B1=1\nb1=2"] {
            assert!(cells(t).is_err(), "{t}");
        }
        assert_eq!(value("0.05"), Value::Number(0.05));
        assert_eq!(value("TRUE"), Value::Bool(true));
        assert_eq!(value("あ"), Value::text("あ"));
        assert_eq!(value(""), Value::Empty);
    }
}
