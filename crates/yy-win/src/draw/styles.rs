//! 「書式」メニュー: 図形の回転・透明度・グラデーションなどと、線の矢じり・文字の位置など。
use super::*;
use yy_draw::style::{self, DASHES, GRADIENTS, HEADS};

pub(super) const ROTATE: u16 = 200;
pub(super) const ROTATE_LEFT: u16 = 201;
pub(super) const ROTATE_RIGHT: u16 = 202;
pub(super) const OPACITY: u16 = 203;
pub(super) const SHADOW: u16 = 204;
pub(super) const NO_FILL: u16 = 205;
pub(super) const NO_STROKE: u16 = 206;
pub(super) const WRAP: u16 = 207;
pub(super) const UNDERLINE: u16 = 208;
pub(super) const VERTICAL: u16 = 209;
const PADDING: u16 = 210;
pub(super) const LABEL_BACK: u16 = 211;
const LABEL_BACK_NONE: u16 = 212;
pub(super) const FONT: u16 = 213;
pub(super) const DOUBLE: u16 = 214;
const HEAD_SIZE: u16 = 215;
pub(super) const LABEL_SIZE: u16 = 216;
pub(super) const START_LABEL: u16 = 217;
pub(super) const END_LABEL: u16 = 218;
pub(super) const LABEL_PLACE: u16 = 219;
const LABEL_USUAL: u16 = 220;
const LINK: u16 = 221;
const TOOLTIP: u16 = 222;
const ATTRIBUTES: u16 = 223;
const OPEN_LINK: u16 = 224;
pub(super) const PAGE_COLOR: u16 = 225;
pub(super) const PAGE_WHITE: u16 = 226;
const FILL_OPACITY: u16 = 227;
const STROKE_OPACITY: u16 = 228;
pub(super) const WIDE: u16 = 229;
const GRADIENT_NONE: u16 = 230;
/// 続く番号が `GRADIENTS`。
const GRADIENT: u16 = 231;
const WIDE_FILL: u16 = 236;
const WIDE_PLAIN: u16 = 237;
const WIDE_SIZE: u16 = 238;
const PULL: u16 = 239;
/// 続く番号が `DASHES`。
const DASH: u16 = 240;
/// 「なし」と、続く番号が `HEADS`。
const START: u16 = 250;
const END: u16 = 300;
const LAST: u16 = 349;

/// 選んだ図形・線を変える操作。
type Edit = Box<dyn Fn(&mut Document, &[Id]) -> std::result::Result<(), String>>;

