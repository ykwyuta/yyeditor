//! シートの設定のうち、値・書式でないもの: 入力規則・メモ・リンク・オートフィルター・グループ化・
//! 印刷・保護・スパークライン。
//!
//! 位置は、絞り込み・並べ替えをしないときの格子の行・列。`.xlsx` と `.yys` の読み書きは
//! [`crate::xlsx`] の `extra`。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yy_formula::Edit;

use crate::cond::{cut_area, origin_of, shift_area};
use crate::formula::{Formula, Spot};
use crate::rich::Rich;
use crate::shape::Link;
use crate::style::{Rect, Rgb};

/// シートの表示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Shown,
    Hidden,
    /// マクロでしか再表示できない（Excel の `veryHidden`）
    VeryHidden,
}

/// 行・列のグループの深さ（1〜7）の並び（重ならず、小さい順）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Levels(pub Vec<(u64, u64, u8)>);

/// グループの深さの上限（Excel と同じ）。
pub const MAX_LEVEL: u8 = 7;

impl Levels {
    pub fn at(&self, n: u64) -> u8 {
        let i = self.0.partition_point(|r| r.1 < n);
        self.0.get(i).filter(|r| r.0 <= n).map_or(0, |r| r.2)
    }

    pub fn max(&self) -> u8 {
        self.0.iter().map(|r| r.2).max().unwrap_or(0)
    }

    /// 順に足す（読むとき用）。
    pub fn push(&mut self, a: u64, b: u64, level: u8) {
        if level == 0 {
            return;
        }
        let level = level.min(MAX_LEVEL);
        match self.0.last_mut() {
            Some(l) if l.1 + 1 == a && l.2 == level => l.1 = b,
            Some(l) if l.1 >= a => self.change(a, b, |_| level),
            _ => self.0.push((a, b, level)),
        }
    }

    /// `a..=b` の深さを変える。
    pub fn change(&mut self, a: u64, b: u64, f: impl Fn(u8) -> u8) {
        let mut out: Vec<(u64, u64, u8)> = Vec::new();
        let mut put = |a: u64, b: u64, l: u8| {
            if a > b || l == 0 {
                return;
            }
            match out.last_mut() {
                Some(x) if x.1 + 1 == a && x.2 == l => x.1 = b,
                _ => out.push((a, b, l)),
            }
        };
        // 変える範囲の中で、まだ見ていない所の始め
        let mut at = a;
        let mut open = true;
        for &(x, y, l) in &self.0 {
            if y < a {
                put(x, y, l);
                continue;
            }
            if x < a {
                put(x, a - 1, l);
            }
            if x > b {
                if open {
                    put(at, b, f(0).min(MAX_LEVEL));
                    open = false;
                }
                put(x, y, l);
                continue;
            }
            let (s, e) = (x.max(a), y.min(b));
            if s > at {
                put(at, s - 1, f(0).min(MAX_LEVEL));
            }
            put(s, e, f(l).min(MAX_LEVEL));
            at = e + 1;
            if y >= b {
                open = false;
                if y > b {
                    put(b + 1, y, l);
                }
            }
        }
        if open {
            put(at, b, f(0).min(MAX_LEVEL));
        }
        self.0 = out;
    }

    /// 深さ `level` 以上が続く範囲。
    pub fn groups(&self, level: u8) -> Vec<(u64, u64)> {
        let mut out: Vec<(u64, u64)> = Vec::new();
        for &(a, b, _) in self.0.iter().filter(|r| r.2 >= level) {
            match out.last_mut() {
                Some(l) if l.1 + 1 == a => l.1 = b,
                _ => out.push((a, b)),
            }
        }
        out
    }

    fn insert(&mut self, at: u64, n: u64) {
        for r in &mut self.0 {
            if r.0 >= at {
                r.0 += n;
            }
            if r.1 >= at {
                r.1 += n;
            }
        }
    }

    fn delete(&mut self, at: u64, n: u64) {
        self.change(at, at + n - 1, |_| 0);
        for r in &mut self.0 {
            if r.0 >= at {
                r.0 -= n;
                r.1 -= n;
            }
        }
        let old = std::mem::take(&mut self.0);
        old.into_iter().for_each(|(a, b, l)| self.push(a, b, l));
    }
}

/// 入力規則の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckKind {
    #[default]
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    Length,
    Custom,
}

