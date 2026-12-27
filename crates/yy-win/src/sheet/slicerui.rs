//! スライサー・タイムラインの操作。

use yy_sheet::chart::Corner;
use yy_sheet::pivot;
use yy_sheet::shape::Sort;
use yy_sheet::slicer::{self, Hit, On, Slicer};

use super::chartui::{How, Moving, Pick, held};
use super::form::Form;
use super::frame::Frame;
use super::*;

pub(super) const ID_SLICER: u16 = 840;
pub(super) const ID_TIMELINE: u16 = 841;
const ID_SETTINGS: u16 = 842;
const ID_CLEAR: u16 = 843;
const ID_CONNECT: u16 = 844;
pub(super) const ID_LAST: u16 = ID_CONNECT;

/// 選んでいるスライサーの右クリックのメニュー。
pub(super) const MENU: [(u16, &str); 3] = [
    (ID_CLEAR, "絞り込みを外す(&C)"),
    (ID_SETTINGS, "スライサーの設定(&S)..."),
    (ID_CONNECT, "つなぐピボットテーブル(&N)..."),
];

const LOOKS: [(&str, &str); 13] = [
    ("SlicerStyleLight1", "淡色 1"),
    ("SlicerStyleLight2", "淡色 2"),
    ("SlicerStyleLight3", "淡色 3"),
    ("SlicerStyleLight4", "淡色 4"),
    ("SlicerStyleLight5", "淡色 5"),
    ("SlicerStyleLight6", "淡色 6"),
    ("SlicerStyleDark1", "濃色 1"),
    ("SlicerStyleDark2", "濃色 2"),
    ("SlicerStyleDark3", "濃色 3"),
    ("SlicerStyleDark4", "濃色 4"),
    ("SlicerStyleDark5", "濃色 5"),
    ("SlicerStyleDark6", "濃色 6"),
    ("SlicerStyleOther1", "灰色"),
];

/// タイムラインで選んでいる途中（図形の番号・始めに押した区切り・今の期間）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    i: usize,
    from: (f64, f64),
    now: (f64, f64),
}

impl App {
    /// 期間を引いている途中のタイムライン。
    pub(super) fn slicer_span(&self, o: &yy_sheet::shape::Object) -> Option<Slicer> {
        let i = self.charts.span?.i;
        let same = std::sync::Arc::ptr_eq(&self.sheet().shapes.get(i)?.xml, &o.xml);
        same.then(|| self.slicer_of(i)).flatten()
    }

    pub(super) fn slicer_of(&self, i: usize) -> Option<Slicer> {
        let o = self.sheet().shapes.get(i)?;
        if !matches!(o.sort(), Sort::Slicer | Sort::Timeline) {
            return None;
        }
        let mut s = self.doc.book.slicer(self.sheet, o)?;
        if let Some(p) = self.charts.span.filter(|p| p.i == i)
            && let Some(t) = &mut s.time
        {
            t.pick = Some(p.now);
        }
        Some(s)
    }

    fn slicer_at(&self, i: usize, at: (f32, f32)) -> Option<(Slicer, Hit)> {
        let s = self.slicer_of(i)?;
        let f = self.frame_of(Pick::Shape(i));
        let b = f.bounds();
        let hit = self.doc.book.slicer_hit(
            &self.ctx,
            &s,
            (at.0 - b.0, at.1 - b.1),
            (f.w, f.h),
            self.painter.point(),
            self.slicer_scroll(&s.name),
        );
        Some((s, hit))
    }

    pub(super) fn slicer_scroll(&self, name: &str) -> Option<f64> {
        self.charts
            .scrolls
            .get(&(self.sheet, name.to_owned()))
            .copied()
    }

    /// 押すと選べる所か。
    pub(super) fn slicer_hot(&self, i: usize, at: (f32, f32)) -> bool {
        self.slicer_at(i, at).is_some_and(|x| x.1 != Hit::Frame)
    }

