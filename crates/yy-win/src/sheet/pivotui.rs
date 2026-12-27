//! ピボットテーブルの操作（作成・配置・絞り込み・集計方法・グループ化・更新）。

use std::io;

use yy_sheet::links;
use yy_sheet::pivot::data::Given;
use yy_sheet::pivot::outside::Origin;
use yy_sheet::pivot::pick::{self, CAPTIONS, DATES, MEASURES, Spot, TOPS, Test};
use yy_sheet::pivot::table::{FUNCS, NEXT, PREV, SHOWS};
use yy_sheet::pivot::{self, By, Data, Func, Key, Show, Source, Table, VALUES};
use yy_sheet::style::{Rect, Style};
use yy_sheet::{Context, Workbook, qtable};

use super::form::Form;
use super::*;

pub(super) const ID_NEW: u16 = 820;
const ID_FIELDS: u16 = 821;
const ID_FIELD: u16 = 822;
const ID_VALUE: u16 = 823;
const ID_PICK: u16 = 824;
const ID_TEST: u16 = 825;
const ID_GROUP: u16 = 826;
const ID_UNGROUP: u16 = 827;
const ID_REFRESH: u16 = 828;
const ID_REFRESH_ALL: u16 = 829;
/// データベースから読んだ表の更新
pub(super) const ID_TABLE: u16 = 879;
const ID_SOURCE: u16 = 830;
const ID_OPTIONS: u16 = 831;
const ID_DETAILS: u16 = 832;
const ID_TOGGLE: u16 = 833;
const ID_OPEN_ALL: u16 = 834;
const ID_CLOSE_ALL: u16 = 835;
const ID_DROP: u16 = 836;
/// ダブルクリック（開く・閉じる、もとのデータを出す）
pub(super) const ID_DOUBLE: u16 = 837;
const ID_CALC_FIELD: u16 = 838;
const ID_CALC_ITEM: u16 = 839;
pub(super) const ID_LAST: u16 = ID_CALC_ITEM;

pub(super) const MENU: [(u16, &str); 24] = [
    (ID_NEW, "ピボットテーブルを作る(&N)..."),
    (ID_FIELDS, "フィールドの配置(&F)..."),
    (0, ""),
    (ID_PICK, "項目の絞り込みと並べ替え(&I)..."),
    (ID_TEST, "条件で絞り込む(&C)..."),
    (ID_VALUE, "値の集計方法・表示方法(&V)..."),
    (ID_FIELD, "フィールドの設定(&S)..."),
    (ID_GROUP, "日付・数をグループにする(&G)..."),
    (ID_UNGROUP, "グループを解除(&U)"),
    (ID_CALC_FIELD, "計算フィールド（式の列）(&N)..."),
    (ID_CALC_ITEM, "計算アイテム（式の項目）(&I)..."),
    (ID_TOGGLE, "項目を開く・閉じる(&T)"),
    (ID_OPEN_ALL, "この段をすべて開く(&E)"),
    (ID_CLOSE_ALL, "この段をすべて閉じる(&L)"),
    (ID_DETAILS, "もとのデータを新しいシートに出す(&D)"),
    (0, ""),
    (super::slicerui::ID_SLICER, "スライサーの挿入(&W)..."),
    (super::slicerui::ID_TIMELINE, "タイムラインの挿入(&M)..."),
    (0, ""),
    (ID_REFRESH, "更新(&R)"),
    (ID_REFRESH_ALL, "ブックのすべてを更新(&A)"),
    (ID_SOURCE, "もとの範囲を変える(&B)..."),
    (ID_OPTIONS, "見た目と総計の設定(&O)..."),
    (ID_DROP, "ピボットテーブルを消す(&X)"),
];

/// セルの右クリックのメニューに足すもの。
pub(super) const CELL_MENU: [(u16, &str); 9] = [
    (0, ""),
    (ID_FIELDS, "フィールドの配置..."),
    (ID_PICK, "項目の絞り込みと並べ替え..."),
    (ID_VALUE, "値の集計方法・表示方法..."),
    (ID_FIELD, "フィールドの設定..."),
    (ID_GROUP, "日付・数をグループにする..."),
    (ID_TOGGLE, "項目を開く・閉じる"),
    (ID_DETAILS, "もとのデータを新しいシートに出す"),
    (ID_REFRESH, "ピボットテーブルを更新"),
];

/// 編集の対象（シートと、その中の番号）。
type At = (usize, usize);

/// 式の画面で、作るか、どれを変えるかを選ぶ（やめたら `None`）。
fn pick_calc(frame: HWND, title: &str, names: &[String]) -> Option<Option<usize>> {
    if names.is_empty() {
        return Some(None);
    }
    let mut all = vec!["（新しく作る）".to_owned()];
    all.extend(names.iter().cloned());
    let mut f = Form::new(title);
    let k = f.list("作る・変えるもの:", &all, 0, 8);
    let a = f.show(frame, &|_| Ok(()))?;
    Some(a.pick(k).checked_sub(1))
}

/// 名前と式を尋ねる。`Ok(None)` は「消す」。
fn ask_calc(
    frame: HWND,
    title: &str,
    now: Option<(&str, &str)>,
    notes: &[String],
    check: &dyn Fn(&str, &str) -> io::Result<()>,
) -> Option<Option<(String, String)>> {
    let mut f = Form::new(title);
    let name = match now {
        Some((n, _)) => {
            f.note(&format!("名前: {n}"), 1);
            None
        }
        None => Some(f.text("名前:", "")),
    };
    let formula = f.text("式:", &now.map_or(String::new(), |n| format!("={}", n.1)));
    for n in notes {
        f.note(n, n.chars().count().div_ceil(56).clamp(1, 5) as i16);
    }
    let drop = now.map(|_| f.button("消す"));
    let get = |a: &super::form::Answers| {
        let n = name.map_or(now.map_or("", |n| n.0), |i| a.text(i).trim());
        (n.to_owned(), a.text(formula).to_owned())
    };
    let a = f.show(frame, &|a| {
        if drop.is_some() && a.button.is_some() {
            return Ok(());
        }
        let (n, t) = get(a);
        check(&n, &t).map_err(|e| format!("{e}。"))
    })?;
    Some((a.button.is_none()).then(|| get(&a)))
}

fn calc_field() {
    let Some(n) = now() else { return };
    let title = "計算フィールド";
    let all: Vec<usize> = (0..n.d.cols.len())
        .filter(|&i| n.d.cols[i].formula.is_some())
        .collect();
    let names: Vec<String> = (all.iter())
        .map(|&i| {
            let c = &n.d.cols[i];
            format!("{} = {}", c.name, c.formula.as_deref().unwrap_or_default())
        })
        .collect();
    let Some(k) = pick_calc(n.frame, title, &names) else {
        return;
    };
    let own = k.map(|k| all[k]);
    let cols: Vec<String> = (n.d.cols.iter().enumerate())
        .filter(|(i, c)| c.group.is_none() && Some(*i) != own)
        .map(|(_, c)| pivot::formula::name_text(&c.name))
        .collect();
    let notes = [
        "列の名前を使った式を入れます。例: =金額*0.1　=金額/数量".to_owned(),
        "行ごとではなく、集計した合計どうしを計算します。".to_owned(),
        format!("使える列: {}", cols.join("、")),
    ];
    let now = own.map(|i| {
        let c = &n.d.cols[i];
        (&*c.name, c.formula.as_deref().unwrap_or_default())
    });
    let check = |name: &str, text: &str| {
        let (mut t, mut d) = (n.t.clone(), n.d.clone());
        pivot::set_calc_field(&mut t, &mut d, own, name, text)
    };
    let Some(a) = ask_calc(n.frame, title, now, &notes, &check) else {
        return;
    };
    change(n.at, &|t, d| match (&a, own) {
        (Some((name, text)), _) => pivot::set_calc_field(t, d, own, name, text),
        (None, Some(f)) => pivot::drop_calc_field(d, f),
        _ => Ok(()),
    });
}

