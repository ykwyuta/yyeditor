//! 「ページ レイアウト」の操作: ページ設定・余白・ヘッダーとフッター・印刷範囲・改ページ。

use yy_sheet::extra::Print;
use yy_sheet::page;
use yy_sheet::shape::Link;
use yy_sheet::style::Rect;
use yy_sheet::xlsx::headpic::{self, Spot};

use super::form::{Answers, Form};
use super::ruleui::{parse_ranges, ranges_text};
use super::{picui, previewui, printui, *};

pub(super) const ID_PAGE: u16 = 800;
pub(super) const ID_MARGINS: u16 = 801;
pub(super) const ID_HEADS: u16 = 802;
pub(super) const ID_TITLES: u16 = 803;
pub(super) const ID_PREVIEW: u16 = 804;
pub(super) const ID_PRINT: u16 = 805;
pub(super) const ID_PDF: u16 = 806;
pub(super) const ID_AREA: u16 = 807;
pub(super) const ID_AREA_ADD: u16 = 808;
pub(super) const ID_AREA_CLEAR: u16 = 809;
pub(super) const ID_BREAK: u16 = 810;
pub(super) const ID_BREAK_REMOVE: u16 = 811;
pub(super) const ID_BREAK_RESET: u16 = 812;
pub(super) const ID_BREAK_SHOW: u16 = 813;

pub(super) const FILE_MENU: [(u16, &str); 3] = [
    (ID_PREVIEW, "印刷プレビュー(&V)\tCtrl+F2"),
    (ID_PRINT, "印刷(&P)...\tCtrl+P"),
    (ID_PDF, "PDF に保存(&B)..."),
];

pub(super) const MENU: [(u16, &str); 13] = [
    (ID_PAGE, "用紙・向き・拡大縮小(&P)..."),
    (ID_MARGINS, "余白と中央揃え(&M)..."),
    (ID_HEADS, "ヘッダーとフッター(&H)..."),
    (ID_TITLES, "印刷タイトル・枠線・見出しなど(&T)..."),
    (0, ""),
    (ID_AREA, "選んだ範囲を印刷範囲にする(&A)"),
    (ID_AREA_ADD, "選んだ範囲を印刷範囲に足す(&D)"),
    (ID_AREA_CLEAR, "印刷範囲を消す(&C)"),
    (0, ""),
    (ID_BREAK, "改ページを入れる(&B)"),
    (ID_BREAK_REMOVE, "改ページを消す(&R)"),
    (ID_BREAK_RESET, "すべての改ページを戻す(&S)"),
    (ID_BREAK_SHOW, "改ページの線を表示(&L)"),
];

type Outcome<T> = std::result::Result<T, String>;

/// 1 cm のインチ。
const CM: f64 = 1.0 / 2.54;

const ERRORS: [(&str, &str); 4] = [
    ("", "表示のまま"),
    ("blank", "空白"),
    ("dash", "--"),
    ("NA", "#N/A"),
];

const NOTES: [(&str, &str); 3] = [
    ("", "印刷しない"),
    (printui::AT_END, "シートの末尾にまとめて"),
    (printui::DISPLAYED, "表示しているメモを、その場所に"),
];

/// 記号の説明。
const CODES: &str = "&&P ページ番号　&&N ページ数　&&D 日付　&&T 時刻　&&F ファイル名　&&A シート名　&&Z フォルダー　&&G 画像\n&&B 太字　&&I 斜体　&&U 下線　&&14 大きさ　&&\"游明朝,太字\" フォント　&&KFF0000 色　&&&& は「&&」";

/// ダイアログの持ち主と、今の設定。
fn start() -> Option<(HWND, Print)> {
    with(|a| {
        let h = a.pages.preview.window().unwrap_or(a.frame);
        (h, a.sheet().extra.print.clone())
    })
}

/// 設定を変える。
fn put(f: impl FnOnce(&mut Print)) {
    with(|a| {
        a.extra_edit(|x| f(&mut x.print));
        a.pages.preview.touch();
    });
}