    /// スライサーの項目などを押した（余白なら `false` で、図として選ぶ）。
    pub(super) fn slicer_press(&mut self, i: usize, at: (f32, f32)) -> bool {
        let Some((s, hit)) = self.slicer_at(i, at) else {
            return false;
        };
        if hit == Hit::Frame {
            return false;
        }
        if self.denied("pivotTables") && !matches!(hit, Hit::Scroll(_)) {
            set_status("シートが保護されているので、選べません");
            return true;
        }
        self.charts.selected.clear();
        match hit {
            Hit::Frame => {}
            Hit::Item(k) => {
                let list = self.doc.book.slicer_items(&self.ctx, &s);
                let mut on: Vec<bool> = list.iter().map(|e| e.on).collect();
                if held(VK_CONTROL) {
                    on[k] = !on[k];
                    if !on.contains(&true) {
                        on.fill(true);
                    }
                } else if held(VK_SHIFT) {
                    let from = on.iter().position(|o| *o).unwrap_or(k);
                    for (j, o) in on.iter_mut().enumerate() {
                        *o = (from.min(k)..=from.max(k)).contains(&j);
                    }
                } else {
                    for (j, o) in on.iter_mut().enumerate() {
                        *o = j == k;
                    }
                }
                self.pivot_run(&|b, ctx, force| b.slicer_choose(ctx, &s, &on, force));
            }
            Hit::Clear => self.slicer_clear(&s),
            Hit::Scroll(v) => self.slicer_scroll_to(i, &s, v),
            Hit::Level => self.charts.level = Some(i),
            Hit::Span(a, b) => {
                // 選んでも帯が動かないように、今の位置を覚える
                let v = self.slicer_moved(i, &s, 0);
                self.slicer_scroll_to(i, &s, v);
                let from = match (&s.time, held(VK_SHIFT)) {
                    (Some(t), true) => t.pick.unwrap_or((a, b)),
                    _ => (a, b),
                };
                self.charts.span = Some(Span {
                    i,
                    from,
                    now: (from.0.min(a), from.1.max(b)),
                });
                self.charts.items.remove(&i);
                self.drag = Some(Drag::Chart(Moving::of(How::Thumb, at)));
            }
        }
        self.invalidate();
        true
    }

    fn slicer_scroll_to(&mut self, i: usize, s: &Slicer, v: f64) {
        let key = (self.sheet, s.name.clone());
        self.charts.scrolls.insert(key, v);
        self.charts.items.remove(&i);
        self.invalidate();
    }

    fn slicer_clear(&mut self, s: &Slicer) {
        self.pivot_run(&|b, ctx, force| match &s.time {
            Some(_) => b.timeline_choose(ctx, s, None, force),
            None => {
                let n = b.slicer_items(ctx, s).len();
                b.slicer_choose(ctx, s, &vec![true; n], force)
            }
        });
    }

    /// 期間を引いて広げている。
    pub(super) fn span_drag(&mut self, at: (f32, f32)) {
        let Some(p) = self.charts.span else { return };
        // 選んでいる途中の期間で位置が動かないように、いまの位置を保つ
        if let Some((_, Hit::Span(a, b))) = self.slicer_at(p.i, at) {
            self.charts.span = Some(Span {
                now: (p.from.0.min(a), p.from.1.max(b)),
                ..p
            });
            self.charts.items.remove(&p.i);
            self.invalidate();
        }
    }

    pub(super) fn span_drop(&mut self) {
        let Some(p) = self.charts.span.take() else {
            return;
        };
        self.charts.items.remove(&p.i);
        if let Some(s) = self.slicer_of(p.i) {
            self.pivot_run(&|b, ctx, force| b.timeline_choose(ctx, &s, Some(p.now), force));
        }
    }

