//! セルの書式（15 章 11）: 表示形式・塗りつぶし・文字の色・太字・斜体・配置・罫線。
//!
//! 書式は選んだ範囲（列全体・行全体はそのまま。絞り込み中は見えている行の続きごと）に、書式の層として
//! 付ける（Undo できる）。

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::Dialogs::{
    CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, IsDlgButtonChecked,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;
use yy_numfmt::{DateSystem, FmtValue};
use yy_sheet::style::{
    BorderPreset, HAlign, Line, LineStyle, More, NO_COLOR, Rect, Rgb, Style, Underline, VAlign,
    border_layers,
};

use super::*;
use crate::goto::{CLASS_BUTTON, CLASS_STATIC, Template};

const CLASS_COMBOBOX: u16 = 0x0085;
const IDOK_: u16 = 1;
const IDCANCEL_: u16 = 2;
/// 入力もできるコンボボックス
const CBS_DROPDOWN_: u32 = 0x2;
const CBN_EDITCHANGE_: u32 = 5;

/// 絞り込み中に、見えている行から作る範囲の数の上限。
const RUN_LIMIT: usize = 100_000;

/// 表示形式の候補。
pub(super) const PRESETS: [(&str, &str); 17] = [
    ("General", "標準"),
    ("0", "数値"),
    ("#,##0", "桁区切り"),
    ("#,##0.00", "桁区切り（小数 2 桁）"),
    ("0%", "パーセント"),
    ("0.00%", "パーセント（小数 2 桁）"),
    ("\"¥\"#,##0", "通貨"),
    ("0.00E+00", "指数"),
    ("yyyy/m/d", "日付"),
    ("yyyy年m月d日", "日付（年月日）"),
    ("ggge年m月d日", "和暦"),
    ("m/d", "月/日"),
    ("h:mm", "時刻"),
    ("h:mm:ss", "時刻（秒）"),
    ("yyyy/m/d h:mm", "日付と時刻"),
    ("[h]:mm:ss", "経過時間"),
    ("@", "文字列"),
];

pub(super) fn colorref(c: Rgb) -> COLORREF {
    COLORREF(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF))
}

fn from_colorref(c: COLORREF) -> Rgb {
    let v = c.0;
    ((v & 0xFF) << 16) | (v & 0xFF00) | ((v >> 16) & 0xFF)
}

thread_local! {
    /// 色の選択のダイアログの「作成した色」
    static CUSTOM: std::cell::RefCell<[COLORREF; 16]> =
        const { std::cell::RefCell::new([COLORREF(0x00FF_FFFF); 16]) };
}

/// 色を選ぶ（キャンセルなら `None`）。
pub(super) fn pick_color(owner: HWND, initial: Rgb) -> Option<Rgb> {
    CUSTOM.with(|custom| {
        let mut custom = custom.borrow_mut();
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: owner,
            rgbResult: colorref(if initial == NO_COLOR { 0 } else { initial }),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
            ..Default::default()
        };
        unsafe { ChooseColorW(&mut cc) }
            .as_bool()
            .then(|| from_colorref(cc.rgbResult))
    })
}

// ---- 選択範囲 ----------------------------------------------------------------------

/// 選択範囲を書式の範囲（絞り込みをしないときの行）にする。
pub(super) fn selection_rects(a: &App) -> std::result::Result<Vec<Rect>, String> {
    let (t, l, b, r) = a.selection();
    let s = a.sheet();
    // 列全体・行全体を選んだなら、これから増える行・列にも効くように
    let (whole_rows, whole_cols) = a.whole;
    let right = if whole_cols { u32::MAX } else { r };
    if whole_rows {
        return Ok(vec![Rect::new(0, l, u64::MAX, right)]);
    }
    if s.view.rows.is_none() {
        return Ok(vec![Rect::new(t, l, b, right)]);
    }
    // 絞り込み・並べ替え中: 見えている行の、元の行で続いている部分ごと
    let mut out: Vec<Rect> = Vec::new();
    for row in t..=b {
        let src = s.source_row(row);
        match out.last_mut() {
            Some(last) if last.bottom + 1 == src => last.bottom = src,
            _ => {
                if out.len() >= RUN_LIMIT {
                    return Err(format!(
                        "絞り込み・並べ替えの表示中に書式を付けられる範囲は {} か所までです。\
                         範囲を狭めるか、表示を解除してから付けてください。",
                        crate::util::group_digits(RUN_LIMIT as u64)
                    ));
                }
                out.push(Rect::new(src, l, src, right));
            }
        }
    }
    Ok(out)
}

