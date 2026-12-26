use std::sync::Arc;

use super::geometry::preset;
use super::layout::Item;
use super::*;
use crate::chart::Corner;

fn object(xml: &str) -> Object {
    Object {
        name: "".into(),
        from: Corner::default(),
        to: Corner::default(),
        place: Placement::default(),
        z: 0,
        xml: xml.into(),
        links: Vec::new(),
        client: String::new(),
        text_links: Vec::new(),
        charts: Vec::new(),
        view: Arc::new(view(xml, &[], &Look::default())),
    }
}

fn sp(xfrm: &str, name: &str, rest: &str) -> String {
    format!(
        "<x:sp><x:spPr><a:xfrm {xfrm}><a:off x=\"0\" y=\"0\"/><a:ext cx=\"1\" cy=\"1\"/></a:xfrm><a:prstGeom prst=\"{name}\"/>{rest}</x:spPr></x:sp>"
    )
}

const RED: &str = "<a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill>";

fn bounds(items: &[Item]) -> (f32, f32, f32, f32) {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut add = |p: &(f32, f32)| {
        b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
    };
    for i in items {
        match i {
            Item::Fill { paths, .. } => paths.iter().flatten().for_each(&mut add),
            Item::Line { points, .. } => points.iter().for_each(&mut add),
            _ => {}
        }
    }
    b
}

const NAMES: &str = "line straightConnector1 lineInv bentConnector2 bentConnector3 bentConnector4 bentConnector5 curvedConnector2 curvedConnector3 curvedConnector4 curvedConnector5 rect ellipse roundRect round1Rect round2SameRect round2DiagRect snip1Rect snip2SameRect snip2DiagRect triangle rtTriangle diamond parallelogram trapezoid nonIsoscelesTrapezoid pentagon hexagon heptagon octagon decagon dodecagon star4 star5 star6 star7 star8 star10 star12 star16 star24 star32 rightArrow leftArrow upArrow downArrow leftRightArrow upDownArrow notchedRightArrow homePlate chevron bentUpArrow plus mathPlus mathMinus mathMultiply mathEqual frame halfFrame corner diagStripe donut noSmoking blockArc pie chord arc can cube bevel foldedCorner plaque leftBrace rightBrace leftBracket rightBracket bracketPair bracePair heart cloud wedgeRectCallout wedgeRoundRectCallout wedgeEllipseCallout cloudCallout borderCallout1 callout2 borderCallout3 accentBorderCallout2 teardrop moon sun lightningBolt smileyFace wave flowChartProcess flowChartAlternateProcess flowChartDecision flowChartInputOutput flowChartPredefinedProcess flowChartInternalStorage flowChartDocument flowChartTerminator flowChartPreparation flowChartManualInput flowChartManualOperation flowChartConnector flowChartOffpageConnector flowChartPunchedCard flowChartPunchedTape flowChartSummingJunction flowChartOr flowChartCollate flowChartSort flowChartExtract flowChartMerge flowChartOnlineStorage flowChartDelay flowChartMagneticDisk flowChartMagneticDrum flowChartDisplay unknownShape";

#[test]
fn presets_stay_near_their_frame() {
    for name in NAMES.split(' ') {
        let o = object(&sp("", name, &format!("{RED}<a:ln>{RED}</a:ln>")));
        let items = layout(&o, (200.0, 100.0), 4.0 / 3.0);
        assert!(!items.is_empty(), "{name}");
        let b = bounds(&items);
        // 吹き出しの先・引き出し線だけが枠の外へ出る
        let free = name.contains("allout");
        let near = |v: f32, w: f32| (v - w).abs() < if free { 100.0 } else { 6.0 };
        assert!(b.0 > -6.0 || free, "{name} {b:?}");
        assert!(
            b.1 > -6.0 && b.2 < 206.0 && (b.3 < 106.0 || free),
            "{name} {b:?}"
        );
        if !matches!(
            name,
            "mathMinus"
                | "mathEqual"
                | "mathPlus"
                | "mathMultiply"
                | "arc"
                | "blockArc"
                | "pie"
                | "chord"
        ) {
            assert!(near(b.0, 0.0) && near(b.2, 200.0), "{name} {b:?}");
        }
    }
}

