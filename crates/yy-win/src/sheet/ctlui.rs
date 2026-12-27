//! フォームのコントロールの操作（クリック・つまみ・一覧）。

use windows::Win32::Graphics::Gdi::ClientToScreen;

use yy_sheet::controls::{Hit, Kind, Props};
use yy_sheet::ctlmake::Setup;
use yy_sheet::shape::Sort;

use super::chartui::{How, Moving, Pick};
use super::form::Form;
use super::frame::Frame;
use super::*;

pub(super) const ID_NEW: u16 = 860;
pub(super) const ID_SETUP: u16 = 869;

/// 作れる部品。
pub(super) const KINDS: [(Kind, &str); 9] = [
    (Kind::Button, "ボタン(&B)"),
    (Kind::Check, "チェック ボックス(&C)"),
    (Kind::Radio, "オプション ボタン(&O)"),
    (Kind::List(true), "コンボ ボックス(&D)"),
    (Kind::List(false), "リスト ボックス(&L)"),
    (Kind::Spin, "スピン ボタン(&S)"),
    (Kind::Scroll, "スクロール バー(&R)"),
    (Kind::Group, "グループ ボックス(&G)"),
    (Kind::Label, "ラベル(&A)"),
];

/// 作ろうとしている部品の番号の始まり（図形の種類の番号の後）。
pub(super) const DRAFT: usize = 1000;

pub(super) fn kind(draft: usize) -> Option<Kind> {
    Some(KINDS.get(draft.checked_sub(DRAFT)?)?.0)
}

fn title(k: Kind) -> String {
    let name = KINDS.iter().find(|x| x.0 == k).map_or("部品", |x| x.1);
    name.split('(').next().unwrap_or(name).to_owned()
}

/// 部品の設定。
pub(super) fn setup() {
    let Some((frame, i, kind, old)) = with(|a| {
        let i = a.picked_part()?;
        let o = &a.sheet().shapes[i];
        let (k, s) = a.doc.book.control_setup(&a.ctx, a.sheet, o)?;
        Some((a.frame, i, k, s))
    })
    .flatten() else {
        return;
    };
    let mut f = Form::new(&format!("{}の設定", title(kind)));
    let text = old.text.as_ref().map(|t| f.text("文字(&T):", t));
    let list = matches!(kind, Kind::List(_));
    let range = list.then(|| f.text("一覧にするセルの範囲(&I):", &old.range));
    let number = matches!(kind, Kind::Spin | Kind::Scroll);
    let nums = number.then(|| {
        [
            ("最小値(&N):", old.min),
            ("最大値(&X):", old.max),
            ("矢印で変わる量(&S):", old.step),
            ("間を押して変わる量(&G):", old.page),
        ]
        .map(|(t, v)| f.text(t, &v.to_string()))
    });
    let wide = (kind == Kind::Scroll).then(|| f.check("横向き(&H)", old.wide));
    let linked = list || number || matches!(kind, Kind::Check | Kind::Radio);
    let link = linked.then(|| f.text("値を入れるセル(&L):", &old.link));
    match kind {
        Kind::Check => f.note("値は TRUE・FALSE で入ります。", 1),
        Kind::Radio => f.note(
            "選んだものの番号（1 から）が入ります。同じグループ ボックスの中（なければシート全体）のボタンで、このセルを共有します。",
            2,
        ),
        Kind::List(_) => f.note("選んだ項目の番号（1 から）が入ります。範囲・セルは A1:A5、Sheet2!A1 のように書きます。", 2),
        Kind::Button => f.note("マクロは登録できません（元からあるものは、保存しても残ります）。", 1),
        _ => {}
    }
    let read = |a: &super::form::Answers| -> std::result::Result<Setup, String> {
        let mut new = old.clone();
        if let Some(i) = text {
            new.text = Some(a.text(i).to_owned());
        }
        let cell = |i: Option<usize>, one: bool| -> std::result::Result<String, String> {
            i.map_or(Ok(String::new()), |i| reference(a.text(i), one))
        };
        new.link = cell(link, true)?;
        new.range = cell(range, false)?;
        if let Some(n) = nums {
            let get = |i: usize, name: &str, (lo, hi): (i64, i64)| {
                let v = a.number(n[i], name)?.unwrap_or(lo as f64);
                if v.fract() != 0.0 || v < lo as f64 || v > hi as f64 {
                    return Err(format!(
                        "{name}は、{lo} から {hi} までの整数で入れてください。"
                    ));
                }
                Ok(v as i64)
            };
            new.min = get(0, "最小値", (0, 30_000))?;
            new.max = get(1, "最大値", (0, 30_000))?;
            new.step = get(2, "矢印で変わる量", (1, 30_000))?;
            new.page = get(3, "間を押して変わる量", (1, 30_000))?;
            if new.max < new.min {
                return Err("最大値は、最小値以上にしてください。".into());
            }
        }
        if let Some(i) = wide {
            new.wide = a.on(i);
        }
        Ok(new)
    };
    let Some(a) = f.show(frame, &|a| read(a).map(drop)) else {
        return;
    };
    let Ok(new) = read(&a) else { return };
    with(|a| {
        let (sheet, look) = (a.sheet, a.look());
        let r = a.doc.edit(|b, ctx| {
            b.set_control_setup(ctx, sheet, i, &new, &look);
            Ok(())
        });
        if let Err(e) = r {
            error_box(a.frame, &format!("設定を変えられませんでした: {e}"));
        }
        a.charts.forget();
        a.after_edit();
    });
}