/// ファイルの名前と、画面の名前。
pub const CHECK_KINDS: [(CheckKind, &str, &str); 8] = [
    (CheckKind::Any, "none", "すべての値"),
    (CheckKind::Whole, "whole", "整数"),
    (CheckKind::Decimal, "decimal", "小数点数"),
    (CheckKind::List, "list", "リスト"),
    (CheckKind::Date, "date", "日付"),
    (CheckKind::Time, "time", "時刻"),
    (CheckKind::Length, "textLength", "文字列（長さ指定）"),
    (CheckKind::Custom, "custom", "ユーザー設定（数式）"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckOp {
    #[default]
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
}

pub const CHECK_OPS: [(CheckOp, &str, &str); 8] = [
    (CheckOp::Between, "between", "次の値の間"),
    (CheckOp::NotBetween, "notBetween", "次の値の間以外"),
    (CheckOp::Equal, "equal", "次の値に等しい"),
    (CheckOp::NotEqual, "notEqual", "次の値に等しくない"),
    (CheckOp::Greater, "greaterThan", "次の値より大きい"),
    (CheckOp::Less, "lessThan", "次の値より小さい"),
    (CheckOp::GreaterEqual, "greaterThanOrEqual", "次の値以上"),
    (CheckOp::LessEqual, "lessThanOrEqual", "次の値以下"),
];

/// 正しくない値を入れたときの動き。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alert {
    /// 入れさせない
    #[default]
    Stop,
    /// 確かめて、続けられる
    Warning,
    /// 知らせるだけ
    Info,
}

pub const ALERTS: [(Alert, &str, &str); 3] = [
    (Alert::Stop, "stop", "停止"),
    (Alert::Warning, "warning", "注意"),
    (Alert::Info, "information", "情報"),
];

/// 入力規則。
#[derive(Clone, Debug, Default)]
pub struct Check {
    /// 範囲（式は、左上のセルから見たもの）
    pub ranges: Vec<Rect>,
    pub kind: CheckKind,
    pub op: CheckOp,
    pub a: Option<Formula>,
    pub b: Option<Formula>,
    /// 空のセルを認める
    pub blank: bool,
    /// リストのボタンを出す
    pub dropdown: bool,
    pub show_input: bool,
    pub show_error: bool,
    pub alert: Alert,
    pub prompt: (String, String),
    pub error: (String, String),
    /// 日本語入力の設定（`.xlsx` の値のまま）
    pub ime: Option<String>,
}

impl Check {
    pub fn origin(&self) -> (u64, u32) {
        origin_of(&self.ranges)
    }

    fn formulas_mut(&mut self) -> Vec<&mut Formula> {
        self.a.iter_mut().chain(&mut self.b).collect()
    }

    /// `rect` を範囲から除く。残らなければ `false`。
    pub fn cut(&mut self, rect: &Rect) -> bool {
        let mut ranges = std::mem::take(&mut self.ranges);
        let keep = cut_area(&mut ranges, self.formulas_mut(), rect);
        self.ranges = ranges;
        keep
    }
}

/// メモの枠の位置（セルからの列・行の差と、ピクセルのずれ。左・上・右・下）。
pub type NoteBox = [(i32, i32); 4];

/// コメントの 1 つの書き込み。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Post {
    /// 書いた人の名前と、Excel の利用者の番号（`userId`・`providerId`）
    pub author: String,
    pub user: String,
    pub provider: String,
    /// 日時（`2024-01-02T03:04:05.00`）
    pub time: String,
    pub text: String,
}

/// セルのメモ・コメント。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub author: Arc<str>,
    pub text: Arc<str>,
    pub rich: Option<Arc<Rich>>,
    /// いつも表示する
    pub shown: bool,
    pub place: Option<NoteBox>,
    /// コメント（返信のできるもの）の書き込み。空ならメモ
    pub posts: Vec<Post>,
    /// 解決済み
    pub done: bool,
}

/// `2026-12-27T02:53:00` を `2026/12/27 02:53` にする。
pub fn short_time(t: &str) -> String {
    let t = t.get(..16).unwrap_or(t);
    t.replace('T', " ").replace('-', "/")
}

impl Note {
    /// 枠の位置。
    pub fn frame(&self, row: u64) -> NoteBox {
        crate::xlsx::note_place(self, row)
    }