/// 選択範囲に書式の層を付ける（`layers` は範囲ごとに付ける層を返す）。
fn apply(layers: impl Fn(Rect) -> Vec<(Rect, Style)>) {
    with(|a| {
        a.end_edit(true);
        let rects = match selection_rects(a) {
            Ok(r) => r,
            Err(e) => {
                info_box(a.frame, &e);
                return;
            }
        };
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            let st = &mut b.sheets[sheet].styles;
            for r in rects {
                for (rect, style) in layers(r) {
                    st.set(rect, style);
                }
            }
            Ok(())
        });
        a.after_edit();
    });
}

/// 選択範囲に同じ書式を付ける。
pub(super) fn apply_style(style: Style) {
    // 入力中は、選んでいる文字だけに付ける
    if with(|a| a.rich_style(&style)) == Some(true) {
        return;
    }
    apply(|r| vec![(r, style.clone())]);
}

/// 選択範囲に罫線を付ける。
pub(super) fn apply_border(preset: BorderPreset, line: Line) {
    apply(|r| border_layers(r, preset, line));
}

/// 選択範囲の書式を既定に戻す。
pub(super) fn clear_format() {
    with(|a| {
        a.end_edit(true);
        let rects = match selection_rects(a) {
            Ok(r) => r,
            Err(e) => {
                info_box(a.frame, &e);
                return;
            }
        };
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            for r in rects {
                b.sheets[sheet].styles.clear(r);
            }
            Ok(())
        });
        a.after_edit();
    });
}

/// アクティブなセルの（フレーム, 書式, 表示形式, 値, 日付の基準）。
type Active = (HWND, Style, Option<Arc<str>>, Value, DateSystem);

fn active_style() -> Option<Active> {
    with(|a| {
        let (r, c) = a.cur;
        let s = a.sheet();
        (
            a.frame,
            s.style_at(r, c),
            s.format_at(r, c),
            s.get(&a.ctx, r, c).unwrap_or_default(),
            a.sys(),
        )
    })
}

/// 太字・斜体・下線・取り消し線・折り返しを切り替える（アクティブなセルの逆にする）。
pub(super) fn toggle(id: u16) {
    let Some((_, mut st, ..)) = active_style() else {
        return;
    };
    if id != ID_WRAP
        && let Some(now) = with(|a| a.rich_now()).flatten()
    {
        st = now;
    }
    let mut style = Style::default();
    let flip = |v: Option<bool>| Some(!v.unwrap_or(false));
    match id {
        ID_BOLD => style.bold = flip(st.bold),
        ID_ITALIC => style.italic = flip(st.italic),
        ID_STRIKE => style.more.strike = flip(st.more.strike),
        ID_WRAP => style.more.wrap = flip(st.more.wrap),
        _ => {
            style.more.underline = Some(match st.more.underline {
                None | Some(Underline::None) => Underline::Single,
                _ => Underline::None,
            });
        }
    }
    apply_style(style);
    if id == ID_WRAP {
        // Excel と同じく、中身に合わせて行を高くする
        with(|a| {
            let rows = a.selected_rows();
            if rows.len() <= 1000 {
                a.set_row_lines(&rows, |a, r| a.fit_lines(r));
            }
        });
    }
}

/// シートの見た目（枠線・見出しの色）を変える。
pub(super) fn sheet_look(f: impl FnOnce(&mut yy_sheet::Sheet)) {
    with(|a| {
        a.end_edit(true);
        let sheet = a.sheet;
        let _ = a.doc.edit(|b, _| {
            f(&mut b.sheets[sheet]);
            Ok(())
        });
        a.refresh_tabs();
        a.after_edit();
    });
}

/// シート見出しの色を選ぶ。
pub(super) fn tab_color() {
    let Some((frame, now)) = with(|a| (a.frame, a.sheet().tab)) else {
        return;
    };
    if let Some(c) = pick_color(frame, now.unwrap_or(0xFFC000)) {
        sheet_look(|s| s.tab = Some(c));
    }
}

/// 塗りつぶし・文字の色を選んで付ける。
pub(super) fn choose_color(fill: bool) {
    let Some((frame, st, ..)) = active_style() else {
        return;
    };
    let initial = if fill {
        st.fill.unwrap_or(0xFFFF00)
    } else {
        st.color.unwrap_or(0xC00000)
    };
    if let Some(c) = pick_color(frame, initial) {
        apply_style(if fill {
            Style {
                fill: Some(c),
                ..Style::default()
            }
        } else {
            Style {
                color: Some(c),
                ..Style::default()
            }
        });
    }
}

/// 表示形式を付ける。
pub(super) fn set_number_format(code: &str) {
    apply_style(Style {
        num_fmt: Some(Arc::from(code)),
        ..Style::default()
    });
}

// ---- セルの書式設定のダイアログ ----------------------------------------------------------