/// セル（`one`）・範囲の参照を、Excel の書き方（`$A$1`）にする。空ならそのまま。
fn reference(text: &str, one: bool) -> std::result::Result<String, String> {
    let t = text.trim().trim_start_matches('=');
    if t.is_empty() {
        return Ok(String::new());
    }
    let what = if one { "セル" } else { "範囲" };
    let bad = || format!("「{t}」は{what}ではありません。");
    match yy_formula::parse(&format!("={t}")).map_err(|_| bad())? {
        yy_formula::Expr::Ref(mut r) => {
            let a = r.area;
            if r.sheet.as_ref().is_some_and(|s| s.contains('['))
                || one && (a.r0, a.c0) != (a.r1, a.c1)
            {
                return Err(bad());
            }
            r.area.abs = [true; 4];
            let t = yy_formula::formula_text(&yy_formula::Expr::Ref(r));
            Ok(t.trim_start_matches('=').to_owned())
        }
        // 範囲の名前
        yy_formula::Expr::Name(..) if !one => Ok(t.to_owned()),
        _ => Err(bad()),
    }
}

impl App {
    /// 選んでいる、設定を変えられる部品。
    pub(super) fn picked_part(&self) -> Option<usize> {
        let [Pick::Shape(i)] = self.picked()[..] else {
            return None;
        };
        let k = self.props(i)?.kind;
        KINDS.iter().any(|x| x.0 == k).then_some(i)
    }

    /// 引いた枠に部品を作る。
    pub(super) fn control_add(&mut self, k: Kind, f: Frame) {
        if self.sheet().shapes.len() >= yy_sheet::shape::MAX_OBJECTS {
            set_status("これ以上は図形を置けません");
            return;
        }
        let at = self.corners(&f.shifted(self.inside(&[f])));
        let (sheet, look) = (self.sheet, self.look());
        let mut made = None;
        let r = self.doc.edit(|b, _| {
            made = b.add_control(sheet, k, at, &look);
            Ok(())
        });
        if let Err(e) = r {
            error_box(self.frame, &format!("部品を作れませんでした: {e}"));
        }
        self.charts.selected = made.map(Pick::Shape).into_iter().collect();
        self.after_edit();
        set_status(&format!(
            "{}を作りました（右クリックの「部品の設定」で、値を入れるセルなどを決めます。後で選ぶには、Ctrl を押しながらクリック）",
            title(k)
        ));
    }

    pub(super) fn props(&self, i: usize) -> Option<Props> {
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