    /// 印刷するときの枠と文字（左上が原点の、`size` の大きさ）。
    pub fn drawn(&self, (w, h): (f32, f32)) -> Vec<crate::shape::layout::Item> {
        use crate::shape::{Body, Para, Run};
        let mut d = crate::controls::Draw::new(1.0);
        d.panel((0.0, 0.0, w, h), 0xFF_FFE1, 0);
        let para = |t: &str| Para {
            align: 0,
            runs: vec![Run {
                text: t.to_owned(),
                size: 9.0,
                font: "Yu Gothic UI".into(),
                ..Run::default()
            }],
        };
        let body = Body {
            paras: self.shown_text().split('\n').map(para).collect(),
            inset: (2.0, 1.0, 2.0, 1.0),
            wrap: true,
            ..Body::default()
        };
        d.body(Some(body), (0.0, 0.0, w, h), 0);
        d.out
    }

    /// 画面に出す文字。
    pub fn shown_text(&self) -> String {
        self.shown_with(&short_time)
    }

    /// [`Self::shown_text`]。`when` は、書いた時刻（協定世界時）の表し方。
    pub fn shown_with(&self, when: &dyn Fn(&str) -> String) -> String {
        if self.posts.is_empty() {
            return self.text.to_string();
        }
        let mut o = String::new();
        for p in &self.posts {
            if !o.is_empty() {
                o.push_str("\n\n");
            }
            o.push_str(&p.author);
            if p.time.len() >= 16 {
                o.push('（');
                o.push_str(&when(&p.time));
                o.push('）');
            }
            o.push('\n');
            o.push_str(&p.text);
        }
        if self.done {
            o.push_str("\n\n（解決済み）");
        }
        o
    }
}

/// ハイパーリンク。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hyper {
    pub range: Option<Rect>,
    /// 外の場所（URL・ファイル。なければ空）
    pub target: String,
    /// ブックの中の場所（`Sheet1!A1`・名前）
    pub location: String,
    pub tip: String,
    pub display: String,
}

/// オートフィルターの条件の比べ方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterOp {
    #[default]
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
}

pub const FILTER_OPS: [(FilterOp, &str); 6] = [
    (FilterOp::Equal, "equal"),
    (FilterOp::NotEqual, "notEqual"),
    (FilterOp::Greater, "greaterThan"),
    (FilterOp::GreaterEqual, "greaterThanOrEqual"),
    (FilterOp::Less, "lessThan"),
    (FilterOp::LessEqual, "lessThanOrEqual"),
];

/// 日付のまとまり（年・月・日・時・分・秒。上の階層だけのこともある）。
pub type DateGroup = Vec<u16>;

/// 列の条件。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum FilterTest {
    /// 条件なし（ボタンの設定だけ）
    #[default]
    None,
    /// 表示されている値の一覧
    Values {
        blank: bool,
        values: Vec<String>,
        dates: Vec<DateGroup>,
    },
    Custom {
        and: bool,
        tests: Vec<(FilterOp, String)>,
    },
    Top {
        bottom: bool,
        percent: bool,
        n: f64,
        /// 絞り込んだときの境目の値
        limit: Option<f64>,
    },
    /// 平均より上・今月など（種類と、求めた範囲）
    Dynamic {
        kind: String,
        from: Option<f64>,
        to: Option<f64>,
    },
    /// セルの色か、文字の色（なければ「塗りつぶしなし」・「自動」）
    Color {
        cell: bool,
        color: Option<Rgb>,
    },
    Icon {
        set: String,
        id: Option<u32>,
    },
}

/// 列の設定。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterCol {
    /// 範囲の左端からの列
    pub col: u32,
    /// ボタンを出さない
    pub no_button: bool,
    pub test: FilterTest,
}

/// 並べ替えの状態（範囲の左端からの列・降順）。
pub type SortMark = (u32, bool);

/// シートのオートフィルター。
#[derive(Clone, Debug, PartialEq)]
pub struct AutoFilter {
    /// 見出しの行を含む範囲
    pub area: Rect,
    pub cols: Vec<FilterCol>,
    pub sort: Vec<SortMark>,
}