fn calc_item() {
    let Some(n) = now() else { return };
    let Some(f) = target(&n, &[]) else { return };
    let title = format!("計算アイテム（{}）", n.t.caption(f as i32, &n.d));
    let items = &n.t.fields[f].items;
    let name = |x: u32| {
        let i = items.iter().position(|i| i.x == x);
        i.map_or("".into(), |i| n.t.item_name(&n.d, f, i as u32))
    };
    let all: Vec<&pivot::data::Made> = n.d.made.iter().filter(|m| m.field == f).collect();
    let names: Vec<String> = (all.iter())
        .map(|m| format!("{} = {}", name(m.x), m.formula))
        .collect();
    let Some(k) = pick_calc(n.frame, &title, &names) else {
        return;
    };
    let own = k.map(|k| all[k]);
    let some: Vec<String> = (items.iter())
        .filter(|i| !i.missing && Some(i.x) != own.map(|m| m.x))
        .take(40)
        .map(|i| pivot::formula::name_text(&name(i.x)))
        .collect();
    let example = match &some[..] {
        [a, b, ..] => format!("例: ={a}+{b}"),
        _ => String::new(),
    };
    let notes = [
        format!("同じ列の項目の名前を使った式を入れます。{example}"),
        "総計には、計算アイテムの値も足されます（Excel と同じ）。".to_owned(),
        format!("使える項目: {}", some.join("、")),
    ];
    let own_name = own.map(|m| name(m.x));
    let now = own.map(|m| (own_name.as_deref().unwrap_or_default(), &*m.formula));
    let x = own.map(|m| m.x);
    let check = |name: &str, text: &str| {
        let (mut t, mut d) = (n.t.clone(), n.d.clone());
        pivot::set_calc_item(&mut t, &mut d, f, x, name, text)
    };
    let Some(a) = ask_calc(n.frame, &title, now, &notes, &check) else {
        return;
    };
    change(n.at, &|t, d| {
        match (&a, x) {
            (Some((name, text)), _) => pivot::set_calc_item(t, d, f, x, name, text)?,
            (None, Some(x)) => pivot::drop_calc_item(d, f, x),
            _ => {}
        }
        Ok(())
    });
}

/// 対象の、今の状態。
struct Now {
    frame: HWND,
    at: At,
    t: Table,
    d: Data,
    spot: Spot,
}

impl App {
    /// ピボットを変えて、できなかったら知らせる。ほかのデータに重なるときは尋ねる。
    pub(super) fn pivot_run(
        &mut self,
        f: &dyn Fn(&mut Workbook, &Context, bool) -> io::Result<()>,
    ) -> bool {
        let list = self.sheet().extra.pivots.iter();
        let before: Vec<_> = list.map(|p| p.xml.clone()).collect();
        let mut r = self.doc.edit(|b, ctx| f(b, ctx, false));
        if let Err(e) = &r
            && pivot::would_overwrite(e)
        {
            let text = format!("{e}。上書きしますか？");
            let answer = unsafe {
                MessageBoxW(
                    Some(self.frame),
                    &HSTRING::from(text),
                    w!("ピボットテーブル"),
                    MB_YESNO | MB_ICONWARNING,
                )
            };
            if answer != IDYES {
                self.after_edit();
                return false;
            }
            r = self.doc.edit(|b, ctx| f(b, ctx, true));
        }
        self.charts.forget();
        self.compute_layout();
        self.clamp_view();
        self.after_edit();
        if let Err(e) = &r {
            info_box(self.frame, &format!("{e}。"));
            return false;
        }
        let now = self.sheet().extra.pivots.iter();
        let moved: Vec<Rect> = now
            .filter(|p| !before.contains(&p.xml) && p.xml.contains("useAutoFormatting=\"1\""))
            .map(|p| p.whole())
            .collect();
        for a in moved {
            self.fit_pivot(&a);
        }
        self.refresh_tabs();
        true
    }

    fn pivot_edit(&mut self, at: At, f: &dyn Fn(&mut Table, &mut Data) -> io::Result<()>) -> bool {
        self.pivot_run(&|b, ctx, force| pivot::edit(b, ctx, at, force, &mut |t, d| f(t, d)))
    }

    /// 列の幅を、ピボットテーブルの中身に合わせる。
    fn fit_pivot(&mut self, a: &Rect) {
        const ROWS: u64 = 2_000;
        if self.sheet().view.rows.is_some() || a.right - a.left > 200 {
            return;
        }
        self.refresh_pivots();
        let button = self.painter.button_w() + 4.0;
        let cols: Vec<u32> = (a.left..=a.right).collect();
        let area = *a;
        self.set_col_chars(&cols, move |app, c| {
            let mut wide: f32 = 0.0;
            for r in area.top..=area.bottom.min(area.top + ROWS) {
                let more = if app.pivot_button(r, c).is_some() {
                    button
                } else {
                    0.0
                };
                wide = wide.max(app.natural_width(r, c) + more);
            }
            (wide > 0.0).then(|| app.px_chars(wide + 8.0).clamp(1.0, 255.0))
        });
        self.compute_layout();
        self.invalidate();
    }

    /// アクティブなセルのピボットテーブル。
    pub(super) fn pivot_here(&self) -> Option<usize> {
        let (r, c) = self.cur_source();
        self.sheet().pivot_at(r, c)
    }

    fn pivot_now(&self) -> Option<Now> {
        let k = self.pivot_here()?;
        let t = self.sheet().extra.pivots[k].table()?;
        let d = pivot::data(&self.doc.book, t.cache, false).ok()?;
        let (r, c) = self.cur_source();
        Some(Now {
            frame: self.frame,
            at: (self.sheet, k),
            spot: t.spot(r, c).unwrap_or_default(),
            t,
            d,
        })
    }
}

fn now() -> Option<Now> {
    let n = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        a.pivot_now()
    })
    .flatten();
    if n.is_none()
        && let Some(f) = with(|a| a.frame)
    {
        info_box(f, "ピボットテーブルの中のセルを選んでから行ってください。");
    }
    n
}

fn change(at: At, f: &dyn Fn(&mut Table, &mut Data) -> io::Result<()>) -> bool {
    with(|a| a.pivot_edit(at, f)) == Some(true)
}

// ---- 作成 --------------------------------------------------------------------------------

fn place_text(sheet: &str, r: &Rect) -> String {
    let cell = |r: u64, c: u32| format!("{}{}", yy_sheet::col_name(c), r + 1);
    format!(
        "{}{}:{}",
        yy_formula::sheet_prefix(sheet),
        cell(r.top, r.left),
        cell(r.bottom, r.right)
    )
}

/// もとの表の書き方を読む（範囲か、テーブル・名前）。
fn parse_source(b: &Workbook, home: usize, text: &str) -> std::result::Result<Source, String> {
    let t = text.trim().trim_start_matches('=');
    if t.is_empty() {
        return Err("もとの範囲を入れてください。".into());
    }
    match yy_formula::parse(&format!("={t}")) {
        Ok(yy_formula::Expr::Ref(r)) => {
            let sheet: std::sync::Arc<str> = match &r.sheet {
                Some(s) => s.as_ref().into(),
                None => b.sheets[home].name.clone(),
            };
            let Some(s) = b
                .sheets
                .iter()
                .find(|s| yy_formula::eq_text(&s.name, &sheet))
            else {
                return Err(format!("シート「{sheet}」がありません。"));
            };
            let a = r.area;
            let (rows, cols) = s.source_extent();
            // 列・行の全体は、使っている所まで
            let area = Rect::new(
                a.r0,
                a.c0,
                a.r1.min(rows.max(1) - 1).max(a.r0),
                a.c1.min(cols.max(1) - 1).max(a.c0),
            );
            if area.bottom == area.top {
                return Err("見出しの行と、データの行が要ります。".into());
            }
            Ok(Source::Area(s.name.clone(), area))
        }
        Ok(yy_formula::Expr::Name(n)) => Ok(Source::Name(n.as_ref().into())),
        _ => Err(format!(
            "「{text}」は範囲ではありません。A1:C9・Sheet1!A1:C9・テーブル名のように書きます。"
        )),
    }
}

fn source_text(s: &Source) -> String {
    match s {
        Source::Name(n) => n.to_string(),
        Source::Area(sheet, r) => place_text(sheet, r),
    }
}

