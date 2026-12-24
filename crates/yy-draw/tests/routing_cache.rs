//! 前回の経路を使い回す経路計算（`router::Incremental`）が、どんな編集のあとでも
//! 毎回すべてを求めた経路（`Router::all`）と同じになることを確かめる。
use yy_draw::*;

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn coordinate(&mut self) -> f64 {
        (self.below(60) * 20) as f64
    }
}

fn add_node(d: &mut Document, r: &mut Random) {
    let shape = [
        Shape::Rectangle,
        Shape::Ellipse,
        Shape::Text,
        Shape::Frame,
        Shape::Diamond,
    ][r.below(5)];
    let p = Point::new(r.coordinate(), r.coordinate());
    d.add_node(shape, p, None);
    let n = d.nodes.last_mut().unwrap();
    n.rect.w = 40. + r.below(6) as f64 * 20.;
    n.rect.h = 30. + r.below(4) as f64 * 20.;
}

fn connect(d: &mut Document, r: &mut Random) {
    let pick = |r: &mut Random, d: &Document| -> Endpoint {
        if !d.connectors.is_empty() && r.below(6) == 0 {
            // 前にある線だけにつなぐので循環しない（後で消えた線につながる端は残る）
            Endpoint::OnLine {
                line: d.connectors[r.below(d.connectors.len())].id,
                at: r.below(5) as f64 / 4.,
            }
        } else if d.nodes.is_empty() || r.below(6) == 0 {
            Endpoint::Free(Point::new(r.coordinate(), r.coordinate()))
        } else {
            Endpoint::Attached {
                node: d.nodes[r.below(d.nodes.len())].id,
                side: r.below(4) as u8,
            }
        }
    };
    let (a, b) = (pick(r, d), pick(r, d));
    d.connect(a, b, r.below(4) != 0);
    let c = d.connectors.last_mut().unwrap();
    c.curved = r.below(6) == 0;
    if r.below(5) == 0 {
        c.waypoints = vec![Point::new(r.coordinate(), r.coordinate())];
    }
}

#[test]
fn reused_routes_match_a_full_routing_after_random_edits() {
    for seed in 1..=3u64 {
        let mut r = Random(seed);
        let mut d = Document::default();
        for _ in 0..40 {
            add_node(&mut d, &mut r);
        }
        for _ in 0..50 {
            connect(&mut d, &mut r);
        }
        let mut cache = router::Incremental::default();
        for step in 0..120 {
            match r.below(10) {
                // 図形を動かす・大きさを変える（よくある編集なので多め）
                0..=3 if !d.nodes.is_empty() => {
                    let i = r.below(d.nodes.len());
                    d.nodes[i].rect.x += r.below(9) as f64 * 10. - 40.;
                    d.nodes[i].rect.y += r.below(9) as f64 * 10. - 40.;
                }
                4 if !d.nodes.is_empty() => {
                    let i = r.below(d.nodes.len());
                    d.nodes[i].rect.w = 20. + r.below(10) as f64 * 15.;
                }
                5 => add_node(&mut d, &mut r),
                // 図形を消す（つながった線は消さず、端が無くなった線も残す）
                6 if d.nodes.len() > 2 => {
                    let i = r.below(d.nodes.len());
                    d.nodes.remove(i);
                }
                // 重なり順を変える・障害物でない形にする
                7 if d.nodes.len() > 2 => {
                    let i = r.below(d.nodes.len());
                    let j = r.below(d.nodes.len());
                    d.nodes.swap(i, j);
                }
                8 if !d.nodes.is_empty() => {
                    let i = r.below(d.nodes.len());
                    d.nodes[i].shape = [Shape::Text, Shape::Rectangle][r.below(2)];
                }
                _ => {
                    if !d.connectors.is_empty() && r.below(2) == 0 {
                        let i = r.below(d.connectors.len());
                        match r.below(4) {
                            0 => d.connectors[i].orthogonal = !d.connectors[i].orthogonal,
                            1 => d.connectors[i].waypoints.clear(),
                            2 => d.connectors[i].color = r.next() as u32 & 0xffffff,
                            _ => {
                                d.connectors.remove(i);
                            }
                        }
                    } else {
                        connect(&mut d, &mut r);
                    }
                }
            }
            let fresh = router::Router::new(&d).all();
            let reused = cache.all(&d);
            assert_eq!(reused, fresh, "seed {seed} step {step}");
        }
    }
}
