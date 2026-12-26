//! セルの書式（15 章 11）。
//!
//! 5000 万行のセルに個別の書式を持たないよう、書式は**範囲で持つ**: 長方形の範囲（列全体・行全体を
//! 含む）と書式の差分の組を付けた順に重ね、後から付けたものが優先する。「書式のクリア」は範囲の書式を
//! 既定に戻す層として重ねる。
//!
//! 行は絞り込み・並べ替えをしないときの格子の行（[`crate::Sheet::source_row`]）で数える。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// 色（0xRRGGBB）。
pub type Rgb = u32;

/// 「色なし」（塗りつぶしなし・文字は自動の色）を明示する値。
pub const NO_COLOR: Rgb = u32::MAX;

/// 横の配置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HAlign {
    /// 値の種類で決める（数値は右、文字列は左）
    #[default]
    General,
    Left,
    Center,
    Right,
    /// セルの幅まで繰り返す
    Fill,
    /// 両端揃え（折り返す）
    Justify,
    /// 右の空のセルも含めた中央（選択範囲内で中央）
    Across,
    /// 均等割り付け
    Distributed,
}

/// 縦の配置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VAlign {
    Top,
    #[default]
    Center,
    Bottom,
    /// 両端揃え
    Justify,
    /// 均等割り付け
    Distributed,
}

/// 下線。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    /// 会計用（文字から離す）
    SingleLow,
    DoubleLow,
}

/// 上付き・下付きの文字。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Script {
    #[default]
    Base,
    Super,
    Sub,
}

/// 塗りつぶしの模様。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pattern {
    /// 網かけ（`.xlsx` の種類の名前と、線の色。地の色は塗りつぶしの色）
    Hatch(Arc<str>, Rgb),
    /// グラデーション
    Gradient(Arc<Gradient>),
    /// なし（下の層の模様を消す）
    Plain,
}

/// グラデーションの塗りつぶし。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    /// 線形なら角度（度。0 は左から右、90 は上から下）。中心から広がるものなら `None`
    pub angle: Option<f32>,
    /// 中心の範囲（左・右・上・下。0〜1）
    pub center: [f32; 4],
    /// （位置 0〜1, 色）
    pub stops: Vec<(f32, Rgb)>,
}

/// 斜めの罫線。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagonal {
    /// 左下から右上
    pub up: bool,
    /// 左上から右下
    pub down: bool,
    pub line: Line,
}

/// 書式の残りの項目（差分。`None` は下の層のまま）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct More {
    /// フォントの名前（空なら標準）
    pub font: Option<Arc<str>>,
    /// 文字の大きさ（ポイント。0 なら標準）
    pub size: Option<f32>,
    pub underline: Option<Underline>,
    pub strike: Option<bool>,
    pub script: Option<Script>,
    /// 縦の配置（なければシートの標準）
    pub valign: Option<VAlign>,
    pub wrap: Option<bool>,
    pub shrink: Option<bool>,
    pub indent: Option<u8>,
    /// 文字の向き（`.xlsx` の値。1〜90 は左回り、91〜180 は右回りの角度 + 90、255 は縦書き）
    pub rotation: Option<u8>,
    pub pattern: Option<Pattern>,
    pub diagonal: Option<Diagonal>,
    /// シートを保護したときに、書き換えられるか・式を隠すか
    pub unlocked: Option<bool>,
    pub hidden: Option<bool>,
}

impl More {
    pub fn is_empty(&self) -> bool {
        *self == More::default()
    }

    fn apply(&mut self, o: &More) {
        macro_rules! set {
            ($($f:ident),*) => {$(if o.$f.is_some() { self.$f.clone_from(&o.$f); })*};
        }
        set!(
            font, size, underline, strike, script, valign, wrap, shrink, indent, rotation, pattern,
            diagonal, unlocked, hidden
        );
    }
}