fn create() {
    let Some((frame, sheet, text, name)) = with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let s = a.sheet();
        let (r, c) = a.cur_source();
        let text = match s.tables.iter().find(|d| d.table.contains(r, c)) {
            Some(d) => d.table.name.to_string(),
            None => {
                let (t, l, b, rr) = a.selection();
                let area = if (t, l) == (b, rr) || a.whole != (false, false) {
                    s.region(&a.ctx, r, c)
                } else {
                    Rect::new(t, l, b, rr)
                };
                place_text(&s.name, &area)
            }
        };
        (a.frame, a.sheet, text, s.name.to_string())
    }) else {
        return;
    };
    let mut f = Form::new("ピボットテーブルを作る");
    let src = f.text("もとの範囲:", &text);
    let new = f.check("新しいシートに作る", true);
    let at = f.text("作るセル:", "");
    f.note(
        "もとの範囲の 1 行目は見出しにします。テーブルの名前も書けます。今のシートに作るときは、「作るセル」に左上のセル（F3 など）を入れます。",
        3,
    );
    let cell = |t: &str| match yy_formula::parse(&format!("={}", t.trim())) {
        Ok(yy_formula::Expr::Ref(r)) if r.sheet.is_none() => Some((r.area.r0, r.area.c0)),
        _ => None,
    };
    let Some(ans) = f.show(frame, &|a| {
        with(|x| parse_source(&x.doc.book, sheet, a.text(src)).map(|_| ())).unwrap_or(Ok(()))?;
        if !a.on(new) && cell(a.text(at)).is_none() {
            return Err(format!("シート「{name}」の、作るセルを入れてください。"));
        }
        Ok(())
    }) else {
        return;
    };
    let done = with(|a| {
        let from = parse_source(&a.doc.book, sheet, ans.text(src)).ok()?;
        let fresh = ans.on(new);
        let spot = if fresh { (2, 0) } else { cell(ans.text(at))? };
        let ok = a.pivot_run(&|b, ctx, _| {
            if fresh {
                let name = (1..)
                    .map(|k| format!("Sheet{k}"))
                    .find(|n| b.sheet_name_error(n, None).is_none())
                    .unwrap_or_default();
                let mut s = yy_sheet::Sheet::new(&name);
                s.base = b.sheets[sheet].base.clone();
                b.sheets.push(s);
                b.move_sheet(b.sheets.len() - 1, sheet);
            }
            pivot::create(b, ctx, &from, sheet, spot).map(|_| ())
        });
        if !ok {
            return None;
        }
        a.refresh_tabs();
        a.switch_sheet(sheet);
        a.refresh_tabs();
        a.move_to(spot.0, spot.1, false);
        Some(())
    });
    if done.flatten().is_some() {
        fields();
    }
}

// ---- 配置 --------------------------------------------------------------------------------

/// 置いてある所。
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Page(usize),
    Row(usize),
    Col(usize),
    Value(usize),
}

fn slots(t: &Table) -> Vec<Slot> {
    let mut out: Vec<Slot> = (0..t.pages.len()).map(Slot::Page).collect();
    out.extend((0..t.rows.len()).map(Slot::Row));
    out.extend((0..t.cols.len()).map(Slot::Col));
    out.extend((0..t.values.len()).map(Slot::Value));
    out
}

fn slot_text(t: &Table, d: &Data, s: Slot) -> String {
    let name = |f: i32| match f {
        VALUES => "値".to_owned(),
        f => t.caption(f, d).to_string(),
    };
    match s {
        Slot::Page(i) => format!("フィルター： {}", name(t.pages[i].field as i32)),
        Slot::Row(i) => format!("行： {}", name(t.rows[i])),
        Slot::Col(i) => format!("列： {}", name(t.cols[i])),
        Slot::Value(i) => format!("値： {}", t.values[i].name),
    }
}

/// 列を、行・列・フィルターのどこからも外す。
fn unplace(t: &mut Table, f: usize) {
    t.rows.retain(|x| *x != f as i32);
    t.cols.retain(|x| *x != f as i32);
    t.pages.retain(|p| p.field != f);
}

fn swap(t: &mut Table, s: Slot, up: bool) {
    fn go<T>(v: &mut [T], i: usize, up: bool) {
        let j = if up { i.wrapping_sub(1) } else { i + 1 };
        if j < v.len() {
            v.swap(i, j);
        }
    }
    match s {
        Slot::Page(i) => go(&mut t.pages, i, up),
        Slot::Row(i) => go(&mut t.rows, i, up),
        Slot::Col(i) => go(&mut t.cols, i, up),
        Slot::Value(i) => go(&mut t.values, i, up),
    }
}

/// フィールドの配置。閉じるまで続けて変えられる。
fn fields() {
    let mut field = 0;
    let mut slot = 0;
    loop {
        let Some(n) = now() else { return };
        let (t, d) = (&n.t, &n.d);
        let mark = |f: usize| {
            let on = t.rows.contains(&(f as i32))
                || t.cols.contains(&(f as i32))
                || t.pages.iter().any(|p| p.field == f)
                || t.values.iter().any(|v| v.field == f);
            if on { "✓ " } else { "　 " }
        };
        let names: Vec<String> = (0..d.cols.len())
            .map(|f| format!("{}{}", mark(f), t.caption(f as i32, d)))
            .collect();
        let all = slots(t);
        let placed: Vec<String> = all.iter().map(|s| slot_text(t, d, *s)).collect();
        let mut f = Form::new("フィールドの配置");
        let k = f.list("もとの列:", &names, field, 9);
        let p = f.list(
            "置いた所:",
            &placed,
            slot.min(placed.len().saturating_sub(1)),
            8,
        );
        f.note(
            "上の一覧の列を、下の「行に」「列に」「値に」「フィルターに」で置きます。「上へ」「下へ」「外す」「設定」は、「置いた所」の一覧で選んだものに働きます。",
            3,
        );
        let puts = [
            f.button("行に"),
            f.button("列に"),
            f.button("値に"),
            f.button("フィルターに"),
        ];
        let up = f.button("上へ");
        let down = f.button("下へ");
        let off = f.button("外す");
        let set = f.button("設定...");
        f.only_close();
        let Some(ans) = f.show(n.frame, &|_| Ok(())) else {
            return;
        };
        field = ans.pick(k);
        slot = ans.pick(p);
        let Some(b) = ans.button else { return };
        let one = all.get(slot).copied();
        if let Some(i) = puts.iter().position(|x| *x == b) {
            if field >= d.cols.len() {
                continue;
            }
            change(n.at, &|t, d| {
                match i {
                    2 => pivot::add_value(t, d, field, None),
                    _ if d.cols[field].formula.is_some() => {
                        return Err(io::Error::other("計算フィールドは、値にだけ置けます"));
                    }
                    _ => {
                        unplace(t, field);
                        match i {
                            0 => t.rows.push(field as i32),
                            1 => t.cols.push(field as i32),
                            _ => pivot::add_page(t, field),
                        }
                    }
                }
                Ok(())
            });
            // 置いたものを選んでおく
            if let Some(m) = now() {
                let is = |s: &Slot| match (i, *s) {
                    (0, Slot::Row(k)) => m.t.rows[k] == field as i32,
                    (1, Slot::Col(k)) => m.t.cols[k] == field as i32,
                    (2, Slot::Value(k)) => k + 1 == m.t.values.len(),
                    (3, Slot::Page(k)) => m.t.pages[k].field == field,
                    _ => false,
                };
                slot = slots(&m.t).iter().position(is).unwrap_or(slot);
            }
            continue;
        }
        let Some(s) = one else { continue };
        if b == up || b == down {
            change(n.at, &|t, _| {
                swap(t, s, b == up);
                Ok(())
            });
            let next = if b == up {
                slot.wrapping_sub(1)
            } else {
                slot + 1
            };
            let same = all
                .get(next)
                .is_some_and(|x| std::mem::discriminant(x) == std::mem::discriminant(&s));
            if same {
                slot = next;
            }
        } else if b == off {
            change(n.at, &|t, _| {
                match s {
                    Slot::Page(i) => drop(t.pages.remove(i)),
                    Slot::Row(i) if t.rows[i] == VALUES => t.values.clear(),
                    Slot::Col(i) if t.cols[i] == VALUES => t.values.clear(),
                    Slot::Row(i) => drop(t.rows.remove(i)),
                    Slot::Col(i) => drop(t.cols.remove(i)),
                    Slot::Value(i) => drop(t.values.remove(i)),
                }
                Ok(())
            });
        } else if b == set {
            match s {
                Slot::Value(i) => value_dialog(&n, i),
                Slot::Page(i) => field_dialog(&n, t.pages[i].field),
                Slot::Row(i) => {
                    if let Ok(f) = usize::try_from(t.rows[i]) {
                        field_dialog(&n, f);
                    }
                }
                Slot::Col(i) => {
                    if let Ok(f) = usize::try_from(t.cols[i]) {
                        field_dialog(&n, f);
                    }
                }
            }
        }
    }
}