#[test]
fn any_adjustment_and_size_is_safe() {
    for name in NAMES.split(' ') {
        for v in [-1e300, -5e6, 0.0, 1.0, 5e6, 1e300] {
            let adj: Vec<(String, f64)> = (1..=8)
                .map(|i| (format!("adj{i}"), v))
                .chain([("adj".into(), v)])
                .collect();
            for (w, h) in [(0.0, 0.0), (0.0, 50.0), (1e-9, 1e6), (300.0, 1.0)] {
                preset(name, &adj, w, h);
                let mut o = object(&sp("rot=\"900000\"", name, &format!("<a:ln>{RED}</a:ln>")));
                let mut view = (*o.view).clone();
                view.parts[0].geometry = Geometry::Preset(name.into(), adj.clone());
                o.view = Arc::new(view);
                for i in layout(&o, (w as f32, h as f32), 1.0) {
                    if let Item::Line { points, .. } = i {
                        assert!(points.iter().all(|p| p.0.is_finite() && p.1.is_finite()));
                    }
                }
            }
        }
    }
}

#[test]
fn rotation_and_flips_like_excel() {
    let first = |xfrm: &str, size| {
        let o = object(&sp(xfrm, "line", &format!("<a:ln>{RED}</a:ln>")));
        match &layout(&o, size, 1.0)[0] {
            Item::Line { points, .. } => (points[0], *points.last().unwrap()),
            _ => panic!(),
        }
    };
    let near = |a: ((f32, f32), (f32, f32)), b: ((f32, f32), (f32, f32))| {
        let d = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        assert!(d(a.0, b.0) + d(a.1, b.1) < 0.01, "{a:?} {b:?}");
    };
    near(first("", (100.0, 40.0)), ((0.0, 0.0), (100.0, 40.0)));
    near(
        first("flipV=\"1\"", (100.0, 40.0)),
        ((0.0, 40.0), (100.0, 0.0)),
    );
    // 90 度: 枠は回した後の大きさ
    near(
        first("rot=\"5400000\"", (40.0, 100.0)),
        ((40.0, 0.0), (0.0, 100.0)),
    );
    near(
        first("rot=\"10800000\"", (100.0, 40.0)),
        ((100.0, 40.0), (0.0, 0.0)),
    );
    // 文字は左右の反転では変わらず、上下の反転で逆さになる
    let angle = |xfrm: &str| {
        let x = sp(xfrm, "rect", "").replace(
            "</x:sp>",
            "<x:txBody><a:bodyPr/><a:p><a:r><a:t>a</a:t></a:r></a:p></x:txBody></x:sp>",
        );
        match layout(&object(&x), (100.0, 40.0), 1.0).pop() {
            Some(Item::Text { matrix: m, .. }) => (m.a.round(), m.b.round(), m.d.round()),
            i => panic!("{i:?}"),
        }
    };
    assert_eq!(angle("flipH=\"1\""), (1.0, 0.0, 1.0));
    assert_eq!(angle("flipV=\"1\"").0, -1.0);
    assert_eq!(angle("flipH=\"1\" flipV=\"1\"").0, -1.0);
}

#[test]
fn custom_paths_and_bad_xml() {
    let x = "<x:sp><x:spPr><a:custGeom><a:pathLst><a:path w=\"100\" h=\"50\"><a:moveTo><a:pt x=\"0\" y=\"0\"/></a:moveTo><a:lnTo><a:pt x=\"100\" y=\"50\"/></a:lnTo><a:arcTo wR=\"10\" hR=\"10\" stAng=\"0\" swAng=\"5400000\"/><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val=\"0000FF\"><a:alpha val=\"50000\"/></a:srgbClr></a:solidFill></x:spPr></x:sp>";
    let items = layout(&object(x), (200.0, 100.0), 1.0);
    let [
        Item::Fill {
            paths,
            color,
            alpha,
        },
    ] = &items[..]
    else {
        panic!("{items:?}")
    };
    assert_eq!((*color, *alpha, paths[0][1]), (0xFF, 0.5, (200.0, 100.0)));
    for x in ["", "<a", "<a/>", "<a:sp/>", "<x:grpSp><x:grpSp/></x:grpSp>"] {
        layout(&object(x), (10.0, 10.0), 1.0);
    }
}

