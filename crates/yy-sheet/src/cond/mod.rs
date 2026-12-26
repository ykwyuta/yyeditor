//! 条件付き書式。
//!
//! 規則は範囲で持ち、値を見るのは表示するセルだけにする（[`View`]）。範囲の全体を見る規則（上位・平均・
//! 重複・カラースケールなど）は、範囲を 1 回読んだまとめ（[`Stats`]）を使い回す。

use std::sync::Arc;

use yy_formula::Edit;

use crate::formula::Formula;
use crate::style::{Rect, Rgb, Style};

pub mod icons;
mod view;

pub use view::{BarOut, Out, Stats, View};

/// 1 つのシートに持つ規則の数・1 つの規則の範囲の数の上限。
pub const MAX_RULES: usize = 20_000;
pub const MAX_RANGES: usize = 100_000;

/// 比べ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
}

pub(crate) const OPS: [(Op, &str); 8] = [
    (Op::Between, "between"),
    (Op::NotBetween, "notBetween"),
    (Op::Equal, "equal"),
    (Op::NotEqual, "notEqual"),
    (Op::Greater, "greaterThan"),
    (Op::Less, "lessThan"),
    (Op::GreaterEqual, "greaterThanOrEqual"),
    (Op::LessEqual, "lessThanOrEqual"),
];

/// しきい値の決め方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    Min,
    Max,
    /// 自動（0 と最小値の小さいほう・0 と最大値の大きいほう）
    AutoMin,
    AutoMax,
    Num,
    Percent,
    Percentile,
    Formula,
}

pub(crate) const LIMITS: [(LimitKind, &str); 8] = [
    (LimitKind::Min, "min"),
    (LimitKind::Max, "max"),
    (LimitKind::AutoMin, "autoMin"),
    (LimitKind::AutoMax, "autoMax"),
    (LimitKind::Num, "num"),
    (LimitKind::Percent, "percent"),
    (LimitKind::Percentile, "percentile"),
    (LimitKind::Formula, "formula"),
];

/// しきい値。
#[derive(Clone, Debug)]
pub struct Limit {
    pub kind: LimitKind,
    pub value: Option<Formula>,
    /// アイコン: しきい値と等しいものを含むか
    pub or_equal: bool,
}

impl Limit {
    pub fn new(kind: LimitKind, value: Option<f64>) -> Limit {
        Limit {
            kind,
            value: value.map(|v| Formula::from_expr(yy_formula::Expr::Num(v))),
            or_equal: true,
        }
    }
}

/// データバーの向き。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Context,
    LeftToRight,
    RightToLeft,
}

/// データバーの軸の位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    #[default]
    Auto,
    Middle,
    None,
}

/// データバー。
#[derive(Clone, Debug)]
pub struct Bar {
    pub min: Limit,
    pub max: Limit,
    pub color: Rgb,
    pub show_value: bool,
    /// バーの長さの下限・上限（セルの幅の %）
    pub length: (u32, u32),
    pub gradient: bool,
    pub border: Option<Rgb>,
    /// 負の値の色・枠の色（`None` は正の値と同じ）
    pub negative: Option<Rgb>,
    pub negative_border: Option<Rgb>,
    pub axis: Axis,
    pub axis_color: Rgb,
    pub direction: Direction,
    /// Excel 2010 以降の設定を持つ
    pub modern: bool,
}

/// アイコン（種類の番号・何番目か）。
pub type Icon = (icons::Set, u8);

/// アイコンセット。
#[derive(Clone, Debug)]
pub struct Icons {
    pub set: icons::Set,
    pub limits: Vec<Limit>,
    pub reverse: bool,
    pub show_value: bool,
    /// アイコンを 1 つずつ選んだもの（`None` はアイコンなし）
    pub custom: Option<Vec<Option<Icon>>>,
}

/// ファイルに書き戻す、規則の種類の名前（計算は式でする）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub kind: Arc<str>,
    pub operator: Option<Arc<str>>,
    pub text: Option<Arc<str>>,
    pub period: Option<Arc<str>>,
}

/// 規則の種類。
#[derive(Clone, Debug)]
pub enum Kind {
    /// セルの値
    Cell(Op, Formula, Option<Formula>),
    /// 式（文字列・空白・エラー・期間の規則も、ファイルにある式で計算する）
    Formula(Formula, Option<Label>),
    /// 上位・下位
    Top {
        rank: u32,
        percent: bool,
        bottom: bool,
    },
    /// 平均より上・下
    Average {
        below: bool,
        equal: bool,
        std_dev: u32,
    },
    Duplicate,
    Unique,
    Scale(Vec<(Limit, Rgb)>),
    Bar(Box<Bar>),
    Icons(Box<Icons>),
}

/// 規則。シートの中では優先順に並べる。
#[derive(Clone, Debug)]
pub struct Rule {
    /// 範囲（絞り込み・並べ替えをしないときの格子の行）。式は、すべての範囲を囲む長方形の左上のセルから
    /// 見たもの
    pub ranges: Vec<Rect>,
    pub stop: bool,
    /// 付ける書式（`Scale`・`Bar`・`Icons` では使わない）
    pub style: Style,
    pub kind: Kind,
}