// ---- 設定 --------------------------------------------------------------------------------

/// 対象の列。セルから決まらなければ、置いてある列から選んでもらう。
fn target(n: &Now, only: &[usize]) -> Option<usize> {
    if let Some(f) = n.spot.field.filter(|_| only.len() < 2) {
        return Some(f);
    }
    let placed: Vec<usize> = match only {
        [] => {
            let rows = n.t.rows.iter().chain(&n.t.cols);
            rows.filter_map(|f| usize::try_from(*f).ok())
                .chain(n.t.pages.iter().map(|p| p.field))
                .collect()
        }
        l => l.to_vec(),
    };
    match placed[..] {
        [] => {
            info_box(
                n.frame,
                "行・列・フィルターに置いた列がありません。「フィールドの配置」で置いてください。",
            );
            None
        }
        [f] => Some(f),
        _ => {
            let names: Vec<_> = placed
                .iter()
                .map(|f| n.t.caption(*f as i32, &n.d))
                .collect();
            let mut f = Form::new("列を選ぶ");
            let k = f.list("列:", &names, 0, 8);
            let a = f.show(n.frame, &|_| Ok(()))?;
            placed.get(a.pick(k)).copied()
        }
    }
}

fn field_dialog(n: &Now, k: usize) {
    let fd = &n.t.fields[k];
    let mut f = Form::new("フィールドの設定");
    f.note(&format!("もとの列: {}", n.d.cols[k].name), 1);
    let name = f.text("名前:", &n.t.caption(k as i32, &n.d));
    let shape = match (fd.outline, fd.compact) {
        (false, _) => 2,
        (true, false) => 1,
        _ => 0,
    };
    let form = f.choice(
        "並べ方:",
        &[
            "コンパクト（段を字下げで示す）",
            "アウトライン（段ごとに列を分ける）",
            "表の形（段ごとに列を分け、同じ行から始める）",
        ],
        shape,
    );
    let sub = f.choice(
        "小計:",
        &["自動", "なし", "方法を選ぶ"],
        match (fd.funcs.is_empty(), fd.subtotal) {
            (false, _) => 2,
            (true, true) => 0,
            _ => 1,
        },
    );
    let funcs = f.checks(
        "小計の方法:",
        FUNCS
            .iter()
            .map(|x| (x.3.to_owned(), fd.funcs.contains(&x.0)))
            .collect(),
        5,
    );
    let top = f.check("小計をグループの先頭に出す", fd.sub_top);
    let blank = f.check("項目のあとに空の行を入れる", fd.blank_line);
    let fill = f.check("項目の名前を各行に繰り返す", fd.fill_down);
    let Some(a) = f.show(n.frame, &|a| {
        if a.text(name).trim().is_empty() {
            return Err("名前を入れてください。".into());
        }
        if a.pick(sub) == 2 && a.picks(funcs).is_empty() {
            return Err("小計の方法を選んでください。".into());
        }
        Ok(())
    }) else {
        return;
    };
    change(n.at, &|t, d| {
        let new = a.text(name).trim();
        let taken = t.values.iter().any(|v| yy_formula::eq_text(&v.name, new))
            || (0..t.fields.len())
                .any(|i| i != k && yy_formula::eq_text(&t.caption(i as i32, d), new));
        if taken {
            return Err(io::Error::other(format!(
                "「{new}」は、ほかの列か値の名前に使われています"
            )));
        }
        let base = d.cols[k].name.clone();
        let f = &mut t.fields[k];
        f.name = (*base != *new).then(|| new.into());
        (f.outline, f.compact) = match a.pick(form) {
            0 => (true, true),
            1 => (true, false),
            _ => (false, false),
        };
        f.subtotal = a.pick(sub) != 1;
        f.funcs = match a.pick(sub) {
            2 => a.picks(funcs).iter().map(|i| FUNCS[*i].0).collect(),
            _ => Vec::new(),
        };
        f.sub_top = a.on(top);
        f.blank_line = a.on(blank);
        f.fill_down = a.on(fill);
        Ok(())
    });
}

const FORMATS: [&str; 7] = [
    "標準",
    "#,##0",
    "#,##0.00",
    "0",
    "0.0%",
    "0.00%",
    "\"¥\"#,##0",
];

fn value_dialog(n: &Now, k: usize) {
    let v = &n.t.values[k];
    let t = &n.t;
    let mut f = Form::new("値の集計方法・表示方法");
    f.note(&format!("もとの列: {}", n.d.cols[v.field].name), 1);
    let name = f.text("名前:", &v.name);
    let func = f.choice(
        "集計方法:",
        &FUNCS.map(|x| x.3),
        FUNCS.iter().position(|x| x.0 == v.func).unwrap_or(0),
    );
    let show = f.choice(
        "表示方法:",
        &SHOWS.map(|x| x.2),
        SHOWS.iter().position(|x| x.0 == v.show).unwrap_or(0),
    );
    // 基準にできるのは、行・列に置いた列
    let axes: Vec<usize> = t
        .rows
        .iter()
        .chain(&t.cols)
        .filter_map(|f| usize::try_from(*f).ok())
        .collect();
    let names: Vec<_> = axes.iter().map(|f| t.caption(*f as i32, &n.d)).collect();
    let base = f.choice(
        "基準の列:",
        &names,
        axes.iter().position(|f| *f == v.base_field).unwrap_or(0),
    );
    let item = match v.base_item {
        PREV => "（前の項目）".to_owned(),
        NEXT => "（次の項目）".to_owned(),
        i if axes.contains(&v.base_field) => t.item_name(&n.d, v.base_field, i).to_string(),
        _ => "（前の項目）".to_owned(),
    };
    let mut items = vec!["（前の項目）".to_owned(), "（次の項目）".to_owned()];
    for f in &axes {
        for i in 0..t.fields[*f].items.len().min(500) as u32 {
            let s = t.item_name(&n.d, *f, i).to_string();
            if !items.contains(&s) {
                items.push(s);
            }
        }
    }
    let item = f.combo("基準の項目:", &items, &item);
    let fmt = f.combo("表示形式:", &FORMATS, v.fmt.as_deref().unwrap_or("標準"));
    f.note(
        "「基準の項目に対する比率」「差分」「累計」では、基準の列（と項目）を使います。比率の表示形式は、選ばなければ % にします。",
        2,
    );
    let base_item = |a: &super::form::Answers| -> std::result::Result<u32, String> {
        let text = a.text(item).trim();
        match text {
            "（前の項目）" => return Ok(PREV),
            "（次の項目）" => return Ok(NEXT),
            _ => {}
        }
        let Some(&f) = axes.get(a.pick(base)) else {
            return Err("基準にする列が、行か列に要ります。".into());
        };
        (0..t.fields[f].items.len() as u32)
            .find(|i| *t.item_name(&n.d, f, *i) == *text)
            .ok_or_else(|| {
                format!(
                    "「{}」に「{text}」という項目はありません。",
                    t.caption(f as i32, &n.d)
                )
            })
    };
    let need = |s: Show| match s {
        Show::Percent | Show::Difference | Show::PercentDiff => (true, true),
        Show::RunTotal => (true, false),
        _ => (false, false),
    };
    let Some(a) = f.show(n.frame, &|a| {
        if a.text(name).trim().is_empty() {
            return Err("名前を入れてください。".into());
        }
        let (on, with_item) = need(SHOWS[a.pick(show)].0);
        if on && axes.is_empty() {
            return Err("基準にする列が、行か列に要ります。".into());
        }
        if with_item {
            base_item(a)?;
        }
        Ok(())
    }) else {
        return;
    };
    let func = FUNCS[a.pick(func)].0;
    let show = SHOWS[a.pick(show)].0;
    let (on, with_item) = need(show);
    change(n.at, &|t, d| {
        let new = a.text(name).trim();
        let taken = d.cols.iter().any(|c| yy_formula::eq_text(&c.name, new))
            || t.values
                .iter()
                .enumerate()
                .any(|(i, v)| i != k && yy_formula::eq_text(&v.name, new));
        if taken {
            return Err(io::Error::other(format!(
                "「{new}」は、ほかの列か値の名前に使われています"
            )));
        }
        // 名前を変えていなければ、集計方法に合わせる
        let auto = |f: Func| {
            *t.values[k].name
                == format!("{} / {}", f.name(), t.caption(t.values[k].field as i32, d))
        };
        let name: std::sync::Arc<str> =
            if *new == *t.values[k].name && auto(t.values[k].func) && func != t.values[k].func {
                pivot::value_name(t, d, t.values[k].field, func)
            } else {
                new.into()
            };
        let ratio = !matches!(
            show,
            Show::Normal | Show::Difference | Show::RunTotal | Show::Index
        );
        let fmt = match a.text(fmt).trim() {
            "" | "標準" if ratio => Some("0.00%".into()),
            "" | "標準" => None,
            "0.00%" if !ratio && t.values[k].show != show => None,
            t => Some(t.into()),
        };
        let v = &mut t.values[k];
        v.name = name;
        v.func = func;
        v.show = show;
        v.fmt = fmt;
        if on {
            v.base_field = axes[a.pick(base)];
            v.base_item = if with_item {
                base_item(&a).unwrap_or(PREV)
            } else {
                0
            };
        }
        Ok(())
    });
}