#[test]
fn callout_lines_reach_their_target() {
    for (name, n, end) in [
        ("callout1", 2, (-38.333, 112.5)),
        ("borderCallout2", 3, (-46.667, 112.5)),
        ("accentBorderCallout3", 4, (-8.333, 112.963)),
    ] {
        let o = preset(name, &[], 100.0, 100.0);
        let steps = &o.last().unwrap().steps;
        assert_eq!(steps.len(), n, "{name}");
        let Some(Step::Line(p)) = steps.last() else {
            panic!("{name}")
        };
        assert!(
            (p.0 - end.0).abs() + (p.1 - end.1).abs() < 0.01,
            "{name} {p:?}"
        );
    }
    // 雲形の先の小さい丸は、指す位置が中心
    let adj = [("adj1".into(), 75_000.0), ("adj2".into(), -40_000.0)];
    let o = preset("cloudCallout", &adj, 100.0, 100.0);
    let tip = &o[o.len() - 3];
    assert!(
        matches!(tip.steps[0], Step::Move(p) if (p.0 - (125.0 - 2.7778)).abs() < 0.01 && (p.1 - 10.0).abs() < 0.01)
    );
}

#[test]
fn handles_follow_the_pointer() {
    let mut with = 0;
    for name in NAMES.split(' ') {
        for (xfrm, size) in [
            ("", (200.0, 100.0)),
            ("rot=\"5400000\" flipH=\"1\"", (90.0, 210.0)),
        ] {
            let mut o = object(&sp(xfrm, name, ""));
            let points = layout::handle_points(&o, size, 1.0);
            for (i, p) in points.iter().enumerate() {
                with += 1;
                // その場に置いても動かない
                let v = layout::handle_drag(&o, size, 1.0, i, *p).unwrap();
                Arc::make_mut(&mut o.view).set_adjust(v);
                let q = layout::handle_points(&o, size, 1.0)[i];
                assert!((q.0 - p.0).hypot(q.1 - p.1) < 0.6, "{name} {i} {p:?} {q:?}");
                // 遠くへ引いても、離れる向きには動かない
                let to = (p.0 + 7.0, p.1 - 5.0);
                let v = layout::handle_drag(&o, size, 1.0, i, to).unwrap();
                assert!(v.iter().all(|x| x.1.is_finite()), "{name} {v:?}");
                let mut n = o.clone();
                Arc::make_mut(&mut n.view).set_adjust(v);
                let q = layout::handle_points(&n, size, 1.0)[i];
                let far = |a: (f32, f32)| (a.0 - to.0).hypot(a.1 - to.1);
                assert!(far(q) <= far(*p) + 0.6, "{name} {i} {p:?} {q:?}");
                if name.starts_with("wedge") || name.contains("allout") {
                    assert!(far(q) < 0.1, "{name} {i} {q:?}");
                }
            }
        }
    }
    assert!(with > 150, "{with}");
}

