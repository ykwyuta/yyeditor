//! 書式・式・結合の多いブックでの、操作ごとの速さを測る（表でない格子のセルのブック）。
//!
//! ```text
//! cargo run --release -p yy-sheet --example opsbench -- [行数] [作業フォルダ]
//! ```

use std::path::PathBuf;
use std::time::Instant;

use yy_sheet::paste::What;
use yy_sheet::style::{Rect, Style};
use yy_sheet::{Context, Document, Value, xlsx};

/// `n` 回の平均（ミリ秒）を表示する。
fn time(name: &str, n: u32, mut f: impl FnMut(u32)) {
    let t = Instant::now();
    for i in 0..n {
        f(i);
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
    println!("{name:<44}{ms:>12.3} ms");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rows: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(50_000);
    let dir = PathBuf::from(args.get(2).map_or("bench-out", String::as_str));
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = Context::new(yy_sheet::budget::DEFAULT_LIMIT, dir.clone());
    crowded(&ctx);
    println!("--- 値 8 列・式 2 列 × {rows} 行");
    let mut doc = Document::new(ctx.clone());
    let bold = Style {
        bold: Some(true),
        ..Style::default()
    };
    time(
        "作る（値 8 列・式 2 列・書式・結合）",
        1,
        |_| {
            doc.edit(|b, ctx| {
                let s = &mut b.sheets[0];
                for r in 0..rows {
                    for c in 0..8 {
                        let v = if c == 3 {
                            Value::Text(format!("品名{}", r % 1000).into())
                        } else {
                            Value::Number((r * 7 + u64::from(c)) as f64)
                        };
                        s.set(ctx, r, c, v)?;
                    }
                    let n = r + 1;
                    s.set_formula(ctx, r, 8, &format!("A{n}*B{n}")).unwrap();
                    s.set_formula(ctx, r, 9, &format!("IF(I{n}>10,SUM(E{n}:H{n}),0)"))
                        .unwrap();
                    if r % 3 == 0 {
                        s.styles.set(Rect::new(r, 0, r, 9), bold.clone());
                    }
                    if r % 10 == 0 {
                        std::sync::Arc::make_mut(&mut s.merges).push(Rect::new(r, 11, r, 13));
                    }
                }
                Ok(())
            })
            .unwrap();
        },
    );
    let mid = rows / 2;
    time("使っている範囲", 100, |_| {
        std::hint::black_box(doc.book.sheets[0].extent());
    });
    time(
        "画面 1 枚分の値・書式・式・結合（60×30）",
        50,
        |i| {
            let s = &doc.book.sheets[0];
            for r in mid + u64::from(i)..mid + u64::from(i) + 60 {
                for c in 0..30 {
                    std::hint::black_box((
                        s.get(&ctx, r, c).unwrap(),
                        s.style_at(r, c),
                        s.formula_at(r, c),
                        s.merge_at(r, c),
                    ));
                }
            }
        },
    );
    doc.defer_recalc = true;
    time("1 セルに値を入れる（計算を除く）", 20, |i| {
        doc.edit(|b, ctx| b.sheets[0].set(ctx, mid + u64::from(i), 0, Value::Number(1.0)))
            .unwrap();
    });
    time("1 セルに書式を付ける", 20, |i| {
        doc.edit(|b, _| {
            let r = mid + u64::from(i);
            b.sheets[0].styles.set(Rect::new(r, 1, r, 1), bold.clone());
            Ok(())
        })
        .unwrap();
        std::hint::black_box(doc.book.sheets[0].style_at(mid, 1));
    });
    let calc = |doc: &mut Document,
                name: &str,
                n: u32,
                f: &mut dyn FnMut(&mut yy_sheet::Workbook, u32)| {
        let mut b = doc.book.clone();
        yy_sheet::formula::recalc(&mut b, &ctx);
        time(name, n, |i| {
            f(&mut b, i);
            yy_sheet::formula::recalc(&mut b, &ctx);
        });
        doc.put_recalc(b);
    };
    calc(
        &mut doc,
        "1 セル変えて計算し直す",
        5,
        &mut |b, i| {
            b.sheets[0]
                .set(&ctx, mid + u64::from(i), 0, Value::Number(5.0))
                .unwrap();
        },
    );
    calc(
        &mut doc,
        "すべての式を計算し直す",
        2,
        &mut |b, _| {
            b.sheets[0].formulas.touch_all();
        },
    );
    let k = rows.min(10_000);
    calc(
        &mut doc,
        "範囲を引く式・累計（各 1 万個）を足して計算",
        1,
        &mut |b, _| {
            let s = &mut b.sheets[0];
            for r in 0..k {
                let n = r + 1;
                s.set_formula(&ctx, r, 60, &format!("VLOOKUP(E{n},$E$1:$I${k},5,FALSE)"))
                    .unwrap();
                s.set_formula(&ctx, r, 61, &format!("SUM($I$1:I{n})"))
                    .unwrap();
            }
        },
    );
    calc(
        &mut doc,
        "そのあと 1 セル変えて計算し直す",
        3,
        &mut |b, i| {
            b.sheets[0]
                .set(&ctx, k - 2 - u64::from(i), 0, Value::Number(5.0))
                .unwrap();
        },
    );
    time("行を挿入する", 3, |_| {
        doc.edit(|b, ctx| b.edit_rows_cols(ctx, 0, yy_formula_edit(mid)))
            .unwrap();
    });
    let n = rows.min(5000);
    time("5,000 行 × 10 列をコピーして貼る", 1, |_| {
        let from = doc.book.sheets[0].clone();
        doc.edit(|b, ctx| {
            b.paste(
                ctx,
                &from,
                (0, 0, n - 1, 9),
                0,
                (0, 20, n - 1, 29),
                What::All,
            )
        })
        .unwrap();
    });
    time("5,000 行 × 10 列を切り取って貼る", 1, |_| {
        doc.edit(|b, ctx| b.move_cells(ctx, 0, (0, 20, n - 1, 29), (false, false), 0, (0, 40)))
            .unwrap();
    });
    time("5,000 行 × 10 列を消す", 1, |_| {
        doc.edit(|b, ctx| {
            for r in 0..n {
                for c in 40..50 {
                    b.sheets[0].set(ctx, r, c, Value::Empty)?;
                }
            }
            Ok(())
        })
        .unwrap();
    });
    calc(&mut doc, "計算し直す（貼ったあと）", 1, &mut |_, _| {});
    time("シート全体の集計", 3, |_| {
        let s = &doc.book.sheets[0];
        std::hint::black_box(s.totals(&ctx, 0, 0, s.extent().0, u32::MAX).unwrap());
    });
    let path = dir.join("ops.xlsx");
    time(".xlsx に保存", 1, |_| {
        xlsx::save(&ctx, &doc.book, 0, &path, &mut |_, _| true).unwrap();
    });
    println!(
        "    {:.1} MB",
        std::fs::metadata(&path).unwrap().len() as f64 / 1e6
    );
    time(".xlsx を開く", 1, |_| {
        std::hint::black_box(xlsx::open(&ctx, &path, &mut |_, _| true).unwrap());
    });
}

/// 共有式・スピル・結合・書式の層が、とても多いブック。
fn crowded(ctx: &std::sync::Arc<Context>) {
    println!("--- 共有式 3,000・スピル 3,000・結合 2 万・書式の層 5 万");
    let mut doc = Document::new(ctx.clone());
    let color = |i: u64| Style {
        color: Some(i as u32 & 0xff_ffff),
        ..Style::default()
    };
    doc.defer_recalc = true;
    time("作る", 1, |_| {
        doc.edit(|b, ctx| {
            let s = &mut b.sheets[0];
            for r in 0..2000 {
                s.set(ctx, r, 0, Value::Number(r as f64))?;
            }
            for c in 1..101 {
                for k in 0..30 {
                    let r = k * 60;
                    s.set_formula(ctx, r, c, &format!("$A{}+{c}", r + 1))
                        .unwrap();
                    s.fill_down(ctx, r, r + 40, c, c).unwrap();
                }
            }
            for r in 0..3000 {
                s.set_formula(ctx, r * 3, 110, "SEQUENCE(2,2)").unwrap();
                s.set_formula(
                    ctx,
                    r * 3,
                    113,
                    &format!("SUM(DG{}:DH{})", r * 3 + 1, r * 3 + 2),
                )
                .unwrap();
            }
            let m = std::sync::Arc::make_mut(&mut s.merges);
            m.extend((0..20_000).map(|r| Rect::new(r, 120, r, 122)));
            for i in 0..50_000 {
                let (r, c) = (i / 10, (i % 10) as u32 * 10);
                s.styles.set(Rect::new(r, c, r, c), color(i));
            }
            Ok(())
        })
        .unwrap();
    });
    time("計算する", 1, |_| {
        let mut b = doc.take_recalc().unwrap();
        yy_sheet::formula::recalc(&mut b, ctx);
        doc.put_recalc(b);
    });
    time("1 セル変えて計算し直す", 3, |i| {
        doc.edit(|b, ctx| b.sheets[0].set(ctx, u64::from(i), 0, Value::Number(5.0)))
            .unwrap();
        let mut b = doc.take_recalc().unwrap();
        yy_sheet::formula::recalc(&mut b, ctx);
        doc.put_recalc(b);
    });
    time("画面 1 枚分（60×40）", 20, |i| {
        let s = &doc.book.sheets[0];
        for r in u64::from(i)..u64::from(i) + 60 {
            for c in 90..130 {
                std::hint::black_box((
                    s.get(ctx, r, c).unwrap(),
                    s.style_at(r, c),
                    s.merge_at(r, c),
                ));
            }
        }
    });
    time("1 セルに書式を付けて引く", 20, |i| {
        doc.edit(|b, _| {
            let r = u64::from(i);
            b.sheets[0].styles.set(Rect::new(r, 3, r, 3), color(7));
            Ok(())
        })
        .unwrap();
        std::hint::black_box(doc.book.sheets[0].style_at(1, 1));
    });
    time("行を挿入する", 3, |_| {
        doc.edit(|b, ctx| b.edit_rows_cols(ctx, 0, yy_formula_edit(30)))
            .unwrap();
    });
    time("2,000 行 × 20 列を切り取って貼る", 1, |_| {
        doc.edit(|b, ctx| b.move_cells(ctx, 0, (0, 0, 1999, 19), (false, false), 0, (0, 200)))
            .unwrap();
    });
}

fn yy_formula_edit(at: u64) -> yy_formula::Edit {
    yy_formula::Edit::InsertRows(at, 1)
}