fn value() {
    let Some(n) = now() else { return };
    let i = match (n.spot.value, n.t.values.len()) {
        (_, 0) => {
            info_box(
                n.frame,
                "値に置いた列がありません。「フィールドの配置」で置いてください。",
            );
            return;
        }
        (Some(v), len) if v < len => v,
        (_, 1) => 0,
        _ => {
            let names: Vec<_> = n.t.values.iter().map(|v| v.name.clone()).collect();
            let mut f = Form::new("値を選ぶ");
            let k = f.list("値:", &names, 0, 8);
            match f.show(n.frame, &|_| Ok(())) {
                Some(a) => a.pick(k),
                None => return,
            }
        }
    };
    value_dialog(&n, i);
}

/// 項目の絞り込みと並べ替え。
pub(super) fn choose(only: &[usize]) {
    let Some(n) = now() else { return };
    let Some(k) = target(&n, only) else { return };
    let (t, d) = (&n.t, &n.d);
    let page = t.pages.iter().any(|p| p.field == k);
    let items: Vec<(String, bool)> = t
        .chosen(k)
        .into_iter()
        .enumerate()
        .map(|(i, on)| (t.item_name(d, k, i as u32).to_string(), on))
        .collect();
    let mut f = Form::new(&format!(
        "「{}」の絞り込みと並べ替え",
        t.caption(k as i32, d)
    ));
    let mut sorts = vec!["そのまま".to_owned(), "昇順".to_owned(), "降順".to_owned()];
    for v in &t.values {
        sorts.push(format!("{} の小さい順", v.name));
        sorts.push(format!("{} の大きい順", v.name));
    }
    let fd = &t.fields[k];
    let at = match (fd.sort, fd.sort_by) {
        (None, _) => 0,
        (Some(desc), None) => 1 + usize::from(desc),
        (Some(desc), Some(v)) => 3 + v as usize * 2 + usize::from(desc),
    };
    let sort = (!page).then(|| f.choice("並べ替え:", &sorts, at.min(sorts.len() - 1)));
    let list = f.checks("出す項目:", items, 16);
    let all = f.button("すべて選ぶ");
    let clear = f.button("条件を外す");
    let Some(a) = f.show(n.frame, &|a| {
        if a.button.is_none() && a.picks(list).is_empty() {
            return Err("項目を 1 つ以上選んでください。".into());
        }
        Ok(())
    }) else {
        return;
    };
    let count = t.fields[k].items.len();
    let mut on = vec![a.button == Some(all) || a.button == Some(clear); count];
    for i in a.picks(list) {
        on[*i] = true;
    }
    change(n.at, &|t, _| {
        t.choose(k, &on);
        if a.button == Some(clear) {
            t.set_test(k, None);
        }
        if let Some(s) = sort {
            let f = &mut t.fields[k];
            match a.pick(s) {
                0 => (f.sort, f.sort_by) = (None, None),
                i @ 1..=2 => (f.sort, f.sort_by) = (Some(i == 2), None),
                i => (f.sort, f.sort_by) = (Some((i - 3) % 2 == 1), Some((i - 3) as u32 / 2)),
            }
        }
        Ok(())
    });
}

/// 条件で絞り込む。
fn test() {
    let Some(n) = now() else { return };
    let Some(k) = target(&n, &[]) else { return };
    let (t, d) = (&n.t, &n.d);
    if t.pages.iter().any(|p| p.field == k) {
        info_box(
            n.frame,
            "フィルターに置いた列は、「項目の絞り込みと並べ替え」で選んでください。",
        );
        return;
    }
    let sys = with(|a| a.sys()).unwrap_or(DateSystem::D1900);
    let base = d.cols[k].group.as_ref().map_or(k, |g| g.base);
    let dates = d.cols[base]
        .items
        .as_ref()
        .is_some_and(|v| v.iter().any(|k| matches!(k, Key::Date(_))));
    let mut kinds: Vec<(String, Test)> = Vec::new();
    for (i, x) in CAPTIONS.iter().enumerate() {
        kinds.push((
            format!("項目の名前が: {}", x.1),
            Test::Caption(i, String::new(), String::new()),
        ));
    }
    if dates {
        for (i, x) in DATES.iter().enumerate() {
            kinds.push((format!("日付が: {}", x.1), Test::Date(i, 0.0, 0.0)));
        }
    }
    if !t.values.is_empty() {
        for (i, x) in MEASURES.iter().enumerate() {
            kinds.push((format!("集計が: {}", x.1), Test::Value(i, 0, 0.0, 0.0)));
        }
        for (i, x) in TOPS.iter().enumerate() {
            kinds.push((format!("集計の上位 ({})", x.1), Test::Top(false, i, 0.0, 0)));
            kinds.push((format!("集計の下位 ({})", x.1), Test::Top(true, i, 0.0, 0)));
        }
    }
    let old = t.test(k);
    let same = |a: &Test, b: &Test| match (a, b) {
        (Test::Caption(i, ..), Test::Caption(j, ..))
        | (Test::Value(i, ..), Test::Value(j, ..))
        | (Test::Date(i, ..), Test::Date(j, ..)) => i == j,
        (Test::Top(a, i, ..), Test::Top(b, j, ..)) => (a, i) == (b, j),
        _ => false,
    };
    let day = |v: f64| yy_sheet::autofilter::shown_text(&Value::Number(v), Some("yyyy/m/d"), sys);
    let (x, y, m) = match &old {
        Some(Test::Caption(_, a, b)) => (a.clone(), b.clone(), 0),
        Some(Test::Value(_, m, a, b)) => (a.to_string(), b.to_string(), *m),
        Some(Test::Date(_, a, b)) => (day(*a), day(*b), 0),
        Some(Test::Top(_, _, n, m)) => (n.to_string(), String::new(), *m),
        _ => (String::new(), String::new(), 0),
    };
    let names: Vec<&str> = kinds.iter().map(|k| k.0.as_str()).collect();
    let at = old
        .as_ref()
        .and_then(|o| kinds.iter().position(|k| same(&k.1, o)))
        .unwrap_or(0);
    let mut f = Form::new(&format!("「{}」を条件で絞り込む", t.caption(k as i32, d)));
    let kind = f.choice("条件:", &names, at);
    let one = f.text("値:", &x);
    let two = f.text("値（終わり）:", &y);
    let values: Vec<_> = t.values.iter().map(|v| v.name.clone()).collect();
    let by = (!values.is_empty()).then(|| f.choice("見る集計:", &values, m));
    f.note(
        "「間」の条件では、終わりの値も入れます。名前の条件では * と ? を使えます。",
        1,
    );
    let off = f.button("条件を外す");
    let read = |a: &super::form::Answers| -> std::result::Result<Test, String> {
        let kind = &kinds[a.pick(kind)];
        let between = kind.0.contains("の間");
        let by = by.map_or(0, |b| a.pick(b));
        let num = |i: usize| -> std::result::Result<f64, String> {
            match parse_entry(a.text(i).trim(), sys) {
                Value::Number(n) => Ok(n),
                _ => Err("数か日付を入れてください。".into()),
            }
        };
        let end = |x: f64| if between { num(two) } else { Ok(x) };
        Ok(match kind.1 {
            Test::Caption(i, ..) => {
                let (x, y) = (a.text(one).to_owned(), a.text(two).to_owned());
                if x.is_empty() || (between && y.is_empty()) {
                    return Err("値を入れてください。".into());
                }
                Test::Caption(i, x, y)
            }
            Test::Value(i, ..) => {
                let x = num(one)?;
                Test::Value(i, by, x, end(x)?)
            }
            Test::Date(i, ..) => {
                let x = num(one)?;
                Test::Date(i, x, end(x)?)
            }
            Test::Top(low, i, ..) => {
                let x = num(one)?;
                if x <= 0.0 {
                    return Err("0 より大きい数を入れてください。".into());
                }
                Test::Top(low, i, x, by)
            }
            Test::Other => Test::Other,
        })
    };
    let Some(a) = f.show(n.frame, &|a| {
        if a.button.is_some() {
            return Ok(());
        }
        read(a).map(|_| ())
    }) else {
        return;
    };
    let new = match a.button {
        Some(b) if b == off => None,
        _ => read(&a).ok(),
    };
    change(n.at, &|t, _| {
        t.set_test(k, new.as_ref());
        Ok(())
    });
}

