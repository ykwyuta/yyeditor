//! 手書きの線（ペン・蛍光ペン・消しゴム）。

use yy_sheet::geom::PT;
use yy_sheet::shape::Sort;
use yy_sheet::shape::ink::{self, Stroke};
use yy_sheet::shape::layout::Item as Drawn;

use super::form::Form;
use super::frame::Frame;
use super::shapeui::Item;
use super::*;

const ID_PEN: u16 = 871;
const ID_MARKER: u16 = 872;
const ID_ERASER: u16 = 873;
const ID_SETUP: u16 = 874;
pub(super) const ID_LAST: u16 = ID_SETUP;

pub(super) const MENU: [(u16, &str); 4] = [
    (ID_PEN, "ペン(&P)"),
    (ID_MARKER, "蛍光ペン(&M)"),
    (ID_ERASER, "消しゴム（線ごとに消す）(&E)"),
    (ID_SETUP, "ペンの色と太さ(&S)..."),
];

/// 作ろうとしている図の番号のうち、手書きのもの。
const DRAFT: usize = 2000;
/// 消しゴムの半径（DIP）。
const ERASER: f32 = 5.0;

/// ペンの設定（色・太さ）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Pens {
    pen: (u32, f64),
    marker: (u32, f64),
}

impl Default for Pens {
    fn default() -> Pens {
        Pens {
            pen: (0xE7_1224, 1.5),
            marker: (0xFF_FC00, 12.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tool {
    Pen,
    Marker,
    Eraser,
}

impl App {
    fn ink_tool(&self) -> Option<Tool> {
        match self.charts.draft?.checked_sub(DRAFT)? {
            0 => Some(Tool::Pen),
            1 => Some(Tool::Marker),
            2 => Some(Tool::Eraser),
            _ => None,
        }
    }

    /// 手書きの途中か。
    pub(super) fn inking(&self) -> bool {
        self.ink_tool().is_some()
    }

    fn ink_style(&self, t: Tool) -> (u32, f64) {
        match t {
            Tool::Marker => self.charts.pens.marker,
            _ => self.charts.pens.pen,
        }
    }

    /// 引いている途中の線（格子に描くもの）。
    pub(super) fn ink_shown(&self) -> Option<Drawn> {
        let t = self.ink_tool().filter(|t| *t != Tool::Eraser)?;
        let (color, width) = self.ink_style(t);
        let mut points = self.charts.track.clone();
        if let [p] = points[..] {
            let r = width as f32 * self.painter.point() / 2.0;
            points = vec![(p.0 - r, p.1), (p.0 + r, p.1)];
        }
        (points.len() > 1).then(|| Drawn::Line {
            points,
            closed: false,
            width: width as f32 * self.painter.point(),
            color,
            alpha: if t == Tool::Marker { 0.5 } else { 1.0 },
            dash: yy_sheet::shape::Dash::Solid,
        })
    }

    /// ボタンを離した。線を作るか、触れた線を消す。道具はそのまま使い続ける。
    pub(super) fn ink_drop(&mut self) {
        let track = std::mem::take(&mut self.charts.track);
        let Some(t) = self.ink_tool().filter(|_| !track.is_empty()) else {
            return;
        };
        self.invalidate();
        if t == Tool::Eraser {
            self.ink_erase(&track);
            return;
        }
        let emu = PT / f64::from(self.painter.point());
        let (color, width) = self.ink_style(t);
        let stroke = Stroke {
            color,
            width,
            marker: t == Tool::Marker,
            points: track
                .iter()
                .map(|p| (f64::from(p.0) * emu, f64::from(p.1) * emu))
                .collect(),
        };
        let Some((o, b)) = ink::create(vec![stroke], &self.look()) else {
            return;
        };
        let d = |v: f64| (v / emu) as f32;
        let f = Frame {
            c: (d(b.0 + b.2 / 2.0), d(b.1 + b.3 / 2.0)),
            w: d(b.2),
            h: d(b.3),
            ..Frame::default()
        };
        if self.add_items(vec![(Item::Shape(Box::new(o)), f)], "線を作れ", &[]) {
            // 続けて描けるように、選ばない
            self.charts.selected.clear();
        }
    }

    fn ink_erase(&mut self, track: &[(f32, f32)]) {
        let shapes = self.sheet().shapes.clone();
        let look = self.look();
        // 新しい線と、その枠（線がなくなれば `None`）
        let mut new = Vec::new();
        let mut count = 0;
        for (i, o) in shapes.iter().enumerate() {
            if o.sort() != Sort::Ink {
                continue;
            }
            let (l, t, r, e) = self.frame_of(super::chartui::Pick::Shape(i)).bounds();
            let far = track.iter().all(|p| p.0 < l - ERASER)
                || track.iter().all(|p| p.0 > r + ERASER)
                || track.iter().all(|p| p.1 < t - ERASER)
                || track.iter().all(|p| p.1 > e + ERASER);
            if far {
                continue;
            }
            let Some((list, size)) = ink::strokes(o) else {
                continue;
            };
            let (kx, ky) = (
                size.0 / f64::from((r - l).max(0.1)),
                size.1 / f64::from((e - t).max(0.1)),
            );
            let own: Vec<(f64, f64)> = track
                .iter()
                .map(|p| (f64::from(p.0 - l) * kx, f64::from(p.1 - t) * ky))
                .collect();
            let all = list.len();
            let left: Vec<Stroke> = (list.into_iter())
                .filter(|s| !s.touched(&own, f64::from(ERASER) * kx.max(ky)))
                .collect();
            if left.len() == all {
                continue;
            }
            count += all - left.len();
            let mut o = o.clone();
            let at = ink::set(&mut o, left, &look).map(|b| {
                let x = |v: f64| l + (v / kx) as f32;
                let y = |v: f64| t + (v / ky) as f32;
                self.corners_at((x(b.0), y(b.1), x(b.0 + b.2), y(b.1 + b.3)))
            });
            if let Some(at) = at {
                (o.from, o.to) = at;
                new.push((i, Some(o)));
            } else {
                new.push((i, None));
            }
        }
        if new.is_empty() {
            return;
        }
        self.charts.selected.clear();
        self.objects_edit("線を消せ", |s| {
            let list = Arc::make_mut(&mut s.shapes);
            for (i, o) in new.into_iter().rev() {
                match o {
                    Some(o) => list[i] = o,
                    None => drop(list.remove(i)),
                }
            }
        });
        set_status(&format!(
            "線を {count} 本消しました（Esc で消しゴムをやめる）"
        ));
    }
}

fn setup() {
    let Some((frame, now)) = with(|a| (a.frame, a.charts.pens)) else {
        return;
    };
    let mut f = Form::new("ペンの色と太さ");
    let pc = f.color("ペンの色(&P):", Some(now.pen.0), None);
    let pw = f.text("ペンの太さ（ポイント）(&W):", &now.pen.1.to_string());
    let mc = f.color("蛍光ペンの色(&M):", Some(now.marker.0), None);
    let mw = f.text("蛍光ペンの太さ（ポイント）(&H):", &now.marker.1.to_string());
    let width = |a: &super::form::Answers, i: usize| match a.number(i, "太さ")? {
        Some(v) if (0.25..=100.0).contains(&v) => Ok(v),
        _ => Err("太さは、0.25 から 100 までの数で入れてください。".to_owned()),
    };
    let check = |a: &super::form::Answers| width(a, pw).and(width(a, mw)).map(drop);
    let Some(a) = f.show(frame, &check) else {
        return;
    };
    let (Ok(p), Ok(m)) = (width(&a, pw), width(&a, mw)) else {
        return;
    };
    let hex = |i: usize, old: u32| a.color(i).unwrap_or(old);
    let pens = Pens {
        pen: (hex(pc, now.pen.0), p),
        marker: (hex(mc, now.marker.0), m),
    };
    with(|a| a.charts.pens = pens);
}

pub(super) fn command(id: u16) -> bool {
    let tool = match id {
        ID_PEN => 0,
        ID_MARKER => 1,
        ID_ERASER => 2,
        ID_SETUP => {
            setup();
            return true;
        }
        _ => return false,
    };
    with(|a| {
        a.end_edit(true);
        a.charts.selected.clear();
        a.charts.draft = Some(DRAFT + tool);
        a.invalidate();
    });
    set_status(match tool {
        2 => "消す線をなぞってください（続けて使えます。Esc でやめる）",
        _ => "線を引いてください（続けて引けます。Esc でやめる）",
    });
    true
}
