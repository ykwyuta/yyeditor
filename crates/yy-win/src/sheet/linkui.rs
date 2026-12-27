//! ほかのブックへのリンク（値の更新・もとの変更・解除）。
//!
//! ほかのファイルは、利用者がここで選んだときだけ読む。

use yy_sheet::{Workbook, links};

use super::form::Form;
use super::*;

pub(super) const ID_LINKS: u16 = 850;

/// 別の機械に触りに行くパスか。
fn far(p: &Path) -> bool {
    p.to_string_lossy().starts_with("\\\\")
}

/// 読む前に確かめる（ネットワークの場所は、つなぎに行くだけで相手に分かる）。
pub(super) fn agreed(frame: HWND, p: &Path) -> bool {
    if !far(p) {
        return true;
    }
    let text = format!(
        "ネットワークの場所のファイルを読みに行きます。よろしいですか？\n{}",
        p.display()
    );
    let answer = unsafe {
        MessageBoxW(
            Some(frame),
            &HSTRING::from(text),
            w!("ほかのブックへのリンク"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    answer == IDYES
}

/// もとのデータのファイル（ブックか CSV など）を読む。
pub(super) fn read_data(path: &Path) -> std::result::Result<Workbook, String> {
    if !matches!(&*extension(path), "csv" | "tsv" | "txt") {
        return read(path);
    }
    let ctx = with(|a| a.ctx.clone()).ok_or("")?;
    let p = path.to_owned();
    let r = crate::remote::wait(&set_status, move |w| {
        let mut opts = yy_sheet::csv::preview(&p)?.options;
        opts.header = true;
        let sheet = yy_sheet::csv::import(&ctx, &p, &opts, &|done, total| {
            w.report(format!(
                "読んでいます… {}%（Esc で中止）",
                done.min(total) * 100 / total.max(1)
            ));
            !w.cancelled()
        })?;
        Ok(Workbook {
            sheets: vec![sheet],
            ..Workbook::default()
        })
    });
    set_status("");
    r.map_err(|e: std::io::Error| match e.kind() {
        std::io::ErrorKind::Interrupted => "読むのを中止しました".into(),
        std::io::ErrorKind::NotFound => "ファイルがありません".into(),
        _ => e.to_string(),
    })
}

/// もとのブックを読む。
fn read(path: &Path) -> std::result::Result<Workbook, String> {
    let ctx = with(|a| a.ctx.clone()).ok_or("")?;
    let p = path.to_owned();
    let excel = is_excel_path(path) && !looks_like_yys(path);
    if !excel && extension(path) != "yys" {
        return Err("値を読めるのは、Excel のブック（.xlsx・.xlsm）と .yys だけです".into());
    }
    let r = crate::remote::wait(&set_status, move |w| {
        if !excel {
            return yys::open(ctx, &p).map(|d| d.book);
        }
        yy_sheet::xlsx::open(&ctx, &p, &mut |done, total| {
            w.report(format!(
                "ほかのブックを読んでいます… {}%（Esc で中止）",
                done.min(total) * 100 / total.max(1)
            ));
            !w.cancelled()
        })
        .map(|l| l.book)
    });
    set_status("");
    r.map_err(|e| match e.kind() {
        std::io::ErrorKind::Interrupted => "読むのを中止しました".into(),
        std::io::ErrorKind::NotFound => "ファイルがありません".into(),
        _ => e.to_string(),
    })
}

pub(super) fn after(frame: HWND, r: std::io::Result<()>) -> bool {
    with(|a| {
        a.charts.forget();
        a.after_edit();
    });
    match r {
        Ok(()) => true,
        Err(e) => {
            info_box(frame, &format!("{e}。"));
            false
        }
    }
}

/// `list` のリンクを更新して、結果を伝える。
fn refresh(frame: HWND, list: &[usize]) {
    let mut cells = 0;
    let mut bad = Vec::new();
    for &k in list {
        let Some((name, path)) = with(|a| {
            let l = a.doc.book.links.get(k)?;
            if l.raw.is_some() {
                return None;
            }
            let p = links::path_of(&l.target, a.doc.path.as_deref());
            Some((l.name.to_string(), p))
        })
        .flatten() else {
            continue;
        };
        let Some(path) = path else {
            bad.push(format!(
                "{name}: Web の場所などは読みません。「もとの変更」でファイルを選んでください"
            ));
            continue;
        };
        if !agreed(frame, &path) {
            bad.push(format!("{name}: 読みませんでした"));
            continue;
        }
        let from = match read(&path) {
            Ok(b) => b,
            Err(e) => {
                bad.push(format!("{name}: {e}\n  {}", path.display()));
                continue;
            }
        };
        let mut done = links::Refreshed::default();
        let r = with(|a| {
            a.doc.edit(|b, ctx| {
                done = b.link_refresh(ctx, k, &from)?;
                Ok(())
            })
        });
        let ok = after(frame, r.unwrap_or(Ok(())));
        if ok {
            cells += done.cells;
            if !done.missing.is_empty() {
                bad.push(format!(
                    "{name}: シート「{}」がないので、その値は前のままです",
                    done.missing.join("」「")
                ));
            }
        }
    }
    set_status(&format!(
        "ほかのブックの値を更新しました（{} 個のセルを読みました）",
        crate::util::group_digits(cells as u64)
    ));
    if !bad.is_empty() {
        info_box(
            frame,
            &format!("更新できなかったものがあります。\n\n{}", bad.join("\n")),
        );
    }
}

fn change(frame: HWND, k: usize) {
    if with(|a| a.doc.book.links[k].raw.is_some()) == Some(true) {
        info_box(
            frame,
            "ほかのアプリの値へのリンク（DDE・OLE）は、もとを変えられません。前に読んだ値を使います。",
        );
        return;
    }
    let Some(p) = show_open(frame) else { return };
    let r = with(|a| {
        a.doc.edit(|b, _| {
            b.link_move(k, &p);
            Ok(())
        })
    });
    if after(frame, r.unwrap_or(Ok(()))) {
        refresh(frame, &[k]);
    }
}

fn cut(frame: HWND, k: usize) {
    let Some((name, (cells, rest))) = with(|a| {
        let b = &a.doc.book;
        (b.links[k].name.to_string(), b.link_uses(k))
    }) else {
        return;
    };
    let mut text = format!(
        "「{name}」を使う {} 個のセルの式を、今の値に置き換えます。よろしいですか？",
        crate::util::group_digits(cells as u64)
    );
    if rest > 0 {
        text.push_str(&format!(
            "\n\nグラフ・名前・条件付き書式など {rest} か所でも使っているので、リンクは残ります。"
        ));
    }
    let answer = unsafe {
        MessageBoxW(
            Some(frame),
            &HSTRING::from(text),
            w!("リンクの解除"),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    if answer != IDYES {
        return;
    }
    let r = with(|a| a.doc.edit(|b, ctx| b.link_break(ctx, k).map(|_| ())));
    if after(frame, r.unwrap_or(Ok(()))) {
        set_status("式を値に置き換えました（Ctrl+Z で戻せます）");
    }
}

fn dialog() {
    let mut at = 0;
    loop {
        let Some((frame, list)) = with(|a| {
            a.commit_formula_bar();
            a.end_edit(true);
            let base = a.doc.path.as_deref();
            let one = |(k, l): (usize, &links::Link)| {
                let place = links::path_of(&l.target, base)
                    .map_or_else(|| l.target.to_string(), |p| p.display().to_string());
                let app = "ほかのアプリの値（更新はできません）";
                let place = if l.raw.is_some() { app } else { &place };
                (k, format!("{} — {place}", l.name))
            };
            let all = a.doc.book.links.iter().enumerate();
            let list: Vec<_> = all.filter(|(_, l)| !l.name.is_empty()).map(one).collect();
            (a.frame, list)
        }) else {
            return;
        };
        if list.is_empty() {
            info_box(frame, "このブックには、ほかのブックを使う式がありません。");
            return;
        }
        let names: Vec<&str> = list.iter().map(|l| l.1.as_str()).collect();
        let mut f = Form::new("ほかのブックへのリンク");
        let k = f.list("", &names, at.min(names.len() - 1), 10);
        f.note(
            "開いたときは、前に読んだ値のままです。「値の更新」を押したときだけ、上の場所のファイルを読みます。",
            2,
        );
        let one = f.button("値の更新");
        let all = f.button("すべて更新");
        let to = f.button("もとの変更...");
        let off = f.button("リンクの解除...");
        f.only_close();
        let Some(a) = f.show(frame, &|_| Ok(())) else {
            return;
        };
        at = a.pick(k);
        let (Some(b), Some(&(k, _))) = (a.button, list.get(at)) else {
            return;
        };
        if b == one {
            refresh(frame, &[k]);
        } else if b == all {
            refresh(frame, &list.iter().map(|l| l.0).collect::<Vec<_>>());
        } else if b == to {
            change(frame, k);
        } else if b == off {
            cut(frame, k);
        }
    }
}

pub(super) fn command(id: u16) -> bool {
    if id != ID_LINKS {
        return false;
    }
    dialog();
    true
}
