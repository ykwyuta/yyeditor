//! ブックの外のデータをもとにしたピボットテーブルの、もとの場所と読み直し。
//!
//! 外のファイルは、ここでは読まない。利用者が選んだファイルを開いたブックを受け取る。

use std::io;

use super::data::{self, Data, Given};
use super::db::Db;
use super::{commit, err, read_table, users};
use crate::shape::Target;
use crate::style::Rect;
use crate::xlsx::xml::Elem;
use crate::{Context, Workbook};

/// もとのデータの場所。
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// ブックの中の表
    Inside,
    /// ほかのファイル
    File {
        /// リンクの場所の書き方（[`crate::links::path_of`]）
        target: String,
        place: Place,
    },
    /// データベース
    Db(Db),
    /// 直接は読めないもの（画面に出す説明）
    Other(String),
    /// データ モデル・分析サービス（行ごとのデータを持たない）
    Model,
}

/// ファイルの中の場所。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub sheet: String,
    /// テーブルか名前
    pub name: String,
    pub area: Option<Rect>,
}

/// 接続の文字列（`Data Source=…;…`）の項目。
fn part<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text;
    while !rest.is_empty() {
        let (k, v) = rest.split_once('=')?;
        let v = v.trim_start();
        let (v, next) = match v.strip_prefix('"') {
            // 囲んだ値の中の `;` は区切りでない
            Some(q) => {
                let end = q.find('"').unwrap_or(q.len());
                (&q[..end], q[end..].split_once(';').map_or("", |x| x.1))
            }
            None => v.split_once(';').unwrap_or((v, "")),
        };
        if k.trim().eq_ignore_ascii_case(name) {
            return Some(v.trim());
        }
        rest = next;
    }
    None
}

/// 命令（`Data$`・`Data$A1:C5`・`select * from [Data$]`・名前）の指す場所。
fn command(text: &str) -> Option<Place> {
    let t = text.trim().trim_end_matches(';').trim();
    let words: Vec<&str> = t.split_whitespace().collect();
    let t = match &words[..] {
        [a, b, c, ..] if a.eq_ignore_ascii_case("select") => {
            // 条件のない、表全体の読み取りだけ
            if *b != "*" || !c.eq_ignore_ascii_case("from") {
                return None;
            }
            let at = t.to_ascii_lowercase().find("from")? + 4;
            t[at..].trim()
        }
        _ => t,
    };
    let t = t.trim_matches(['[', ']', '`', '"', '\'']);
    if t.contains(['[', ']', '`', ',', '(']) {
        return None;
    }
    let t = t.rsplit_once("\\").map_or(t, |x| x.1);
    let Some((sheet, area)) = t.rsplit_once('$') else {
        return Some(Place {
            name: t.trim_matches('\'').to_owned(),
            ..Place::default()
        });
    };
    let area = match area {
        "" => None,
        a => Some(crate::xlsx::cond::range(a)?),
    };
    Some(Place {
        sheet: sheet.trim_matches('\'').to_owned(),
        area,
        ..Place::default()
    })
}

pub(crate) fn connection(book: &Workbook, id: &str) -> Option<Elem> {
    let all = book.outside.as_ref()?.links.iter();
    let b = all
        .filter(|l| l.kind.ends_with("/connections"))
        .find_map(|l| match &l.to {
            Target::Part(b) => Some(b),
            _ => None,
        })?;
    let root = Elem::parse(&b.bytes).ok()?;
    root.kids.into_iter().find(|c| c.str("id") == id)
}

fn origin_of(book: &Workbook, d: &Data, links: &[crate::shape::Link]) -> Origin {
    if d.is_model() {
        return Origin::Model;
    }
    let Some(s) = d.source() else {
        return Origin::Other(String::new());
    };
    if let Some(w) = s.kid("worksheetSource") {
        if w.tag().rel("id").is_none() {
            return Origin::Inside;
        }
        let target = links.iter().find_map(|l| match &l.to {
            Target::Url { target, .. } => Some(target.clone()),
            _ => None,
        });
        return Origin::File {
            target: target.unwrap_or_default(),
            place: Place {
                sheet: w.str("sheet"),
                name: w.str("name"),
                area: crate::xlsx::cond::range(&w.str("ref")),
            },
        };
    }
    if s.str("type") == "consolidation" {
        return Origin::Inside;
    }
    by_connection(book, &s.str("connectionId"))
}