const D_FMT: u16 = 10;
const D_PREVIEW: u16 = 11;
const D_BOLD: u16 = 12;
const D_ITALIC: u16 = 13;
const D_ALIGN: u16 = 14;
const D_FILL: u16 = 15;
const D_FILL_NONE: u16 = 16;
const D_FILL_LABEL: u16 = 17;
const D_COLOR: u16 = 18;
const D_COLOR_AUTO: u16 = 19;
const D_COLOR_LABEL: u16 = 20;
const D_BORDER: u16 = 21;
const D_LINE: u16 = 22;
const D_LINE_COLOR: u16 = 23;
const D_LINE_LABEL: u16 = 24;
const D_COBOL: u16 = 25;
const D_COBOL_INFO: u16 = 26;
const D_STRIKE: u16 = 27;
const D_UNDERLINE: u16 = 28;
const D_FONT: u16 = 29;
const D_SIZE: u16 = 30;
const D_WRAP: u16 = 31;
const D_SHRINK: u16 = 32;
const D_INDENT: u16 = 33;
const D_TURN: u16 = 34;
const D_VALIGN: u16 = 35;
const D_LOCK: u16 = 36;
const D_HIDE: u16 = 37;

/// COBOL の型の候補（固定長）。
const COBOL_PRESETS: [&str; 17] = [
    "X(10)",
    "A(10)",
    "N(10)",
    "N(10) NATIONAL",
    "9(5)",
    "9(5)V99",
    "S9(5)",
    "S9(7)V99",
    "S9(5) SIGN LEADING SEPARATE",
    "S9(7)V99 COMP-3",
    "9(8) COMP-3",
    "S9(4) COMP",
    "S9(9) COMP",
    "S9(9) COMP-5",
    "COMP-1",
    "COMP-2",
    "ZZ,ZZ9.99-",
];

const ALIGNS: [(Option<HAlign>, &str); 9] = [
    (None, "変更しない"),
    (Some(HAlign::General), "標準"),
    (Some(HAlign::Left), "左"),
    (Some(HAlign::Center), "中央"),
    (Some(HAlign::Right), "右"),
    (Some(HAlign::Fill), "繰り返し"),
    (Some(HAlign::Justify), "両端揃え"),
    (Some(HAlign::Across), "選択範囲内で中央"),
    (Some(HAlign::Distributed), "均等割り付け"),
];

const VALIGNS: [(Option<VAlign>, &str); 6] = [
    (None, "変更しない"),
    (Some(VAlign::Top), "上"),
    (Some(VAlign::Center), "中央"),
    (Some(VAlign::Bottom), "下"),
    (Some(VAlign::Justify), "両端揃え"),
    (Some(VAlign::Distributed), "均等割り付け"),
];

const UNDERLINES: [(Underline, &str); 5] = [
    (Underline::None, "なし"),
    (Underline::Single, "下線"),
    (Underline::Double, "二重"),
    (Underline::SingleLow, "会計"),
    (Underline::DoubleLow, "会計二重"),
];

/// 文字の向き（`.xlsx` の値）。
const TURNS: [(u8, &str); 6] = [
    (0, "横"),
    (45, "45°"),
    (90, "90°"),
    (135, "-45°"),
    (180, "-90°"),
    (255, "縦書き"),
];

const FONTS: [&str; 10] = [
    "游ゴシック",
    "游明朝",
    "メイリオ",
    "Meiryo UI",
    "ＭＳ ゴシック",
    "ＭＳ Ｐゴシック",
    "ＭＳ 明朝",
    "BIZ UDゴシック",
    "Arial",
    "Calibri",
];
pub(super) const SIZES: [&str; 14] = [
    "8", "9", "10", "10.5", "11", "12", "14", "16", "18", "20", "24", "28", "36", "48",
];

const BORDERS: [(Option<BorderPreset>, &str); 8] = [
    (None, "変更しない"),
    (Some(BorderPreset::None), "罫線なし"),
    (Some(BorderPreset::All), "格子"),
    (Some(BorderPreset::Outline), "外枠"),
    (Some(BorderPreset::Top), "上"),
    (Some(BorderPreset::Bottom), "下"),
    (Some(BorderPreset::Left), "左"),
    (Some(BorderPreset::Right), "右"),
];

pub(super) const LINES: [(LineStyle, &str); 13] = [
    (LineStyle::Thin, "細線"),
    (LineStyle::Medium, "中線"),
    (LineStyle::Thick, "太線"),
    (LineStyle::Dotted, "点線"),
    (LineStyle::Dashed, "破線"),
    (LineStyle::Double, "二重線"),
    (LineStyle::Hair, "極細線"),
    (LineStyle::DashDot, "一点鎖線"),
    (LineStyle::DashDotDot, "二点鎖線"),
    (LineStyle::MediumDashed, "中破線"),
    (LineStyle::MediumDashDot, "中一点鎖線"),
    (LineStyle::MediumDashDotDot, "中二点鎖線"),
    (LineStyle::SlantDashDot, "斜め一点鎖線"),
];