pub(super) fn add_menu(root: HMENU) -> Result<()> {
    unsafe {
        let popup = |items: &[(u16, &str)]| -> Result<HMENU> {
            let menu = CreatePopupMenu()?;
            for (id, label) in items {
                let flags = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
                AppendMenuW(menu, flags, *id as usize, &HSTRING::from(*label))?;
            }
            Ok(menu)
        };
        let sub = |parent: HMENU, menu: HMENU, label: &str| {
            AppendMenuW(parent, MF_POPUP, menu.0 as usize, &HSTRING::from(label))
        };
        let menu = popup(&[
            (ROTATE, "図形の回転角度…"),
            (ROTATE_LEFT, "左に 90° 回転"),
            (ROTATE_RIGHT, "右に 90° 回転"),
            (0, ""),
            (OPACITY, "不透明度…"),
            (FILL_OPACITY, "塗りだけの不透明度…"),
            (STROKE_OPACITY, "枠線だけの不透明度…"),
            (SHADOW, "影"),
            (NO_FILL, "塗りなし"),
            (NO_STROKE, "枠線なし"),
        ])?;
        let mut items = vec![(GRADIENT_NONE, "なし")];
        items.extend((GRADIENT..).zip(GRADIENTS));
        sub(menu, popup(&items)?, "グラデーション")?;
        let items: Vec<_> = (DASH..).zip(DASHES.iter().map(|d| d.1)).collect();
        sub(menu, popup(&items)?, "線の種類")?;
        for (first, label) in [(START, "始点の矢じり"), (END, "終点の矢じり")] {
            let mut items = vec![(first, "なし")];
            items.extend((first + 1..).zip(HEADS.iter().map(|h| h.2)));
            sub(menu, popup(&items)?, label)?;
        }
        AppendMenuW(menu, MF_STRING, HEAD_SIZE as usize, w!("矢じりの大きさ…"))?;
        AppendMenuW(menu, MF_STRING, DOUBLE as usize, w!("二重線"))?;
        let items = popup(&[
            (WIDE, "太い矢印にする"),
            (WIDE_SIZE, "太さと頭の大きさ…"),
            (WIDE_FILL, "塗りの色…"),
            (WIDE_PLAIN, "塗りをなくす"),
        ])?;
        sub(menu, items, "太い矢印")?;
        AppendMenuW(
            menu,
            MF_STRING,
            PULL as usize,
            w!("直交線・曲線を draw.io と同じ通り方にする"),
        )?;
        let items = popup(&[
            (WRAP, "図形の幅で折り返す"),
            (UNDERLINE, "下線"),
            (VERTICAL, "縦向き（下から上へ）"),
            (PADDING, "文字の余白…"),
            (LABEL_BACK, "文字の背景色…"),
            (LABEL_BACK_NONE, "文字の背景をなくす"),
            (FONT, "この図形・線だけのフォント…"),
        ])?;
        sub(menu, items, "文字")?;
        let items = popup(&[
            (START_LABEL, "始点の文字…"),
            (END_LABEL, "終点の文字…"),
            (LABEL_PLACE, "文字の位置…"),
            (LABEL_USUAL, "文字を既定の位置に戻す"),
            (LABEL_SIZE, "文字の大きさ…"),
        ])?;
        sub(menu, items, "線の文字")?;
        let items = popup(&[
            (LINK, "リンク…"),
            (OPEN_LINK, "リンクを開く"),
            (TOOLTIP, "ツールチップ…"),
            (ATTRIBUTES, "独自の属性…"),
        ])?;
        sub(menu, items, "リンク・情報")?;
        AppendMenuW(menu, MF_SEPARATOR, 0, w!(""))?;
        AppendMenuW(menu, MF_STRING, PAGE_COLOR as usize, w!("ページの背景色…"))?;
        AppendMenuW(
            menu,
            MF_STRING,
            PAGE_WHITE as usize,
            w!("ページの背景を白に戻す"),
        )?;
        sub(root, menu, "書式")
    }
}

/// 右の欄のボタンで出す選択肢（線の種類・グラデーション・矢じり）。
pub(super) fn popup_for(button: u16) -> Result<HMENU> {
    let mut items: Vec<(u16, &str)> = vec![];
    match button {
        panel::DASH_MENU => items.extend((DASH..).zip(DASHES.iter().map(|d| d.1))),
        panel::GRADIENT_MENU => {
            items.push((GRADIENT_NONE, "なし"));
            items.extend((GRADIENT..).zip(GRADIENTS));
        }
        _ => {
            let first = if button == panel::START_MENU {
                START
            } else {
                END
            };
            items.push((first, "なし"));
            items.extend((first + 1..).zip(HEADS.iter().map(|h| h.2)));
            items.extend([(0, ""), (HEAD_SIZE, "矢じりの大きさ…")]);
        }
    }
    let menu = unsafe { CreatePopupMenu()? };
    fill_menu(menu, &items)?;
    Ok(menu)
}