/// 罫線の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LineStyle {
    /// 線なし（下の層の線を消す）
    None,
    Thin,
    Medium,
    Thick,
    Dotted,
    Dashed,
    Double,
    Hair,
    MediumDashed,
    DashDot,
    MediumDashDot,
    DashDotDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl LineStyle {
    /// 重なったときの優先度（Excel と同じく太い線・二重線が勝つ）。
    pub fn weight(self) -> u8 {
        match self {
            LineStyle::None => 0,
            LineStyle::Dotted | LineStyle::Hair => 1,
            LineStyle::Dashed | LineStyle::DashDot | LineStyle::DashDotDot => 2,
            LineStyle::Thin => 3,
            LineStyle::Medium
            | LineStyle::MediumDashed
            | LineStyle::MediumDashDot
            | LineStyle::MediumDashDotDot
            | LineStyle::SlantDashDot => 4,
            LineStyle::Double => 5,
            LineStyle::Thick => 6,
        }
    }
}

/// 罫線。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Line {
    pub style: LineStyle,
    pub color: Rgb,
}

/// 辺（上・右・下・左）。
pub const TOP: usize = 0;
pub const RIGHT: usize = 1;
pub const BOTTOM: usize = 2;
pub const LEFT: usize = 3;

/// 書式（差分）。`None` の項目は下の層（なければ既定）のまま。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Style {
    /// 表示形式（Excel の書式記号）
    pub num_fmt: Option<Arc<str>>,
    /// 塗りつぶし（[`NO_COLOR`] でなし）
    pub fill: Option<Rgb>,
    /// 文字の色（[`NO_COLOR`] で自動）
    pub color: Option<Rgb>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub align: Option<HAlign>,
    /// 罫線（上・右・下・左）
    pub border: [Option<Line>; 4],
    /// 残りの項目（`.yys` では別の記録に置く）
    #[serde(skip)]
    pub more: More,
}

impl Style {
    pub fn is_empty(&self) -> bool {
        *self == Style::default()
    }

    /// `o` の項目（`Some` のもの）で上書きする。
    pub fn apply(&mut self, o: &Style) {
        if o.num_fmt.is_some() {
            self.num_fmt = o.num_fmt.clone();
        }
        macro_rules! set {
            ($($f:ident),*) => {$(if o.$f.is_some() { self.$f = o.$f; })*};
        }
        // 新しい塗りつぶしは、下の層の網かけも消す
        if o.fill.is_some() && o.more.pattern.is_none() {
            self.more.pattern = None;
        }
        set!(fill, color, bold, italic, align);
        self.more.apply(&o.more);
        for i in 0..4 {
            if o.border[i].is_some() {
                self.border[i] = o.border[i];
            }
        }
    }

    /// 塗りつぶしの色（なければ `None`）。
    pub fn fill_rgb(&self) -> Option<Rgb> {
        self.fill.filter(|&c| c != NO_COLOR)
    }

    /// 文字の色（自動なら `None`）。
    pub fn color_rgb(&self) -> Option<Rgb> {
        self.color.filter(|&c| c != NO_COLOR)
    }

    /// 辺の線（線なしなら `None`）。
    pub fn line(&self, side: usize) -> Option<Line> {
        self.border[side].filter(|l| l.style != LineStyle::None)
    }
}

/// 長方形の範囲（両端を含む。`u64::MAX`・`u32::MAX` まで伸ばせば列全体・行全体）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub top: u64,
    pub left: u32,
    pub bottom: u64,
    pub right: u32,
}

impl Rect {
    pub fn new(top: u64, left: u32, bottom: u64, right: u32) -> Rect {
        Rect {
            top: top.min(bottom),
            left: left.min(right),
            bottom: top.max(bottom),
            right: left.max(right),
        }
    }