    /// ホイール。スライサーの上なら動かして `true`。
    pub(super) fn slicer_wheel(&mut self, x: i32, y: i32, lines: i64) -> bool {
        let Some((Pick::Shape(i), _)) = self.chart_at(x, y) else {
            return false;
        };
        let Some(s) = self.slicer_of(i) else {
            return false;
        };
        let v = self.slicer_moved(i, &s, lines);
        self.slicer_scroll_to(i, &s, v);
        true
    }

    fn slicer_moved(&self, i: usize, s: &Slicer, lines: i64) -> f64 {
        let f = self.frame_of(Pick::Shape(i));
        self.doc.book.slicer_wheel(
            &self.ctx,
            s,
            (f.w, f.h),
            self.painter.point(),
            self.slicer_scroll(&s.name),
            lines,
        )
    }

    /// 選んでいるスライサー（図形の番号）。
    pub(super) fn picked_slicer(&self) -> Option<(usize, Slicer)> {
        match self.picked()[..] {
            [Pick::Shape(i)] => Some((i, self.slicer_of(i)?)),
            _ => None,
        }
    }
}

/// 単位を選ぶ一覧。
pub(super) fn open_level() {
    let Some((grid, i, s, at)) = with(|a| {
        let i = a.charts.level.take()?;
        let s = a.slicer_of(i)?;
        let b = a.frame_of(Pick::Shape(i)).bounds();
        let mut at = POINT {
            x: a.painter.to_px(b.2 - 60.0),
            y: a.painter.to_px(b.1 + 44.0 * a.painter.point()),
        };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(a.grid, &mut at);
        }
        Some((a.grid, i, s, at))
    })
    .flatten() else {
        return;
    };
    let now = s.time.map(|t| usize::from(t.level));
    let list = ["年", "四半期", "月", "日"].map(str::to_owned);
    let Some(k) = cellui::menu_of(grid, at, &list, now) else {
        return;
    };
    with(|a| {
        let sheet = a.sheet;
        let level = k.to_string();
        let _ = a.doc.edit(|b, _| {
            let set = [("level", level.clone()), ("selectionLevel", level)];
            b.slicer_set(sheet, &s.name, &set);
            Ok(())
        });
        a.charts.items.remove(&i);
        a.after_edit();
    });
}

/// 列の名前と、日付だけの列か。
type Column = (String, bool);

/// 作れるもとと、その列。
fn sources() -> Option<(HWND, On, Vec<Column>)> {
    with(|a| {
        a.commit_formula_bar();
        a.end_edit(true);
        let (r, c) = a.cur_source();
        if let Some(k) = a.pivot_here() {
            let cache = a.sheet().extra.pivots[k].cache;
            let d = pivot::data(&a.doc.book, cache, false).ok()?;
            let list = d.cols.iter().map(|c| {
                let base = match &c.group {
                    Some(g) => &d.cols[g.base],
                    None => c,
                };
                let keys = base.items.as_deref().unwrap_or_default();
                let dates = keys.iter().any(|k| matches!(k, pivot::Key::Date(_)))
                    && keys
                        .iter()
                        .all(|k| matches!(k, pivot::Key::Date(_) | pivot::Key::Blank));
                (c.name.to_string(), dates && c.real)
            });
            return Some((a.frame, On::Pivot(a.sheet, k), list.collect()));
        }
        let s = a.sheet();
        let k = s.tables.iter().position(|d| d.table.contains(r, c))?;
        let list = s.tables[k].table.columns.iter();
        Some((
            a.frame,
            On::Table(a.sheet, k),
            list.map(|c| (c.to_string(), false)).collect(),
        ))
    })
    .flatten()
}

