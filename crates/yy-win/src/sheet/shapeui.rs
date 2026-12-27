//! 図形の操作: 作る・動かした結果を残す・写す・文字の編集・色。
//!
//! 選択とつまみでの操作は、グラフと合わせて [`super::chartui`]。図形の XML の書き換えは
//! [`yy_sheet::shape::edit`]。

use std::sync::Arc;

use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH, HDC, SetBkColor, SetTextColor};

use yy_sheet::chart::{Chart, Corner, MAX_CHARTS};
use yy_sheet::geom::PT;
use yy_sheet::shape::{self, Edit, KINDS, Look, MAX_OBJECTS, Object, Run};

use super::chartui::{How, ID_REMOVE, Live, Moving, Pick, held};
use super::frame::{Frame, snapped};
use super::*;

pub(super) const ID_FILL_NONE: u16 = 470;
pub(super) const ID_LINE: u16 = 471;
pub(super) const ID_LINE_NONE: u16 = 472;
pub(super) const ID_EDIT_TEXT: u16 = 473;
pub(super) const ID_FRONT: u16 = 474;
pub(super) const ID_BACK: u16 = 475;
pub(super) const ID_TURN_RIGHT: u16 = 476;
pub(super) const ID_TURN_LEFT: u16 = 477;
pub(super) const ID_FLIP_H: u16 = 478;
pub(super) const ID_FLIP_V: u16 = 479;
pub(super) const ID_WIDTH: u16 = 480;
const ID_KIND: u16 = 500;

/// 線の太さ（ポイント）。
const WIDTHS: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.25, 3.0, 4.5, 6.0];
/// クリックだけで作ったときの大きさ（ポイント）。
const SIZE: f32 = 72.0;
/// 写した図・複製の、ずらす量（ポイント）。
const STEP: f32 = 12.0;

#[derive(Clone)]
pub(super) enum Item {
    Chart(Box<Chart>),
    Shape(Box<Object>),
}

/// 写した図。
#[derive(Clone)]
pub(super) struct Clip {
    /// クリップボードに置いた印（ほかのものを写したら、使わない）
    mark: Vec<u8>,
    /// 元のシート（文書を替えたら `None`）
    sheet: Option<usize>,
    /// 左上の角
    from: Corner,
    /// 図と枠（左上からのポイント。奥から手前の順）
    items: Vec<(Item, Frame)>,
    /// 同じ所へ貼り付けた回数
    times: u16,
}

/// 図形の文字の編集。
pub(super) struct TextEdit {
    pub(super) hwnd: HWND,
    pub(super) index: usize,
    font: HFONT,
    brush: HBRUSH,
    colors: (u32, u32),
    old: String,
    /// 場所を決めるための、傾けない・文字のある図形
    shape: Box<Object>,
}

fn scaled(f: Frame, k: f32, (dx, dy): (f32, f32)) -> Frame {
    Frame {
        c: (f.c.0 * k + dx, f.c.1 * k + dy),
        w: f.w * k,
        h: f.h * k,
        ..f
    }
}

fn colorref(c: u32) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF((c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF)
}

impl App {
    pub(super) fn look(&self) -> Look {
        shape::look(&self.doc.book)
    }

    pub(super) fn corners(&self, f: &Frame) -> (Corner, Corner) {
        self.corners_at(f.bounds())
    }

    /// 表の左・上へはみ出した図を、大きさを変えずに端へ寄せる量。
    pub(super) fn inside(&self, list: &[Frame]) -> (f32, f32) {
        let o = self.chart_corner(&Corner::default());
        let min = list
            .iter()
            .map(Frame::bounds)
            .fold(o, |m, b| (m.0.min(b.0), m.1.min(b.1)));
        (o.0 - min.0, o.1 - min.1)
    }

    /// 図の変更を 1 回の操作として残す。
    pub(super) fn objects_edit(&mut self, what: &str, f: impl FnOnce(&mut yy_sheet::Sheet)) {
        let sheet = self.sheet;
        let r = self.doc.edit(|b, _| {
            let before = b.sheets[sheet].shapes.len();
            f(&mut b.sheets[sheet]);
            if b.sheets[sheet].shapes.len() > before {
                // 写したスライサーに、自分の設定を付ける
                b.tidy_slicers();
                // 写したコントロールにも
                b.tidy_controls();
            }
            Ok(())
        });
        if let Err(e) = r {
            error_box(self.frame, &format!("{what}ませんでした: {e}"));
        }
        self.after_edit();
    }