/// 色の選び方。
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Keep,
    Clear,
    Rgb(Rgb),
}

impl Pick {
    fn label(self, clear: &str) -> String {
        match self {
            Pick::Keep => "変更しない".into(),
            Pick::Clear => clear.into(),
            Pick::Rgb(c) => format!("#{c:06X}"),
        }
    }

    fn value(self) -> Option<Rgb> {
        match self {
            Pick::Keep => None,
            Pick::Clear => Some(NO_COLOR),
            Pick::Rgb(c) => Some(c),
        }
    }
}

struct FormatState {
    /// アクティブなセルの書式（変えた項目だけを付けるため）
    now: More,
    /// 標準のフォントと大きさ
    base: (String, f32),
    initial_fmt: String,
    initial_bold: bool,
    initial_italic: bool,
    sample: Value,
    sys: DateSystem,
    fill: Pick,
    color: Pick,
    line_color: Rgb,
    current_fill: Rgb,
    current_color: Rgb,
    /// COBOL の型（アクティブなセルの列の項目の型。表の列でなければ `None`）
    cobol: Option<String>,
    /// 結果（書式と罫線と、変えた COBOL の型）
    result: Option<(Style, Option<Bordering>, Option<String>)>,
}

/// 付ける罫線（形と線）。
type Bordering = (BorderPreset, Line);

