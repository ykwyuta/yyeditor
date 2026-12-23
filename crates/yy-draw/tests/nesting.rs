//! グループの入れ子・容器・折りたたみ・ページだけのレイヤー。
use yy_draw::*;

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}
/// 大きい箱 1 つと、中の図形 2 つ、外の図形 1 つ。
fn sample() -> (Document, [Id; 4]) {
    let mut d = Document {
        snap: false,
        ..Default::default()
    };
    let ids = [
        rect(0., 0., 300., 200.),
        rect(20., 60., 60., 40.),
        rect(120., 60., 60., 40.),
        rect(500., 60., 60., 40.),
    ]
    .map(|r| {
        let id = d.add_node(Shape::Rectangle, p(0., 0.), None);
        d.nodes.last_mut().unwrap().rect = r;
        id
    });
    (d, ids)
}
fn saved(d: &Document) {
    d.validate().unwrap();
    assert_eq!(&format::decode(&format::encode(d).unwrap()).unwrap(), d);
}
fn sorted(mut ids: Vec<Id>) -> Vec<Id> {
    ids.sort();
    ids
}

#[test]
fn grouping_keeps_inner_groups_and_ungroups_one_level_at_a_time() {
    let (mut d, [a, b, c, e]) = sample();
    d.group_objects(&[a, b]).unwrap();
    let inner = d.group_of(a).unwrap();
    d.group_objects(&[a, c]).unwrap();
    saved(&d);
    assert_eq!(d.group_of(a), Some(inner));
    let outer = d.unit_of(a, None).unwrap();
    assert_ne!(outer, inner);
    assert_eq!(sorted(d.expanded_selection(&[c])), [a, b, c]);
    assert_eq!(sorted(d.expanded_in(&[a], Some(outer))), [a, b]);
    // もう一度グループにしても増えない
    d.group_objects(&[a]).unwrap();
    assert_eq!(d.unit_of(a, None), Some(outer));
    // グループの中でのグループ化は、外のグループの中にできる
    let mut inside = d.clone();
    inside.group_in(&[a, c], Some(outer)).unwrap();
    assert_eq!(inside.unit_of(c, None), Some(outer));
    assert_eq!(inside.tree().chain(inside.group_of(a)).count(), 3);
    saved(&inside);
    // コピーは構造ごと写り、リンクする
    let copy = d.duplicate(&d.expanded_selection(&[a]));
    saved(&d);
    assert_eq!(copy.len(), 3);
    let copied = d.unit_of(copy[0], None).unwrap();
    assert_ne!(copied, outer);
    assert_eq!(d.linked_copies(outer), 1);
    assert_eq!(d.tree().chain(d.group_of(copy[0])).count(), 2);
    // 編集はコピーにも、中のグループごと反映する
    let before = d.clone();
    d.nodes[0].fill = 0x112233;
    assert_eq!(d.sync_group(&before, outer), 1);
    saved(&d);
    let twin = d.expanded_selection(&[copy[0]]);
    assert!(twin.iter().any(|i| d.node(*i).unwrap().fill == 0x112233));
    assert_eq!(d.tree().chain(d.group_of(copy[0])).count(), 2);
    // 解くのは外側の 1 段だけ
    d.ungroup_objects(&[a]);
    saved(&d);
    assert_eq!(d.unit_of(a, None), Some(inner));
    assert_eq!(d.group_of(c), None);
    d.ungroup_objects(&[a]);
    assert_eq!(d.group_of(a), None);
    assert_eq!(d.group_of(e), None);
    saved(&d);
}

#[test]
fn containers_carry_their_contents() {
    let (mut d, [a, b, c, e]) = sample();
    let line = d.connect(
        Endpoint::Attached { node: b, side: 1 },
        Endpoint::Attached { node: e, side: 3 },
        false,
    );
    let group = d.make_container(&[a, b, c], None).unwrap();
    saved(&d);
    assert_eq!(d.expanded_selection(&[b]), [b]);
    assert_eq!(sorted(d.with_contents(&[a])), [a, b, c]);
    d.translate(&[a], 10., 5.);
    assert_eq!(d.node(b).unwrap().rect, rect(30., 65., 60., 40.));
    assert_eq!(d.node(e).unwrap().rect.x, 500.);
    // 外へ動かすと出て、中へ動かすと入る
    d.translate(&[b], 600., 0.);
    d.settle(&[b], None);
    assert_eq!(d.group_of(b), None);
    d.translate(&[b, e], -600., 0.);
    d.settle(&[b], None);
    assert_eq!(d.group_of(b), Some(group));
    saved(&d);
    // 複製・取り出し・削除は中身も一緒
    let copy = d.duplicate(&[a]);
    assert_eq!(copy.len(), 1);
    assert_eq!(d.with_contents(&copy).len(), 3);
    saved(&d);
    let part = d.fragment(&copy);
    assert_eq!(part.nodes.len(), 3);
    saved(&part);
    let mut other = Document::default();
    let pasted = other.paste(&part, p(0., 0.));
    assert!(!pasted.is_empty());
    assert_eq!(other.nodes.len(), 3);
    assert_eq!(other.groups.len(), 1);
    saved(&other);
    d.delete(&copy);
    assert_eq!(d.nodes.len(), 4);
    assert_eq!(d.groups.len(), 1);
    // 折りたたむと中身が隠れ、線は容器から出る
    let before = d.clone();
    assert!(d.toggle_fold(group));
    saved(&d);
    assert!(!d.is_visible(b) && d.is_visible(a) && d.is_visible(e));
    let shown = d.shown();
    let c = shown.connectors.iter().find(|c| c.id == line).unwrap();
    assert_eq!(c.start.target(), Some(a));
    assert_eq!(shown.nodes.len(), 2);
    let hit = geometry::hit(&d, d.node(b).unwrap().rect.center(), 1.);
    assert_ne!(hit, Some(b));
    drop(shown);
    // 畳んだまま動かして開いても、中身の位置は変わらない
    d.translate(&[a], 40., 40.);
    d.toggle_fold(group);
    let moved = |d: &Document, id| d.node(id).unwrap().rect;
    let old = moved(&before, b);
    assert_eq!(
        moved(&d, b),
        Rect {
            x: old.x + 40.,
            y: old.y + 40.,
            ..old
        }
    );
    assert_eq!((moved(&d, a).w, moved(&d, a).h), (300., 200.));
    // 容器をやめる
    d.ungroup_objects(&[a]);
    assert!(d.groups.is_empty());
    assert_eq!(d.group_of(b), None);
    saved(&d);
}

