//! 名前ボックスでの移動と、キーボードでの入力の補助（オート SUM・日付と時刻）。

use yy_formula::{Area, AreaKind, Expr};

use super::paint::Range4;
use super::*;

impl App {
    /// 名前ボックスに出す文字。
    pub(super) fn place_name(&self) -> String {
        if let [p] = self.picked()[..] {
            return self.object_name(p);
        }
        let (t, l, b, r) = self.selection();
        if matches!(self.drag, Some(Drag::Select)) && !self.one_cell() {
            return format!("{}R × {}C", b - t + 1, r - l + 1);
        }
        let (r, c) = self.cur;
        format!(
            "{}{}",
            yy_sheet::col_name(c),
            self.sheet().source_row(r) + 1
        )
    }

    /// 名前ボックスに入力した所（`B5`・`A1:C3`・`Sheet2!A1`・`B:B`・名前・テーブル）へ移る。
    pub(super) fn go_to(&mut self, text: &str) -> bool {
        let text = text.trim().trim_start_matches('=');
        let Some((sheet, a)) = self.find_place(text) else {
            return false;
        };
        if sheet != self.sheet {
            self.switch_sheet(sheet);
            self.refresh_tabs();
        }
        self.chart_deselect();
        let (rows, cols) = self.sheet().extent();
        let row = |r: u64| self.grid_row(r);
        let (from, to, whole) = match a.kind {
            AreaKind::Cols => (
                (0, a.c0),
                (rows.max(1) - 1, a.c1.min(yy_formula::MAX_COL)),
                (true, false),
            ),
            AreaKind::Rows => ((row(a.r0), 0), (row(a.r1), cols.max(1) - 1), (false, true)),
            _ => (
                (row(a.r0), a.c0),
                (row(a.r1), a.c1.min(yy_formula::MAX_COL)),
                (false, false),
            ),
        };
        self.select(from, to);
        self.whole = whole;
        self.compute_layout();
        self.ensure_visible(from);
        self.update_scrollbars();
        self.sync_formula();
        self.invalidate();
        true
    }

    fn find_place(&self, text: &str) -> Option<(usize, Area)> {
        let book = &self.doc.book;
        let of = |e: &Expr| {
            let Expr::Ref(r) = e else { return None };
            let sheet = match &r.sheet {
                None => self.sheet,
                Some(n) => book
                    .sheets
                    .iter()
                    .position(|s| yy_formula::eq_text(&s.name, n))?,
            };
            Some((sheet, r.area))
        };
        if let Ok(e) = yy_formula::parse(&format!("={text}"))
            && let Some(at) = of(&e)
        {
            return Some(at);
        }
        if let Some(n) = yy_sheet::formula::find_name(book, self.sheet, text) {
            return of(&n.formula.expr);
        }
        let (i, t) = yy_sheet::tables::find_table(book, text)?;
        // 見出しと集計の行を除く（Excel と同じ）
        let t = &t.table;
        let (r0, r1) = t.data();
        Some((
            i,
            Area {
                r1,
                c1: t.c1(),
                kind: AreaKind::Range,
                ..Area::cell(r0, t.c0)
            },
        ))
    }

    /// シートの行に当たる、表示している行。
    fn grid_row(&self, src: u64) -> u64 {
        let s = self.sheet();
        if s.view.rows.is_none() {
            return src;
        }
        (0..s.extent().0)
            .find(|&r| s.source_row(r) == src)
            .unwrap_or(src)
    }