#[test]
fn edits_keep_the_rest_of_the_xml() {
    let look = Look::default();
    let xml = "<x:sp xmlns:x=\"s\" xmlns:d=\"http://schemas.openxmlformats.org/drawingml/2006/main\" textlink=\"\"><x:nvSpPr><x:cNvPr id=\"7\" name=\"a &amp; &quot;b&quot; 3\"><d:extLst><d:ext uri=\"u\"><z:creationId id=\"q\"/></d:ext></d:extLst></x:cNvPr></x:nvSpPr><x:spPr><d:prstGeom prst=\"rect\"/><d:ln w=\"12700\"><d:prstDash val=\"dash\"/></d:ln><d:effectLst/></x:spPr><x:txBody><d:bodyPr anchor=\"b\"/><d:p><d:pPr algn=\"ctr\"/><d:r><d:rPr b=\"1\" sz=\"2000\"/><d:t>あか</d:t></d:r><d:r><d:rPr sz=\"900\"/><d:t>&lt;あお</d:t></d:r></d:p><d:p><d:pPr algn=\"r\"/><d:r><d:t>末</d:t></d:r></d:p></x:txBody></x:sp>";
    let mut o = object(xml);
    assert_eq!(text(&o).unwrap(), "あか<あお\n末");
    assert!(edit(
        &mut o,
        &look,
        &Edit::Text("あかい<あお\n新\n末".into())
    ));
    let b = o.view.parts[0].text.as_ref().unwrap();
    let runs: Vec<(u8, &str, f32, bool)> = b
        .paras
        .iter()
        .flat_map(|p| p.runs.iter().map(|r| (p.align, &*r.text, r.size, r.bold)))
        .collect();
    // 同じ書式の文字は 1 つに続き（書体の違う英数字と日本語は分ける）、改行で足した行は前の行の書式になる
    assert_eq!(
        runs,
        [
            (1, "あかい", 20.0, true),
            (1, "<", 9.0, false),
            (1, "あお", 9.0, false),
            (1, "新", 9.0, false),
            (2, "末", 11.0, false)
        ]
    );
    assert_eq!(b.anchor, 2);
    for e in [
        Edit::Fill(Some(0x11_2233)),
        Edit::Line(Some(0x44_5566)),
        Edit::Width(3.0),
        Edit::TextColor(0x77_8899),
        Edit::Turn(450.0, true, false),
        Edit::Adjust(vec![("adj".into(), 5.0)]),
    ] {
        assert!(edit(&mut o, &look, &e), "{e:?}");
    }
    let p = &o.view.parts[0];
    assert_eq!(p.fill, Some((0x11_2233, 1.0)));
    let l = p.line.unwrap();
    assert_eq!((l.color, l.width, l.dash), (0x44_5566, 3.0, Dash::Dash));
    let runs = p.text.iter().flat_map(|b| &b.paras).flat_map(|p| &p.runs);
    assert!(runs.into_iter().all(|r| r.color == 0x77_8899));
    assert_eq!((p.turn.angle, p.turn.flip_h), (90.0, true));
    // 順番の決まった要素: 形、塗り、線、効果
    let at = |s: &str| o.xml.find(s).unwrap_or_else(|| panic!("{s}: {}", o.xml));
    assert!(at("<d:prstGeom") < at("<d:solidFill>") && at("<d:solidFill>") < at("<d:ln "));
    assert!(at("<d:xfrm") < at("<d:prstGeom") && at("</d:ln>") < at("<d:effectLst/>"));
    assert!(o.xml.contains("name=\"a &amp; &quot;b&quot; 3\""));
    let mut new = [o.clone()];
    renumber(&mut new, &[o], &look);
    assert_eq!(&*new[0].name, "a & \"b\" 7");
    assert!(new[0].xml.contains("id=\"8\"") && !new[0].xml.contains("creationId"));
    assert!(edit(&mut new[0], &look, &Edit::Fill(None)));
    assert_eq!(new[0].view.parts[0].fill, None);
    assert!(edit(&mut new[0], &look, &Edit::Text(String::new())));
    assert_eq!(text(&new[0]).unwrap(), "");
}

#[test]
fn makes_every_kind_of_shape() {
    let look = Look::default();
    for k in KINDS {
        let at = (Corner::default(), Corner::default());
        let mut o = create(k, &look, at, (914_400.0, 914_400.0));
        assert!(!layout(&o, (96.0, 96.0), 1.0).is_empty(), "{}", k.name);
        assert_eq!(text(&o).is_some(), !k.line);
        assert_eq!(layout::is_line(&o), k.line);
        assert_eq!(edit(&mut o, &look, &Edit::Text("あ\nい".into())), !k.line);
        if !k.line {
            assert_eq!(text(&o).unwrap(), "あ\nい");
        }
    }
}

#[test]
fn copies_keep_connections_between_them() {
    let look = Look::default();
    let cxn = "<x:cxnSp><x:nvCxnSpPr><x:cNvPr id=\"4\" name=\"線 3\"/><x:cNvCxnSpPr><a:stCxn id=\"2\" idx=\"0\"/><a:endCxn id=\"3\" idx=\"1\"/></x:cNvCxnSpPr></x:nvCxnSpPr><x:spPr><a:prstGeom prst=\"line\"/></x:spPr></x:cxnSp>";
    let a = object("<x:sp><x:nvSpPr><x:cNvPr id=\"2\" name=\"四角 1\"/></x:nvSpPr></x:sp>");
    let mut new = [object(cxn), a];
    let there = new.clone();
    renumber(&mut new, &there, &look);
    // 写した図形へのつながりは新しい番号に、ほかは外す
    assert!(new[0].xml.contains("stCxn id=\"6\""), "{}", new[0].xml);
    assert!(!new[0].xml.contains("endCxn"));
    assert_eq!((&*new[0].name, &*new[1].name), ("線 4", "四角 5"));
    let mut o = object(cxn);
    assert_eq!(
        (joins(&o).ids, joins(&o).ends),
        (vec![4], [Some(2), Some(3)])
    );
    assert!(edit(&mut o, &look, &Edit::Loose(false, true)));
    assert!(o.xml.contains("stCxn") && !o.xml.contains("endCxn"));
}