    pub fn contains(&self, row: u64, col: u32) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&col)
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        overlaps(self, o)
    }

    /// 行・列の挿入と削除に合わせた範囲（すべて消えたら `None`）。
    pub fn shifted(&self, edit: yy_formula::Edit) -> Option<Rect> {
        use yy_formula::Edit;
        match edit {
            Edit::InsertRows(at, n) => Some(self.rows_inserted(at, n)),
            Edit::DeleteRows(at, n) => self.rows_deleted(at, n),
            Edit::InsertCols(at, n) => Some(self.cols_inserted(at, n)),
            Edit::DeleteCols(at, n) => self.cols_deleted(at, n),
        }
    }

    /// 列全体か。
    pub fn whole_cols(&self) -> bool {
        self.top == 0 && self.bottom == u64::MAX
    }
}

impl Rect {
    fn rows_inserted(&self, at: u64, n: u64) -> Rect {
        let mut r = *self;
        if r.top >= at {
            r.top = r.top.saturating_add(n);
        }
        if r.bottom >= at && r.bottom != u64::MAX {
            r.bottom = r.bottom.saturating_add(n);
        }
        r
    }

    fn cols_inserted(&self, at: u32, n: u32) -> Rect {
        let mut r = *self;
        if r.left >= at {
            r.left = r.left.saturating_add(n);
        }
        if r.right >= at && r.right != u32::MAX {
            r.right = r.right.saturating_add(n);
        }
        r
    }

    fn rows_deleted(&self, at: u64, n: u64) -> Option<Rect> {
        let end = at + n;
        let mut r = *self;
        let shrink = |x: u64| {
            if x == u64::MAX || x < at {
                x
            } else if x >= end {
                x - n
            } else {
                at
            }
        };
        if r.top >= at && r.bottom < end {
            return None;
        }
        let bottom_inside = r.bottom >= at && r.bottom < end;
        r.top = shrink(r.top);
        r.bottom = if bottom_inside {
            at.checked_sub(1)?
        } else {
            shrink(r.bottom)
        };
        (r.top <= r.bottom).then_some(r)
    }

    fn cols_deleted(&self, at: u32, n: u32) -> Option<Rect> {
        let end = at + n;
        let mut r = *self;
        let shrink = |x: u32| {
            if x == u32::MAX || x < at {
                x
            } else if x >= end {
                x - n
            } else {
                at
            }
        };
        if r.left >= at && r.right < end {
            return None;
        }
        let right_inside = r.right >= at && r.right < end;
        r.left = shrink(r.left);
        r.right = if right_inside {
            at.checked_sub(1)?
        } else {
            shrink(r.right)
        };
        (r.left <= r.right).then_some(r)
    }
}

/// 書式の層。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub rect: Rect,
    /// 先に範囲の書式を既定に戻す（書式のクリア）
    pub clear: bool,
    pub style: Style,
}

/// 層の数がこれを超えたら、覆われて効かなくなった層を捨てる。
const COMPACT_AT: usize = 4096;

/// 層をまとめて持つ数。Undo の写しは、変えていないまとまりを共有する。
const CHUNK: usize = 512;

/// 層の並び。最後のほかは、どのまとまりも [`CHUNK`] 個。
#[derive(Clone, Copy, Debug)]
pub struct Layers<'a>(&'a [Arc<Vec<Layer>>]);

impl<'a> Layers<'a> {
    pub fn len(&self) -> usize {
        match self.0 {
            [] => 0,
            [head @ .., last] => head.len() * CHUNK + last.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &'a Layer> + use<'a> {
        self.0.iter().flat_map(|c| c.iter())
    }

    pub fn get(&self, i: usize) -> Option<&'a Layer> {
        self.0.get(i / CHUNK)?.get(i % CHUNK)
    }
}

impl std::ops::Index<usize> for Layers<'_> {
    type Output = Layer;
    fn index(&self, i: usize) -> &Layer {
        &self.0[i / CHUNK][i % CHUNK]
    }
}

/// 初めの `len` 個の層の索引。
#[derive(Debug)]
struct Prefix {
    len: usize,
    rows: RowIndex,
}