fn group() {
    let Some(n) = now() else { return };
    let Some(k) = target(&n, &[]) else { return };
    let base = n.d.cols[k].group.as_ref().map_or(k, |g| g.base);
    let keys = n.d.cols[base].items.clone().unwrap_or_default();
    let dates = keys.iter().any(|k| matches!(k, Key::Date(_)));
    let units = [
        (By::Seconds, "秒"),
        (By::Minutes, "分"),
        (By::Hours, "時"),
        (By::Days, "日"),
        (By::Months, "月"),
        (By::Quarters, "四半期"),
        (By::Years, "年"),
    ];
    let mut f = Form::new("グループにする");
    let mut list = 0;
    if dates {
        let now: Vec<By> =
            n.d.cols
                .iter()
                .filter_map(|c| c.group.as_ref())
                .filter(|g| g.base == base)
                .map(|g| g.by)
                .collect();
        let on = |b: By| match now.is_empty() {
            true => matches!(b, By::Months | By::Years),
            false => now.contains(&b),
        };
        list = f.checks(
            "単位:",
            units.iter().map(|u| (u.1.to_owned(), on(u.0))).collect(),
            8,
        );
    }
    let nums: Vec<f64> = keys.iter().filter_map(Key::number).collect();
    let span = nums.iter().copied().fold(f64::MIN, f64::max)
        - nums.iter().copied().fold(f64::MAX, f64::min);
    let guess = if span > 0.0 && span.is_finite() {
        10f64.powf((span / 10.0).log10().ceil())
    } else {
        1.0
    };
    let step = f.text(
        if dates { "日数:" } else { "間隔:" },
        &if dates {
            "1".to_owned()
        } else {
            guess.to_string()
        },
    );
    if dates {
        f.note(
            "日数は、「日」だけを選んだときに使います（7 なら 1 週間ごと）。",
            1,
        );
    }
    let Some(a) = f.show(n.frame, &|a| {
        match a.number(step, "間隔")? {
            Some(s) if s > 0.0 => {}
            _ => return Err("間隔には、0 より大きい数を入れてください。".into()),
        }
        if dates && a.picks(list).is_empty() {
            return Err("単位を選んでください。".into());
        }
        Ok(())
    }) else {
        return;
    };
    let step = a.number(step, "").ok().flatten().unwrap_or(1.0);
    let by: Vec<By> = if dates {
        a.picks(list).iter().map(|i| units[*i].0).collect()
    } else {
        vec![By::Range]
    };
    let step = if dates && by != [By::Days] { 1.0 } else { step };
    let grouped = n.d.cols[k].group.is_some();
    with(|a| {
        a.pivot_run(&|b, ctx, force| {
            if grouped {
                pivot::edit(b, ctx, n.at, true, &mut |t, d| pivot::ungroup(t, d, k))?;
            }
            pivot::edit(b, ctx, n.at, force, &mut |t, d| {
                pivot::group(t, d, base, &by, step)
            })
        })
    });
}

fn toggle_all(closed: bool) {
    let Some(n) = now() else { return };
    let Some(k) = target(&n, &[]) else { return };
    change(n.at, &|t, _| {
        t.fields[k].items.iter_mut().for_each(|i| i.closed = closed);
        Ok(())
    });
}

/// 項目を開く・閉じる。閉じられない所なら、もとのデータを出す。
pub(super) fn toggle(or_details: bool) {
    let Some(n) = now() else { return };
    match (n.spot.field, n.spot.item) {
        (Some(f), Some(i)) if n.spot.opens => {
            change(n.at, &|t, _| {
                if let Some(x) = t.fields[f].items.get_mut(i as usize) {
                    x.closed = !x.closed;
                }
                Ok(())
            });
        }
        _ if or_details && n.spot.body => details(),
        _ if or_details => {}
        _ => info_box(n.frame, "中に項目のある行・列の見出しを選んでください。"),
    }
}

fn details() {
    let Some(n) = now() else { return };
    if !n.spot.body {
        info_box(n.frame, "値のセルを選んでください。");
        return;
    }
    let sheet = n.at.0;
    with(|a| {
        if a.pivot_run(&|b, ctx, _| pick::details(b, ctx, n.at, &n.spot).map(|_| ())) {
            a.refresh_tabs();
            a.switch_sheet(sheet);
            a.refresh_tabs();
            a.move_to(0, 0, false);
            let cols: Vec<u32> = (0..a.sheet().extent().1).collect();
            // 見出しのボタンの分もあるので、もとの幅より狭くはしない
            a.set_col_chars(&cols, |a, c| {
                Some(a.fit_col_chars(c)?.max(a.px_chars(a.cols_width(c, c + 1))))
            });
            a.compute_layout();
            a.invalidate();
            set_status("もとのデータの行を、新しいシートに出しました");
        }
    });
}

/// 説明の行の数。
fn lines(t: &str) -> i16 {
    let wide = |c: char| if c.is_ascii() { 1 } else { 2 };
    (t.chars().map(wide).sum::<usize>().div_ceil(48) + 1).clamp(1, 7) as i16
}

/// データベースにつないで読み直す（相手と命令を、利用者が確かめてから）。`None` は、ファイルを選ぶ
/// （`file` のとき）。読んだ行は `put` に渡す。
fn refresh_db(
    frame: HWND,
    db: &pivot::db::Db,
    file: bool,
    put: &dyn Fn(&[Given]) -> bool,
) -> Option<bool> {
    let r = match db.ready() {
        Ok(r) => r,
        Err(e) => {
            info_box(
                frame,
                &format!(
                    "接続「{}」は使えません。\n{e}。{}",
                    db.name,
                    if file {
                        "\n\nデータを書き出したファイルを選んで更新できます。"
                    } else {
                        ""
                    }
                ),
            );
            return None;
        }
    };
    let mut f = Form::new("データベースのデータで更新");
    let place = if r.place.is_empty() {
        &db.name
    } else {
        &r.place
    };
    let about = format!("つなぐ相手: {}", place.replace('\\', "\\\u{200B}"));
    f.note(&about, lines(&about));
    let sql: String = r.sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let more = if sql.chars().count() > 300 { "…" } else { "" };
    let sql = format!(
        "読む命令: {}{more}",
        sql.chars().take(300).collect::<String>()
    );
    f.note(&sql, lines(&sql));
    f.note(
        "この相手と命令は、ブックに書いてあったものです。心当たりのないブックなら、つながないでください。",
        2,
    );
    let login = r.login.as_ref().map(|u| {
        let k = (f.text("利用者の名前(&U):", u), f.secret("合い言葉(&P):"));
        f.note("名前と合い言葉は、今 1 回だけ使います。保存しません。", 1);
        let ms = |s: &pivot::db::Server| matches!(s.kind, pivot::db::Native::SqlServer(_));
        if r.native.as_ref().is_some_and(ms) {
            f.note("名前を空にすると、今の Windows の利用者でつなぎます。", 1);
        }
        k
    });
    let other = file.then(|| f.button("ファイルを選ぶ..."));
    f.ok("つないで更新");
    let Some(a) = f.show(frame, &|_| Ok(())) else {
        return Some(false);
    };
    if a.button.is_some() && a.button == other {
        return None;
    }
    let login = login.map_or(Default::default(), |(u, p)| {
        (a.text(u).trim().to_owned(), a.text(p).to_owned())
    });
    set_status("データベースにつないでいます…（Esc で中止）");
    let got = crate::remote::wait(&set_status, move |w| {
        super::dbread::read(&r, &login, &|n| {
            w.report(format!("読んでいます… {n} 行（Esc で中止）"));
            !w.cancelled()
        })
    });
    let rows = match got {
        Ok(r) => r,
        Err(e) => {
            set_status("更新しませんでした");
            error_box(frame, &format!("データベースから読めませんでした。\n{e}"));
            return Some(false);
        }
    };
    let done = put(&rows);
    if !done {
        set_status("更新しませんでした");
    }
    Some(done)
}