/// セルの書式設定（Ctrl+1）。
pub(super) fn format_dialog() {
    let Some((frame, st, fmt, value, sys)) = active_style() else {
        return;
    };
    // COBOL の型は表の列に付ける
    let cobol = with(|a| {
        let s = a.sheet();
        // マルチレイアウトでは型はレイアウトで決まる
        let multi = s.fixed.as_deref().is_some_and(|f| f.is_multi());
        (a.cur.1 < s.table.cols() && !multi).then(|| {
            yy_sheet::fixed::column_field(s, a.cur.1)
                .map(|(_, f)| f.describe.clone())
                .unwrap_or_default()
        })
    })
    .flatten();
    let mut t = Template::dialog("セルの書式設定", 260, 292);
    let label = |t: &mut Template, x, y, cx, id, text: &str| {
        t.item(0, x, y, cx, 10, id, CLASS_STATIC, text);
    };
    let button = |t: &mut Template, x, y, cx, id, text: &str| {
        t.item(
            WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
            x,
            y,
            cx,
            14,
            id,
            CLASS_BUTTON,
            text,
        );
    };
    let check = |t: &mut Template, x, y, cx, id, text: &str| {
        t.item(
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            x,
            y,
            cx,
            10,
            id,
            CLASS_BUTTON,
            text,
        );
    };
    let combo = |t: &mut Template, x, y, cx, id, style: u32| {
        t.item(
            (WS_TABSTOP | WS_VSCROLL).0 | style,
            x,
            y,
            cx,
            160,
            id,
            CLASS_COMBOBOX,
            "",
        );
    };
    label(&mut t, 7, 9, 50, 0, "表示形式:");
    combo(
        &mut t,
        60,
        7,
        193,
        D_FMT,
        CBS_DROPDOWN_ | CBS_AUTOHSCROLL as u32,
    );
    label(&mut t, 7, 26, 50, 0, "例:");
    label(&mut t, 60, 26, 193, D_PREVIEW, "");
    check(&mut t, 7, 42, 50, D_BOLD, "太字");
    check(&mut t, 60, 42, 50, D_ITALIC, "斜体");
    check(&mut t, 113, 42, 56, D_STRIKE, "取り消し線");
    label(&mut t, 172, 42, 22, 0, "下線:");
    combo(&mut t, 195, 40, 58, D_UNDERLINE, CBS_DROPDOWNLIST as u32);
    label(&mut t, 7, 60, 50, 0, "フォント:");
    combo(
        &mut t,
        60,
        58,
        120,
        D_FONT,
        CBS_DROPDOWN_ | CBS_AUTOHSCROLL as u32,
    );
    label(&mut t, 186, 60, 28, 0, "サイズ:");
    combo(
        &mut t,
        215,
        58,
        38,
        D_SIZE,
        CBS_DROPDOWN_ | CBS_AUTOHSCROLL as u32,
    );
    check(&mut t, 7, 78, 50, D_WRAP, "折り返す");
    check(&mut t, 60, 78, 50, D_SHRINK, "縮小する");
    label(&mut t, 113, 78, 38, 0, "インデント:");
    combo(&mut t, 152, 76, 32, D_INDENT, CBS_DROPDOWNLIST as u32);
    label(&mut t, 190, 78, 24, 0, "向き:");
    combo(&mut t, 215, 76, 38, D_TURN, CBS_DROPDOWNLIST as u32);
    label(&mut t, 7, 98, 50, 0, "横の配置:");
    combo(&mut t, 60, 96, 80, D_ALIGN, CBS_DROPDOWNLIST as u32);
    label(&mut t, 148, 98, 20, 0, "縦:");
    combo(&mut t, 170, 96, 83, D_VALIGN, CBS_DROPDOWNLIST as u32);
    label(&mut t, 7, 118, 50, 0, "塗りつぶし:");
    button(&mut t, 60, 115, 60, D_FILL, "色を選ぶ...");
    button(&mut t, 124, 115, 40, D_FILL_NONE, "なし");
    label(&mut t, 170, 118, 83, D_FILL_LABEL, "");
    label(&mut t, 7, 136, 50, 0, "文字の色:");
    button(&mut t, 60, 133, 60, D_COLOR, "色を選ぶ...");
    button(&mut t, 124, 133, 40, D_COLOR_AUTO, "自動");
    label(&mut t, 170, 136, 83, D_COLOR_LABEL, "");
    label(&mut t, 7, 158, 50, 0, "罫線:");
    combo(&mut t, 60, 156, 90, D_BORDER, CBS_DROPDOWNLIST as u32);
    label(&mut t, 7, 176, 50, 0, "線:");
    combo(&mut t, 60, 174, 60, D_LINE, CBS_DROPDOWNLIST as u32);
    button(&mut t, 124, 173, 60, D_LINE_COLOR, "線の色...");
    label(&mut t, 190, 176, 63, D_LINE_LABEL, "");
    label(&mut t, 7, 195, 50, 0, "保護:");
    check(&mut t, 60, 195, 50, D_LOCK, "ロックする");
    check(
        &mut t,
        113,
        195,
        140,
        D_HIDE,
        "数式を見せない（シートの保護中）",
    );
    label(&mut t, 7, 216, 52, 0, "COBOL の型:");
    combo(
        &mut t,
        60,
        214,
        193,
        D_COBOL,
        CBS_DROPDOWN_ | CBS_AUTOHSCROLL as u32,
    );
    t.item(0, 60, 231, 193, 34, D_COBOL_INFO, CLASS_STATIC, "");
    t.item(
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        149,
        272,
        50,
        14,
        IDOK_,
        CLASS_BUTTON,
        "OK",
    );
    button(&mut t, 203, 272, 50, IDCANCEL_, "キャンセル");

    let base = with(|a| a.base_font()).unwrap_or((String::new(), 11.0));
    let mut state = FormatState {
        now: st.more.clone(),
        base,
        initial_fmt: fmt.as_deref().unwrap_or("General").to_owned(),
        initial_bold: st.bold.unwrap_or(false),
        initial_italic: st.italic.unwrap_or(false),
        sample: match value {
            Value::Number(_) => value,
            _ => Value::Number(1234.5),
        },
        sys,
        fill: Pick::Keep,
        color: Pick::Keep,
        line_color: 0,
        current_fill: st.fill_rgb().unwrap_or(0xFFFF00),
        current_color: st.color_rgb().unwrap_or(0xC00000),
        cobol,
        result: None,
    };
    let aligned = t.aligned();
    unsafe {
        DialogBoxIndirectParamW(
            None,
            aligned.as_ptr() as *const DLGTEMPLATE,
            Some(frame),
            Some(format_proc),
            LPARAM(&mut state as *mut FormatState as isize),
        );
    }
    let Some((style, border, cobol)) = state.result else {
        return;
    };
    let layers = |r| {
        let mut v = Vec::new();
        if !style.is_empty() {
            v.push((r, style.clone()));
        }
        if let Some((preset, line)) = border {
            v.extend(border_layers(r, preset, line));
        }
        v
    };
    match cobol {
        // 書式と罫線を 1 回の編集で（Undo 1 回で戻る）
        None => apply(layers),
        Some(ty) => apply_with_type(&ty, layers),
    }
}