/// シートの書式（層の並び）。
#[derive(Clone, Debug, Default)]
pub struct Styles {
    layers: Vec<Arc<Vec<Layer>>>,
    /// 行から層を引く索引（層が多いとき、初めて引くときに作る）。あとに足した層は順に見る
    index: Arc<std::sync::OnceLock<Prefix>>,
    /// 層の数がこれを超えたら、覆われた層を捨てる（0 なら [`COMPACT_AT`]）
    compact_at: usize,
}

impl PartialEq for Styles {
    fn eq(&self, o: &Styles) -> bool {
        let (a, b) = (self.layers(), o.layers());
        a.len() == b.len() && a.iter().eq(b.iter())
    }
}

/// 層の数がこれを超えたら索引を使う。
const INDEX_AT: usize = 64;
/// 索引の 1 区画の行数（2 の何乗か）。
const BUCKET: u32 = 6;

/// 行の区画ごとの、かかる層の番号。
#[derive(Debug, Default)]
pub struct RowIndex {
    buckets: std::collections::HashMap<u64, Vec<u32>>,
    /// 多くの区画にかかる層
    tall: Vec<u32>,
}

impl RowIndex {
    pub(crate) fn new<'a>(rects: impl Iterator<Item = &'a Rect>) -> RowIndex {
        let mut ix = RowIndex::default();
        for (i, r) in rects.enumerate() {
            let (a, b) = (r.top >> BUCKET, r.bottom >> BUCKET);
            if b - a > 16 {
                ix.tall.push(i as u32);
            } else {
                for k in a..=b {
                    ix.buckets.entry(k).or_default().push(i as u32);
                }
            }
        }
        ix
    }

    /// `row` にかかりうる層の番号を、付けた順に渡す。
    pub(crate) fn each(&self, row: u64, mut f: impl FnMut(usize)) {
        let near = self.buckets.get(&(row >> BUCKET)).map_or(&[][..], |v| v);
        let (mut i, mut j) = (0, 0);
        while i < near.len() || j < self.tall.len() {
            let a = near.get(i).copied().unwrap_or(u32::MAX);
            let b = self.tall.get(j).copied().unwrap_or(u32::MAX);
            if a < b {
                i += 1;
            } else {
                j += 1;
            }
            f(a.min(b) as usize);
        }
    }
}