/// 選んでいる最初の図形と線。
fn first(doc: &Document, selected: &[Id]) -> (Option<Node>, Option<Connector>) {
    let node = doc.nodes.iter().find(|n| selected.contains(&n.id));
    let line = doc.connectors.iter().find(|c| selected.contains(&c.id));
    (node.cloned(), line.cloned())
}
/// 選んだ図形・線を変える。変えるものがなければエラー。
fn nodes(edit: impl Fn(&mut Node) + 'static) -> Edit {
    each(edit, |_| {}, true, false)
}
fn lines(edit: impl Fn(&mut Connector) + 'static) -> Edit {
    each(|_| {}, edit, false, true)
}
fn both(node: impl Fn(&mut Node) + 'static, line: impl Fn(&mut Connector) + 'static) -> Edit {
    each(node, line, true, true)
}
fn each(
    node: impl Fn(&mut Node) + 'static,
    line: impl Fn(&mut Connector) + 'static,
    on_nodes: bool,
    on_lines: bool,
) -> Edit {
    Box::new(move |doc, selected| {
        let mut found = false;
        let targets = doc.nodes.iter_mut().filter(|n| on_nodes && !n.locked);
        for n in targets.filter(|n| selected.contains(&n.id)) {
            node(n);
            found = true;
        }
        let targets = doc.connectors.iter_mut().filter(|_| on_lines);
        for c in targets.filter(|c| selected.contains(&c.id)) {
            line(c);
            found = true;
        }
        if found {
            return Ok(());
        }
        Err(match (on_nodes, on_lines) {
            (true, true) => "変更する図形・線を選択してください",
            (true, false) => "変更する図形を選択してください",
            _ => "変更する線を選択してください",
        }
        .into())
    })
}
/// 入力した数値。`count` 個でなければ `None`。
fn numbers(input: &str, count: usize) -> Option<Vec<f64>> {
    let values: Vec<f64> = input
        .split([',', '、', ' ', '　'])
        .filter(|v| !v.is_empty())
        .map(|v| v.trim_end_matches(['%', '°']).parse().ok())
        .collect::<Option<_>>()?;
    (values.len() == count && values.iter().all(|v| v.is_finite())).then_some(values)
}
/// 開いてよいリンクか（Web とメールだけ。ファイルやプログラムは開かない）。
fn web_link(link: &str) -> bool {
    let link = link.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| link.starts_with(p))
}
fn attributes(meta: &Meta) -> String {
    let items = meta.attributes.iter().map(|(k, v)| format!("{k}={v}"));
    items.collect::<Vec<_>>().join("; ")
}
fn parse_attributes(input: &str) -> Option<Vec<(String, String)>> {
    input
        .split(';')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| {
            let (k, v) = v.split_once('=')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_owned(), v.trim().to_owned()))
        })
        .collect()
}