/// 列の削除・挿入に合わせる（`left`・`width` は変える前の範囲）。
pub(crate) fn shift_filter_cols(
    cols: &mut Vec<FilterCol>,
    sort: &mut Vec<SortMark>,
    left: u32,
    edit: Edit,
) {
    let map = |c: u32| -> Option<u32> {
        let c = left + c;
        match edit {
            Edit::InsertCols(at, n) if at > left => Some(c + if c >= at { n } else { 0 } - left),
            Edit::DeleteCols(at, n) => {
                if (at..at + n).contains(&c) {
                    return None;
                }
                let before = |x: u32| x - (at + n).min(x).saturating_sub(at);
                Some(before(c) - before(left))
            }
            _ => Some(c - left),
        }
    };
    cols.retain_mut(|c| map(c.col).map(|n| c.col = n).is_some());
    sort.retain_mut(|c| map(c.0).map(|n| c.0 = n).is_some());
}

/// パスワードの照合に使う値（`.xlsx` の属性のまま）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Password {
    /// 前の版の 16 ビットの値
    pub legacy: String,
    pub algorithm: String,
    pub hash: String,
    pub salt: String,
    pub spin: u32,
}

impl Password {
    pub fn is_empty(&self) -> bool {
        self.legacy.is_empty() && self.hash.is_empty()
    }
}

/// 前の版の、パスワードの 16 ビットの値。
pub fn legacy_hash(password: &str) -> u16 {
    let b: Vec<u16> = password.encode_utf16().map(|c| c & 0xFF).collect();
    if b.is_empty() {
        return 0;
    }
    let mut h: u16 = 0;
    for c in b.iter().rev() {
        h = (h >> 14 & 1) | (h << 1 & 0x7FFF);
        h ^= c;
    }
    h = (h >> 14 & 1) | (h << 1 & 0x7FFF);
    h ^ b.len() as u16 ^ 0xCE4B
}

/// 保護したシートでできること（ファイルの名前・画面の名前・書いていないときに禁止か）。
pub const GUARDS: [(&str, &str, bool); 15] = [
    ("selectLockedCells", "ロックされたセルの選択", false),
    ("selectUnlockedCells", "ロックされていないセルの選択", false),
    ("formatCells", "セルの書式設定", true),
    ("formatColumns", "列の書式設定", true),
    ("formatRows", "行の書式設定", true),
    ("insertColumns", "列の挿入", true),
    ("insertRows", "行の挿入", true),
    ("insertHyperlinks", "ハイパーリンクの挿入", true),
    ("deleteColumns", "列の削除", true),
    ("deleteRows", "行の削除", true),
    ("sort", "並べ替え", true),
    ("autoFilter", "オートフィルターの使用", true),
    (
        "pivotTables",
        "ピボットテーブルとピボットグラフの使用",
        true,
    ),
    ("objects", "オブジェクトの編集", false),
    ("scenarios", "シナリオの編集", false),
];

/// パスワードで書き換えられる範囲。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenRange {
    pub name: String,
    pub ranges: Vec<Rect>,
    pub password: Password,
}

/// シートの保護。
#[derive(Clone, Debug, PartialEq)]
pub struct Protect {
    pub on: bool,
    /// [`GUARDS`] の順に、禁止しているか
    pub denied: [bool; GUARDS.len()],
    pub password: Password,
}

impl Default for Protect {
    fn default() -> Protect {
        Protect {
            on: true,
            denied: GUARDS.map(|g| g.2),
            password: Password::default(),
        }
    }
}

impl Protect {
    /// `name`（ファイルの名前）の操作が禁止か。
    pub fn denies(&self, name: &str) -> bool {
        self.on
            && GUARDS
                .iter()
                .zip(&self.denied)
                .any(|(g, d)| g.0 == name && *d)
    }
}

/// ブックの保護。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookProtect {
    /// シートの追加・削除・名前の変更など
    pub structure: bool,
    pub windows: bool,
    pub password: Password,
}

