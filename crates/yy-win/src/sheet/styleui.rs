//! 塗りつぶしの効果（網かけ・グラデーション）と斜めの罫線、上付き・下付き。

use yy_sheet::style::{
    Diagonal, Gradient, Line, LineStyle, More, NO_COLOR, Pattern, Rgb, Script, Style,
};

use super::form::Form;
use super::*;

pub(super) const ID_SUPER: u16 = 760;
pub(super) const ID_SUB: u16 = 761;
pub(super) const ID_EFFECT: u16 = 762;
pub(super) const ID_DIAGONAL: u16 = 763;

/// 網かけの種類（ファイルの名前・画面の名前。Excel の並び）。
const HATCHES: [(&str, &str); 17] = [
    ("darkGray", "灰色 75%"),
    ("mediumGray", "灰色 50%"),
    ("lightGray", "灰色 25%"),
    ("gray125", "灰色 12.5%"),
    ("gray0625", "灰色 6.25%"),
    ("darkHorizontal", "横縞"),
    ("darkVertical", "縦縞"),
    ("darkDown", "右下がりの斜線縞"),
    ("darkUp", "左下がりの斜線縞"),
    ("darkGrid", "左下がりの斜線格子"),
    ("darkTrellis", "極太線の左下がりの斜線格子"),
    ("lightHorizontal", "実線の横線"),
    ("lightVertical", "実線の縦線"),
    ("lightDown", "実線の右下がりの斜線"),
    ("lightUp", "実線の左下がりの斜線"),
    ("lightGrid", "実線の格子"),
    ("lightTrellis", "実線の斜線格子"),
];

/// グラデーションの向き（画面の名前・角度・中心）。
const WAYS: [(&str, Option<f32>, [f32; 4]); 9] = [
    ("上から下", Some(90.0), [0.0; 4]),
    ("左から右", Some(0.0), [0.0; 4]),
    ("左上から右下", Some(45.0), [0.0; 4]),
    ("右上から左下", Some(135.0), [0.0; 4]),
    ("左上の角から", None, [0.0, 1.0, 0.0, 1.0]),
    ("右上の角から", None, [1.0, 0.0, 0.0, 1.0]),
    ("左下の角から", None, [0.0, 1.0, 1.0, 0.0]),
    ("右下の角から", None, [1.0, 0.0, 1.0, 0.0]),
    ("中央から", None, [0.5; 4]),
];

fn current() -> Option<(HWND, Style)> {
    with(|a| {
        a.end_edit(true);
        (a.frame, a.sheet().style_at(a.cur.0, a.cur.1))
    })
}

fn effect() {
    let Some((frame, st)) = current() else { return };
    let mut f = Form::new("塗りつぶしの効果");
    let (mut mode, mut hatch, mut fore) = (0, 0, None);
    let mut grad = (0xFF_FFFF, 0x00_70C0, 0, false);
    match &st.more.pattern {
        Some(Pattern::Hatch(n, c)) => {
            mode = 1;
            hatch = HATCHES.iter().position(|h| h.0 == &**n).unwrap_or(0);
            fore = Some(*c).filter(|c| *c != NO_COLOR);
        }
        Some(Pattern::Gradient(g)) if g.stops.len() > 1 => {
            mode = 2;
            let near = |w: &(&str, Option<f32>, [f32; 4])| match (w.1, g.angle) {
                (Some(a), Some(b)) => (a - b).abs() < 1.0,
                (None, None) => w.2 == g.center,
                _ => false,
            };
            grad = (
                g.stops[0].1,
                g.stops[1].1,
                WAYS.iter().position(near).unwrap_or(0),
                g.stops.len() > 2,
            );
        }
        _ => {}
    }
    let kind = f.choice(
        "塗り方:",
        &["1 色（またはなし）", "網かけ", "グラデーション"],
        mode,
    );
    let back = f.color("背景の色:", st.fill_rgb(), Some("なし"));
    f.note("網かけのとき:", 1);
    let shape = f.choice("模様:", &HATCHES.map(|h| h.1), hatch);
    let line = f.color("模様の色:", fore, Some("自動"));
    f.note("グラデーションのとき:", 1);
    let one = f.color("始めの色:", Some(grad.0), None);
    let two = f.color("終わりの色:", Some(grad.1), None);
    let way = f.choice("向き:", &WAYS.map(|w| w.0), grad.2);
    let back_again = f.check("終わりで始めの色に戻す", grad.3);
    let Some(a) = f.show(frame, &|_| Ok(())) else {
        return;
    };
    let pattern = match a.pick(kind) {
        1 => Pattern::Hatch(
            HATCHES[a.pick(shape)].0.into(),
            a.color(line).unwrap_or(NO_COLOR),
        ),
        2 => {
            let w = WAYS[a.pick(way)];
            let (x, y) = (a.color(one).unwrap_or(0), a.color(two).unwrap_or(0));
            let stops = if a.on(back_again) {
                vec![(0.0, x), (0.5, y), (1.0, x)]
            } else {
                vec![(0.0, x), (1.0, y)]
            };
            Pattern::Gradient(Arc::new(Gradient {
                angle: w.1,
                center: w.2,
                stops,
            }))
        }
        _ => Pattern::Plain,
    };
    format::apply_style(Style {
        fill: Some(a.color(back).unwrap_or(NO_COLOR)),
        more: More {
            pattern: Some(pattern),
            ..More::default()
        },
        ..Style::default()
    });
}

fn diagonal() {
    let Some((frame, st)) = current() else { return };
    let now = st.more.diagonal.filter(|d| d.line.style != LineStyle::None);
    let mut f = Form::new("斜めの罫線");
    let down = f.check("左上から右下（＼）", now.is_none_or(|d| d.down));
    let up = f.check("左下から右上（／）", now.is_some_and(|d| d.up));
    let kinds = format::LINES.map(|l| l.1);
    let at = now.and_then(|d| format::LINES.iter().position(|l| l.0 == d.line.style));
    let kind = f.choice("線の種類:", &kinds, at.unwrap_or(0));
    let color = f.color(
        "線の色:",
        now.map(|d| d.line.color).filter(|c| *c != 0),
        Some("自動"),
    );
    let none = f.button("斜線を消す");
    let Some(a) = f.show(frame, &|_| Ok(())) else {
        return;
    };
    let (mut d, u) = (a.on(down), a.on(up));
    let mut style = format::LINES[a.pick(kind)].0;
    if a.button == Some(none) || !d && !u {
        (d, style) = (false, LineStyle::None);
    }
    format::apply_style(Style {
        more: More {
            diagonal: Some(Diagonal {
                up: u && style != LineStyle::None,
                down: d,
                line: Line {
                    style,
                    color: a.color(color).unwrap_or(0) as Rgb,
                },
            }),
            ..More::default()
        },
        ..Style::default()
    });
}

/// 上付き・下付きを切り替える。
fn script(to: Script) {
    let now = with(|a| {
        a.rich_now()
            .unwrap_or_else(|| a.sheet().style_at(a.cur.0, a.cur.1))
            .more
            .script
    });
    let same = now.flatten() == Some(to);
    format::apply_style(Style {
        more: More {
            script: Some(if same { Script::Base } else { to }),
            ..More::default()
        },
        ..Style::default()
    });
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_SUPER => script(Script::Super),
        ID_SUB => script(Script::Sub),
        ID_EFFECT => effect(),
        ID_DIAGONAL => diagonal(),
        _ => return false,
    }
    true
}
