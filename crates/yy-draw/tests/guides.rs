//! ドラッグ中の配置ガイド（端・中央の揃い、等間隔、同じ大きさ）。
use yy_draw::{
    editing::Handle,
    guides::{Guides, Line, Span, Targets},
    *,
};

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}
fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
/// `rects` の図形を置き、先頭の図形を動かすときの相手を集める。用紙は遠くに置く。
fn targets(rects: &[Rect]) -> (Rect, Targets) {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    d.pages[0].width = 90_000.;
    d.pages[0].height = 90_000.;
    for r in rects {
        d.add_node(Shape::Rectangle, p(r.x, r.y), None);
        d.nodes.last_mut().unwrap().rect = *r;
    }
    let first = d.nodes[0].id;
    let t = Targets::new(&d, &[first], None, |_| true);
    (Targets::bounds(&d, &[first]).unwrap(), t)
}
fn span(a: (f64, f64), b: (f64, f64)) -> Span {
    Span {
        a: p(a.0, a.1),
        b: p(b.0, b.1),
    }
}

#[test]
fn edges_and_centers_snap_and_other_directions_use_the_grid() {
    let (me, t) = targets(&[rect(1000., 1000., 100., 60.), rect(1400., 1300., 140., 80.)]);
    // 左端どうしが 3 だけずれている。縦は揃う相手がないので方眼の移動量になる
    let (d, g) = t.movement(me, p(397., 91.), p(400., 100.), 5.);
    assert_eq!(d, p(400., 100.));
    assert_eq!(
        g.lines,
        [Line {
            a: p(1400., 1088.),
            b: p(1400., 1392.)
        }]
    );
    // 中央どうし
    let (d, g) = t.movement(me, p(417.5, 0.), p(416., 0.), 5.);
    assert_eq!(d.x, 420.);
    assert_eq!(g.lines[0].a.x, 1470.);
    // 遠ければ何も出さない
    let (d, g) = t.movement(me, p(200., 91.), p(208., 96.), 5.);
    assert_eq!((d, g), (p(208., 96.), Guides::default()));
}
#[test]
fn equal_sizes_show_both_edges_without_the_center() {
    let (me, t) = targets(&[rect(1000., 1000., 100., 60.), rect(1300., 1300., 100., 60.)]);
    let (_, g) = t.movement(me, p(299., 0.), p(299., 0.), 5.);
    assert_eq!(
        g.lines.iter().map(|l| l.a.x).collect::<Vec<_>>(),
        [1300., 1400.]
    );
}
#[test]
fn equal_gaps_snap_between_and_after_neighbours() {
    // 間隔 50 で並んだ 2 つの右へ、縦にずれた位置から近づける
    let row = [
        rect(1500., 1010., 80., 60.),
        rect(1000., 1000., 100., 100.),
        rect(1150., 1000., 100., 100.),
    ];
    let (me, t) = targets(&row);
    let (d, g) = t.movement(me, p(-203., 3.), p(-203., 3.), 5.);
    assert_eq!(me.x + d.x, 1300.);
    assert!(g.spans.contains(&span((1250., 1043.), (1300., 1043.))));
    assert!(g.spans.contains(&span((1100., 1050.), (1150., 1050.))));
    assert_eq!(g.spans[0].length(), 50.);
    // 2 つの間の真ん中
    let (me, t) = targets(&[
        rect(1500., 1010., 80., 60.),
        rect(1000., 1000., 100., 100.),
        rect(1333., 1000., 100., 100.),
    ]);
    let (d, g) = t.movement(me, p(-326., 3.), p(-326., 3.), 5.);
    assert_eq!(me.x + d.x, 1176.5);
    assert_eq!(g.spans.len(), 2);
    assert_eq!(g.spans[0].length(), g.spans[1].length());
}
#[test]
fn shapes_in_other_rows_do_not_make_gaps() {
    let (me, t) = targets(&[
        rect(1500., 3000., 80., 60.),
        rect(1000., 1000., 100., 100.),
        rect(1150., 1000., 100., 100.),
    ]);
    let (d, g) = t.movement(me, p(-203., 3.), p(-203., 3.), 5.);
    assert_eq!(d, p(-203., 3.));
    assert!(g.is_empty());
}
#[test]
fn resizing_matches_edges_and_sizes_of_other_shapes() {
    let (me, t) = targets(&[rect(1000., 1000., 100., 60.), rect(1400., 1300., 140., 80.)]);
    // 右下のつまみ: 同じ幅 140・同じ高さ 80
    let q = t.resize_point(
        me,
        Handle::BottomRight,
        p(1143., 1078.),
        p(1144., 1072.),
        5.,
    );
    assert_eq!(q, p(1140., 1080.));
    let now = Handle::BottomRight.resize(me, q, false, 16.);
    let g = t.resized(now, Handle::BottomRight, 10.);
    assert_eq!(g.spans.len(), 4);
    assert!(g.spans.contains(&span((1000., 1090.), (1140., 1090.))));
    // 右の辺だけを、相手の左端に合わせる
    let q = t.resize_point(me, Handle::Right, p(1398., 1033.), p(1392., 1040.), 5.);
    assert_eq!(q.x, 1400.);
    let now = Handle::Right.resize(me, q, false, 16.);
    let g = t.resized(now, Handle::Right, 10.);
    assert_eq!((g.lines.len(), g.spans.len()), (1, 0));
    // 離れていれば方眼
    let q = t.resize_point(me, Handle::Right, p(1203., 1033.), p(1208., 1040.), 5.);
    assert_eq!(q.x, 1208.);
}
#[test]
fn page_center_hidden_shapes_and_the_view_are_respected() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let a = d.add_node(Shape::Rectangle, p(0., 0.), None);
    let b = d.add_node(Shape::Rectangle, p(5000., 5000.), None);
    let me = Targets::bounds(&d, &[a]).unwrap();
    let page = d.page_bounds().center();
    let to = p(page.x - me.w / 2., page.y - me.h / 2.);
    let all = Targets::new(&d, &[a], None, |_| true);
    let (moved, g) = all.movement(me, p(to.x + 3., to.y - 3.), Point::default(), 5.);
    assert_eq!((moved, g.lines.len()), (to, 2));
    let near_b = |t: &Targets| t.movement(me, p(5002., 3000.), p(5002., 3000.), 5.).0.x;
    assert_eq!(near_b(&all), 5000.);
    assert_eq!(near_b(&Targets::new(&d, &[a], None, |id| id != b)), 5002.);
    let view = Some(rect(0., 0., 900., 900.));
    assert_eq!(near_b(&Targets::new(&d, &[a], view, |_| true)), 5002.);
}
#[test]
fn containers_move_with_their_contents_and_do_not_align_to_them() {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let big = d.add_node(Shape::Rectangle, p(3000., 3000.), None);
    d.nodes[0].rect = rect(3000., 3000., 400., 300.);
    let small = d.add_node(Shape::Rectangle, p(3040., 3040.), None);
    d.make_container(&[big, small], None).unwrap();
    let t = Targets::new(&d, &[big], None, |_| true);
    let me = Targets::bounds(&d, &[big]).unwrap();
    // 中の図形が元あった位置には揃わない
    let (moved, g) = t.movement(me, p(42., 42.), p(42., 42.), 5.);
    assert_eq!(moved, p(42., 42.));
    assert!(g.is_empty());
}