/// データベースから読んだ表を、読み直す。
fn refresh_table(frame: HWND, at: qtable::At) -> bool {
    let Some((from, name)) = with(|a| {
        let b = &a.doc.book;
        (
            qtable::origin(b, at),
            qtable::place(b, at).map_or_else(String::new, |p| p.0),
        )
    }) else {
        return false;
    };
    let Origin::Db(db) = from else {
        let about = match from {
            Origin::File { target, .. } => target,
            Origin::Other(t) => t,
            _ => String::new(),
        };
        info_box(
            frame,
            &format!(
                "表「{name}」のもとの接続「{about}」は、ここから直接は読めません。今の値と設定は、そのまま残します。"
            ),
        );
        return false;
    };
    let locked = with(|a| {
        let b = &a.doc.book;
        let s = qtable::place(b, at).map(|p| &b.sheets[p.1].extra);
        s.is_some_and(|x| x.protect.as_ref().is_some_and(|p| p.on))
    });
    if locked == Some(true) {
        info_box(
            frame,
            &format!("表「{name}」のシートは保護されています。保護を外してから更新してください。"),
        );
        return false;
    }
    let put = |rows: &[Given]| {
        let r = with(|a| a.doc.edit(|b, ctx| qtable::fill(b, ctx, at, rows)));
        super::linkui::after(frame, r.unwrap_or(Ok(())))
    };
    refresh_db(frame, &db, false, &put) == Some(true)
}

/// セルのあるデータベースの表を更新する。
fn refresh_here() {
    let Some((frame, at)) = with(|a| {
        a.end_edit(true);
        let (r, c, ..) = a.selection();
        let r = a.sheet().source_row(r);
        let b = &a.doc.book;
        let mut all = qtable::all(b);
        let here = qtable::at(b, a.sheet, r, c);
        // 1 つしかなければ、それにする
        (a.frame, here.or((all.len() == 1).then(|| all.remove(0))))
    }) else {
        return;
    };
    let Some(at) = at else {
        info_box(
            frame,
            "データベースから読んだ表のセルを選んでください。（.xlsx に入っている、データベースにつないだ表を更新します）",
        );
        return;
    };
    if refresh_table(frame, at) {
        set_status("データベースの表を読み直しました（Ctrl+Z で戻せます）");
    }
}

/// ブックの外のデータを読み直す（読むファイルを、利用者が確かめてから）。
fn refresh_outside(frame: HWND, id: u32, from: &Origin) -> bool {
    if let Origin::Db(db) = from
        && let Some(done) = refresh_db(frame, db, true, &|rows| {
            with(|a| {
                a.pivot_run(&|b, ctx, force| pivot::outside::refresh_with(b, ctx, id, rows, force))
            }) == Some(true)
        })
    {
        return done;
    }
    let shown = |t: &str| with(|a| links::path_of(t, a.doc.path.as_deref())).flatten();
    let (path, place, about) = match from {
        Origin::File { target, place } => {
            let p = shown(target);
            let text = match &p {
                // 長い場所は、区切りで折り返す
                Some(p) => {
                    let p = p.display().to_string().replace('/', "\\");
                    format!("もとのデータ: {}", p.replace('\\', "\\\u{200B}"))
                }
                None => format!("もとのデータ: {target}（この場所は読めません）"),
            };
            (p, place.clone(), text)
        }
        Origin::Other(_) | Origin::Db(_) => {
            let t = match from {
                Origin::Db(d) => &d.name,
                Origin::Other(t) => t,
                _ => "",
            };
            (
                None,
                pivot::outside::Place::default(),
                format!(
                    "もとのデータの接続: {t}。同じ見出しのデータを書き出したファイルを選んでください。"
                ),
            )
        }
        _ => return false,
    };
    let names = with(|a| {
        let b = &a.doc.book;
        let d = pivot::data(b, id, false).ok()?;
        let all = d.cols.iter().filter(|c| c.real);
        Some(all.map(|c| c.name.to_string()).collect::<Vec<_>>())
    });
    let names = names.flatten().unwrap_or_default().join("、");
    let mut f = Form::new("ブックの外のデータで更新");
    f.note(&about, lines(&about));
    let names = format!("使う列（1 行目の見出し）: {names}");
    f.note(&names, lines(&names));
    f.note(
        "選んだファイルを今 1 回だけ読みます。もとの場所の設定は変わりません。",
        1,
    );
    let other = path.is_some().then(|| f.button("ほかのファイル..."));
    f.ok(if path.is_some() {
        "読んで更新"
    } else {
        "ファイルを選ぶ..."
    });
    let Some(a) = f.show(frame, &|_| Ok(())) else {
        return false;
    };
    let path = match path {
        Some(p) if a.button.is_none() || a.button != other => p,
        _ => match show_open(frame) {
            Some(p) => p,
            None => return false,
        },
    };
    if !super::linkui::agreed(frame, &path) {
        return false;
    }
    let from = match super::linkui::read_data(&path) {
        Ok(b) => b,
        Err(e) => {
            info_box(frame, &format!("{}\n{e}。", path.display()));
            return false;
        }
    };
    with(|a| {
        a.pivot_run(&|b, ctx, force| {
            let at = pivot::outside::find(b, id, &from, ctx, &place)?;
            pivot::outside::refresh_from(b, ctx, id, &from, at, force)
        })
    }) == Some(true)
}

fn origin(id: u32) -> Origin {
    with(|a| pivot::outside::origin(&a.doc.book, id))
        .and_then(io::Result::ok)
        .unwrap_or(Origin::Inside)
}

fn refresh() {
    let Some(n) = now() else { return };
    let id = n.t.cache;
    let from = origin(id);
    if matches!(from, Origin::File { .. } | Origin::Db(_) | Origin::Other(_)) {
        if refresh_outside(n.frame, id, &from) {
            set_status("外のデータを読み直しました");
        }
        return;
    }
    if with(|a| a.pivot_run(&|b, ctx, force| pivot::refresh(b, ctx, id, force))) == Some(true) {
        set_status("もとの表を読み直しました");
    }
}

fn refresh_all() {
    let Some((frame, ids, tables)) = with(|a| {
        a.end_edit(true);
        let ids: Vec<u32> = a.doc.book.caches.iter().map(|c| c.id).collect();
        (a.frame, ids, qtable::all(&a.doc.book))
    }) else {
        return;
    };
    if ids.is_empty() && tables.is_empty() {
        set_status("このブックには、ピボットテーブルも、データベースから読んだ表もありません");
        return;
    }
    // ピボットテーブルのもとになることがあるので、表を先にする
    let total = tables.len();
    let left = total
        - tables
            .into_iter()
            .filter(|t| refresh_table(frame, *t))
            .count();
    if ids.is_empty() {
        set_status(&match left {
            0 => "データベースの表を読み直しました".to_owned(),
            n => format!("データベースの表のうち {n} 個は、前のままです"),
        });
        return;
    }
    let (mut inside, mut outside, mut models) = (Vec::new(), Vec::new(), 0);
    for id in ids {
        match origin(id) {
            Origin::Inside => inside.push(id),
            Origin::Model => models += 1,
            o => outside.push((id, o)),
        }
    }
    let ok = with(|a| {
        a.pivot_run(&|b, ctx, force| {
            inside
                .iter()
                .try_for_each(|id| pivot::refresh(b, ctx, *id, force))
        })
    });
    if ok != Some(true) {
        return;
    }
    let done = (outside.iter())
        .filter(|(id, o)| refresh_outside(frame, *id, o))
        .count();
    set_status(&match (outside.len() - done) + models {
        0 => "すべてのピボットテーブルを更新しました".to_owned(),
        n => format!("ピボットテーブルを更新しました（外のデータのもの {n} 個は、前のままです）"),
    });
}