/// 用紙・拡大縮小などの設定。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Print {
    /// 余白（インチ。左・右・上・下・ヘッダー・フッター）
    pub margins: Option<[f64; 6]>,
    /// 用紙の番号（9: A4、8: A3、13: B5 など。0 は既定）
    pub paper: u32,
    pub landscape: bool,
    /// 拡大・縮小（%。0 は 100）
    pub scale: u32,
    /// 横・縦のページ数に合わせる（0 は自動）
    pub fit: Option<(u32, u32)>,
    pub first_page: Option<u32>,
    /// 左から右へ、そのあと下へ
    pub over: bool,
    pub mono: bool,
    pub draft: bool,
    /// メモ・エラーの印刷（`.xlsx` の値のまま）
    pub notes: String,
    pub errors: String,
    pub copies: u32,
    pub center: (bool, bool),
    pub headings: bool,
    pub grid: bool,
    /// ヘッダー・フッター（奇数・偶数・先頭のページ。`&L`・`&P` などの記号を含む）
    pub heads: [(String, String); 3],
    pub odd_even: bool,
    pub first: bool,
    /// ヘッダーを拡大・縮小しない、余白に合わせない
    pub no_scale: bool,
    pub no_align: bool,
    /// 改ページ（この行・列の前で分ける）
    pub row_breaks: Vec<u64>,
    pub col_breaks: Vec<u32>,
    /// 印刷範囲・印刷タイトル
    pub area: Vec<Rect>,
    pub title_rows: Option<(u64, u64)>,
    pub title_cols: Option<(u32, u32)>,
}

/// スパークラインの種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SparkKind {
    #[default]
    Line,
    Column,
    /// 勝敗
    WinLoss,
}

/// 縦軸の端の決め方。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SparkLimit {
    #[default]
    Each,
    /// グループで同じ
    Group,
    Value(f64),
}

/// 色を付ける点（`.xlsx` の属性・色の要素の名前と、画面の名前）。
pub const SPARK_MARKS: [(&str, &str, &str); 6] = [
    ("high", "colorHigh", "頂点（山）"),
    ("low", "colorLow", "頂点（谷）"),
    ("negative", "colorNegative", "負のポイント"),
    ("first", "colorFirst", "始点"),
    ("last", "colorLast", "終点"),
    ("markers", "colorMarkers", "マーカー"),
];

/// スパークラインのグループ。
#[derive(Clone, Debug)]
pub struct Sparks {
    pub kind: SparkKind,
    pub color: Rgb,
    /// [`SPARK_MARKS`] の順に、色を付けるかと色
    pub marks: [(bool, Rgb); 6],
    pub axis: Option<Rgb>,
    /// 線の太さ（ポイント）
    pub weight: f32,
    pub min: SparkLimit,
    pub max: SparkLimit,
    /// 空のセル（`gap`・`zero`・`span`）
    pub empty: String,
    pub hidden: bool,
    pub rtl: bool,
    pub dates: Option<Formula>,
    /// （データの範囲, 置くセル）
    pub list: Vec<(Option<Formula>, (u64, u32))>,
}

impl Default for Sparks {
    /// 新しく作るときの Excel の値。
    fn default() -> Sparks {
        Sparks {
            kind: SparkKind::Line,
            color: 0x37_6092,
            marks: [(false, 0xD0_0000); 6],
            axis: None,
            weight: 0.75,
            min: SparkLimit::Each,
            max: SparkLimit::Each,
            empty: "gap".into(),
            hidden: false,
            rtl: false,
            dates: None,
            list: Vec::new(),
        }
    }
}

/// XML の一部と、使う部品（部品への参照は、図形と同じ印に置き換えてある）。
#[derive(Clone, Debug)]
pub struct Frag {
    pub xml: Arc<str>,
    pub links: Vec<Link>,
}

/// フォームのコントロール・埋め込みオブジェクト。画面に出す枠は、同じ番号の図形が持つ。
#[derive(Clone, Debug)]
pub struct Control {
    /// 図形の番号（`_x0000_s1025` の 1025）
    pub id: u32,
    /// 埋め込みオブジェクト（`oleObject`）
    pub ole: bool,
    pub frag: Frag,
}

/// シートの設定。
#[derive(Clone, Debug, Default)]
pub struct Extra {
    /// データベースから読んだ範囲の設定（`queryTable` の部品。範囲は同じ名前の定義が持つ）
    pub queries: Vec<Arc<str>>,
    /// ファイルの中のシートの番号（スライサーがシートを指すのに使う。0 は未定）
    pub id: u32,
    pub state: State,
    /// グラフだけのシート（1 つ目のグラフを窓いっぱいに出す）
    pub chart_sheet: bool,
    /// 行・列のグループ
    pub row_levels: Levels,
    pub col_levels: Levels,
    /// 集計の行がグループの上・列が左にある
    pub sum_above: bool,
    pub sum_left: bool,
    pub checks: Vec<Check>,
    pub notes: BTreeMap<(u64, u32), Arc<Note>>,
    pub links: Vec<Hyper>,
    pub filter: Option<AutoFilter>,
    pub protect: Option<Protect>,
    pub open_ranges: Vec<OpenRange>,
    pub print: Print,
    pub sparks: Vec<Sparks>,
    /// データ テーブル・シナリオ（What-If）
    pub tables: Vec<crate::whatif::DataTable>,
    pub scenarios: Vec<crate::whatif::Scenario>,
    pub pivots: Vec<crate::pivot::Pivot>,
    pub controls: Vec<Control>,
    /// コントロールなどの、前の版向けの図形（番号・`v:shape`）
    pub vml: Vec<(u32, Frag)>,
    /// 枠の図形を持たないコントロールの番号
    pub loose: Vec<u32>,
    /// スライサー・タイムラインの一覧（`<ext>` の全体）
    pub exts: Vec<Frag>,
    /// シートの背景の画像・ヘッダーの画像
    pub background: Option<Link>,
    pub head_images: Option<Link>,
}