/// 入力のいらない操作。
fn simple(id: u16, doc: &Document, selected: &[Id]) -> Option<Edit> {
    let (n, c) = first(doc, selected);
    // 切り替えは、最初に選んだものの逆の状態にすべてをそろえる
    let node_on = |get: fn(&NodeStyle) -> bool| !n.as_ref().is_some_and(|n| get(&n.style));
    Some(match id {
        ROTATE_LEFT | ROTATE_RIGHT => {
            let d = if id == ROTATE_LEFT { -90. } else { 90. };
            nodes(move |n| {
                if n.shape != Shape::Junction {
                    n.style.rotation = style::normalize_angle(n.style.rotation + d);
                }
            })
        }
        SHADOW => {
            let on = match (&n, &c) {
                (Some(n), _) => !n.style.shadow,
                (_, Some(c)) => !c.style.shadow,
                _ => true,
            };
            both(move |n| n.style.shadow = on, move |c| c.style.shadow = on)
        }
        NO_FILL => {
            let on = node_on(|s| s.no_fill);
            nodes(move |n| n.style.no_fill = on)
        }
        NO_STROKE => {
            let on = node_on(|s| s.no_stroke);
            nodes(move |n| n.style.no_stroke = on)
        }
        WRAP => {
            let on = node_on(|s| s.wrap);
            nodes(move |n| n.style.wrap = on)
        }
        VERTICAL => {
            let on = node_on(|s| s.vertical);
            nodes(move |n| n.style.vertical = on)
        }
        UNDERLINE => {
            let on = match (&n, &c) {
                (Some(n), _) => !n.style.underline,
                (_, Some(c)) => !c.style.underline,
                _ => true,
            };
            both(
                move |n| n.style.underline = on,
                move |c| c.style.underline = on,
            )
        }
        LABEL_BACK_NONE => both(
            |n| n.style.label_background = None,
            |c| {
                c.style.label_background = None;
                for l in &mut c.style.labels {
                    l.background = None;
                }
            },
        ),
        DOUBLE => {
            let on = !c.is_some_and(|c| c.style.double);
            lines(move |c| c.style.double = on)
        }
        WIDE => {
            let on = c.is_none_or(|c| c.style.wide.is_none());
            lines(move |c| {
                if !on {
                    c.style.wide = None;
                } else if c.style.wide.is_none() {
                    c.style.wide = Some(Wide::default());
                }
            })
        }
        WIDE_PLAIN => lines(|c| {
            if let Some(w) = &mut c.style.wide {
                w.fill = None;
            }
        }),
        PULL => {
            let on = !c.is_some_and(|c| c.style.pull);
            lines(move |c| {
                c.style.pull = on;
            })
        }
        LABEL_USUAL => lines(|c| c.style.label_place = None),
        GRADIENT_NONE => nodes(|n| n.style.gradient = None),
        _ if (DASH..DASH + DASHES.len() as u16).contains(&id) => {
            let dash = DASHES[usize::from(id - DASH)].0;
            both(
                move |n| n.style.dash = dash.to_vec(),
                move |c| {
                    c.dashed = !dash.is_empty();
                    c.style.dash = if dash == style::LINE_DASH {
                        vec![]
                    } else {
                        dash.to_vec()
                    };
                },
            )
        }
        START | END => lines(move |c| {
            if id == START {
                c.arrow_start = false;
            } else {
                c.arrow_end = false;
            }
        }),
        _ if (START..=LAST).contains(&id) => {
            let end = id > END;
            let (kind, filled, _) =
                *HEADS.get(usize::from(id - if end { END } else { START }) - 1)?;
            lines(move |c| {
                let (on, head) = if end {
                    (&mut c.arrow_end, &mut c.style.end)
                } else {
                    (&mut c.arrow_start, &mut c.style.start)
                };
                *on = true;
                (head.kind, head.filled) = (kind, filled);
            })
        }
        _ => return None,
    })
}
/// 数値・文字を尋ねる操作の、説明と最初の値。
fn question(id: u16, doc: &Document, selected: &[Id]) -> Option<(&'static str, String)> {
    let (n, c) = first(doc, selected);
    let node = n.as_ref().map(|n| &n.style);
    let line = c.as_ref().map(|c| &c.style);
    let meta = node.map(|s| &s.meta).or(line.map(|s| &s.meta));
    let end_text = |end: bool| {
        let near = |l: &&LineLabel| {
            if end {
                l.place.at > 0.5
            } else {
                l.place.at < -0.5
            }
        };
        let label = line.and_then(|s| s.labels.iter().find(near));
        label.map_or(String::new(), |l| l.text.clone())
    };
    Some(match id {
        ROTATE => (
            "時計回りの角度 (-180～180°)",
            node.map_or(0., |s| s.rotation).to_string(),
        ),
        OPACITY => (
            "不透明度 (0～100 %)",
            node.map(|s| s.opacity)
                .or(line.map(|s| s.opacity))
                .unwrap_or(100)
                .to_string(),
        ),
        FILL_OPACITY => (
            "塗りの不透明度 (0～100 %)",
            node.map_or(100, |s| s.fill_opacity).to_string(),
        ),
        STROKE_OPACITY => (
            "枠線の不透明度 (0～100 %)",
            node.map_or(100, |s| s.stroke_opacity).to_string(),
        ),
        WIDE_SIZE => {
            let w = line.and_then(|s| s.wide.clone()).unwrap_or_default();
            let [a, b] = w.heads;
            (
                "帯の太さ, 始点の頭の長さ, 広がり, 終点の頭の長さ, 広がり (DIP)",
                format!("{}, {}, {}, {}, {}", w.width, a.0, a.1, b.0, b.1),
            )
        }
        PADDING => (
            "左, 上, 右, 下の余白 (DIP)",
            node.map_or([0.; 4], |s| s.padding)
                .map(|v| v.to_string())
                .join(", "),
        ),
        FONT => (
            "フォント名 (空欄なら図のフォント)",
            node.map(|s| &s.font)
                .or(line.map(|s| &s.font))
                .cloned()
                .unwrap_or_default(),
        ),
        HEAD_SIZE => (
            "始点, 終点の矢じりの大きさ (0～500 DIP)",
            line.map_or("8, 8".into(), |s| {
                format!("{}, {}", s.start.size, s.end.size)
            }),
        ),
        LABEL_SIZE => (
            "線の文字の大きさ (4～512 DIP)",
            line.map_or(style::LINE_FONT_SIZE, |s| s.label_size)
                .to_string(),
        ),
        START_LABEL => ("始点の近くの文字 (空欄なら消す)", end_text(false)),
        END_LABEL => ("終点の近くの文字 (空欄なら消す)", end_text(true)),
        LABEL_PLACE => {
            let p = line.and_then(|s| s.label_place).unwrap_or_default();
            (
                "線に沿った位置 (始点 -100～終点 100), 線からの離れ, 横のずれ, 縦のずれ",
                format!(
                    "{}, {}, {}, {}",
                    (p.at * 1e4).round() / 100.,
                    p.shift,
                    p.offset.x,
                    p.offset.y
                ),
            )
        }
        LINK => (
            "リンク先の URL (空欄なら消す)",
            meta.map_or(String::new(), |m| m.link.clone()),
        ),
        TOOLTIP => (
            "図形を指したときに出す説明 (空欄なら消す)",
            meta.map_or(String::new(), |m| m.tooltip.clone()),
        ),
        ATTRIBUTES => (
            "名前=値; 名前=値 … (空欄なら消す)",
            meta.map_or(String::new(), attributes),
        ),
        _ => return None,
    })
}
/// `question` の答えによる操作。
fn answered(id: u16, input: String) -> std::result::Result<Edit, String> {
    let get = |count| numbers(&input, count).ok_or("数値を確認してください".to_owned());
    Ok(match id {
        ROTATE => {
            let angle = style::normalize_angle(get(1)?[0]);
            nodes(move |n| {
                if n.shape != Shape::Junction {
                    n.style.rotation = angle;
                }
            })
        }
        OPACITY => {
            let v = get(1)?[0];
            if !(0.0..=100.).contains(&v) {
                return Err("不透明度は 0～100 で指定してください".into());
            }
            let v = v.round() as u8;
            both(move |n| n.style.opacity = v, move |c| c.style.opacity = v)
        }
        FILL_OPACITY | STROKE_OPACITY => {
            let v = get(1)?[0];
            if !(0.0..=100.).contains(&v) {
                return Err("不透明度は 0～100 で指定してください".into());
            }
            let v = v.round() as u8;
            nodes(move |n| {
                if id == FILL_OPACITY {
                    n.style.fill_opacity = v;
                } else {
                    n.style.stroke_opacity = v;
                }
            })
        }
        WIDE_SIZE => {
            let v = get(5)?;
            lines(move |c| {
                let w = c.style.wide.get_or_insert_default();
                w.width = v[0];
                w.heads = [(v[1], v[2]), (v[3], v[4])];
            })
        }
        PADDING => {
            let v = get(4)?;
            nodes(move |n| n.style.padding = [v[0], v[1], v[2], v[3]])
        }
        FONT => {
            let font = input.trim().to_owned();
            let other = font.clone();
            both(
                move |n| n.style.font.clone_from(&font),
                move |c| c.style.font.clone_from(&other),
            )
        }
        HEAD_SIZE => {
            let v = get(2)?;
            lines(move |c| (c.style.start.size, c.style.end.size) = (v[0], v[1]))
        }
        LABEL_SIZE => {
            let v = get(1)?[0];
            lines(move |c| c.style.label_size = v)
        }
        LABEL_PLACE => {
            let v = get(4)?;
            if !(-100.0..=100.).contains(&v[0]) {
                return Err("線に沿った位置は -100～100 で指定してください".into());
            }
            let place = Place {
                at: v[0] / 100.,
                shift: v[1],
                offset: Point::new(v[2], v[3]),
            };
            lines(move |c| c.style.label_place = Some(place))
        }
        START_LABEL | END_LABEL => {
            let end = id == END_LABEL;
            lines(move |c| {
                let labels = &mut c.style.labels;
                let near = |l: &LineLabel| {
                    if end {
                        l.place.at > 0.5
                    } else {
                        l.place.at < -0.5
                    }
                };
                match labels.iter().position(near) {
                    Some(i) if input.is_empty() => {
                        labels.remove(i);
                    }
                    Some(i) => labels[i].text.clone_from(&input),
                    None if input.is_empty() => {}
                    None => labels.push(LineLabel::at_end(input.clone(), end, c.text.color)),
                }
            })
        }
        LINK | TOOLTIP | ATTRIBUTES => {
            let set: std::rc::Rc<dyn Fn(&mut Meta)> = if id == ATTRIBUTES {
                let list = parse_attributes(&input)
                    .ok_or("属性は「名前=値」を「;」で区切って指定してください")?;
                std::rc::Rc::new(move |m| m.attributes.clone_from(&list))
            } else {
                let input = input.trim().to_owned();
                std::rc::Rc::new(move |m| {
                    if id == LINK {
                        m.link.clone_from(&input);
                    } else {
                        m.tooltip.clone_from(&input);
                    }
                })
            };
            let other = set.clone();
            both(
                move |n| set(&mut n.style.meta),
                move |c| other(&mut c.style.meta),
            )
        }
        _ => return Err("不明な操作です".into()),
    })
}
/// 色を選ぶ操作の、最初の色。
fn color(id: u16, doc: &Document, selected: &[Id]) -> Option<u32> {
    let (n, c) = first(doc, selected);
    match id {
        PAGE_COLOR => Some(doc.pages[doc.active_page].background.unwrap_or(0xffffff)),
        LABEL_BACK => Some(
            n.and_then(|n| n.style.label_background)
                .or(c.and_then(|c| c.style.label_background))
                .unwrap_or(0xffffff),
        ),
        WIDE_FILL => Some(
            c.and_then(|c| c.style.wide.as_ref().and_then(|w| w.fill))
                .unwrap_or(0xffffff),
        ),
        _ if (GRADIENT..GRADIENT + GRADIENTS.len() as u16).contains(&id) => {
            Some(n.map_or(0xffffff, |n| n.style.gradient.map_or(0xffffff, |g| g.0)))
        }
        _ => None,
    }
}
fn colored(id: u16, color: u32) -> Edit {
    match id {
        PAGE_COLOR => page_color(Some(color)),
        LABEL_BACK => both(
            move |n| n.style.label_background = Some(color),
            move |c| c.style.label_background = Some(color),
        ),
        WIDE_FILL => lines(move |c| c.style.wide.get_or_insert_default().fill = Some(color)),
        _ => {
            let direction = (id - GRADIENT) as u8;
            nodes(move |n| n.style.gradient = Some((color, direction)))
        }
    }
}
fn page_color(color: Option<u32>) -> Edit {
    Box::new(move |doc, _| {
        let page = doc.active_page;
        doc.pages[page].background = color.filter(|c| *c != 0xffffff);
        Ok(())
    })
}