impl Styles {
    pub fn layers(&self) -> Layers<'_> {
        Layers(&self.layers)
    }

    /// 層の中身を直す（ファイルから読むとき。範囲は変えない）。
    pub(crate) fn layer_mut(&mut self, i: usize) -> Option<&mut Layer> {
        Arc::make_mut(self.layers.get_mut(i / CHUNK)?).get_mut(i % CHUNK)
    }

    pub fn from_layers(layers: Vec<Layer>) -> Styles {
        let mut s = Styles::default();
        s.refill(0, layers);
        s
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// `keep` 個目のまとまりから後ろを、`rest` に入れ替える。
    fn refill(&mut self, keep: usize, rest: Vec<Layer>) {
        self.index = Arc::default();
        self.layers.truncate(keep);
        let mut rest = rest.into_iter();
        loop {
            let chunk: Vec<Layer> = rest.by_ref().take(CHUNK).collect();
            if chunk.is_empty() {
                break;
            }
            self.layers.push(Arc::new(chunk));
        }
    }

    /// セルの書式（すべての層を重ねたもの）。
    pub fn at(&self, row: u64, col: u32) -> Style {
        let mut s = Style::default();
        let mut add = |l: &Layer| {
            if l.rect.contains(row, col) {
                if l.clear {
                    s = Style::default();
                }
                s.apply(&l.style);
            }
        };
        let layers = self.layers();
        let len = layers.len();
        if len <= INDEX_AT {
            layers.iter().for_each(add);
        } else {
            let index = self.index.get_or_init(|| Prefix {
                len,
                rows: RowIndex::new(layers.iter().map(|l| &l.rect)),
            });
            index.rows.each(row, |i| add(&layers[i]));
            (index.len..len).for_each(|i| add(&layers[i]));
        }
        s
    }

    /// 範囲に書式を付ける（罫線の「外枠」は呼ぶ側で辺ごとの範囲に分ける）。
    pub fn set(&mut self, rect: Rect, style: Style) {
        if style.is_empty() {
            return;
        }
        self.push(Layer {
            rect,
            clear: false,
            style,
        });
    }

    /// 範囲の書式を既定に戻す。
    pub fn clear(&mut self, rect: Rect) {
        // 範囲にすっぽり入る層は捨てるだけでよい
        let inside = |r: &Rect| {
            r.top >= rect.top
                && r.bottom <= rect.bottom
                && r.left >= rect.left
                && r.right <= rect.right
        };
        let first = self.layers().iter().position(|l| inside(&l.rect));
        if let Some(i) = first {
            let keep = i / CHUNK;
            let rest = Layers(&self.layers[keep..]);
            let rest = rest.iter().filter(|l| !inside(&l.rect)).cloned().collect();
            self.refill(keep, rest);
        }
        if self.layers().iter().any(|l| overlaps(&l.rect, &rect)) {
            self.add(Layer {
                rect,
                clear: true,
                style: Style::default(),
            });
        }
    }

    /// 層を後ろに足す。
    fn add(&mut self, layer: Layer) {
        // 索引は初めの方の層のものとして使い続ける。まだなければ、写しと別に作る（写しにはこの層がない）
        let len = self.layers().len();
        if self.index.get().is_none_or(|x| len - x.len >= INDEX_AT) {
            self.index = Arc::default();
        }
        match self.layers.last_mut().filter(|c| c.len() < CHUNK) {
            Some(c) => Arc::make_mut(c).push(layer),
            None => self.layers.push(Arc::new(vec![layer])),
        }
    }

    fn push(&mut self, layer: Layer) {
        // 同じ範囲への続けての書式は 1 つにまとめる
        if let Some(c) = self.layers.last_mut()
            && c.last().is_some_and(|l| l.rect == layer.rect)
            && let Some(last) = Arc::make_mut(c).last_mut()
        {
            last.style.apply(&layer.style);
            return;
        }
        self.add(layer);
        if self.layers().len() > self.compact_at.max(COMPACT_AT) {
            let mut all: Vec<Layer> = self.layers().iter().cloned().collect();
            let len = all.len();
            compact(&mut all);
            if all.len() < len {
                self.refill(0, all);
            }
            // 減らなければ、次は倍になるまで調べない
            self.compact_at = self.layers().len() * 2;
        }
    }

    /// 行の挿入（`at` 行目の前に `n` 行）。
    pub fn insert_rows(&mut self, at: u64, n: u64) {
        self.map(|r| Some(r.rows_inserted(at, n)));
    }

    /// 行の削除（`at` 行目から `n` 行）。
    pub fn delete_rows(&mut self, at: u64, n: u64) {
        self.map(|r| r.rows_deleted(at, n));
    }

    /// 列の挿入。
    pub fn insert_cols(&mut self, at: u32, n: u32) {
        self.map(|r| Some(r.cols_inserted(at, n)));
    }

    /// 列の削除。
    pub fn delete_cols(&mut self, at: u32, n: u32) {
        self.map(|r| r.cols_deleted(at, n));
    }

    fn map(&mut self, f: impl Fn(&Rect) -> Option<Rect>) {
        if self.layers.is_empty() {
            return;
        }
        let moved = self
            .layers()
            .iter()
            .filter_map(|l| f(&l.rect).map(|rect| Layer { rect, ..l.clone() }));
        let moved = moved.collect();
        self.refill(0, moved);
    }
}

/// 罫線の付け方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderPreset {
    /// 罫線なし（範囲の 4 辺とも消す）
    None,
    /// 格子（すべてのセルの 4 辺）
    All,
    /// 外枠
    Outline,
    Top,
    Bottom,
    Left,
    Right,
}