fn shift_point(p: &mut (u64, u32), edit: Edit) -> bool {
    match Rect::new(p.0, p.1, p.0, p.1).shifted(edit) {
        Some(r) => {
            *p = (r.top, r.left);
            true
        }
        None => false,
    }
}

impl Extra {
    /// 写したシートのものにする（ブックで 1 つのもの・ほかの部品が指すものは写さない）。
    pub(crate) fn copied(&mut self) {
        self.id = 0;
        self.state = State::Shown;
        self.exts.clear();
    }

    /// グラフだけのシートとして扱うか（グラフを消すと、ふつうのシートになる）。
    pub fn is_chart_sheet(&self, s: &crate::Sheet) -> bool {
        self.chart_sheet && !s.charts.is_empty()
    }

    /// 行・列の挿入と削除で動くものがあるか。
    pub(crate) fn has_cells(&self) -> bool {
        let p = &self.print;
        !(self.row_levels.0.is_empty()
            && self.col_levels.0.is_empty()
            && self.checks.is_empty()
            && self.notes.is_empty()
            && self.links.is_empty()
            && self.filter.is_none()
            && self.open_ranges.is_empty()
            && self.sparks.is_empty()
            && self.pivots.is_empty()
            && self.tables.is_empty()
            && self.scenarios.is_empty()
            && p.row_breaks.is_empty()
            && p.col_breaks.is_empty()
            && p.area.is_empty()
            && p.title_rows.is_none()
            && p.title_cols.is_none())
    }

    pub(crate) fn has_formulas(&self) -> bool {
        !self.sparks.is_empty() || self.checks.iter().any(|c| c.a.is_some())
    }

    pub(crate) fn each_formula(&mut self, f: &mut dyn FnMut(Spot, &mut Formula)) {
        for c in &mut self.checks {
            c.formulas_mut().into_iter().for_each(|x| f(Spot::Area, x));
        }
        for s in &mut self.sparks {
            let data = s.list.iter_mut().filter_map(|x| x.0.as_mut());
            s.dates.iter_mut().chain(data).for_each(|x| f(Spot::One, x));
        }
    }