/// 接続の番号の指す場所。
pub(crate) fn by_connection(book: &Workbook, id: &str) -> Origin {
    let Some(c) = connection(book, id) else {
        return Origin::Other(String::new());
    };
    let name = c.str("name");
    if let Some(t) = c.kid("textPr") {
        return Origin::File {
            target: t.str("sourceFile"),
            place: Place::default(),
        };
    }
    let db = c.kid("dbPr");
    let text = db.map_or(String::new(), |d| d.str("connection"));
    let from = part(&text, "Data Source").or_else(|| part(&text, "DBQ"));
    let ext = |p: &str| {
        let e = p.rsplit_once('.').map_or("", |x| x.1).to_ascii_lowercase();
        matches!(&*e, "xlsx" | "xlsm" | "csv" | "txt" | "tsv")
    };
    if let Some(p) = from.filter(|p| ext(p))
        && let Some(place) = db.and_then(|d| command(&d.str("command")))
    {
        return Origin::File {
            target: p.to_owned(),
            place,
        };
    }
    if let Some(d) = db
        && let Some(x) = Db::new(&name, &text, &d.str("command"), &d.str("commandType"))
    {
        return Origin::Db(x);
    }
    // つなぎ方の文字列には秘密が入ることがあるので、場所だけを出す
    let place = from.filter(|p| !p.is_empty() && !p.starts_with('$'));
    Origin::Other(match place {
        Some(p) => format!("{name}（{p}）"),
        None => name,
    })
}

/// もとのデータの場所を調べる。
pub fn origin(book: &Workbook, id: u32) -> io::Result<Origin> {
    let k = super::cache_at(book, id)?;
    let d = Data::read(&book.caches[k], book.date_system, false)?;
    Ok(origin_of(book, &d, &book.caches[k].def.links))
}

/// 開いたブック `from` の、もとの表の場所を探す。書いてある場所になければ、同じ見出しのある表を探す。
pub fn find(
    book: &Workbook,
    id: u32,
    from: &Workbook,
    ctx: &Context,
    place: &Place,
) -> io::Result<(usize, Rect)> {
    let k = super::cache_at(book, id)?;
    let d = Data::read(&book.caches[k], book.date_system, false)?;
    let need: Vec<&str> = (d.cols.iter())
        .filter(|c| c.real)
        .map(|c| &*c.name)
        .collect();
    let has = |i: usize, r: &Rect| -> Vec<&str> {
        let s = &from.sheets[i];
        let heads: Vec<String> = (r.left..=r.right.min(r.left + 16_383))
            .filter_map(|c| s.get_source(ctx, r.top, c).ok())
            .map(|v| v.general_text().to_string())
            .collect();
        let there = |n: &&str| !heads.iter().any(|h| yy_formula::eq_text(h, n));
        need.iter().copied().filter(there).collect()
    };
    let whole = |i: usize| {
        let (r, c) = from.sheets[i].source_extent();
        (r > 1 && c > 0).then(|| Rect::new(0, 0, r - 1, c - 1))
    };
    let mut all: Vec<(usize, Rect)> = Vec::new();
    let sheet = (from.sheets.iter()).position(|s| yy_formula::eq_text(&s.name, &place.sheet));
    if !place.name.is_empty() {
        if let Some((i, d)) = crate::tables::find_table(from, &place.name) {
            let t = &d.table;
            let end = t.r1 - u64::from(t.totals && t.r1 > t.r0);
            all.push((i, Rect::new(t.r0, t.c0, end, t.c1())));
        }
        if let Some(n) = crate::formula::find_name(from, sheet.unwrap_or(0), &place.name)
            && let yy_formula::Expr::Ref(r) = &*n.formula.expr
        {
            let i = match &r.sheet {
                Some(s) => from
                    .sheets
                    .iter()
                    .position(|x| yy_formula::eq_text(&x.name, s)),
                None => sheet.or(Some(0)),
            };
            let a = &r.area;
            all.extend(i.map(|i| (i, Rect::new(a.r0, a.c0, a.r1, a.c1))));
        }
    }
    if let Some(i) = sheet {
        // 書いてある範囲より下に行が増えていれば、そこまで読む
        if let (Some(a), Some(w)) = (place.area, whole(i)) {
            let wide = Rect::new(a.top, a.left, a.bottom.max(w.bottom), a.right);
            all.push((i, wide));
        }
        all.extend(whole(i).map(|w| (i, w)));
    }
    all.extend((0..from.sheets.len()).filter_map(|i| Some((i, whole(i)?))));
    if all.is_empty() {
        return err("選んだファイルに、データがありません");
    }
    if let Some(x) = all.iter().find(|(i, r)| has(*i, r).is_empty()) {
        return Ok(*x);
    }
    let (i, r) = &all[0];
    err(&format!(
        "ピボットテーブルの使う列「{}」が、選んだファイルにありません",
        has(*i, r).join("」「")
    ))
}