/// 答えを設定に当てる関数で確かめ、OK なら書く。
fn ask(owner: HWND, f: &Form, old: &Print, set: impl Fn(&Answers, &mut Print) -> Outcome<()>) {
    let check = |a: &Answers| set(a, &mut old.clone());
    if let Some(a) = f.show(owner, &check) {
        put(|p| {
            let _ = set(&a, p);
        });
    }
}

fn whole(a: &Answers, i: usize, name: &str, from: u32, to: u32) -> Outcome<Option<u32>> {
    match a.number(i, name)? {
        None => Ok(None),
        Some(n) if n.fract() == 0.0 && n >= f64::from(from) && n <= f64::from(to) => {
            Ok(Some(n as u32))
        }
        Some(_) => Err(format!("{name}は {from}〜{to} の整数で入れてください。")),
    }
}

fn paper_dialog() {
    let Some((owner, p)) = start() else { return };
    let mut papers: Vec<(u32, String)> = page::PAPERS
        .iter()
        .map(|x| {
            let mm = |v: u32| f64::from(v) / 10.0;
            (x.0, format!("{}（{} × {} mm）", x.1, mm(x.2), mm(x.3)))
        })
        .collect();
    let now = if p.paper == 0 { 9 } else { p.paper };
    if !papers.iter().any(|x| x.0 == now) {
        papers.push((now, format!("プリンターの用紙（番号 {now}）")));
    }
    let names: Vec<&String> = papers.iter().map(|x| &x.1).collect();
    let mut f = Form::new("用紙・向き・拡大縮小");
    let paper = f.choice(
        "用紙",
        &names,
        papers.iter().position(|x| x.0 == now).unwrap_or(0),
    );
    let side = f.choice("向き", &["縦", "横"], usize::from(p.landscape));
    let how = f.choice(
        "拡大・縮小",
        &["倍率を決める", "ページ数に合わせて縮める"],
        usize::from(p.fit.is_some()),
    );
    let scale = f.text(
        "倍率（10〜400 %）",
        &p.scale.max(if p.scale == 0 { 100 } else { 10 }).to_string(),
    );
    let (w, h) = p.fit.unwrap_or((1, 1));
    let num = |v: u32| if v == 0 { String::new() } else { v.to_string() };
    let across = f.text("横のページ数（空なら自動）", &num(w));
    let down = f.text("縦のページ数（空なら自動）", &num(h));
    let order = f.choice(
        "ページの方向",
        &["上から下、次に右", "左から右、次に下"],
        usize::from(p.over),
    );
    let first = f.text(
        "先頭の番号（空なら自動）",
        &p.first_page.map_or(String::new(), |n| n.to_string()),
    );
    ask(owner, &f, &p, |a, p| {
        p.paper = papers[a.pick(paper)].0;
        p.landscape = a.pick(side) == 1;
        p.over = a.pick(order) == 1;
        p.first_page = whole(a, first, "先頭のページ番号", 1, 32_767)?;
        if a.pick(how) == 1 {
            let w = whole(a, across, "横のページ数", 1, 32_767)?.unwrap_or(0);
            let h = whole(a, down, "縦のページ数", 1, 32_767)?.unwrap_or(0);
            p.fit = Some((w, h));
        } else {
            p.fit = None;
            p.scale = whole(a, scale, "倍率", 10, 400)?.unwrap_or(100);
        }
        Ok(())
    });
}

fn margin_dialog() {
    let Some((owner, p)) = start() else { return };
    let now = p.margins.unwrap_or(page::MARGINS);
    let mut f = Form::new("余白と中央揃え");
    f.note("長さは cm で入れます。", 1);
    let names = [
        "左",
        "右",
        "上",
        "下",
        "ヘッダー（紙の上から）",
        "フッター（紙の下から）",
    ];
    let at: Vec<usize> = names
        .iter()
        .zip(now)
        .map(|(n, v)| f.text(n, &format!("{}", (v / CM * 100.0).round() / 100.0)))
        .collect();
    let h = f.check("左右の中央に置く", p.center.0);
    let v = f.check("上下の中央に置く", p.center.1);
    ask(owner, &f, &p, |a, p| {
        let mut m = [0.0; 6];
        for ((m, i), (name, old)) in m.iter_mut().zip(&at).zip(names.iter().zip(now)) {
            let n = a.number(*i, name)?.unwrap_or(0.0);
            if !(0.0..=100.0).contains(&n) {
                return Err(format!("{name}は 0〜100 cm で入れてください。"));
            }
            // 変えていない値は、丸めずに残す
            let same = ((old / CM * 100.0).round() / 100.0 - n).abs() < 1e-9;
            *m = if same { old } else { n * CM };
        }
        let (w, h2) = page::paper_size(p);
        let inch = page::INCH as f32;
        if (m[0] + m[1]) as f32 * inch >= w || (m[2] + m[3]) as f32 * inch >= h2 {
            return Err("余白が用紙より大きくなっています。".into());
        }
        if p.margins.is_some() || m != now {
            p.margins = Some(m);
        }
        p.center = (a.on(h), a.on(v));
        Ok(())
    });
}