#[test]
fn broken_nesting_is_rejected() {
    let (mut d, [a, b, c, _]) = sample();
    d.group_objects(&[a, b]).unwrap();
    d.group_objects(&[a, c]).unwrap();
    let inner = d.group_of(a).unwrap();
    let outer = d.unit_of(a, None).unwrap();
    let edits: [&dyn Fn(&mut Document); 5] = [
        // 循環
        &|d| d.groups.entry(outer).or_default().parent = Some(inner),
        // 自分の中の容器
        &|d| {
            d.groups.insert(
                inner,
                GroupInfo {
                    head: Some(a),
                    ..Default::default()
                },
            );
        },
        &|d| d.groups.get_mut(&inner).unwrap().parent = Some(a),
        &|d| d.groups.get_mut(&inner).unwrap().folded = true,
        &|d| d.groups.get_mut(&inner).unwrap().parent = Some(1 << 50),
    ];
    for (i, edit) in edits.iter().enumerate() {
        let mut d = d.clone();
        d.validate().unwrap();
        edit(&mut d);
        assert!(d.validate().is_err(), "{i}");
    }
}

#[test]
fn a_page_can_have_its_own_layers() {
    let (mut d, [a, b, ..]) = sample();
    let shared = d.add_layer("注記".into()).unwrap();
    d.move_to_layer(&[b], shared);
    d.add_page("二枚目".into()).unwrap();
    let x = d.add_node(Shape::Rectangle, p(0., 0.), None);
    d.set_own_layers(true);
    let own = d.add_layer("自分だけ".into()).unwrap();
    d.move_to_layer(&[x], own);
    saved(&d);
    assert_eq!(d.layers.len(), 3);
    // 自分だけのレイヤーを消しても、ほかのページは変わらない
    d.delete_layer(shared).unwrap();
    saved(&d);
    d.switch_page(0).unwrap();
    saved(&d);
    assert_eq!(d.layers.len(), 2);
    assert_eq!(d.node(b).unwrap().layer, shared);
    assert_eq!(d.node(a).unwrap().layer, 0);
    // 共通に戻すと、足りないレイヤーが増える
    d.switch_page(1).unwrap();
    d.set_own_layers(false);
    saved(&d);
    assert_eq!(d.layers.len(), 3);
    let layer = d.node(x).unwrap().layer;
    assert_eq!(d.layer(layer).unwrap().name, "自分だけ");
    let copy = d.duplicate_page().unwrap();
    d.switch_page(copy).unwrap();
    saved(&d);
}

#[test]
fn lines_on_lines_follow_copies() {
    let (mut d, [a, _, c, e]) = sample();
    let side = |node, side| Endpoint::Attached { node, side };
    let base = d.connect(side(a, 1), side(e, 3), false);
    let on = d.connect(
        side(c, 2),
        Endpoint::OnLine {
            line: base,
            at: 0.5,
        },
        true,
    );
    saved(&d);
    let copy = d.duplicate(&[a, c, e, base, on]);
    saved(&d);
    let line = d
        .connectors
        .iter()
        .find(|c| copy.contains(&c.id) && c.orthogonal);
    let target = line.unwrap().end.target().unwrap();
    assert!(copy.contains(&target) && target != base);
    // 相手の線を含まない取り出しでは、その位置の端になる
    let part = d.fragment(&[c, on]);
    let at = d.line_end(d.connectors.iter().find(|c| c.id == on).unwrap(), true);
    assert_eq!(part.connectors[0].end, Endpoint::Free(at));
    // 循環はエラー
    d.connectors[0].end = Endpoint::OnLine { line: on, at: 0. };
    assert!(d.validate().is_err());
}