pub(super) fn handle(hwnd: HWND, id: u16) -> bool {
    if !(ROTATE..=LAST).contains(&id) {
        return false;
    }
    if !with(|a| a.apply_properties()).unwrap_or(false) {
        return true;
    }
    let ask = |get: &dyn Fn(&Document, &[Id]) -> bool| {
        with(|a| get(&a.tabs[a.tab].doc, &a.tabs[a.tab].selected)).unwrap_or(false)
    };
    if id == OPEN_LINK {
        open_link();
        return true;
    }
    if id != PAGE_COLOR && id != PAGE_WHITE && ask(&|_, s| s.is_empty()) {
        with(|a| a.status("変更する図形・線を選択してください"));
        return true;
    }
    let state = with(|a| {
        let tab = &a.tabs[a.tab];
        (
            simple(id, &tab.doc, &tab.selected),
            question(id, &tab.doc, &tab.selected),
            color(id, &tab.doc, &tab.selected),
        )
    });
    let edit = match state {
        _ if id == PAGE_WHITE => page_color(None),
        Some((Some(edit), _, _)) => edit,
        Some((_, Some((label, initial)), _)) => {
            let Some(input) = crate::goto::prompt_text(hwnd, "書式", label, &initial) else {
                return true;
            };
            match answered(id, input) {
                Ok(edit) => edit,
                Err(e) => {
                    error_box(hwnd, &e);
                    return true;
                }
            }
        }
        Some((_, _, Some(initial))) => {
            let Some(color) = colors::pick(hwnd, initial) else {
                return true;
            };
            colored(id, color)
        }
        _ => return true,
    };
    with(|a| a.apply_style(&edit));
    true
}
fn open_link() {
    let link = with(|a| {
        let tab = &a.tabs[a.tab];
        let (n, c) = first(&tab.doc, &tab.selected);
        // 取り込めなかった画像は、画像の場所を開く
        let link = n
            .map(|n| {
                if n.style.meta.link.is_empty() {
                    n.style.picture.clone()
                } else {
                    n.style.meta.link.clone()
                }
            })
            .or(c.map(|c| c.style.meta.link.clone()))
            .unwrap_or_default();
        if web_link(&link) {
            return Some(link);
        }
        a.status(if link.is_empty() {
            "選んだ図形・線にリンクはありません"
        } else {
            "開けるリンクは http・https・mailto だけです"
        });
        None
    })
    .flatten();
    if let Some(link) = link
        && !cfg!(test)
    {
        unsafe {
            windows::Win32::UI::Shell::ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(link),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
}
impl App {
    fn apply_style(&mut self, edit: &Edit) {
        let tab = self.current();
        let before = tab.doc.clone();
        let result = edit(&mut tab.doc, &tab.selected).and_then(|()| tab.doc.validate());
        if let Err(e) = result {
            tab.doc = before;
            self.status(&e);
            return;
        }
        tab.history.commit(before, &tab.doc);
        self.properties();
        self.refresh_tabs();
        self.invalidate();
    }
    pub(super) fn update_style_menu(&self, menu: HMENU) {
        for (id, checked) in self.style_checks() {
            let state = if checked { MF_CHECKED } else { MF_UNCHECKED };
            unsafe {
                CheckMenuItem(menu, u32::from(id), (MF_BYCOMMAND | state).0);
            }
        }
    }
    /// 選んだ図形・線で有効になっている書式。
    pub(super) fn style_checks(&self) -> Vec<(u16, bool)> {
        let tab = &self.tabs[self.tab];
        let (n, c) = first(&tab.doc, &tab.selected);
        let node = n.as_ref().map(|n| &n.style);
        let line = c.as_ref().map(|c| &c.style);
        let on = |get: fn(&NodeStyle) -> bool| node.is_some_and(|n| get(n));
        let mut checks = vec![
            (
                SHADOW,
                node.map(|s| s.shadow)
                    .or(line.map(|s| s.shadow))
                    .unwrap_or(false),
            ),
            (NO_FILL, on(|s| s.no_fill)),
            (NO_STROKE, on(|s| s.no_stroke)),
            (WRAP, on(|s| s.wrap)),
            (VERTICAL, on(|s| s.vertical)),
            (
                UNDERLINE,
                node.map(|s| s.underline)
                    .or(line.map(|s| s.underline))
                    .unwrap_or(false),
            ),
            (DOUBLE, line.is_some_and(|s| s.double)),
            (WIDE, line.is_some_and(|s| s.wide.is_some())),
            (PULL, line.is_some_and(|s| s.pull)),
            (GRADIENT_NONE, node.is_some_and(|s| s.gradient.is_none())),
        ];
        for i in 0..GRADIENTS.len() {
            let now = node.and_then(|s| s.gradient);
            checks.push((
                GRADIENT + i as u16,
                now.is_some_and(|g| usize::from(g.1) == i),
            ));
        }
        let dash = match (node, &c) {
            (Some(s), _) => Some(&s.dash[..]),
            (_, Some(c)) if !c.dashed => Some(&[][..]),
            (_, Some(c)) if c.style.dash.is_empty() => Some(style::LINE_DASH),
            (_, Some(c)) => Some(&c.style.dash[..]),
            _ => None,
        };
        for (i, d) in DASHES.iter().enumerate() {
            checks.push((DASH + i as u16, dash == Some(d.0)));
        }
        for (base, head) in [
            (START, c.as_ref().map(|c| (c.arrow_start, c.style.start))),
            (END, c.as_ref().map(|c| (c.arrow_end, c.style.end))),
        ] {
            checks.push((base, head.is_some_and(|h| !h.0)));
            for (i, &(kind, filled, _)) in HEADS.iter().enumerate() {
                let same = |h: Head| h.kind == kind && h.filled == filled;
                checks.push((base + 1 + i as u16, head.is_some_and(|h| h.0 && same(h.1))));
            }
        }
        checks
    }
    /// 指した図形のツールチップ。
    pub(super) fn tooltip(&self) -> Option<(Point, String)> {
        if self.drag.is_some() || self.palette_state.drag.is_some() {
            return None;
        }
        let tab = &self.tabs[self.tab];
        let n = tab.doc.node(self.hover_node?)?;
        let text = n.style.meta.tooltip.lines().collect::<Vec<_>>().join(" ");
        let short: String = text.chars().take(80).collect();
        let r = n.frame();
        (!short.is_empty()).then(|| (Point::new(r.x + r.w / 2., r.y + r.h), short))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> (Document, Vec<Id>) {
        let mut d = Document::default();
        let a = d.add_node(Shape::Rectangle, Point::new(0., 0.), None);
        let b = d.add_node(Shape::Ellipse, Point::new(300., 0.), None);
        let end = |node, side| Endpoint::Attached { node, side };
        let c = d.connect(end(a, 1), end(b, 3), false);
        (d, vec![a, b, c])
    }
    #[test]
    fn every_menu_item_edits_the_selection_and_stays_valid() {
        let (base, ids) = sample();
        for id in ROTATE..=LAST {
            let edit = if let Some(edit) = simple(id, &base, &ids) {
                edit
            } else if let Some((_, initial)) = question(id, &base, &ids) {
                // 最初の値をそのまま答えても受け付ける
                answered(id, initial).unwrap_or_else(|e| panic!("{id}: {e}"))
            } else if let Some(initial) = color(id, &base, &ids) {
                assert_eq!(initial, 0xffffff);
                colored(id, 0x123456)
            } else {
                continue;
            };
            let mut d = base.clone();
            edit(&mut d, &ids).unwrap();
            d.validate().unwrap();
            assert_eq!(format::decode(&format::encode(&d).unwrap()).unwrap(), d);
        }
        assert!(GRADIENT + GRADIENTS.len() as u16 <= WIDE_FILL);
        assert!(HEADS.len() < usize::from(END - START));
        assert!(END + HEADS.len() as u16 <= LAST);
    }
    #[test]
    fn answers_change_the_intended_values_and_reject_bad_input() {
        let (mut d, ids) = sample();
        let mut set = |id, input: &str| answered(id, input.into()).unwrap()(&mut d, &ids).unwrap();
        set(ROTATE, "270");
        set(OPACITY, "40%");
        set(FILL_OPACITY, "30");
        set(STROKE_OPACITY, "0");
        set(WIDE_SIZE, "12, 1, 2, 20, 30");
        set(LABEL_PLACE, "50, 4, 1, 2");
        set(START_LABEL, "1");
        set(END_LABEL, "*");
        set(START_LABEL, "0..1");
        set(LINK, " https://example.com ");
        set(ATTRIBUTES, "環境 = 本番; a=b=c");
        let n = &d.nodes[0].style;
        assert_eq!((n.rotation, n.opacity), (-90., 40));
        assert_eq!((n.fill_opacity, n.stroke_opacity), (30, 0));
        assert_eq!(n.meta.link, "https://example.com");
        assert_eq!(attributes(&n.meta), "環境=本番; a=b=c");
        let c = &d.connectors[0].style;
        assert_eq!(c.label_place.unwrap().at, 0.5);
        let wide = c.wide.as_ref().unwrap();
        assert_eq!((wide.width, wide.heads[1]), (12., (20., 30.)));
        let texts: Vec<_> = c.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["0..1", "*"]);
        for (id, input) in [
            (ROTATE, "x"),
            (ROTATE, "NaN"),
            (OPACITY, "101"),
            (FILL_OPACITY, "-1"),
            (WIDE_SIZE, "1, 2"),
            (PADDING, "1, 2"),
            (LABEL_PLACE, "200, 0, 0, 0"),
            (ATTRIBUTES, "値だけ"),
        ] {
            assert!(answered(id, input.into()).is_err(), "{id} {input}");
        }
        // 線だけの操作は、図形だけを選んでいるとエラーになる
        let edit = simple(DOUBLE, &d, &ids[..1]).unwrap();
        assert!(edit(&mut d, &ids[..1]).is_err());
    }
    #[test]
    fn only_web_and_mail_links_are_opened() {
        for link in ["https://example.com", "HTTP://a", "mailto:a@example.com"] {
            assert!(web_link(link), "{link}");
        }
        for link in ["", "file:///c:/a.exe", "C:\\a.exe", "javascript:x", "calc"] {
            assert!(!web_link(link), "{link}");
        }
    }
}