fn insert(time: bool) {
    let Some((frame, on, cols)) = sources() else {
        if let Some(f) = with(|a| a.frame) {
            info_box(
                f,
                if time {
                    "ピボットテーブルの中のセルを選んでから行ってください。"
                } else {
                    "ピボットテーブルかテーブルの中のセルを選んでから行ってください。"
                },
            );
        }
        return;
    };
    let cols: Vec<String> = cols
        .into_iter()
        .filter(|c| !time || c.1)
        .map(|c| c.0)
        .collect();
    if cols.is_empty() || (time && matches!(on, On::Table(..))) {
        info_box(
            frame,
            "日付だけの列がありません。タイムラインは、ピボットテーブルのもとの日付の列で作ります。",
        );
        return;
    }
    let mut f = Form::new(if time {
        "タイムラインの挿入"
    } else {
        "スライサーの挿入"
    });
    let k = f.checks("列:", cols.iter().map(|c| (c.clone(), false)).collect(), 12);
    f.note("選んだ列ごとに、クリックで絞り込める一覧を置きます。", 1);
    let Some(a) = f.show(frame, &|a| {
        if a.picks(k).is_empty() {
            Err("列を選んでください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    with(|x| {
        let sheet = x.sheet;
        // 表の右に、少しずつずらして置く
        let area = match on {
            On::Pivot(s, i) => x.doc.book.sheets[s].extra.pivots[i].whole(),
            On::Table(s, i) => {
                let t = &x.doc.book.sheets[s].tables[i].table;
                yy_sheet::style::Rect::new(t.r0, t.c0, t.r1, t.c1())
            }
        };
        let z = x.painter.point();
        let (w, h) = if time { (250.0, 108.0) } else { (144.0, 180.0) };
        let (px, py) = x.chart_corner(&Corner {
            row: area.top,
            col: area.right + 2,
            ..Corner::default()
        });
        let spots: Vec<(Corner, Corner)> = a
            .picks(k)
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let step = if time {
                    (0.0, i as f32 * (h + 8.0) * z)
                } else {
                    (
                        (i % 4) as f32 * (w + 8.0) * z,
                        (i / 4) as f32 * (h + 8.0) * z,
                    )
                };
                x.corners(&Frame {
                    c: (px + step.0 + w * z / 2.0, py + step.1 + h * z / 2.0),
                    w: w * z,
                    h: h * z,
                    ..Frame::default()
                })
            })
            .collect();
        let ok = x.pivot_run(&|b, ctx, _| {
            for (i, at) in a.picks(k).iter().zip(&spots) {
                let mut o = b.add_slicer(ctx, sheet, on, &cols[*i], time)?;
                (o.from, o.to) = *at;
                let s = &mut b.sheets[sheet];
                o.z = s
                    .shapes
                    .iter()
                    .map(|o| o.z + 1)
                    .chain(s.charts.iter().map(|c| c.z + 1))
                    .max()
                    .unwrap_or(0);
                let mut new = [o];
                let look = yy_sheet::shape::Look::default();
                yy_sheet::shape::renumber(&mut new, &s.shapes, &look);
                let [mut o] = new;
                if let Some(n) = slicer::name_of(&o) {
                    o.name = n.into();
                }
                std::sync::Arc::make_mut(&mut s.shapes).push(o);
            }
            Ok(())
        });
        if ok {
            // 続けて設定・移動できるよう、作ったものを選んでおく
            let n = x.sheet().shapes.len();
            x.charts.selected = (n - spots.len()..n).map(Pick::Shape).collect();
            x.after_edit();
            set_status(
                "クリックで選びます。Ctrl を押しながらで追加、右上のしるしで絞り込みを外します",
            );
        }
    });
}

