//! フォームのコントロールの操作（クリック・つまみ・一覧）。

use windows::Win32::Graphics::Gdi::ClientToScreen;

use yy_sheet::controls::{Hit, Kind, Props};
use yy_sheet::shape::Sort;

use super::chartui::{How, Moving, Pick};
use super::form::Form;
use super::*;

impl App {
    fn props(&self, i: usize) -> Option<Props> {
        let o = self.sheet().shapes.get(i)?;
        self.doc.book.control_props(&self.ctx, self.sheet, o)
    }

    /// クリックで値の変わるコントロールか。
    pub(super) fn is_control(&self, i: usize) -> bool {
        matches!(self.sheet().shapes[i].sort(), Sort::Control(_))
            && self.props(i).is_some_and(|p| {
                !matches!(p.kind, Kind::Ole | Kind::Label | Kind::Group | Kind::Other)
            })
    }

    /// コントロールを押した（値の変わらないものなら `false` で、図として選ぶ）。
    pub(super) fn control_press(&mut self, i: usize, at: (f32, f32)) -> bool {
        if !self.is_control(i) {
            return false;
        }
        let Some(p) = self.props(i) else { return false };
        let f = self.frame_of(Pick::Shape(i));
        let b = f.bounds();
        let count = match p.kind {
            Kind::List(_) => self.doc.book.control_list(&self.ctx, self.sheet, &p).len(),
            _ => 0,
        };
        self.charts.selected.clear();
        let zoom = self.painter.point();
        match p.press((at.0 - b.0, at.1 - b.1), (f.w, f.h), zoom, count) {
            Hit::Nothing => {
                if p.kind == Kind::Button {
                    set_status(
                        "ボタンのマクロは実行できません（動かす・消すには、Ctrl を押しながらクリックして選びます）",
                    );
                }
            }
            Hit::Value(v) => self.control_set(i, v),
            Hit::Top(t) => {
                let sheet = self.sheet;
                let _ = self.doc.edit(|b, _| {
                    b.set_control_top(sheet, i, t);
                    Ok(())
                });
                self.after_edit();
            }
            Hit::Thumb => {
                self.charts.thumb = Some((i, p.value, p.value));
                self.drag = Some(Drag::Chart(Moving::of(How::Thumb, at)));
            }
            Hit::Open => self.charts.open = Some(i),
        }
        self.invalidate();
        true
    }

    pub(super) fn thumb_drag(&mut self, d: (f32, f32)) {
        let Some((i, from, _)) = self.charts.thumb else {
            return;
        };
        let Some(p) = self.props(i) else { return };
        let f = self.frame_of(Pick::Shape(i));
        // 今の値からではなく、つかんだときの値から動かす
        let p = Props { value: from, ..p };
        let now = p.dragged(from, d, (f.w, f.h), self.painter.point());
        self.charts.thumb = Some((i, from, now));
        self.charts.items.remove(&i);
        set_status(&format!("値: {now}"));
    }

    pub(super) fn thumb_drop(&mut self) {
        let Some((i, from, now)) = self.charts.thumb.take() else {
            return;
        };
        self.charts.items.remove(&i);
        if from != now {
            self.control_set(i, now);
        }
        self.invalidate();
    }

    fn control_set(&mut self, i: usize, value: i64) {
        let Some(p) = self.props(i) else { return };
        let sheet = self.sheet;
        if let Some((s, r, c)) = self.doc.book.linked_cell(sheet, &p) {
            if s == sheet && self.locked((r, c, r, c)) {
                return;
            }
            if s != sheet
                && self.doc.book.sheets[s]
                    .extra
                    .protect
                    .as_ref()
                    .is_some_and(|p| p.on)
            {
                set_status("値を入れるセルのあるシートが保護されています");
                return;
            }
        }
        let r = self.doc.edit(|b, ctx| b.set_control(ctx, sheet, i, value));
        if let Err(e) = r {
            error_box(self.frame, &format!("値を変えられませんでした: {e}"));
        }
        self.after_edit();
    }
}

/// 押したコントロールの一覧を開く。
pub(super) fn open_list() {
    let Some((grid, frame, i, at, list, now)) = with(|a| {
        let i = a.charts.open.take()?;
        let p = a.props(i)?;
        let b = a.frame_of(Pick::Shape(i)).bounds();
        let mut at = POINT {
            x: a.painter.to_px(b.0),
            y: a.painter.to_px(b.3),
        };
        unsafe {
            let _ = ClientToScreen(a.grid, &mut at);
        }
        let list = a.doc.book.control_list(&a.ctx, a.sheet, &p);
        Some((a.grid, a.frame, i, at, list, p.value))
    })
    .flatten() else {
        return;
    };
    if list.is_empty() {
        set_status("選べる項目がありません");
        return;
    }
    let chosen = if list.len() > 60 {
        let mut f = Form::new("一覧から選ぶ");
        let k = f.list("", &list, usize::try_from(now - 1).unwrap_or(0), 20);
        f.show(frame, &|_| Ok(())).map(|a| a.pick(k) as i64 + 1)
    } else {
        cellui::menu_of(grid, at, &list, usize::try_from(now - 1).ok()).map(|i| i as i64 + 1)
    };
    if let Some(v) = chosen {
        with(|a| a.control_set(i, v));
    }
}