    /// 名前ボックスで Enter を押した。
    pub(super) fn name_enter(&mut self) {
        let text = window_text(self.name_box);
        if self.go_to(&text) {
            unsafe {
                let _ = SetFocus(Some(self.grid));
            }
            self.sync_formula();
            return;
        }
        set_status(&format!(
            "「{}」という場所・名前はありません（B5・A1:C3・Sheet2!A1 や、定義された名前・テーブルの名前を入力します）",
            text.trim()
        ));
        unsafe {
            SendMessageW(self.name_box, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    /// 名前ボックスから離れる。
    pub(super) fn name_leave(&mut self) {
        unsafe {
            let _ = SetFocus(Some(self.grid));
        }
        self.sync_formula();
    }

    // ---- 入力の補助 ------------------------------------------------------------------

    fn is_number(&self, r: u64, c: u32) -> bool {
        matches!(self.sheet().get(&self.ctx, r, c), Ok(Value::Number(_)))
    }

    /// セルの上（なければ左）に続く数値の範囲。
    fn sum_range(&self, (r, c): (u64, u32)) -> Option<Range4> {
        const FAR: u64 = 1_000_000;
        // 間に空のセルが 1 つあってもよい（見出しのすぐ下など）
        let up = |r: u64| r.checked_sub(1).filter(|&r| self.is_number(r, c));
        if let Some(b) = up(r) {
            let mut t = b;
            while let Some(n) = up(t).filter(|_| b - t < FAR) {
                t = n;
            }
            return Some((t, c, b, c));
        }
        let left = |c: u32| c.checked_sub(1).filter(|&c| self.is_number(r, c));
        let e = left(c)?;
        let mut l = e;
        while let Some(n) = left(l) {
            l = n;
        }
        Some((r, l, r, e))
    }

    /// オート SUM（Alt+Shift+=）。1 つのセルなら式を入れて確かめてもらい、範囲ならその下（右）に入れる。
    pub(super) fn auto_sum(&mut self) {
        self.end_edit(true);
        let name = |(t, l, b, r): Range4| {
            let kind = if (t, l) == (b, r) {
                AreaKind::Cell
            } else {
                AreaKind::Range
            };
            yy_formula::area_text(&Area {
                r1: b,
                c1: r,
                kind,
                ..Area::cell(t, l)
            })
        };
        if self.sheet().view.rows.is_some() {
            info_box(
                self.frame,
                "絞り込み・並べ替えの表示中は、合計の範囲を決められません。解除してから行ってください。",
            );
            return;
        }
        if self.one_cell() {
            let range = self.sum_range(self.cur).map(name).unwrap_or_default();
            self.begin_edit(Some(&format!("=SUM({range})")));
            if let Some(h) = self.editor.as_ref().map(|e| e.hwnd) {
                let end = 5 + range.encode_utf16().count();
                unsafe {
                    SendMessageW(h, EM_SETSEL, Some(WPARAM(5)), Some(LPARAM(end as isize)));
                }
            }
            set_status("合計する範囲を確かめて Enter を押してください（ドラッグで選び直せます）");
            return;
        }
        let (t, l, b, r) = self.selection();
        // 横 1 行なら右の、ほかは下の空いたセルへ
        let list: Vec<((u64, u32), Range4)> = if t == b {
            vec![((t, r + 1), (t, l, t, r))]
        } else {
            let last_empty =
                (l..=r).all(|c| matches!(self.sheet().get(&self.ctx, b, c), Ok(Value::Empty)));
            let (end, at) = if last_empty && b > t + 1 {
                (b - 1, b)
            } else {
                (b, b + 1)
            };
            (l..=r).map(|c| ((at, c), (t, c, end, c))).collect()
        };
        if list.len() > 1000 || list.iter().any(|x| x.0.1 > yy_formula::MAX_COL) {
            return;
        }
        for ((r, c), _) in &list {
            if !matches!(self.sheet().get(&self.ctx, *r, *c), Ok(Value::Empty)) {
                info_box(
                    self.frame,
                    "合計を入れるセル（選択範囲の下か右）に、すでに値があります。",
                );
                return;
            }
        }
        let sheet = self.sheet;
        let res = self.doc.edit(|bk, ctx| {
            for ((r, c), a) in &list {
                bk.sheets[sheet]
                    .set_formula(ctx, *r, *c, &format!("=SUM({})", name(*a)))
                    .map_err(std::io::Error::other)?;
            }
            Ok(())
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("入力できませんでした: {e}"));
        }
        self.after_edit();
    }

    /// 今日の日付・今の時刻を入力する（編集を始める）。
    pub(super) fn enter_now(&mut self, time: bool) {
        let n = now();
        let text = if time {
            format!("{}:{:02}", n.hour, n.minute)
        } else {
            format!("{}/{}/{}", n.year, n.month, n.day)
        };
        if let Some(h) = self.entry_target() {
            unsafe {
                let w = HSTRING::from(text);
                SendMessageW(
                    h,
                    EM_REPLACESEL,
                    Some(WPARAM(1)),
                    Some(LPARAM(w.as_ptr() as isize)),
                );
            }
        } else {
            self.begin_edit(Some(&text));
        }
    }
}