fn settings() {
    let Some((frame, _, s)) = with(|a| a.picked_slicer().map(|(i, s)| (a.frame, i, s))).flatten()
    else {
        return;
    };
    let mut f = Form::new(if s.time.is_some() {
        "タイムラインの設定"
    } else {
        "スライサーの設定"
    });
    let caption = f.text("見出し:", &s.caption);
    let show = f.check("見出しを出す", s.show_caption);
    let time = s.time.is_some();
    let old = s.style.replace("TimeSlicerStyle", "SlicerStyle");
    let at = LOOKS.iter().position(|l| l.0 == old).unwrap_or(0);
    let look = f.choice("見た目:", &LOOKS.map(|l| l.1), at);
    let cols = (!time).then(|| f.text("列の数:", &s.cols.to_string()));
    let row = (!time).then(|| {
        let pt = s.row / yy_sheet::geom::PT;
        f.text("項目の高さ（ポイント）:", &format!("{pt:.1}"))
    });
    let Some(a) = f.show(frame, &|a| {
        if let Some(c) = cols {
            match a.number(c, "列の数")? {
                Some(n) if (1.0..=100.0).contains(&n) => {}
                _ => return Err("列の数は 1 から 100 までです。".into()),
            }
        }
        if let Some(r) = row {
            match a.number(r, "項目の高さ")? {
                Some(n) if (8.0..=400.0).contains(&n) => {}
                _ => return Err("項目の高さは 8 から 400 までです。".into()),
            }
        }
        Ok(())
    }) else {
        return;
    };
    let mut set: Vec<(&str, String)> = vec![("caption", a.text(caption).to_owned())];
    let on = a.on(show);
    set.push((
        if time { "showHeader" } else { "showCaption" },
        if on { String::new() } else { "0".into() },
    ));
    let name = LOOKS[a.pick(look)].0;
    if a.pick(look) != at || !s.style.is_empty() {
        let name = if time {
            name.replace("SlicerStyle", "TimeSlicerStyle")
        } else {
            name.to_owned()
        };
        set.push(("style", name));
    }
    let num = |k: Option<usize>| k.and_then(|k| a.number(k, "").ok().flatten());
    if let Some(n) = num(cols) {
        set.push((
            "columnCount",
            if n > 1.0 {
                format!("{n:.0}")
            } else {
                String::new()
            },
        ));
    }
    if let Some(n) = num(row) {
        set.push(("rowHeight", format!("{:.0}", n * yy_sheet::geom::PT)));
    }
    with(|x| {
        let sheet = x.sheet;
        let _ = x.doc.edit(|b, _| {
            b.slicer_set(sheet, &s.name, &set);
            Ok(())
        });
        x.charts.forget();
        x.after_edit();
    });
}

fn connect() {
    let Some((frame, s, list, names)) = with(|a| {
        let (_, s) = a.picked_slicer()?;
        let list = a.doc.book.slicer_links(&s);
        let b = &a.doc.book;
        let names: Vec<(String, bool)> = list
            .iter()
            .map(|((i, k), on)| {
                let s = &b.sheets[*i];
                (format!("{} （{}）", s.extra.pivots[*k].name, s.name), *on)
            })
            .collect();
        Some((a.frame, s, list, names))
    })
    .flatten() else {
        return;
    };
    if list.is_empty() {
        info_box(
            frame,
            "テーブルのスライサーは、作ったテーブルだけにつながります。",
        );
        return;
    }
    let mut f = Form::new("つなぐピボットテーブル");
    let k = f.checks("", names, 10);
    f.note(
        "同じもとの範囲を使うピボットテーブルを、まとめて絞り込めます。",
        1,
    );
    let Some(a) = f.show(frame, &|a| {
        if a.picks(k).is_empty() {
            Err("1 つ以上選んでください。".into())
        } else {
            Ok(())
        }
    }) else {
        return;
    };
    let to: Vec<(usize, usize)> = a.picks(k).iter().map(|i| list[*i].0).collect();
    with(|x| x.pivot_run(&|b, ctx, _| b.slicer_connect(ctx, &s, &to)));
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_SLICER => insert(false),
        ID_TIMELINE => insert(true),
        ID_SETTINGS => settings(),
        ID_CLEAR => drop(with(|a| {
            if let Some((_, s)) = a.picked_slicer() {
                a.slicer_clear(&s);
            }
        })),
        ID_CONNECT => connect(),
        _ => return false,
    }
    true
}