/// 範囲に罫線を付ける書式の層（範囲・書式）。
pub fn border_layers(rect: Rect, preset: BorderPreset, line: Line) -> Vec<(Rect, Style)> {
    let side = |sides: &[usize], l: Line| {
        let mut st = Style::default();
        for &i in sides {
            st.border[i] = Some(l);
        }
        st
    };
    let none = Line {
        style: LineStyle::None,
        color: 0,
    };
    let top_row = Rect {
        bottom: rect.top,
        ..rect
    };
    let bottom_row = Rect {
        top: rect.bottom,
        ..rect
    };
    let left_col = Rect {
        right: rect.left,
        ..rect
    };
    let right_col = Rect {
        left: rect.right,
        ..rect
    };
    match preset {
        BorderPreset::None => vec![(rect, side(&[TOP, RIGHT, BOTTOM, LEFT], none))],
        BorderPreset::All => vec![(rect, side(&[TOP, RIGHT, BOTTOM, LEFT], line))],
        BorderPreset::Outline => vec![
            (top_row, side(&[TOP], line)),
            (bottom_row, side(&[BOTTOM], line)),
            (left_col, side(&[LEFT], line)),
            (right_col, side(&[RIGHT], line)),
        ],
        BorderPreset::Top => vec![(top_row, side(&[TOP], line))],
        BorderPreset::Bottom => vec![(bottom_row, side(&[BOTTOM], line))],
        BorderPreset::Left => vec![(left_col, side(&[LEFT], line))],
        BorderPreset::Right => vec![(right_col, side(&[RIGHT], line))],
    }
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.top <= b.bottom && b.top <= a.bottom && a.left <= b.right && b.left <= a.right
}

