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