    /// 動かした・回した・調整した結果を残す。つながったコネクタの端は付いて行かせる。
    pub(super) fn settle(
        &mut self,
        mut live: Vec<Live>,
        how: How,
        adjust: Option<Vec<(String, f64)>>,
    ) {
        if live.iter().all(|l| l.now == l.from) && adjust.is_none() && self.charts.joint.is_none() {
            return;
        }
        if matches!(how, How::Move | How::Turn) {
            let d = self.inside(&live.iter().map(|l| l.now).collect::<Vec<_>>());
            live.iter_mut().for_each(|l| l.now = l.now.shifted(d));
        }
        let mut edits: Vec<(usize, Edit)> = Vec::new();
        if let (
            Some(a),
            [
                Live {
                    pick: Pick::Shape(i),
                    ..
                },
            ],
        ) = (adjust, &live[..])
        {
            edits.push((*i, Edit::Adjust(a)));
        } else if let (How::End(_), Some(Pick::Shape(i))) = (how, live.first().map(|l| l.pick)) {
            edits.extend(self.end_edits(i, how).into_iter().map(|e| (i, e)));
        } else {
            self.follow(&mut live, how, &mut edits);
        }
        for l in &live {
            if let Pick::Shape(i) = l.pick
                && (l.now.angle, l.now.flip) != (l.from.angle, l.from.flip)
            {
                let (h, v) = l.now.flip;
                edits.push((i, Edit::Turn(l.now.angle, h, v)));
            }
        }
        let places: Vec<(Pick, (Corner, Corner))> = live
            .iter()
            .filter(|l| l.now != l.from)
            .map(|l| (l.pick, self.corners(&l.now)))
            .collect();
        let look = self.look();
        self.objects_edit("図を変えられ", |s| {
            for (p, at) in places {
                match p {
                    Pick::Chart(i) => {
                        let c = &mut Arc::make_mut(&mut s.charts)[i];
                        (c.from, c.to) = at;
                    }
                    Pick::Shape(i) => {
                        let c = &mut Arc::make_mut(&mut s.shapes)[i];
                        (c.from, c.to) = at;
                    }
                }
            }
            for (i, e) in edits {
                shape::edit(&mut Arc::make_mut(&mut s.shapes)[i], &look, &e);
            }
        });
    }

    /// 動かした図形につながるコネクタの端を付いて行かせ、コネクタだけを動かしたならつながりを外す。
    fn follow(&self, live: &mut Vec<Live>, how: How, edits: &mut Vec<(usize, Edit)>) {
        let shapes = &self.sheet().shapes;
        if !shapes.iter().any(|o| o.xml.contains("Cxn ")) {
            return;
        }
        let joins: Vec<shape::Joins> = shapes.iter().map(shape::joins).collect();
        let owner = |id: Option<u32>| {
            let id = id?;
            joins.iter().position(|j| j.ids.contains(&id))
        };
        let at = |live: &[Live], i: usize| live.iter().position(|l| l.pick == Pick::Shape(i));
        let mut more: Vec<Live> = Vec::new();
        for (i, j) in joins.iter().enumerate() {
            if j.ends == [None, None] {
                continue;
            }
            let to = j.ends.map(|e| owner(e).and_then(|k| at(live, k)));
            if at(live, i).is_some() {
                let loose = |n: usize| {
                    j.ends[n].is_some()
                        && match how {
                            How::End(k) => k == n,
                            _ => to[n].is_none(),
                        }
                };
                if loose(0) || loose(1) {
                    edits.push((i, Edit::Loose(loose(0), loose(1))));
                }
            } else if to != [None, None] {
                let f = self.frame_of(Pick::Shape(i));
                let mut ends = f.ends();
                for (p, k) in ends.iter_mut().zip(to) {
                    if let Some(l) = k.map(|k| live[k]) {
                        *p = l.now.follow(&l.from, *p);
                    }
                }
                more.push(Live {
                    pick: Pick::Shape(i),
                    from: f,
                    now: Frame::of_ends(ends, f.angle),
                });
            }
        }
        live.append(&mut more);
    }

    // ---- 作る ----------------------------------------------------------------------

    /// 引いている大きさの、新しい図形。
    pub(super) fn drafted(&self, m: &Moving) -> Option<(Object, Frame, Vec<Edit>)> {
        // コントロールは、引いている間は四角で見せる
        let k = match self.charts.draft? {
            d if super::ctlui::kind(d).is_some() => KINDS.iter().find(|k| k.preset() == "rect"),
            d => KINDS.get(d),
        }?;
        let point = self.painter.point();
        let (a, mut b) = (m.start, m.now);
        if !m.moved {
            let size = self.charts.draft.and_then(super::ctlui::kind);
            let (w, h) = size.map_or((SIZE, SIZE), yy_sheet::ctlmake::default_size);
            b = (a.0 + w * point, a.1 + h * point);
        }
        let shift = held(VK_SHIFT) && m.moved;
        let mut after = Vec::new();
        let mut route = None;
        let f = if k.line {
            // 図形の決まった場所の近くなら、つなぐ
            let joints = [
                self.joint_at(a, None),
                (m.moved && !shift)
                    .then(|| self.joint_at(b, None))
                    .flatten(),
            ];
            for (n, j) in joints.iter().enumerate() {
                after.extend(j.map(|j| Edit::Join(n, j.id, j.site)));
            }
            route = self.route(k.preset(), joints);
            let a = joints[0].map_or(a, |j| j.at);
            let b = match joints[1] {
                Some(j) => j.at,
                None if shift => snapped(a, b, 15.0),
                None => b,
            };
            Frame::of_ends([a, b], route.map_or(0.0, |r| r.1))
        } else {
            let (mut w, mut h) = (b.0 - a.0, b.1 - a.1);
            if shift {
                let n = w.abs().max(h.abs());
                (w, h) = (n.copysign(w), n.copysign(h));
            }
            Frame {
                c: (a.0 + w / 2.0, a.1 + h / 2.0),
                w: w.abs(),
                h: h.abs(),
                ..Frame::default()
            }
        };
        let look = self.look();
        let emu = |v: f32| f64::from(v / point) * PT;
        let mut o = shape::create(k, &look, Default::default(), (emu(f.w), emu(f.h)));
        if let Some((p, _)) = route
            && p != k.preset()
        {
            shape::edit(&mut o, &look, &Edit::Preset(p));
        }
        if f.flip != (false, false) || f.angle != 0.0 {
            shape::edit(&mut o, &look, &Edit::Turn(f.angle, f.flip.0, f.flip.1));
        }
        Some((o, f, after))
    }