/// 開いたブック `from` の表を読み、使っているピボットテーブルを計算し直す（もとの場所の設定は
/// 変えない）。
pub fn refresh_from(
    book: &mut Workbook,
    ctx: &Context,
    id: u32,
    from: &Workbook,
    (sheet, area): (usize, Rect),
    force: bool,
) -> io::Result<()> {
    let sys = book.date_system;
    let read = || data::read_other(from, ctx, sheet, area, sys);
    refresh_by(book, ctx, id, read, force)
}

/// データベースから読んだ `rows` で、使っているピボットテーブルを計算し直す。
pub fn refresh_with(
    book: &mut Workbook,
    ctx: &Context,
    id: u32,
    rows: &[Given],
    force: bool,
) -> io::Result<()> {
    let k = super::cache_at(book, id)?;
    let d = Data::read(&book.caches[k], book.date_system, false)?;
    let has = |n: &str| rows.iter().any(|g| yy_formula::eq_text(g.name.trim(), n));
    let need = d.cols.iter().filter(|c| c.real);
    let lost: Vec<&str> = need.map(|c| &*c.name).filter(|n| !has(n)).collect();
    if !lost.is_empty() {
        return err(&format!(
            "ピボットテーブルの使う列「{}」が、読んだデータにありません",
            lost.join("」「")
        ));
    }
    let sys = book.date_system;
    refresh_by(book, ctx, id, || data::of_given(rows.to_vec(), sys), force)
}

fn refresh_by(
    book: &mut Workbook,
    ctx: &Context,
    id: u32,
    read: impl FnOnce() -> io::Result<Vec<data::Col>>,
    force: bool,
) -> io::Result<()> {
    let k = super::cache_at(book, id)?;
    let mut d = Data::read(&book.caches[k], book.date_system, false)?;
    if d.is_model() {
        return err(MODEL);
    }
    let list = users(book, id);
    let mut tables = Vec::new();
    for &(s, p) in &list {
        tables.push(read_table(book, s, p)?);
    }
    d.absorb(read()?, &super::listed(&tables))?;
    let list = list.into_iter().zip(tables).collect();
    commit(book, ctx, &mut d, k, list, force)
}

pub(super) const MODEL: &str = "データ モデル（Power Pivot）や分析サービスのピボットテーブルは、ファイルに行ごとのデータがないため計算し直せません（表示と保存はできます）";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_connection_strings_and_commands() {
        let t = "Provider=X;Data Source=C:\\a b\\src.xlsx;Extended Properties=\"Excel 12.0;HDR=YES\";Password=x";
        assert_eq!(part(t, "data source"), Some("C:\\a b\\src.xlsx"));
        assert_eq!(part(t, "Extended Properties"), Some("Excel 12.0;HDR=YES"));
        assert_eq!(part(t, "Password"), Some("x"));
        assert_eq!(part("", "x"), None);
        let p = command("Data$").unwrap();
        assert_eq!((&*p.sheet, p.area), ("Data", None));
        let p = command("SELECT * FROM [売上 表$A1:C5]").unwrap();
        assert_eq!(
            (&*p.sheet, p.area),
            ("売上 表", Some(Rect::new(0, 0, 4, 2)))
        );
        assert_eq!(command("表1").unwrap().name, "表1");
        assert_eq!(command("select a, b from [x$]"), None);
    }
}