fn head_dialog() {
    let Some((owner, p)) = start() else { return };
    // どのページのものを変えるか
    let mut which = 0;
    let mut now = p.clone();
    let Some(mut images) = with(|a| a.sheet().extra.head_images.clone()) else {
        return;
    };
    loop {
        let mut f = Form::new("ヘッダーとフッター");
        f.note(CODES, 4);
        let pair = &now.heads[which];
        let (top, bottom) = (page::head_parts(&pair.0), page::head_parts(&pair.1));
        let sides = ["左", "中央", "右"];
        let show = |t: &str| t.replace('\r', "").replace('\n', "\r\n");
        let t: Vec<usize> = sides
            .iter()
            .zip(&top)
            .map(|(s, v)| f.lines(&format!("ヘッダーの{s}"), &show(v), 2))
            .collect();
        let b: Vec<usize> = sides
            .iter()
            .zip(&bottom)
            .map(|(s, v)| f.lines(&format!("フッターの{s}"), &show(v), 2))
            .collect();
        let first = f.check("先頭のページだけ別にする", now.first);
        let even = f.check("奇数と偶数のページを別にする", now.odd_even);
        let scale = f.check("表に合わせて拡大・縮小する", !now.no_scale);
        let align = f.check("左右の余白に合わせる", !now.no_align);
        let names = ["ふつうのページ", "偶数のページ", "先頭のページ"];
        let page = f.choice("編集するページ", &names, which);
        let other = f.button("このページに切り替え(&W)");
        let picture = f.button("画像(&G)...");
        let Some(a) = f.show(owner, &|_| Ok(())) else {
            return;
        };
        let join = |list: &[usize]| {
            let part = |i: usize| a.text(list[i]).replace("\r\n", "\n");
            page::head_text(&[part(0), part(1), part(2)])
        };
        let new = (join(&t), join(&b));
        if new.0.encode_utf16().count() > 255 || new.1.encode_utf16().count() > 255 {
            info_box(owner, "ヘッダー・フッターは、それぞれ 255 文字までです。");
            continue;
        }
        // 書き方だけの違いでは変えない
        let old = &now.heads[which];
        let same = |o: &str, n: &str| page::head_text(&page::head_parts(o)) == n;
        let kept = (
            if same(&old.0, &new.0) {
                old.0.clone()
            } else {
                new.0
            },
            if same(&old.1, &new.1) {
                old.1.clone()
            } else {
                new.1
            },
        );
        now.heads[which] = kept;
        now.first = a.on(first);
        now.odd_even = a.on(even);
        now.no_scale = !a.on(scale);
        now.no_align = !a.on(align);
        if a.button == Some(other) {
            which = a.pick(page);
            if which == 1 {
                now.odd_even = true;
            } else if which == 2 {
                now.first = true;
            }
            continue;
        }
        if a.button == Some(picture) {
            picture_dialog(owner, which, &mut now, &mut images);
            continue;
        }
        with(|a| {
            a.extra_edit(|x| {
                x.head_images = images;
                let p = &mut x.print;
                p.heads = now.heads;
                p.first = now.first;
                p.odd_even = now.odd_even;
                p.no_scale = now.no_scale;
                p.no_align = now.no_align;
            });
            a.pages.preview.touch();
        });
        return;
    }
}