impl Rule {
    /// 式の基準のセル。
    pub fn origin(&self) -> (u64, u32) {
        origin_of(&self.ranges)
    }

    pub fn contains(&self, row: u64, col: u32) -> bool {
        self.ranges.iter().any(|r| r.contains(row, col))
    }

    /// 規則の中の式。
    pub(crate) fn formulas_mut(&mut self) -> Vec<&mut Formula> {
        match &mut self.kind {
            Kind::Cell(_, a, b) => std::iter::once(a).chain(b).collect(),
            Kind::Formula(f, _) => vec![f],
            Kind::Scale(l) => l.iter_mut().filter_map(|l| l.0.value.as_mut()).collect(),
            Kind::Bar(b) => [&mut b.min, &mut b.max]
                .into_iter()
                .filter_map(|l| l.value.as_mut())
                .collect(),
            Kind::Icons(i) => i
                .limits
                .iter_mut()
                .filter_map(|l| l.value.as_mut())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// 行・列の挿入と削除に範囲を合わせる。範囲がなくなったら `false`。
    ///
    /// 式の基準が動くので、先に基準を新しい左上のセルに移してから、残りの参照を付け替える。
    pub(crate) fn shift(&mut self, edit: Edit) -> bool {
        let mut ranges = std::mem::take(&mut self.ranges);
        let keep = shift_area(&mut ranges, self.formulas_mut(), edit);
        self.ranges = ranges;
        keep
    }
}

/// 範囲の左上（式の基準のセル）。
pub(crate) fn origin_of(ranges: &[Rect]) -> (u64, u32) {
    let top = ranges.iter().map(|r| r.top).min().unwrap_or(0);
    let left = ranges.iter().map(|r| r.left).min().unwrap_or(0);
    (top, left)
}

impl Rule {
    /// `rect` を範囲から除く。残らなければ `false`。
    pub fn cut(&mut self, rect: &Rect) -> bool {
        let mut ranges = std::mem::take(&mut self.ranges);
        let keep = cut_area(&mut ranges, self.formulas_mut(), rect);
        self.ranges = ranges;
        keep
    }
}

/// 基準のセルが動いた分、式の相対参照をずらす。
fn rebase(old: (u64, u32), new: (u64, u32), formulas: Vec<&mut Formula>) {
    let (dr, dc) = (
        new.0 as i64 - old.0 as i64,
        i64::from(new.1) - i64::from(old.1),
    );
    if (dr, dc) != (0, 0) {
        for f in formulas {
            *f = Formula::from_expr(shift_wrapped(&f.expr, dr, dc));
        }
    }
}

/// 行・列の挿入と削除に、範囲と（左上を基準とする）式を合わせる。残らなければ `false`。
pub(crate) fn shift_area(ranges: &mut Vec<Rect>, formulas: Vec<&mut Formula>, edit: Edit) -> bool {
    let old = origin_of(ranges);
    // 残る範囲の、編集の前の左上
    let (mut kept, mut before) = (Vec::new(), Vec::new());
    for r in ranges.iter() {
        if let Some(n) = r.shifted(edit) {
            kept.push(n);
            before.push(survivor(r, edit));
        }
    }
    *ranges = kept;
    if ranges.is_empty() {
        return false;
    }
    rebase(old, origin_of(&before), formulas);
    true
}

/// `rect` を範囲から除き、（左上を基準とする）式を合わせる。残らなければ `false`。
pub(crate) fn cut_area(ranges: &mut Vec<Rect>, formulas: Vec<&mut Formula>, rect: &Rect) -> bool {
    let old = origin_of(ranges);
    *ranges = ranges.iter().flat_map(|r| subtract(r, rect)).collect();
    if ranges.is_empty() {
        return false;
    }
    rebase(old, origin_of(ranges), formulas);
    true
}

/// `r` のうち、削除で消えない部分（挿入ならそのまま）。
fn survivor(r: &Rect, edit: Edit) -> Rect {
    let mut r = *r;
    match edit {
        Edit::DeleteRows(at, n) if r.top >= at && r.top < at + n => r.top = at + n,
        Edit::DeleteCols(at, n) if r.left >= at && r.left < at + n => r.left = at + n,
        _ => {}
    }
    r
}

/// `r` から `cut` を除いた残り。
pub(crate) fn subtract(r: &Rect, cut: &Rect) -> Vec<Rect> {
    if !r.intersects(cut) {
        return vec![*r];
    }
    let mut out = Vec::new();
    if r.top < cut.top {
        out.push(Rect::new(r.top, r.left, cut.top - 1, r.right));
    }
    if r.bottom > cut.bottom {
        out.push(Rect::new(cut.bottom + 1, r.left, r.bottom, r.right));
    }
    let (top, bottom) = (r.top.max(cut.top), r.bottom.min(cut.bottom));
    if r.left < cut.left {
        out.push(Rect::new(top, r.left, bottom, cut.left - 1));
    }
    if r.right > cut.right {
        out.push(Rect::new(top, cut.right + 1, bottom, r.right));
    }
    out
}

/// 相対参照をずらす。シートの端を越えた参照は、反対の端から続く（Excel の条件付き書式と同じ）。
pub(crate) fn shift_wrapped(e: &yy_formula::Expr, dr: i64, dc: i64) -> yy_formula::Expr {
    use yy_formula::{AreaKind, Expr};
    const ROWS: i64 = crate::xlsx::MAX_ROWS as i64;
    const COLS: i64 = crate::xlsx::MAX_COLS as i64;
    let f = |x: &Expr| Box::new(shift_wrapped(x, dr, dc));
    match e {
        Expr::Ref(r) => {
            let mut a = r.area;
            let row = |v: u64, abs: bool| {
                if abs || a.kind == AreaKind::Cols {
                    v
                } else {
                    (v as i64 + dr).rem_euclid(ROWS) as u64
                }
            };
            let col = |v: u32, abs: bool| {
                if abs || a.kind == AreaKind::Rows {
                    v
                } else {
                    (i64::from(v) + dc).rem_euclid(COLS) as u32
                }
            };
            let (r0, r1) = (row(a.r0, a.abs[0]), row(a.r1, a.abs[2]));
            let (c0, c1) = (col(a.c0, a.abs[1]), col(a.c1, a.abs[3]));
            (a.r0, a.r1, a.c0, a.c1) = (r0, r1, c0, c1);
            if a.r0 > a.r1 {
                std::mem::swap(&mut a.r0, &mut a.r1);
                a.abs.swap(0, 2);
            }
            if a.c0 > a.c1 {
                std::mem::swap(&mut a.c0, &mut a.c1);
                a.abs.swap(1, 3);
            }
            Expr::Ref(yy_formula::Ref {
                sheet: r.sheet.clone(),
                area: a,
            })
        }
        Expr::Neg(x) => Expr::Neg(f(x)),
        Expr::Plus(x) => Expr::Plus(f(x)),
        Expr::Percent(x) => Expr::Percent(f(x)),
        Expr::Paren(x) => Expr::Paren(f(x)),
        Expr::At(x) => Expr::At(f(x)),
        Expr::Bin(op, l, r) => Expr::Bin(*op, f(l), f(r)),
        Expr::Call(func, args) => Expr::Call(
            func.clone(),
            args.iter().map(|x| shift_wrapped(x, dr, dc)).collect(),
        ),
        e => e.clone(),
    }
}

/// 文字列・空白・エラー・期間の規則の式（ファイルに式がないとき・新しく作るとき）。`cell` は基準のセル。
pub fn label_formula(l: &Label, cell: &str) -> Option<String> {
    let text = l.text.as_deref().unwrap_or("");
    let quoted = text.replace('"', "\"\"");
    let n = text.encode_utf16().count();
    Some(match &*l.kind {
        "containsText" => format!("NOT(ISERROR(SEARCH(\"{quoted}\",{cell})))"),
        "notContainsText" => format!("ISERROR(SEARCH(\"{quoted}\",{cell}))"),
        "beginsWith" => format!("LEFT({cell},{n})=\"{quoted}\""),
        "endsWith" => format!("RIGHT({cell},{n})=\"{quoted}\""),
        "containsBlanks" => format!("LEN(TRIM({cell}))=0"),
        "notContainsBlanks" => format!("LEN(TRIM({cell}))>0"),
        "containsErrors" => format!("ISERROR({cell})"),
        "notContainsErrors" => format!("NOT(ISERROR({cell}))"),
        "timePeriod" => {
            let day = format!("ROUNDDOWN({cell},0)");
            let month = |n: i32| {
                format!(
                    "AND(MONTH({cell})=MONTH(EDATE(TODAY(),0+{n})),YEAR({cell})=YEAR(EDATE(TODAY(),0+{n})))"
                )
            };
            match l.period.as_deref()? {
                "today" => format!("FLOOR({cell},1)=TODAY()"),
                "yesterday" => format!("FLOOR({cell},1)=TODAY()-1"),
                "tomorrow" => format!("FLOOR({cell},1)=TODAY()+1"),
                "last7Days" => {
                    format!("AND(TODAY()-FLOOR({cell},1)<=6,FLOOR({cell},1)<=TODAY())")
                }
                "thisWeek" => format!(
                    "AND(TODAY()-{day}<=WEEKDAY(TODAY())-1,{day}-TODAY()<=7-WEEKDAY(TODAY()))"
                ),
                "lastWeek" => {
                    format!("AND(TODAY()-{day}>=WEEKDAY(TODAY()),TODAY()-{day}<WEEKDAY(TODAY())+7)")
                }
                "nextWeek" => format!(
                    "AND({day}-TODAY()>7-WEEKDAY(TODAY()),{day}-TODAY()<15-WEEKDAY(TODAY()))"
                ),
                "thisMonth" => {
                    format!("AND(MONTH({cell})=MONTH(TODAY()),YEAR({cell})=YEAR(TODAY()))")
                }
                "lastMonth" => month(-1).replace("0+-1", "0-1"),
                "nextMonth" => month(1),
                _ => return None,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