/// あとの「クリア」の層にすっぽり覆われた層を捨てる。
fn compact(layers: &mut Vec<Layer>) {
    // 総当たりなので、多すぎるときはしない
    let clears = layers.iter().filter(|l| l.clear).count();
    if clears.saturating_mul(layers.len()) > 100_000_000 {
        return;
    }
    let mut keep = vec![true; layers.len()];
    for (i, l) in layers.iter().enumerate() {
        if l.clear {
            for (j, k) in keep.iter_mut().enumerate().take(i) {
                let r = &layers[j].rect;
                if r.top >= l.rect.top
                    && r.bottom <= l.rect.bottom
                    && r.left >= l.rect.left
                    && r.right <= l.rect.right
                {
                    *k = false;
                }
            }
        }
    }
    let mut i = 0;
    layers.retain(|_| {
        i += 1;
        keep[i - 1]
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(c: Rgb) -> Style {
        Style {
            fill: Some(c),
            ..Style::default()
        }
    }

    #[test]
    fn layers_override_in_order() {
        let mut s = Styles::default();
        s.set(Rect::new(0, 1, u64::MAX, 1), fill(0xFF0000));
        s.set(
            Rect::new(2, 0, 3, 5),
            Style {
                bold: Some(true),
                fill: Some(0x00FF00),
                ..Style::default()
            },
        );
        assert_eq!(s.at(0, 1).fill_rgb(), Some(0xFF0000));
        assert_eq!(s.at(2, 1).fill_rgb(), Some(0x00FF00));
        assert_eq!(s.at(2, 4).bold, Some(true));
        assert_eq!(s.at(9, 4), Style::default());
        // 同じ範囲は 1 つの層にまとめる
        s.set(
            Rect::new(2, 0, 3, 5),
            Style {
                italic: Some(true),
                ..Style::default()
            },
        );
        assert_eq!(s.layers().len(), 2);
        assert_eq!(s.at(3, 0).italic, Some(true));
        assert_eq!(s.at(3, 0).bold, Some(true));
        // クリア: 中に入る層は捨て、はみ出す層の上には既定に戻す層を重ねる
        s.clear(Rect::new(0, 0, 10, 5));
        assert_eq!(s.layers().len(), 2);
        assert_eq!(s.at(2, 1), Style::default());
        assert_eq!(s.at(20, 1).fill_rgb(), Some(0xFF0000));
        // 色なしで上書き
        s.set(Rect::new(20, 1, 20, 1), fill(NO_COLOR));
        assert_eq!(s.at(20, 1).fill_rgb(), None);
    }

    #[test]
    fn border_presets() {
        let line = Line {
            style: LineStyle::Thin,
            color: 0x112233,
        };
        let mut s = Styles::default();
        for (r, st) in border_layers(Rect::new(1, 1, 3, 2), BorderPreset::Outline, line) {
            s.set(r, st);
        }
        assert_eq!(s.at(1, 1).line(TOP), Some(line));
        assert_eq!(s.at(1, 1).line(LEFT), Some(line));
        assert_eq!(s.at(1, 1).line(RIGHT), None);
        assert_eq!(s.at(2, 1).line(TOP), None);
        assert_eq!(s.at(3, 2).line(BOTTOM), Some(line));
        assert_eq!(s.at(3, 2).line(RIGHT), Some(line));
        for (r, st) in border_layers(Rect::new(1, 1, 3, 2), BorderPreset::None, line) {
            s.set(r, st);
        }
        assert!((0..4).all(|i| s.at(3, 2).line(i).is_none()));
    }

    #[test]
    fn rows_and_cols_follow_edits() {
        let mut s = Styles::default();
        s.set(Rect::new(5, 2, 9, 3), fill(1));
        s.set(Rect::new(0, 4, u64::MAX, 4), fill(2));
        s.insert_rows(6, 2);
        assert_eq!(s.layers()[0].rect, Rect::new(5, 2, 11, 3));
        assert_eq!(s.layers()[1].rect, Rect::new(0, 4, u64::MAX, 4));
        s.delete_rows(4, 3);
        assert_eq!(s.layers()[0].rect, Rect::new(4, 2, 8, 3));
        s.delete_rows(4, 5);
        assert_eq!(s.layers().len(), 1);
        s.insert_cols(0, 1);
        assert_eq!(s.layers()[0].rect.left, 5);
        s.delete_cols(5, 1);
        assert!(s.is_empty());
        // 一部を削れば縮む
        s.set(Rect::new(0, 2, 0, 6), fill(3));
        s.delete_cols(4, 5);
        assert_eq!(s.layers()[0].rect, Rect::new(0, 2, 0, 3));
    }

    #[test]
    fn indexed_lookup_matches_the_layers() {
        let mut layers = Vec::new();
        for i in 0..3000u64 {
            let top = i * 37 % 5000;
            layers.push(Layer {
                rect: Rect::new(
                    top,
                    (i % 9) as u32,
                    if i % 50 == 0 { u64::MAX } else { top + i % 200 },
                    (i % 9) as u32 + 3,
                ),
                clear: i % 11 == 0,
                style: Style {
                    fill: Some(i as u32),
                    ..Style::default()
                },
            });
        }
        let mut all = Styles::from_layers(layers.clone());
        // 索引を作ったあとで足した層も引ける。写しはそれぞれの層だけを使う
        all.at(0, 0);
        let old = all.clone();
        for k in 0..100u32 {
            let mut other = all.clone();
            let l = |fill| Layer {
                rect: Rect::new(5100, k, 5100, k),
                clear: false,
                style: Style {
                    fill: Some(fill),
                    ..Style::default()
                },
            };
            other.set(l(9).rect, l(9).style);
            all.set(l(k).rect, l(k).style);
            layers.push(l(k));
            assert_eq!(other.at(5100, k).fill, Some(9));
            assert_eq!(all.at(5100, k).fill, Some(k));
        }
        assert_eq!(old.layers().len(), 3000);
        assert_eq!(old.at(5100, 50).fill, None);
        for (r, c) in (0..5200)
            .step_by(13)
            .flat_map(|r| (0..12).map(move |c| (r, c)))
        {
            let mut want = Style::default();
            for l in &layers {
                if l.rect.contains(r, c) {
                    if l.clear {
                        want = Style::default();
                    }
                    want.apply(&l.style);
                }
            }
            assert_eq!(all.at(r, c), want, "{r},{c}");
        }
    }
}