/// 選択範囲の表の列の COBOL の型を変え、書式の層も付ける（1 回の編集で）。
fn apply_with_type(ty: &str, layers: impl Fn(Rect) -> Vec<(Rect, Style)>) {
    with(|a| {
        a.end_edit(true);
        let rects = match selection_rects(a) {
            Ok(r) => r,
            Err(e) => {
                info_box(a.frame, &e);
                return;
            }
        };
        let (_, l, _, r) = a.selection();
        let ncols = a.sheet().table.cols();
        let cols: Vec<u32> = (l..=r.min(ncols.saturating_sub(1))).collect();
        let (codec, sep) = a
            .fixed_last
            .as_ref()
            .map(|s| (s.codec, s.separator))
            .unwrap_or((
                yy_cobol::Codec::new(yy_cobol::Charset::Ms932),
                yy_sheet::fixed::RecordSep::Crlf,
            ));
        let sheet = a.sheet;
        let mut bad = None;
        let res = a.doc.edit(|b, _| {
            let sh = &mut b.sheets[sheet];
            if cols.is_empty() {
                bad = Some("COBOL の型は表の列に付けます".to_string());
                return Err(std::io::Error::other("type"));
            }
            for &c in &cols {
                if let Err(e) = yy_sheet::fixed::set_column_type(sh, c, ty, codec, sep) {
                    bad = Some(format!("{} 列: {e}", yy_sheet::col_name(c)));
                    return Err(std::io::Error::other("type"));
                }
            }
            let st = &mut sh.styles;
            for r in rects {
                for (rect, style) in layers(r) {
                    st.set(rect, style);
                }
            }
            Ok(())
        });
        if let Some(e) = bad {
            error_box(a.frame, &format!("COBOL の型を変えられませんでした。\n{e}"));
        } else if let Err(e) = res {
            error_box(a.frame, &format!("書式を付けられませんでした: {e}"));
        } else if let Some(spec) = a.sheet().fixed.clone() {
            set_status(&format!(
                "COBOL の型を {ty} にしました（レコード長 {} バイト）",
                spec.layout.record_len
            ));
        }
        a.after_edit();
        a.sync_formula();
        a.invalidate();
    });
}

/// COBOL の型の欄の下に、長さと意味（誤りなら理由）を出す。
fn cobol_info(hwnd: HWND, ty: &str) {
    let text = if ty.trim().is_empty() {
        "空なら変えません。例: X(10)・S9(7)V99 COMP-3（ヘルプに一覧）".to_string()
    } else {
        match yy_cobol::check_type(ty) {
            Ok((k, len)) => format!("{len} バイト: {}", yy_cobol::meaning(&k, len)),
            Err(e) => format!("誤り: {e}"),
        }
    };
    set_text(hwnd, D_COBOL_INFO, &text);
}

fn send(hwnd: HWND, id: u16, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendDlgItemMessageW(hwnd, id as i32, msg, WPARAM(w), LPARAM(l)).0 }
}

fn set_text(hwnd: HWND, id: u16, s: &str) {
    unsafe {
        let _ = SetDlgItemTextW(hwnd, id as i32, &HSTRING::from(s));
    }
}

fn get_text(hwnd: HWND, id: u16) -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetDlgItemTextW(hwnd, id as i32, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn add(hwnd: HWND, id: u16, s: &str) {
    let w = HSTRING::from(s);
    send(hwnd, id, CB_ADDSTRING, 0, w.as_ptr() as isize);
}

fn preview(hwnd: HWND, st: &FormatState, code: &str) {
    let text = match &st.sample {
        Value::Number(n) => {
            let f = yy_numfmt::format::parsed(code).format(FmtValue::Number(*n), st.sys);
            if f.overflow { "#####".into() } else { f.text }
        }
        _ => String::new(),
    };
    set_text(hwnd, D_PREVIEW, &text);
}

fn refresh_labels(hwnd: HWND, st: &FormatState) {
    set_text(hwnd, D_FILL_LABEL, &st.fill.label("なし"));
    set_text(hwnd, D_COLOR_LABEL, &st.color.label("自動"));
    set_text(hwnd, D_LINE_LABEL, &format!("#{:06X}", st.line_color));
}

/// アクティブなセルのフォントと大きさ（ダイアログに出す文字）。
fn shown_font(st: &FormatState) -> (String, String) {
    let font = st.now.font.as_deref().filter(|f| !f.is_empty());
    let size = st.now.size.filter(|z| *z > 0.0).unwrap_or(st.base.1);
    (font.unwrap_or(&st.base.0).to_owned(), size.to_string())
}

/// ダイアログで変えた、残りの書式。
fn more(hwnd: HWND, st: &FormatState) -> std::result::Result<More, &'static str> {
    let mut m = More::default();
    let on = |id: u16| unsafe { IsDlgButtonChecked(hwnd, id as i32) == BST_CHECKED.0 };
    let changed = |id, was: Option<bool>| Some(on(id)).filter(|v| *v != was.unwrap_or(false));
    m.strike = changed(D_STRIKE, st.now.strike);
    m.wrap = changed(D_WRAP, st.now.wrap);
    m.shrink = changed(D_SHRINK, st.now.shrink);
    m.hidden = changed(D_HIDE, st.now.hidden);
    m.unlocked = Some(!on(D_LOCK)).filter(|v| *v != st.now.unlocked.unwrap_or(false));
    let at = |id| usize::try_from(send(hwnd, id, CB_GETCURSEL, 0, 0)).ok();
    m.underline = at(D_UNDERLINE)
        .and_then(|i| UNDERLINES.get(i))
        .map(|u| u.0)
        .filter(|u| *u != st.now.underline.unwrap_or_default());
    m.indent = at(D_INDENT)
        .map(|i| i as u8)
        .filter(|i| *i != st.now.indent.unwrap_or(0).min(15));
    m.rotation = at(D_TURN)
        .and_then(|i| TURNS.get(i))
        .map(|t| t.0)
        .filter(|t| *t != st.now.rotation.unwrap_or(0));
    let (font, size) = shown_font(st);
    let text = get_text(hwnd, D_FONT).trim().to_owned();
    if text != font {
        // 標準のフォントは、名前を持たない
        m.font = Some(if text == st.base.0 { "" } else { &text }.into());
    }
    let text = get_text(hwnd, D_SIZE).trim().to_owned();
    if text != size {
        let z = text.parse::<f32>().unwrap_or(0.0);
        if !(1.0..=409.0).contains(&z) {
            return Err("文字の大きさは 1〜409 の数で入れてください。");
        }
        m.size = Some(if z == st.base.1 { 0.0 } else { z });
    }
    Ok(m)
}