/// ヘッダー・フッターの画像を置く・消す・大きさを変える。
fn picture_dialog(owner: HWND, page: usize, p: &mut Print, images: &mut Option<Link>) {
    let list = headpic::list(images.as_ref());
    let here = |i: usize| Spot {
        page,
        footer: i > 2,
        side: i % 3,
    };
    let of = |i: usize| list.iter().find(|x| x.at == here(i));
    let cm = |pt: f32| f64::from((pt / 72.0 * 254.0).round()) / 100.0;
    let names: Vec<String> = (0..6)
        .map(|i| {
            let part = ["ヘッダー", "フッター"][i / 3];
            let name = format!("{part}の{}", ["左", "中央", "右"][i % 3]);
            match of(i) {
                Some(x) => format!("{name}（{} × {} cm の画像）", cm(x.size.0), cm(x.size.1)),
                None => name,
            }
        })
        .collect();
    let mut f = Form::new("ヘッダー・フッターの画像");
    let first = (0..6).find(|i| of(*i).is_some()).unwrap_or(0);
    let place = f.choice("場所", &names, first);
    let high = f.text("高さ（cm。空なら元の大きさ）", "");
    let size = f.button("高さだけを変える(&H)");
    let drop = f.button("画像を消す(&D)");
    f.ok("画像を選ぶ...");
    let limits = |a: &Answers| match a.number(high, "高さ")? {
        Some(n) if !(0.05..=100.0).contains(&n) => {
            Err("高さは 0.05〜100 cm で入れてください。".to_owned())
        }
        n => Ok(n.map(|n| (n * CM * 72.0) as f32)),
    };
    let Some(a) = f.show(owner, &|a| limits(a).map(|_| ())) else {
        return;
    };
    let high = match limits(&a) {
        Ok(h) => h,
        Err(e) => return info_box(owner, &e),
    };
    let i = a.pick(place);
    let fit = |(w, h): (f32, f32)| match high {
        Some(n) => (w * n / h.max(0.01), n),
        None => (w, h),
    };
    let new = if a.button == Some(drop) || a.button == Some(size) {
        let Some(x) = of(i) else {
            return info_box(owner, "その場所には、画像がありません。");
        };
        let natural = picui::points(&x.media).unwrap_or(x.size);
        let base = if high.is_none() { natural } else { x.size };
        (a.button == Some(size)).then(|| (x.media.clone(), fit(base)))
    } else {
        match picui::choose_media(owner) {
            Some((m, s)) => Some((m, fit(s))),
            None => return,
        }
    };
    // 文字列の「&G」も合わせる
    let pair = &mut p.heads[page];
    let text = if i > 2 { &mut pair.1 } else { &mut pair.0 };
    let mut parts = page::head_parts(text);
    let part = &mut parts[i % 3];
    let has = part.contains("&G") || part.contains("&g");
    if new.is_none() {
        *part = part.replace("&G", "").replace("&g", "");
    } else if !has {
        part.push_str("&G");
    }
    *text = page::head_text(&parts);
    *images = headpic::put(images.as_ref(), here(i), new);
}