    /// 行・列の挿入と削除に合わせる。
    pub(crate) fn shift(&mut self, edit: Edit) {
        match edit {
            Edit::InsertRows(at, n) => self.row_levels.insert(at, n),
            Edit::DeleteRows(at, n) => self.row_levels.delete(at, n),
            Edit::InsertCols(at, n) => self.col_levels.insert(u64::from(at), u64::from(n)),
            Edit::DeleteCols(at, n) => self.col_levels.delete(u64::from(at), u64::from(n)),
        }
        self.checks.retain_mut(|c| {
            let mut ranges = std::mem::take(&mut c.ranges);
            let keep = shift_area(&mut ranges, c.formulas_mut(), edit);
            c.ranges = ranges;
            keep
        });
        let notes = std::mem::take(&mut self.notes);
        self.notes = notes
            .into_iter()
            .filter_map(|(mut k, v)| shift_point(&mut k, edit).then_some((k, v)))
            .collect();
        self.links.retain_mut(|l| {
            l.range = l.range.and_then(|r| r.shifted(edit));
            l.range.is_some()
        });
        if let Some(f) = &mut self.filter {
            shift_filter_cols(&mut f.cols, &mut f.sort, f.area.left, edit);
            // 見出しの行が消えたら、フィルターも消える
            let head = Rect {
                bottom: f.area.top,
                ..f.area
            };
            match (f.area.shifted(edit), head.shifted(edit)) {
                (Some(a), Some(_)) => f.area = a,
                _ => self.filter = None,
            }
        }
        for o in &mut self.open_ranges {
            o.ranges = o.ranges.iter().filter_map(|r| r.shifted(edit)).collect();
        }
        self.open_ranges.retain(|o| !o.ranges.is_empty());
        for s in &mut self.sparks {
            s.list.retain_mut(|x| shift_point(&mut x.1, edit));
        }
        self.sparks.retain(|s| !s.list.is_empty());
        self.pivots.retain_mut(|p| match p.area.shifted(edit) {
            Some(a) => {
                p.area = a;
                true
            }
            None => false,
        });
        crate::whatif::shift(&mut self.tables, &mut self.scenarios, edit);
        let p = &mut self.print;
        p.area = p.area.iter().filter_map(|r| r.shifted(edit)).collect();
        p.row_breaks.retain_mut(|r| {
            let mut k = (*r, 0);
            let keep = matches!(edit, Edit::InsertCols(..) | Edit::DeleteCols(..))
                || shift_point(&mut k, edit);
            *r = k.0;
            keep
        });
        p.col_breaks.retain_mut(|c| {
            let mut k = (0, *c);
            let keep = matches!(edit, Edit::InsertRows(..) | Edit::DeleteRows(..))
                || shift_point(&mut k, edit);
            *c = k.1;
            keep
        });
        p.title_rows = p.title_rows.and_then(|(a, b)| {
            let r = Rect::new(a, 0, b, u32::MAX).shifted(edit)?;
            Some((r.top, r.bottom))
        });
        p.title_cols = p.title_cols.and_then(|(a, b)| {
            let r = Rect::new(0, a, u64::MAX, b).shifted(edit)?;
            Some((r.left, r.right))
        });
    }

    /// セルの入力規則（`Any` で文言だけのものも含む）。
    pub fn check_at(&self, row: u64, col: u32) -> Option<&Check> {
        self.checks
            .iter()
            .find(|c| c.ranges.iter().any(|r| r.contains(row, col)))
    }

    /// セルのリンク。
    pub fn link_at(&self, row: u64, col: u32) -> Option<&Hyper> {
        let hit = |l: &&Hyper| l.range.is_some_and(|r| r.contains(row, col));
        self.links.iter().rev().find(hit)
    }

    /// 範囲の入力規則・リンクを除く（`notes` ならメモも）。
    pub fn clear_cells(&mut self, rect: &Rect, notes: bool) {
        self.checks.retain_mut(|c| c.cut(rect));
        self.tables.retain(|t| {
            let a = &t.area;
            !(rect.contains(a.top, a.left) && rect.contains(a.bottom, a.right))
        });
        let links = std::mem::take(&mut self.links);
        for l in links {
            let Some(r) = l.range else { continue };
            for part in crate::cond::subtract(&r, rect) {
                self.links.push(Hyper {
                    range: Some(part),
                    ..l.clone()
                });
            }
        }
        if notes {
            self.notes.retain(|k, _| !rect.contains(k.0, k.1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_change_and_shift() {
        let mut l = Levels::default();
        l.change(2, 9, |x| x + 1);
        l.change(4, 6, |x| x + 1);
        assert_eq!(l.0, [(2, 3, 1), (4, 6, 2), (7, 9, 1)]);
        assert_eq!(l.groups(1), [(2, 9)]);
        assert_eq!(l.groups(2), [(4, 6)]);
        l.insert(5, 2);
        assert_eq!(l.0, [(2, 3, 1), (4, 8, 2), (9, 11, 1)]);
        l.delete(3, 6);
        assert_eq!(l.0, [(2, 5, 1)]);
        l.change(0, 20, |x| x.saturating_sub(1));
        assert!(l.0.is_empty());
        l.change(0, 3, |x| x + 1);
        l.change(2, 8, |x| x + 1);
        assert_eq!(l.0, [(0, 1, 1), (2, 3, 2), (4, 8, 1)]);
        assert_eq!((l.at(3), l.at(8), l.at(9), l.max()), (2, 1, 0, 2));
    }

    #[test]
    fn legacy_password() {
        // Excel が書く値
        assert_eq!(format!("{:04X}", legacy_hash("password")), "83AF");
        assert_eq!(format!("{:04X}", legacy_hash("test")), "CBEB");
    }
}