extern "system" fn format_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam.0);
                let st = &*(lparam.0 as *const FormatState);
                for (code, _) in PRESETS {
                    add(hwnd, D_FMT, code);
                }
                set_text(hwnd, D_FMT, &st.initial_fmt);
                preview(hwnd, st, &st.initial_fmt);
                for (id, on) in [
                    (D_BOLD, st.initial_bold),
                    (D_ITALIC, st.initial_italic),
                    (D_STRIKE, st.now.strike.unwrap_or(false)),
                    (D_WRAP, st.now.wrap.unwrap_or(false)),
                    (D_SHRINK, st.now.shrink.unwrap_or(false)),
                    (D_LOCK, !st.now.unlocked.unwrap_or(false)),
                    (D_HIDE, st.now.hidden.unwrap_or(false)),
                ] {
                    let _ = CheckDlgButton(
                        hwnd,
                        id as i32,
                        if on { BST_CHECKED } else { BST_UNCHECKED },
                    );
                }
                for (_, name) in ALIGNS {
                    add(hwnd, D_ALIGN, name);
                }
                send(hwnd, D_ALIGN, CB_SETCURSEL, 0, 0);
                for (_, name) in VALIGNS {
                    add(hwnd, D_VALIGN, name);
                }
                send(hwnd, D_VALIGN, CB_SETCURSEL, 0, 0);
                let line = st.now.underline.unwrap_or_default();
                for (_, name) in UNDERLINES {
                    add(hwnd, D_UNDERLINE, name);
                }
                let i = UNDERLINES.iter().position(|u| u.0 == line).unwrap_or(0);
                send(hwnd, D_UNDERLINE, CB_SETCURSEL, i, 0);
                for name in FONTS {
                    add(hwnd, D_FONT, name);
                }
                for z in SIZES {
                    add(hwnd, D_SIZE, z);
                }
                let (font, size) = shown_font(st);
                set_text(hwnd, D_FONT, &font);
                set_text(hwnd, D_SIZE, &size);
                for i in 0..=15 {
                    add(hwnd, D_INDENT, &i.to_string());
                }
                let i = usize::from(st.now.indent.unwrap_or(0).min(15));
                send(hwnd, D_INDENT, CB_SETCURSEL, i, 0);
                for (_, name) in TURNS {
                    add(hwnd, D_TURN, name);
                }
                // 一覧にない角度なら、何も選ばない
                let turn = st.now.rotation.unwrap_or(0);
                if let Some(i) = TURNS.iter().position(|t| t.0 == turn) {
                    send(hwnd, D_TURN, CB_SETCURSEL, i, 0);
                }
                for (_, name) in BORDERS {
                    add(hwnd, D_BORDER, name);
                }
                send(hwnd, D_BORDER, CB_SETCURSEL, 0, 0);
                for (_, name) in LINES {
                    add(hwnd, D_LINE, name);
                }
                send(hwnd, D_LINE, CB_SETCURSEL, 0, 0);
                refresh_labels(hwnd, st);
                match &st.cobol {
                    Some(ty) => {
                        for p in COBOL_PRESETS {
                            add(hwnd, D_COBOL, p);
                        }
                        set_text(hwnd, D_COBOL, ty);
                        cobol_info(hwnd, ty);
                    }
                    None => {
                        let _ = EnableWindow(
                            GetDlgItem(Some(hwnd), D_COBOL as i32).unwrap_or_default(),
                            false,
                        );
                        set_text(
                            hwnd,
                            D_COBOL_INFO,
                            "COBOL の型は表の列に付けます（データ > 固定長のレイアウト、または表を開く）。マルチレイアウトでは、型はレイアウト（データ > マルチレイアウトの設定）で決まります",
                        );
                    }
                }
                1
            }
            WM_COMMAND => {
                let id = crate::loword(wparam.0) as u16;
                let code = crate::hiword(wparam.0);
                let st = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FormatState);
                match id {
                    D_FMT if code == CBN_EDITCHANGE_ => {
                        preview(hwnd, st, &get_text(hwnd, D_FMT));
                        1
                    }
                    D_FMT if code == CBN_SELCHANGE => {
                        let i = send(hwnd, D_FMT, CB_GETCURSEL, 0, 0);
                        if let Some((c, _)) = usize::try_from(i).ok().and_then(|i| PRESETS.get(i)) {
                            preview(hwnd, st, c);
                        }
                        1
                    }
                    D_COBOL if code == CBN_EDITCHANGE_ => {
                        cobol_info(hwnd, &get_text(hwnd, D_COBOL));
                        1
                    }
                    D_COBOL if code == CBN_SELCHANGE => {
                        let i = send(hwnd, D_COBOL, CB_GETCURSEL, 0, 0);
                        if let Some(p) = usize::try_from(i).ok().and_then(|i| COBOL_PRESETS.get(i))
                        {
                            cobol_info(hwnd, p);
                        }
                        1
                    }
                    D_FILL | D_COLOR | D_LINE_COLOR => {
                        let initial = match id {
                            D_FILL => st.current_fill,
                            D_COLOR => st.current_color,
                            _ => st.line_color,
                        };
                        if let Some(c) = pick_color(hwnd, initial) {
                            match id {
                                D_FILL => st.fill = Pick::Rgb(c),
                                D_COLOR => st.color = Pick::Rgb(c),
                                _ => st.line_color = c,
                            }
                            refresh_labels(hwnd, st);
                        }
                        1
                    }
                    D_FILL_NONE => {
                        st.fill = Pick::Clear;
                        refresh_labels(hwnd, st);
                        1
                    }
                    D_COLOR_AUTO => {
                        st.color = Pick::Clear;
                        refresh_labels(hwnd, st);
                        1
                    }
                    IDOK_ => {
                        let mut style = Style::default();
                        let fmt = get_text(hwnd, D_FMT).trim().to_owned();
                        if !fmt.is_empty() && fmt != st.initial_fmt {
                            style.num_fmt = Some(Arc::from(fmt.as_str()));
                        }
                        let bold = IsDlgButtonChecked(hwnd, D_BOLD as i32) == BST_CHECKED.0;
                        if bold != st.initial_bold {
                            style.bold = Some(bold);
                        }
                        let italic = IsDlgButtonChecked(hwnd, D_ITALIC as i32) == BST_CHECKED.0;
                        if italic != st.initial_italic {
                            style.italic = Some(italic);
                        }
                        let at =
                            |id| usize::try_from(send(hwnd, id, CB_GETCURSEL, 0, 0)).unwrap_or(0);
                        style.align = ALIGNS.get(at(D_ALIGN)).and_then(|a| a.0);
                        style.fill = st.fill.value();
                        style.more = match more(hwnd, st) {
                            Ok(m) => m,
                            Err(e) => {
                                error_box(hwnd, e);
                                return 1;
                            }
                        };
                        style.more.valign = VALIGNS.get(at(D_VALIGN)).and_then(|a| a.0);
                        style.color = st.color.value();
                        let border = BORDERS.get(at(D_BORDER)).and_then(|b| b.0).map(|p| {
                            (
                                p,
                                Line {
                                    style: LINES.get(at(D_LINE)).map_or(LineStyle::Thin, |l| l.0),
                                    color: st.line_color,
                                },
                            )
                        });
                        // COBOL の型（変えたときだけ。誤りなら閉じない）
                        let ty = get_text(hwnd, D_COBOL).trim().to_owned();
                        let cobol = match &st.cobol {
                            Some(init) if !ty.is_empty() && ty != *init => {
                                if let Err(e) = yy_cobol::check_type(&ty) {
                                    error_box(hwnd, &format!("COBOL の型に誤りがあります。\n{e}"));
                                    return 1;
                                }
                                Some(ty)
                            }
                            _ => None,
                        };
                        st.result = Some((style, border, cobol));
                        let _ = EndDialog(hwnd, IDOK_ as isize);
                        1
                    }
                    IDCANCEL_ => {
                        let _ = EndDialog(hwnd, IDCANCEL_ as isize);
                        1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}