fn title_dialog() {
    let Some((owner, p)) = start() else { return };
    let rows = p
        .title_rows
        .map_or(String::new(), |(a, b)| format!("{}:{}", a + 1, b + 1));
    let name = yy_sheet::col_name;
    let cols = p
        .title_cols
        .map_or(String::new(), |(a, b)| format!("{}:{}", name(a), name(b)));
    let area = if p.area.is_empty() {
        String::new()
    } else {
        ranges_text(&p.area)
    };
    let mut f = Form::new("印刷タイトル・枠線・見出しなど");
    let area = f.text("印刷範囲（空なら全部）", &area);
    let rows = f.text("タイトル行（例 1:2）", &rows);
    let cols = f.text("タイトル列（例 A:B）", &cols);
    let grid = f.check("枠線を印刷する", p.grid);
    let heads = f.check("行・列の番号を印刷する", p.headings);
    let mono = f.check("白黒で印刷する", p.mono);
    let draft = f.check("図・グラフを印刷しない（簡易印刷）", p.draft);
    let names = ERRORS.map(|e| e.1);
    let at = ERRORS.iter().position(|e| e.0 == p.errors).unwrap_or(0);
    let errors = f.choice("エラーの値", &names, at);
    let names = NOTES.map(|e| e.1);
    let at = NOTES.iter().position(|e| e.0 == p.notes).unwrap_or(0);
    let notes = f.choice("メモ・コメント", &names, at);
    ask(owner, &f, &p, |a, p| {
        p.area = match a.text(area).trim() {
            "" => Vec::new(),
            t => parse_ranges(t)?.iter().map(limited).collect(),
        };
        let one = |i: usize, name: &str| -> Outcome<Option<Rect>> {
            match a.text(i).trim() {
                "" => Ok(None),
                t => match parse_ranges(t)?[..] {
                    [r] => Ok(Some(r)),
                    _ => Err(format!("{name}は 1 つの範囲にしてください。")),
                },
            }
        };
        p.title_rows = match one(rows, "タイトル行")? {
            None => None,
            Some(r) if r.bottom < 1_048_576 => Some((r.top, r.bottom)),
            _ => return Err("タイトル行は 1:2 のように書きます。".into()),
        };
        p.title_cols = match one(cols, "タイトル列")? {
            None => None,
            Some(r) if r.right < 16_384 => Some((r.left, r.right)),
            _ => return Err("タイトル列は A:B のように書きます。".into()),
        };
        p.grid = a.on(grid);
        p.headings = a.on(heads);
        p.mono = a.on(mono);
        p.draft = a.on(draft);
        p.errors = ERRORS[a.pick(errors)].0.into();
        p.notes = NOTES[a.pick(notes)].0.into();
        Ok(())
    });
}

/// `.xlsx` のシートの大きさに収める。
fn limited(r: &Rect) -> Rect {
    Rect {
        bottom: r.bottom.min(1_048_575),
        right: r.right.min(16_383),
        ..*r
    }
}

fn area(add: bool) {
    with(|a| {
        let (t, l, b, r) = a.selection();
        let r = limited(&Rect::new(t, l, b, r));
        a.extra_edit(|x| {
            if !add {
                x.print.area.clear();
            }
            if !x.print.area.contains(&r) {
                x.print.area.push(r);
            }
        });
        set_status("印刷範囲を決めました");
    });
}

fn breaks(add: bool) {
    with(|a| {
        if a.sheet().view.rows.is_some() {
            info_box(
                a.frame,
                "絞り込み・並べ替えの表示中は、改ページを変えられません。",
            );
            return;
        }
        let (r, c) = a.cur;
        // 行全体・列全体を選んでいれば、その向きだけ
        let (rows, cols) = match a.whole {
            (true, false) => (false, true),
            (false, true) => (true, false),
            _ => (true, true),
        };
        let (rows, cols) = (rows && r > 0, cols && c > 0);
        if !rows && !cols {
            info_box(
                a.frame,
                "改ページは、選んだセルの上と左に入ります。A1 以外のセルを選んでください。",
            );
            return;
        }
        a.pages.show_breaks = true;
        a.extra_edit(|x| {
            let p = &mut x.print;
            if rows {
                p.row_breaks.retain(|b| *b != r);
            }
            if cols {
                p.col_breaks.retain(|b| *b != c);
            }
            if add {
                p.row_breaks.extend(rows.then_some(r));
                p.col_breaks.extend(cols.then_some(c));
                p.row_breaks.sort_unstable();
                p.col_breaks.sort_unstable();
            }
        });
    });
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_PAGE => paper_dialog(),
        ID_MARGINS => margin_dialog(),
        ID_HEADS => head_dialog(),
        ID_TITLES => title_dialog(),
        ID_PREVIEW => previewui::open(),
        ID_PRINT => printui::print(),
        ID_PDF => printui::save_pdf(),
        ID_AREA => area(false),
        ID_AREA_ADD => area(true),
        ID_AREA_CLEAR => put(|p| p.area.clear()),
        ID_BREAK => breaks(true),
        ID_BREAK_REMOVE => breaks(false),
        ID_BREAK_RESET => put(|p| {
            p.row_breaks.clear();
            p.col_breaks.clear();
        }),
        ID_BREAK_SHOW => {
            with(|a| {
                a.pages.show_breaks = !a.pages.show_breaks;
                a.invalidate();
            });
        }
        _ => return false,
    }
    true
}