    /// 新しい図形を置く。
    pub(super) fn shape_draw(&mut self, m: &Moving) {
        let made = self.drafted(m);
        let kind = self.charts.draft.take();
        let Some((o, f, after)) = made else { return };
        if let Some(k) = kind.and_then(super::ctlui::kind) {
            self.control_add(k, f);
            return;
        }
        if !self.add_items(vec![(Item::Shape(Box::new(o)), f)], "図形を作れ", &after) {
            return;
        }
        set_status("図形を作りました（文字を入れるには、そのまま入力してください）");
        // テキスト ボックスは、すぐに文字を入れる
        if kind.and_then(|k| KINDS.get(k)).is_some_and(|k| k.text)
            && let [Pick::Shape(i)] = self.charts.selected[..]
        {
            self.shape_text_begin(i, "");
        }
    }

    /// 図を一番手前に足して選ぶ。
    pub(super) fn add_items(
        &mut self,
        items: Vec<(Item, Frame)>,
        what: &str,
        after: &[Edit],
    ) -> bool {
        let shapes = items
            .iter()
            .filter(|i| matches!(i.0, Item::Shape(_)))
            .count();
        let s = self.sheet();
        let (nc, ns) = (s.charts.len(), s.shapes.len());
        if ns + shapes > MAX_OBJECTS || nc + items.len() - shapes > MAX_CHARTS {
            info_box(
                self.frame,
                &format!(
                    "1 枚のシートに置けるのは、図形は {MAX_OBJECTS} 個、グラフは {MAX_CHARTS} 個までです。"
                ),
            );
            return false;
        }
        let d = self.inside(&items.iter().map(|i| i.1).collect::<Vec<_>>());
        let mut z = s.top_z();
        let (mut charts, mut new) = (Vec::new(), Vec::new());
        for (item, f) in items {
            let at = self.corners(&f.shifted(d));
            match item {
                Item::Chart(mut c) => {
                    (c.from, c.to, c.z) = (at.0, at.1, z);
                    c.name = format!("グラフ {}", nc + charts.len() + 1).into();
                    charts.push(*c);
                }
                Item::Shape(mut o) => {
                    (o.from, o.to, o.z) = (at.0, at.1, z);
                    new.push(*o);
                }
            }
            z = z.saturating_add(1);
        }
        let look = self.look();
        shape::renumber(&mut new, &s.shapes, &look);
        for e in after {
            for o in &mut new {
                shape::edit(o, &look, e);
            }
        }
        self.charts.selected = (nc..nc + charts.len())
            .map(Pick::Chart)
            .chain((ns..ns + new.len()).map(Pick::Shape))
            .collect();
        self.objects_edit(what, |s| {
            if !charts.is_empty() {
                Arc::make_mut(&mut s.charts).append(&mut charts);
            }
            if !new.is_empty() {
                Arc::make_mut(&mut s.shapes).append(&mut new);
            }
        });
        let now = self.sheet().shapes.len();
        if now < ns + shapes {
            // もとのピボットテーブル・テーブルがない
            self.charts.selected.clear();
            self.after_edit();
            info_box(
                self.frame,
                "スライサーは、もとのピボットテーブルやテーブルのあるブックの中でだけ写せます。",
            );
            return now > ns;
        }
        true
    }

    // ---- 写す ----------------------------------------------------------------------

    /// 選んでいる図（奥から手前の順）と枠。
    fn taken(&self) -> Vec<(Item, Frame)> {
        let picks = self.picked();
        self.stacked()
            .into_iter()
            .filter(|p| picks.contains(p))
            .map(|p| (self.item(p), self.frame_of(p)))
            .collect()
    }

    fn item(&self, p: Pick) -> Item {
        match p {
            Pick::Chart(i) => Item::Chart(Box::new(self.sheet().charts[i].clone())),
            Pick::Shape(i) => Item::Shape(Box::new(self.sheet().shapes[i].clone())),
        }
    }

    /// Ctrl を押しながら引いた先に写す。
    pub(super) fn copy_to(&mut self, live: &[Live]) {
        let list = self
            .stacked()
            .iter()
            .filter_map(|p| live.iter().find(|l| l.pick == *p))
            .map(|l| (self.item(l.pick), l.now))
            .collect();
        self.add_items(list, "写せ", &[]);
    }