fn source() {
    let Some(n) = now() else { return };
    let text = with(|a| pivot::source(&a.doc.book, n.t.cache).map(|s| source_text(&s)))
        .and_then(io::Result::ok)
        .unwrap_or_default();
    let mut f = Form::new("もとの範囲を変える");
    let k = f.text("もとの範囲:", &text);
    f.note(
        "同じもとの範囲を使っているほかのピボットテーブルも、一緒に変わります。見出しの同じ列は、今の置き方のままです。",
        2,
    );
    let home = n.at.0;
    let Some(a) = f.show(n.frame, &|a| {
        with(|x| parse_source(&x.doc.book, home, a.text(k)).map(|_| ())).unwrap_or(Ok(()))
    }) else {
        return;
    };
    with(|x| {
        if let Ok(s) = parse_source(&x.doc.book, home, a.text(k)) {
            x.pivot_run(&|b, ctx, force| pivot::set_source(b, ctx, n.t.cache, &s, force));
        }
    });
}

/// 見た目の名前（ファイルの名前・画面の名前）。
fn looks() -> Vec<(Option<String>, String)> {
    let mut out = vec![(None, "（なし）".to_owned())];
    for (key, name) in [("Light", "淡色"), ("Medium", "中間"), ("Dark", "濃色")] {
        out.extend((1..=28).map(|i| (Some(format!("PivotStyle{key}{i}")), format!("{name} {i}"))));
    }
    out
}

fn options() {
    let Some(n) = now() else { return };
    let t = &n.t;
    let mut looks = looks();
    if let Some(s) = &t.style
        && !looks.iter().any(|l| l.0.as_deref() == Some(s))
    {
        looks.push((Some(s.to_string()), s.to_string()));
    }
    let names: Vec<&str> = looks.iter().map(|l| l.1.as_str()).collect();
    let mut f = Form::new("ピボットテーブルの設定");
    let name = f.text("名前:", &t.name);
    let at = looks
        .iter()
        .position(|l| l.0.as_deref() == t.style.as_deref());
    let look = f.choice("見た目:", &names, at.unwrap_or(0));
    let [rh, ch, rs, cs] = t.style_on;
    let on = [
        f.check("行の見出しに色を付ける", rh),
        f.check("列の見出しに色を付ける", ch),
        f.check("行を縞模様にする", rs),
        f.check("列を縞模様にする", cs),
    ];
    let row = f.check("総計の行を出す（下）", t.grand_row);
    let col = f.check("総計の列を出す（右）", t.grand_col);
    let form = f.choice(
        "すべての列の並べ方:",
        &["変えない", "コンパクト", "アウトライン", "表の形"],
        0,
    );
    let sub = f.choice(
        "すべての小計:",
        &["変えない", "先頭に出す", "末尾に出す", "出さない"],
        0,
    );
    let Some(a) = f.show(n.frame, &|a| {
        let new = a.text(name).trim();
        if new.is_empty() {
            return Err("名前を入れてください。".into());
        }
        let used = with(|x| {
            let list = x.doc.book.sheets[n.at.0].extra.pivots.iter().enumerate();
            list.into_iter()
                .any(|(i, p)| i != n.at.1 && yy_formula::eq_text(&p.name, new))
        });
        if used == Some(true) {
            return Err(format!("「{new}」は、もう使われています。"));
        }
        Ok(())
    }) else {
        return;
    };
    let style = looks[a.pick(look)].0.clone();
    let old = t.name.clone();
    with(|x| {
        x.pivot_run(&|b, ctx, force| {
            pivot::edit(b, ctx, n.at, force, &mut |t, _| {
                t.style = style.as_deref().map(Into::into);
                t.style_on = on.map(|k| a.on(k));
                t.grand_row = a.on(row);
                t.grand_col = a.on(col);
                if a.pick(form) > 0 {
                    let (outline, compact) =
                        [(true, true), (true, false), (false, false)][a.pick(form) - 1];
                    (t.outline, t.compact) = (outline, compact);
                    for f in &mut t.fields {
                        (f.outline, f.compact) = (outline, compact);
                    }
                }
                if a.pick(sub) > 0 {
                    for f in &mut t.fields {
                        f.sub_top = a.pick(sub) == 1;
                        f.subtotal = a.pick(sub) != 3;
                        if a.pick(sub) == 3 {
                            f.funcs.clear();
                        }
                    }
                }
                Ok(())
            })?;
            let new = a.text(name).trim();
            if *new != *old {
                pivot::rename(b, n.at, new);
            }
            Ok(())
        })
    });
}

fn remove() {
    let Some(n) = now() else { return };
    let ok = with(|a| {
        a.pivot_run(&|b, ctx, _| {
            pivot::remove(b, ctx, n.at.0, n.at.1)?;
            b.tidy_slicers();
            Ok(())
        })
    });
    if ok == Some(true) {
        set_status("ピボットテーブルを消しました");
    }
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_NEW => create(),
        ID_FIELDS => fields(),
        ID_FIELD => {
            if let Some(n) = now()
                && let Some(k) = target(&n, &[])
            {
                field_dialog(&n, k);
            }
        }
        ID_VALUE => value(),
        ID_PICK => choose(&[]),
        ID_TEST => test(),
        ID_GROUP => group(),
        ID_UNGROUP => {
            if let Some(n) = now()
                && let Some(k) = target(&n, &[])
            {
                change(n.at, &|t, d| pivot::ungroup(t, d, k));
            }
        }
        ID_REFRESH => refresh(),
        ID_REFRESH_ALL => refresh_all(),
        ID_TABLE => refresh_here(),
        ID_SOURCE => source(),
        ID_OPTIONS => options(),
        ID_DETAILS => details(),
        ID_TOGGLE => toggle(false),
        ID_OPEN_ALL => toggle_all(false),
        ID_CLOSE_ALL => toggle_all(true),
        ID_DROP => remove(),
        ID_DOUBLE => toggle(true),
        ID_CALC_FIELD => calc_field(),
        ID_CALC_ITEM => calc_item(),
        _ => return false,
    }
    true
}

// ---- 表示 --------------------------------------------------------------------------------

/// 画面のシートのピボットテーブル。
pub(super) struct Shown {
    table: Table,
    look: Option<yy_sheet::pivot::look::PivotLook>,
    buttons: Vec<pick::Button>,
    whole: Rect,
}

impl App {
    /// ピボットテーブルの見た目を、文書が変わっていたら作り直す。
    pub(super) fn refresh_pivots(&mut self) {
        let key = (self.doc.stamp(), self.sheet);
        if self.looks.pivots.as_ref().is_some_and(|p| p.0 == key) {
            return;
        }
        let theme = self.theme().clone();
        let list = self
            .sheet()
            .extra
            .pivots
            .iter()
            .filter_map(|p| {
                let table = p.table()?;
                Some(Shown {
                    look: yy_sheet::pivot::look::PivotLook::new(p, &theme),
                    buttons: table.buttons(),
                    whole: table.whole(),
                    table,
                })
            })
            .collect();
        self.looks.pivots = Some((key, list));
    }

    fn pivot_shown(&self, row: u64, col: u32) -> Option<&Shown> {
        let (_, list) = self.looks.pivots.as_ref()?;
        list.iter().find(|p| p.whole.contains(row, col))
    }

    /// ピボットテーブルの見た目の書式（もとの位置で）。
    pub(super) fn pivot_style(&self, row: u64, col: u32) -> Option<Style> {
        self.pivot_shown(row, col)?.look.as_ref()?.at(row, col)
    }

    /// 見出しのボタン（絞り込んでいるか・並べ替え・選べる列）。
    pub(super) fn pivot_button(
        &self,
        row: u64,
        col: u32,
    ) -> Option<(bool, Option<bool>, &[usize])> {
        let p = self.pivot_shown(row, col)?;
        let (_, fields) = p.buttons.iter().find(|b| b.0 == (row, col))?;
        let on = fields.iter().any(|f| p.table.narrowed(*f));
        let sort = fields.iter().find_map(|f| p.table.fields[*f].sort);
        Some((on, sort, fields))
    }

    /// 開く・閉じるしるし（閉じているか）。
    pub(super) fn pivot_mark(&self, row: u64, col: u32) -> Option<bool> {
        let p = self.pivot_shown(row, col)?;
        if !p.table.area.contains(row, col) {
            return None;
        }
        let s = p.table.spot(row, col)?;
        let (f, i) = (s.field?, s.item?);
        (s.opens && s.first && !s.body).then(|| p.table.fields[f].items[i as usize].closed)
    }
}