    fn duplicate(&mut self) {
        let d = STEP * self.painter.point();
        let mut list = self.taken();
        list.iter_mut().for_each(|x| x.1 = x.1.shifted((d, d)));
        self.add_items(list, "写せ", &[]);
    }

    /// 選んでいる図をクリップボードへ。
    fn objects_copy(&mut self) -> bool {
        thread_local! {
            static COUNT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let n = COUNT.get().wrapping_add(1);
        COUNT.set(n);
        let mark = format!("{}:{n}", std::process::id()).into_bytes();
        let list = self.taken();
        let far = (f32::INFINITY, f32::INFINITY);
        let min = list
            .iter()
            .map(|x| x.1.bounds())
            .fold(far, |m, b| (m.0.min(b.0), m.1.min(b.1)));
        let k = 1.0 / self.painter.point();
        let format = crate::clipboard::named_format(FORMAT);
        if !crate::clipboard::set_formats(self.frame, &[(format, mark.clone())]) {
            error_box(self.frame, "クリップボードに置けませんでした。");
            return false;
        }
        self.charts.clip = Some(Clip {
            mark,
            sheet: Some(self.sheet),
            from: self.corner_at(min.0, min.1),
            items: list
                .into_iter()
                .map(|(i, f)| (i, scaled(f, k, (-min.0 * k, -min.1 * k))))
                .collect(),
            times: 0,
        });
        set_status("図をコピーしました");
        true
    }

    /// 文書を替えた: 写した図形は使えるが、セルを見るグラフは貼り付けられない。
    pub(super) fn clip_kept(&mut self) -> Option<Clip> {
        let mut c = self.charts.clip.take()?;
        // コントロールの設定は、元のブックにある
        let part =
            |i: &Item| matches!(i, Item::Shape(o) if matches!(o.sort(), shape::Sort::Control(_)));
        c.items.retain(|(i, _)| !part(i));
        for (i, _) in &mut c.items {
            if let Item::Shape(o) = i {
                self.unlink(o, c.sheet);
            }
        }
        c.sheet = None;
        Some(c)
    }

    /// セルの値を出す図形を、今の文字だけにする。
    fn unlink(&self, o: &mut Object, sheet: Option<usize>) {
        if o.text_links.is_empty() {
            return;
        }
        let now = sheet
            .filter(|s| *s < self.doc.book.sheets.len())
            .and_then(|s| shape::linked(o, &self.doc.book, &self.ctx, s));
        let run = |o: &Object| Some(first_run(o)?.text.clone());
        let text = now.as_ref().and_then(run).or_else(|| shape::text(o));
        shape::edit(o, &self.look(), &Edit::Text(text.unwrap_or_default()));
    }

    /// クリップボードにあるのが写した図なら貼り付ける。
    fn objects_paste(&mut self) -> bool {
        let format = crate::clipboard::named_format(FORMAT);
        let Some(mark) = crate::clipboard::get_data(self.frame, format, 100) else {
            return false;
        };
        // 確保した大きさは、置いた長さより大きいことがある
        let clip = self.charts.clip.take_if(|c| mark.starts_with(&c.mark));
        let Some(mut clip) = clip else {
            info_box(
                self.frame,
                "この図は貼り付けられません。別の yysheet のウィンドウで写した図は使えません。",
            );
            return true;
        };
        self.end_edit(true);
        let here = clip.sheet == Some(self.sheet);
        let k = self.painter.point();
        let at = if here && !self.picked().is_empty() {
            clip.times = clip.times.saturating_add(1);
            let d = f32::from(clip.times) * STEP * k;
            let (x, y) = self.chart_corner(&clip.from);
            (x + d, y + d)
        } else {
            let (t, l, ..) = self.selection();
            self.chart_corner(&Corner {
                row: t,
                col: l,
                ..Corner::default()
            })
        };
        let mut lost = false;
        let mut list = Vec::new();
        for (i, f) in &clip.items {
            let mut i = i.clone();
            match &mut i {
                Item::Chart(_) if clip.sheet.is_none() => {
                    lost = true;
                    continue;
                }
                Item::Chart(_) => {}
                Item::Shape(o) => {
                    if !here {
                        self.unlink(o, clip.sheet);
                    }
                }
            }
            list.push((i, scaled(*f, k, at)));
        }
        self.charts.clip = Some(clip);
        if lost {
            info_box(
                self.frame,
                "グラフは、別の文書へは貼り付けられません（元のデータを参照できないため）。",
            );
        }
        if !list.is_empty() && self.add_items(list, "貼り付けられ", &[]) {
            set_status("図を貼り付けました");
        }
        true
    }

    // ---- 文字 ----------------------------------------------------------------------

    /// 図形 `i` の文字の編集を始める（`add` を終わりに足して）。
    pub(super) fn shape_text_begin(&mut self, i: usize, add: &str) {
        if self.charts.text.is_some() || self.editor.is_some() {
            return;
        }
        let Some(o) = self.sheet().shapes.get(i) else {
            return;
        };
        if self.picked_content().is_some() {
            // 画面で中身を編集する図
            let id = WPARAM(usize::from(super::contentui::ID_CONTENT));
            let _ = unsafe { PostMessageW(Some(self.frame), WM_COMMAND, id, LPARAM(0)) };
            return;
        }
        let Some(old) = shape::text(o) else {
            set_status("この図には文字を入れられません");
            return;
        };
        // 初めの文字の書式で編集する（書体は日本語のもの。文字がなくても分かるように、入れてみる）
        let mut sample = o.clone();
        shape::edit(&mut sample, &self.look(), &Edit::Text("あ".into()));
        let run = first_run(&sample).cloned().unwrap_or_default();
        let align = sample.view.parts.first().and_then(|p| p.text.as_ref());
        let align = align.and_then(|b| b.paras.first()).map_or(0, |p| p.align);
        let fill = o.view.parts.first().and_then(|p| p.fill);
        let fill = fill.map_or(0xFF_FFFF, |f| f.0);
        let face = match (run.font.is_empty(), &self.sheet().base) {
            (false, _) => run.font.clone(),
            (true, Some(b)) => b.font.name.to_string(),
            _ => "Yu Gothic UI".to_owned(),
        };
        let size = if run.size > 0.0 { run.size } else { 11.0 };
        let px = size * self.painter.point() * self.painter.dpi() / 96.0;
        let text = format!("{old}{add}").replace('\n', "\r\n");
        let style = ES_MULTILINE
            | ES_AUTOVSCROLL
            | match align {
                1 => ES_CENTER,
                2 => ES_RIGHT,
                _ => ES_LEFT,
            };
        unsafe {
            let font = CreateFontW(
                -(px.round() as i32),
                0,
                0,
                0,
                if run.bold { 700 } else { 400 },
                u32::from(run.italic),
                u32::from(run.underline),
                u32::from(run.strike),
                windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
                windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
                0,
                &HSTRING::from(face),
            );
            let instance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let Ok(h) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(text.as_str()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WINDOW_STYLE(style as u32),
                0,
                0,
                10,
                10,
                Some(self.grid),
                None,
                Some(instance),
                None,
            ) else {
                let _ = DeleteObject(HGDIOBJ(font.0));
                return;
            };
            SendMessageW(h, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            SendMessageW(
                h,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(
                h,
                EM_SETMARGINS,
                Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
                Some(LPARAM(0)),
            );
            self.charts.text = Some(TextEdit {
                hwnd: h,
                index: i,
                font,
                brush: CreateSolidBrush(colorref(fill)),
                colors: (run.color, fill),
                old,
                shape: {
                    let (h, v) = self.frame_of(Pick::Shape(i)).flip;
                    Arc::make_mut(&mut sample.view).set_turn(0.0, h, v);
                    Box::new(sample)
                },
            });
            self.charts.selected = vec![Pick::Shape(i)];
            self.shape_text_place();
            let n = text.encode_utf16().count();
            SendMessageW(h, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
            SendMessageW(h, EM_SCROLLCARET, None, None);
            let _ = SetFocus(Some(h));
        }
        self.invalidate();
        set_status("図形の文字を編集しています（Esc か、図形の外のクリックで終わります）");
    }

    /// 編集の欄を、図形の文字の所に置く（行が増えたら広げる）。
    pub(super) fn shape_text_place(&mut self) {
        let Some(t) = &self.charts.text else { return };
        let (h, i, o) = (t.hwnd, t.index, &t.shape);
        if i >= self.sheet().shapes.len() {
            return;
        }
        let f = Frame {
            angle: 0.0,
            ..self.frame_of(Pick::Shape(i))
        };
        let b = f.bounds();
        let z = self.painter.point();
        let Some(r) = shape::text_box(o, (f.w, f.h), z) else {
            return;
        };
        let px = |v: f32| self.painter.to_px(v);
        let (l, w) = (px(b.0 + r.0), px((r.2 - r.0).max(20.0)));
        let line = px(self.text_line());
        unsafe {
            // 幅を決めてから、行を数える
            let _ = MoveWindow(h, l, px(b.1 + r.1), w, line, false);
            let n = SendMessageW(h, EM_GETLINECOUNT, None, None).0.max(1) as i32;
            let need = line * n + 2;
            let (top, bottom) = (px(b.1 + r.1), px(b.1 + r.3));
            let body = o.view.parts.first().and_then(|p| p.text.as_ref());
            let y = match body.map_or(1, |b| b.anchor) {
                1 => (top + bottom - need) / 2,
                2 => bottom - need,
                _ => top,
            };
            let _ = MoveWindow(h, l, y, w, need, true);
        }
        self.invalidate();
    }

    /// 編集の欄の 1 行の高さ（DIP）。
    fn text_line(&self) -> f32 {
        use windows::Win32::Graphics::Gdi::{
            GetDC, GetTextMetricsW, ReleaseDC, SelectObject, TEXTMETRICW,
        };
        let Some(t) = &self.charts.text else {
            return 20.0;
        };
        let mut m = TEXTMETRICW::default();
        unsafe {
            let dc = GetDC(Some(t.hwnd));
            let old = SelectObject(dc, HGDIOBJ(t.font.0));
            let _ = GetTextMetricsW(dc, &mut m);
            SelectObject(dc, old);
            ReleaseDC(Some(t.hwnd), dc);
        }
        self.painter.to_dip(m.tmHeight.max(8))
    }

    /// 文字の編集を終える（変わっていれば残す）。
    pub(super) fn shape_text_end(&mut self) {
        let Some(t) = self.charts.text.take() else {
            return;
        };
        let new = window_text(t.hwnd).replace("\r\n", "\n");
        unsafe {
            let _ = DestroyWindow(t.hwnd);
            let _ = DeleteObject(HGDIOBJ(t.font.0));
            let _ = DeleteObject(HGDIOBJ(t.brush.0));
            let _ = SetFocus(Some(self.grid));
        }
        self.invalidate();
        set_status("準備完了");
        if new != t.old && t.index < self.sheet().shapes.len() {
            let look = self.look();
            self.objects_edit("文字を変えられ", |s| {
                let o = &mut Arc::make_mut(&mut s.shapes)[t.index];
                shape::edit(o, &look, &Edit::Text(new));
            });
        }
    }

    /// 編集の欄の色（`WM_CTLCOLOREDIT`）。
    pub(super) fn shape_text_color(&self, h: HWND, dc: HDC) -> Option<HBRUSH> {
        let t = self.charts.text.as_ref().filter(|t| t.hwnd == h)?;
        unsafe {
            SetTextColor(dc, colorref(t.colors.0));
            SetBkColor(dc, colorref(t.colors.1));
        }
        Some(t.brush)
    }

    /// 文字を打った。図形を 1 つ選んでいれば、その終わりに足して編集を始める。
    pub(super) fn chart_char(&mut self, add: &str) -> bool {
        match self.picked()[..] {
            [] => return false,
            [Pick::Shape(i)] => self.shape_text_begin(i, add),
            _ => {}
        }
        true
    }

    // ---- 書式・重なり ----------------------------------------------------------------

    fn picked_shapes(&self) -> Vec<usize> {
        let shape = |p: &Pick| match *p {
            Pick::Shape(i) => Some(i),
            Pick::Chart(_) => None,
        };
        self.picked().iter().filter_map(shape).collect()
    }

    /// 選んでいる図形の種類（メニューに出すもの）。
    pub(super) fn shape_kinds(&self) -> Kinds {
        let list = self.picked_shapes();
        let s = &self.sheet().shapes;
        Kinds {
            count: list.len(),
            text: list.iter().any(|i| shape::text(&s[*i]).is_some()),
            line: (list.iter()).all(|i| shape::is_line(&s[*i]) || s[*i].sort() == shape::Sort::Ink),
            width: list
                .first()
                .and_then(|i| Some(s[*i].view.parts.first()?.line?.width)),
        }
    }

    /// 選んでいる図形の文字の、太字・斜体・下線。
    pub(super) fn shape_marks(&self) -> Option<(bool, bool, bool)> {
        let i = *self.picked_shapes().first()?;
        let r = first_run(&self.sheet().shapes[i]);
        Some(r.map_or((false, false, false), |r| (r.bold, r.italic, r.underline)))
    }

    pub(super) fn shapes_edit(&mut self, e: Edit) {
        let list = self.picked_shapes();
        let look = self.look();
        let mut done = false;
        let out = &mut done;
        self.objects_edit("図形を変えられ", |s| {
            let shapes = Arc::make_mut(&mut s.shapes);
            for i in list {
                *out |= shape::edit(&mut shapes[i], &look, &e);
            }
        });
        if !done {
            set_status("選んでいる図には、その書式がありません");
        }
    }

    fn turn_picked(&mut self, by: f32, h: bool, v: bool) {
        let mut live = self.live_of(&self.picked());
        let shapes = self.sheet().shapes.clone();
        for l in &mut live {
            if let Pick::Shape(_) = l.pick {
                // SmartArt・スライサー・部品などは回せない
                if matches!(l.pick, Pick::Shape(i) if !shape::can_group(&shapes[i])) {
                    continue;
                }
                // 傾いた図形を裏返すと、傾きも裏返る
                let a = if h != v { -l.from.angle } else { l.from.angle };
                l.now.angle = (a + by).rem_euclid(360.0);
                l.now.flip = (l.from.flip.0 != h, l.from.flip.1 != v);
            }
        }
        self.settle(live, How::Turn, None);
    }

    /// 重なりの一番上・一番下へ。
    fn restack(&mut self, front: bool) {
        let picks = self.picked();
        let (mut a, mut b): (Vec<Pick>, Vec<Pick>) =
            self.stacked().into_iter().partition(|p| picks.contains(p));
        if front {
            std::mem::swap(&mut a, &mut b);
        }
        a.append(&mut b);
        self.objects_edit("重なりを変えられ", |s| {
            for (z, p) in a.into_iter().enumerate() {
                match p {
                    Pick::Chart(i) => Arc::make_mut(&mut s.charts)[i].z = z as u32,
                    Pick::Shape(i) => Arc::make_mut(&mut s.shapes)[i].z = z as u32,
                }
            }
        });
    }
}

/// クリップボードの形式の名前。
const FORMAT: &str = "yysheet.objects";

fn first_run(o: &Object) -> Option<&Run> {
    let texts = o.view.parts.iter().filter_map(|p| p.text.as_ref());
    texts.flat_map(|b| &b.paras).flat_map(|p| &p.runs).next()
}

/// 選んでいる図形。
pub(super) struct Kinds {
    count: usize,
    text: bool,
    line: bool,
    width: Option<f32>,
}

impl Kinds {
    /// 文字を編集できる図形を 1 つ選んでいるか。
    pub(super) fn one_text(&self) -> bool {
        self.count == 1 && self.text
    }
}

/// 回転・反転の項目。
pub(super) const TURNS: [(u16, &str); 4] = [
    (ID_TURN_RIGHT, "右へ 90 度回転(&R)"),
    (ID_TURN_LEFT, "左へ 90 度回転(&L)"),
    (ID_FLIP_V, "上下反転(&V)"),
    (ID_FLIP_H, "左右反転(&H)"),
];

/// 線の太さのメニュー。
pub(super) fn width_menu(k: Option<&Kinds>) -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        let now = k.and_then(|k| k.width);
        for (i, w) in WIDTHS.iter().enumerate() {
            let on = now.is_some_and(|x| (x - w).abs() < 0.05);
            let flag = if on { MF_CHECKED } else { MF_UNCHECKED };
            let id = usize::from(ID_WIDTH) + i;
            AppendMenuW(m, MF_STRING | flag, id, &HSTRING::from(format!("{w} pt")))?;
        }
        Ok(m)
    }
}

/// 挿入のメニュー。
pub(super) fn insert_menu() -> Result<HMENU> {
    unsafe {
        let m = CreatePopupMenu()?;
        let mut group: Option<(&str, HMENU)> = None;
        for (i, k) in KINDS.iter().enumerate() {
            // テキスト ボックスは、分類を作らずに置く
            let to = match group {
                _ if k.text => m,
                Some((g, h)) if g == k.group => h,
                _ => {
                    let h = CreatePopupMenu()?;
                    AppendMenuW(m, MF_POPUP, h.0 as usize, &HSTRING::from(k.group))?;
                    group = Some((k.group, h));
                    h
                }
            };
            let name = if k.text { k.group } else { k.name };
            AppendMenuW(
                to,
                MF_STRING,
                usize::from(ID_KIND) + i,
                &HSTRING::from(name),
            )?;
        }
        AppendMenuW(m, MF_SEPARATOR, 0, None)?;
        let h = CreatePopupMenu()?;
        for (i, (_, name)) in super::ctlui::KINDS.iter().enumerate() {
            let id = usize::from(super::ctlui::ID_NEW) + i;
            AppendMenuW(h, MF_STRING, id, &HSTRING::from(*name))?;
        }
        AppendMenuW(
            m,
            MF_POPUP,
            h.0 as usize,
            &HSTRING::from("フォームの部品(&O)"),
        )?;
        let h = CreatePopupMenu()?;
        for (id, name) in super::inkui::MENU {
            AppendMenuW(h, MF_STRING, usize::from(id), &HSTRING::from(name))?;
        }
        AppendMenuW(m, MF_POPUP, h.0 as usize, &HSTRING::from("手書き(&D)"))?;
        AppendMenuW(
            m,
            MF_STRING,
            usize::from(super::contentui::ID_SMART),
            &HSTRING::from("SmartArt(&M)..."),
        )?;
        Ok(m)
    }
}

/// 図形のメニューの項目を足す。
pub(super) fn append_menu(menu: HMENU, k: &Kinds, groups: (bool, bool)) -> Result<()> {
    unsafe {
        let item = |m: HMENU, flag, id: u16, t: &str| {
            AppendMenuW(m, MF_STRING | flag, usize::from(id), &HSTRING::from(t))
        };
        let add = |id: u16, t: &str| item(menu, MF_ENABLED, id, t);
        let sep = || AppendMenuW(menu, MF_SEPARATOR, 0, None);
        if k.count > 0 {
            if k.text {
                if k.count == 1 {
                    add(ID_EDIT_TEXT, "文字を編集(&X)\tF2")?;
                }
                add(ID_FONT_COLOR, "文字の色(&C)...")?;
            }
            if !k.line {
                add(ID_FILL, "塗りつぶしの色(&F)...")?;
                add(ID_FILL_NONE, "塗りつぶしなし(&N)")?;
            }
            add(ID_LINE, "線の色(&L)...")?;
            add(ID_LINE_NONE, "線なし(&I)")?;
            let m = width_menu(Some(k))?;
            AppendMenuW(menu, MF_POPUP, m.0 as usize, &HSTRING::from("線の太さ(&W)"))?;
            sep()?;
            let m = CreatePopupMenu()?;
            for (id, t) in TURNS {
                item(m, MF_ENABLED, id, t)?;
            }
            AppendMenuW(menu, MF_POPUP, m.0 as usize, &HSTRING::from("回転(&O)"))?;
        }
        if groups.0 {
            add(super::picui::ID_GROUP, "グループ化(&G)")?;
        }
        if groups.1 {
            add(super::picui::ID_UNGROUP, "グループ解除(&U)")?;
        }
        add(ID_FRONT, "最前面へ移動(&T)")?;
        add(ID_BACK, "最背面へ移動(&B)")?;
        sep()
    }
}

/// メニュー・ショートカット。図のものなら `true`。
pub(super) fn command(id: u16) -> bool {
    // 文字の編集中の、切り取り・コピー・貼り付け・元に戻すは編集の欄に。ほかは、編集を終えてから
    if let Some(h) = with(|a| a.charts.text.as_ref().map(|t| t.hwnd)).flatten() {
        let msg = match id {
            ID_CUT => WM_CUT,
            ID_COPY => WM_COPY,
            ID_PASTE => WM_PASTE,
            ID_UNDO => EM_UNDO,
            _ => 0,
        };
        if msg != 0 {
            unsafe { SendMessageW(h, msg, None, None) };
            return true;
        }
        with(|a| a.shape_text_end());
    }
    if id == ID_PASTE {
        return with(|a| a.objects_paste()) == Some(true) || super::picui::paste();
    }
    if super::picui::command(id) {
        return true;
    }
    if super::richui::ruby_command(id) {
        return true;
    }
    if super::inkui::command(id) || super::contentui::command(id) || super::whatifui::command(id) {
        return true;
    }
    if id == super::ctlui::ID_SETUP {
        super::ctlui::setup();
        return true;
    }
    let part = id.checked_sub(super::ctlui::ID_NEW).map(usize::from);
    let part = part.filter(|i| *i < super::ctlui::KINDS.len());
    if let Some(i) = part.map(|i| i + super::ctlui::DRAFT).or_else(|| {
        let i = id.checked_sub(ID_KIND).map(usize::from)?;
        (i < KINDS.len()).then_some(i)
    }) {
        with(|a| {
            a.end_edit(true);
            a.charts.draft = Some(i);
        });
        set_status(
            "図形を置く所を引いてください（クリックだけなら決まった大きさ。Shift で正方形・決まった角度、Esc でやめる）",
        );
        return true;
    }
    let Some((picks, shapes)) = with(|a| (a.picked(), a.picked_shapes())) else {
        return false;
    };
    if picks.is_empty() {
        return false;
    }
    match id {
        ID_REMOVE | ID_DELETE => with(|a| a.chart_remove(false)),
        ID_COPY => with(|a| {
            a.objects_copy();
        }),
        ID_CUT => with(|a| {
            if a.objects_copy() {
                a.chart_remove(true);
            }
        }),
        ID_FILL_DOWN => with(|a| a.duplicate()),
        ID_SELECT_ALL => with(|a| {
            a.charts.selected = a.stacked();
            a.invalidate();
        }),
        ID_FRONT | ID_BACK => with(|a| a.restack(id == ID_FRONT)),
        _ if shapes.is_empty() => return false,
        ID_EDIT_TEXT => with(|a| a.shape_text_begin(shapes[0], "")),
        ID_TURN_RIGHT => with(|a| a.turn_picked(90.0, false, false)),
        ID_TURN_LEFT => with(|a| a.turn_picked(-90.0, false, false)),
        ID_FLIP_H => with(|a| a.turn_picked(0.0, true, false)),
        ID_FLIP_V => with(|a| a.turn_picked(0.0, false, true)),
        ID_FILL | ID_LINE | ID_FONT_COLOR => {
            let now = with(|a| {
                let o = &a.sheet().shapes[shapes[0]];
                let p = o.view.parts.first();
                let c = match id {
                    ID_FILL => p.and_then(|p| p.fill).map(|f| f.0),
                    ID_LINE => p.and_then(|p| p.line).map(|l| l.color),
                    _ => first_run(o).map(|r| r.color),
                };
                (a.frame, c.unwrap_or(0))
            });
            let Some((frame, now)) = now else { return true };
            let Some(c) = format::pick_color(frame, now) else {
                return true;
            };
            with(|a| {
                a.shapes_edit(match id {
                    ID_FILL => Edit::Fill(Some(c)),
                    ID_LINE => Edit::Line(Some(c)),
                    _ => Edit::TextColor(c),
                })
            })
        }
        ID_FILL_NONE => with(|a| a.shapes_edit(Edit::Fill(None))),
        ID_LINE_NONE => with(|a| a.shapes_edit(Edit::Line(None))),
        ID_BOLD | ID_ITALIC | ID_UNDERLINE => with(|a| {
            let on = first_run(&a.sheet().shapes[shapes[0]]).is_none_or(|r| !match id {
                ID_BOLD => r.bold,
                ID_ITALIC => r.italic,
                _ => r.underline,
            });
            a.shapes_edit(match id {
                ID_BOLD => Edit::Bold(on),
                ID_ITALIC => Edit::Italic(on),
                _ => Edit::Underline(on),
            });
        }),
        id if (ID_WIDTH..ID_WIDTH + WIDTHS.len() as u16).contains(&id) => {
            with(|a| a.shapes_edit(Edit::Width(WIDTHS[usize::from(id - ID_WIDTH)])))
        }
        _ => return false,
    };
    true
}
