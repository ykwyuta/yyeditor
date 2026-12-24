//! Owner-drawn, categorized palette. Thumbnails are rendered lazily off the UI thread.
use super::*;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use windows::Win32::{
    Foundation::COLORREF,
    Graphics::Gdi::*,
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

pub const CATEGORY: u16 = 104;
const LEFT: i32 = 260;
pub const WIDTH: i32 = LEFT;
/// 一覧の上端
pub const LIST_TOP: i32 = 126;
/// 格子で並べるときの列の数と、行の高さ。検索中は見つけた理由も出すため 1 行に 1 つ並べる。
const COLUMNS: usize = 3;
const ROW: i32 = 66;
pub struct Item {
    pub tool: Tool,
    pub label: String,
    pub category: String,
    pub key: String,
}
pub struct Thumb {
    pub pixels: Vec<u8>,
    pub white: Vec<u8>,
    pub size: u32,
}
pub struct PaletteDrag {
    pub tool: Tool,
    pub key: String,
    pub start: Point,
    pub current: Point,
    pub active: bool,
    /// 置く図形の大きさ
    size: (f64, f64),
    shape: Shape,
    /// 置く位置（方眼・ほかの図形へ吸着した左上）。キャンバスの外では None
    pub place: Option<Point>,
    /// 指した位置での左上（吸着する前）
    raw: Point,
    targets: Option<Targets>,
}
impl PaletteDrag {
    /// 置いたときの図形に重なるように、一覧の画像（48×48 に描いたもの）を見せる範囲。
    pub fn ghost(&self) -> Rect {
        let at = self.place.unwrap_or(self.raw);
        let (w, h) = self.size;
        if self.shape == Shape::Icon {
            let side = w.min(h - 24.);
            return Rect {
                x: at.x + (w - side) / 2.,
                y: at.y + (h - 24. - side) / 2.,
                w: side,
                h: side,
            };
        }
        Rect {
            x: at.x - w * 6. / 36.,
            y: at.y - h * 10. / 28.,
            w: w * 48. / 36.,
            h: h * 48. / 28.,
        }
    }
}
type Thumbnails = Vec<(String, std::result::Result<Thumb, String>)>;
#[derive(Default)]
pub struct State {
    pub category: HWND,
    pub categories: Vec<String>,
    pub items: Vec<Item>,
    pub thumbs: HashMap<String, Thumb>,
    order: VecDeque<String>,
    requested: HashSet<String>,
    queue: Vec<(String, String)>,
    task: Option<yy_draw::jobs::Task<Thumbnails>>,
    pub drag: Option<PaletteDrag>,
    pub columns: usize,
    /// 選んでいる列
    pub column: usize,
    /// 案内を出している項目
    hover: Option<usize>,
}
pub fn install(list: HWND, parent: HWND) {
    unsafe {
        let _ = SetWindowSubclass(list, Some(subclass), 8901, parent.0 as usize);
    }
}
impl State {
    pub fn dpi_changed(&mut self) {
        self.task = None;
        self.thumbs.clear();
        self.order.clear();
        self.requested.clear();
        self.queue.clear();
    }
}
unsafe extern "system" fn subclass(
    list: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    // 左右のキーで格子の中を動く
    if msg == WM_KEYDOWN && matches!(wp.0 as u16, 0x25 | 0x27) {
        let moved = with(|a| a.step_palette(wp.0 as u16 == 0x27)).unwrap_or(false);
        if moved {
            return LRESULT(0);
        }
    }
    if msg == WM_LBUTTONDOWN {
        with(|a| a.palette_state.column = a.palette_column(point(lp).x));
    }
    let result = unsafe { DefSubclassProc(list, msg, wp, lp) };
    if msg == WM_MOUSEMOVE {
        with(|a| a.hover_palette(point(lp)));
    }
    if msg == WM_LBUTTONDOWN {
        let parent = HWND(data as *mut _);
        {
            with(|a| {
                if !a.apply_properties() {
                    return;
                }
                let hit = a.palette_at(point(lp));
                if let Some(item) = hit.and_then(|i| a.palette_state.items.get(i)) {
                    let mut p = windows::Win32::Foundation::POINT {
                        x: point(lp).x as i32,
                        y: point(lp).y as i32,
                    };
                    unsafe {
                        let _ =
                            MapWindowPoints(Some(list), Some(parent), std::slice::from_mut(&mut p));
                        SetCapture(parent);
                    }
                    let p = Point::new(p.x as f64, p.y as f64);
                    a.palette_state.drag = Some(PaletteDrag {
                        tool: item.tool,
                        key: item.key.clone(),
                        start: p,
                        current: p,
                        active: false,
                        shape: match item.tool {
                            Tool::Shape(shape) => shape,
                            _ => Shape::Icon,
                        },
                        size: (0., 0.),
                        place: None,
                        raw: Point::default(),
                        targets: None,
                    });
                    if let Some(drag) = &mut a.palette_state.drag {
                        drag.size = yy_draw::shapes::default_size(drag.shape);
                    }
                }
            });
        }
    }
    result
}
impl App {
    pub(super) fn palette_column(&self, x: f64) -> usize {
        let width = self.px(248 - 20) / self.palette_state.columns.max(1) as i32;
        (x as i32 / width.max(1)).clamp(0, self.palette_state.columns.max(1) as i32 - 1) as usize
    }
    /// 一覧の中の位置にある項目の番号。
    fn palette_at(&self, p: Point) -> Option<usize> {
        let lp = LPARAM(((p.y as i32 as u32) << 16 | (p.x as i32 as u32 & 0xffff)) as isize);
        let hit = unsafe { SendMessageW(self.palette, LB_ITEMFROMPOINT, None, Some(lp)).0 as u32 };
        let index =
            (hit & 0xffff) as usize * self.palette_state.columns.max(1) + self.palette_column(p.x);
        (hit >> 16 == 0 && index < self.palette_state.items.len()).then_some(index)
    }
    /// 指した項目の名前（格子では省いていることがある）を下端に出す。
    fn hover_palette(&mut self, p: Point) {
        let hit = self.palette_at(p);
        if self.palette_state.hover != hit {
            self.palette_state.hover = hit;
            if let Some(item) = hit.and_then(|i| self.palette_state.items.get(i)) {
                self.status(&format!(
                    "{}（{}） / ドラッグ、または選んでキャンバスをクリックで配置",
                    item.label, item.category
                ));
            }
        }
    }
    /// 選んでいる項目を 1 つ右（左）へ動かす。
    fn step_palette(&mut self, right: bool) -> bool {
        let columns = self.palette_state.columns.max(1);
        let row = unsafe { SendMessageW(self.palette, LB_GETCURSEL, None, None).0 };
        if columns == 1 || row < 0 {
            return false;
        }
        let now = row as usize * columns + self.palette_state.column;
        let next = if right {
            now + 1
        } else {
            now.saturating_sub(1)
        };
        if next < self.palette_state.items.len() {
            self.palette_state.column = next % columns;
            unsafe {
                SendMessageW(
                    self.palette,
                    LB_SETCURSEL,
                    Some(WPARAM(next / columns)),
                    None,
                );
                let _ = InvalidateRect(Some(self.palette), None, false);
            }
            self.choose_palette();
        }
        true
    }
    /// 一覧から引き出した図形の置く位置を、方眼・ほかの図形に合わせて決める。
    pub(super) fn move_palette_drag(&mut self, p: Point) {
        let (l, t, w, h) = self.viewport();
        let inside = p.x >= f64::from(l)
            && p.y >= f64::from(t)
            && p.x < f64::from(l) + f64::from(w)
            && p.y < f64::from(t) + f64::from(h);
        let q = self.document_point(p);
        let view = self.visible_rect();
        self.guides = Guides::default();
        let tab = &self.tabs[self.tab];
        let Some(drag) = &mut self.palette_state.drag else {
            return;
        };
        let (w, h) = drag.size;
        let label = if drag.shape == Shape::Icon { 24. } else { 0. };
        drag.raw = Point::new(q.x - w / 2., q.y - (h - label) / 2.);
        drag.place = None;
        if !drag.active || !inside || drag.shape == Shape::Junction {
            return;
        }
        if key(VK_MENU) {
            drag.place = Some(drag.raw);
            return;
        }
        let grid = tab.doc.snap_point(drag.raw);
        if !self.smart_guides {
            drag.place = Some(grid);
            return;
        }
        let targets =
            (drag.targets).get_or_insert_with(|| Targets::new(&tab.doc, &[], view, tab.allowed()));
        let size = Rect { x: 0., y: 0., w, h };
        let (place, guides) = targets.movement(size, drag.raw, grid, 6. / tab.zoom);
        drag.place = Some(place);
        self.guides = guides;
    }
    pub(super) fn rebuild_palette(&mut self) {
        let filter = text(self.filter);
        let searching = !filter.trim().is_empty();
        let selected_category = text(self.palette_state.category);
        let mut categories = BTreeSet::new();
        for e in yy_draw::catalog::all() {
            categories.insert(e.category_path());
        }
        let categories: Vec<_> = ["基本図形".to_owned(), "文書・追加素材".to_owned()]
            .into_iter()
            .chain(yy_draw::shapes::CATEGORIES.iter().map(|s| (*s).to_owned()))
            .chain(
                categories
                    .iter()
                    .filter(|s| s.starts_with("業務・IT / "))
                    .cloned(),
            )
            .chain(
                categories
                    .iter()
                    .filter(|s| s.starts_with("イラスト / "))
                    .cloned(),
            )
            .chain(
                categories
                    .iter()
                    .filter(|s| !s.starts_with("業務・IT / ") && !s.starts_with("イラスト / "))
                    .cloned(),
            )
            .collect();
        unsafe {
            if self.palette_state.categories != categories {
                SendMessageW(self.palette_state.category, CB_RESETCONTENT, None, None);
                for s in &categories {
                    let s = HSTRING::from(s);
                    SendMessageW(
                        self.palette_state.category,
                        CB_ADDSTRING,
                        None,
                        Some(LPARAM(s.as_ptr() as isize)),
                    );
                }
                let index = categories
                    .iter()
                    .position(|s| *s == selected_category)
                    .unwrap_or(0);
                SendMessageW(
                    self.palette_state.category,
                    CB_SETCURSEL,
                    Some(WPARAM(index)),
                    None,
                );
                self.palette_state.categories = categories;
            }
        }
        let category = text(self.palette_state.category);
        // 検索語があるときは分類にかかわらず全体から探し、名前に近いものから並べる。
        // 名前以外で一致したときは、分類の横に一致した言葉を出して見つけた理由を示す。
        let matches = |name: &str, keywords: &str, path: &str| -> Option<(u32, String)> {
            if !searching {
                return (path == category).then(|| (0, path.to_owned()));
            }
            let hit = yy_draw::search::find(&filter, name, keywords, path)?;
            Some((
                hit.score,
                match hit.matched {
                    Some(word) => format!("{path} ・「{word}」に一致"),
                    None => path.to_owned(),
                },
            ))
        };
        let mut items: Vec<(u32, Item)> = vec![];
        for (shape, name) in SHAPES {
            let path = if category == "基本図形" && !searching {
                "基本図形"
            } else {
                yy_draw::shapes::category(*shape)
            };
            let keywords = format!("{shape:?} {}", yy_draw::shapes::search_terms(*shape));
            if let Some((score, info)) = matches(name, &keywords, path) {
                items.push((
                    score,
                    Item {
                        tool: Tool::Shape(*shape),
                        label: (*name).into(),
                        category: if searching {
                            info
                        } else {
                            yy_draw::shapes::category(*shape).into()
                        },
                        key: format!("shape:{shape:?}"),
                    },
                ));
            }
        }
        let originals: HashSet<_> = yy_draw::catalog::all()
            .iter()
            .map(|e| e.svg.as_str())
            .collect();
        let mut seen = HashSet::new();
        for (doc, library) in [(&self.tabs[self.tab].doc, false), (&self.library, true)] {
            for asset in &doc.assets {
                if !yy_draw::library::is_visible(doc, asset.id)
                    || originals.contains(asset.svg.as_str())
                    || !seen.insert(asset.svg.as_str())
                {
                    continue;
                }
                let Some((score, info)) = matches(&asset.name, "", "文書・追加素材") else {
                    continue;
                };
                items.push((
                    score,
                    Item {
                        tool: if library {
                            Tool::LibraryIcon(asset.id)
                        } else {
                            Tool::Icon(asset.id)
                        },
                        label: asset.name.clone(),
                        category: info,
                        key: blake3::hash(asset.svg.as_bytes()).to_hex().to_string(),
                    },
                ));
            }
        }
        for (index, entry) in yy_draw::catalog::all().iter().enumerate() {
            let path = entry.category_path();
            if let Some((score, info)) = matches(&entry.name, &entry.keywords, &path) {
                items.push((
                    score,
                    Item {
                        tool: Tool::CatalogIcon(index),
                        label: entry.name.clone(),
                        category: info,
                        key: format!("catalog:{index}"),
                    },
                ));
            }
        }
        items.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let items: Vec<Item> = items.into_iter().map(|(_, item)| item).collect();
        self.palette_tools = items.iter().map(|i| i.tool).collect();
        self.palette_state.items = items;
        unsafe {
            SendMessageW(self.palette, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(self.palette, LB_RESETCONTENT, None, None);
            let columns = if searching { 1 } else { COLUMNS };
            self.palette_state.columns = columns;
            self.palette_state.column = 0;
            self.palette_state.hover = None;
            for row in self.palette_state.items.chunks(columns) {
                // 読み上げと頭文字での移動には、行の項目をまとめて使う
                let names: Vec<&str> = row.iter().map(|i| i.label.as_str()).collect();
                let label = HSTRING::from(names.join("、"));
                SendMessageW(
                    self.palette,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(label.as_ptr() as isize)),
                );
            }
            SendMessageW(
                self.palette,
                LB_SETITEMHEIGHT,
                Some(WPARAM(0)),
                Some(LPARAM(self.px(ROW) as isize)),
            );
            SendMessageW(self.palette, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(self.palette), None, false);
        }
    }
    fn palette_svg(&self, tool: Tool) -> Option<String> {
        match tool {
            Tool::CatalogIcon(i) => yy_draw::catalog::all().get(i).map(|e| e.svg.clone()),
            Tool::Icon(i) => self.tabs[self.tab]
                .doc
                .assets
                .iter()
                .find(|a| a.id == i)
                .map(|a| a.svg.clone()),
            Tool::LibraryIcon(i) => self
                .library
                .assets
                .iter()
                .find(|a| a.id == i)
                .map(|a| a.svg.clone()),
            Tool::Shape(shape) => {
                let mut d = Document::default();
                d.add_node(shape, Point::new(4., 4.), None);
                let n = &mut d.nodes[0];
                n.rect = Rect {
                    x: 6.,
                    y: 10.,
                    w: 36.,
                    h: 28.,
                };
                n.label = if shape == Shape::Text {
                    "T".into()
                } else {
                    String::new()
                };
                Some(yy_draw::render::scene(
                    &d,
                    &Export {
                        bounds: Rect {
                            x: 0.,
                            y: 0.,
                            w: 48.,
                            h: 48.,
                        },
                        background: None,
                        grid: false,
                        text: true,
                        selected: vec![],
                    },
                ))
            }
            _ => None,
        }
    }
    fn request_thumb(&mut self, key: &str, tool: Tool) {
        if !self.palette_state.requested.contains(key)
            && let Some(svg) = self.palette_svg(tool)
        {
            self.palette_state.queue.push((key.to_owned(), svg));
            self.palette_state.requested.insert(key.to_owned());
        }
    }
    fn draw_thumb(&mut self, dc: HDC, key: &str, (left, top, size): (i32, i32, i32)) {
        let Some(thumb) = self.palette_state.thumbs.get(key) else {
            return;
        };
        self.palette_state.order.retain(|v| v != key);
        self.palette_state.order.push_back(key.to_owned());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: thumb.size as i32,
                biHeight: -(thumb.size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            SetStretchBltMode(dc, HALFTONE);
            StretchDIBits(
                dc,
                left,
                top,
                size,
                size,
                0,
                0,
                thumb.size as i32,
                thumb.size as i32,
                Some(thumb.white.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
    /// 格子の 1 つ（画像と、下に小さい名前）。
    fn draw_palette_cell(&mut self, draw: &DRAWITEMSTRUCT, column: usize) {
        let columns = self.palette_state.columns.max(1);
        let index = draw.itemID as usize * columns + column;
        let width = (draw.rcItem.right - draw.rcItem.left) / columns as i32;
        let mut r = RECT {
            left: draw.rcItem.left + column as i32 * width,
            ..draw.rcItem
        };
        r.right = if column + 1 == columns {
            draw.rcItem.right
        } else {
            r.left + width
        };
        let item = self.palette_state.items.get(index);
        let item = item.map(|i| (i.key.clone(), i.tool, i.label.clone()));
        let selected = item.is_some()
            && draw.itemState.0 & ODS_SELECTED.0 != 0
            && column == self.palette_state.column;
        unsafe {
            let brush = CreateSolidBrush(COLORREF(0x00ffffff));
            FillRect(draw.hDC, &r, brush);
            let _ = DeleteObject(brush.into());
        }
        let Some((key, tool, label)) = item else {
            return;
        };
        self.request_thumb(&key, tool);
        let size = self.px(40);
        self.draw_thumb(
            draw.hDC,
            &key,
            ((r.left + r.right - size) / 2, r.top + self.px(4), size),
        );
        unsafe {
            if selected {
                let brush = CreateSolidBrush(COLORREF(0x00db7b28));
                for i in 0..self.px(2).max(1) {
                    let frame = RECT {
                        left: r.left + i,
                        top: r.top + i,
                        right: r.right - i,
                        bottom: r.bottom - i,
                    };
                    FrameRect(draw.hDC, &frame, brush);
                }
                let _ = DeleteObject(brush.into());
            }
            r.left += self.px(3);
            r.right -= self.px(3);
            r.top += self.px(46);
            SetBkMode(draw.hDC, TRANSPARENT);
            let old = SelectObject(draw.hDC, self.small_font.into());
            SetTextColor(draw.hDC, COLORREF(0x003b3024));
            let mut s: Vec<_> = label.encode_utf16().collect();
            DrawTextW(
                draw.hDC,
                &mut s,
                &mut r,
                DT_SINGLELINE | DT_CENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(draw.hDC, old);
        }
    }
    pub(super) fn draw_palette_item(&mut self, draw: &DRAWITEMSTRUCT) {
        if draw.itemID == u32::MAX {
            return;
        }
        let columns = self.palette_state.columns.max(1);
        if columns > 1 {
            for column in 0..columns {
                self.draw_palette_cell(draw, column);
            }
            return;
        }
        let Some(item) = self.palette_state.items.get(draw.itemID as usize) else {
            return;
        };
        let key = item.key.clone();
        let tool = item.tool;
        let label = item.label.clone();
        let category = item.category.clone();
        self.request_thumb(&key, tool);
        unsafe {
            let selected = draw.itemState.0 & ODS_SELECTED.0 != 0;
            let color = if selected { 0x00f5e8dd } else { 0x00ffffff };
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(draw.hDC, &draw.rcItem, brush);
            let _ = DeleteObject(brush.into());
            let left = draw.rcItem.left + (6. * self.dpi) as i32;
            let top = draw.rcItem.top + (8. * self.dpi) as i32;
            let size = (44. * self.dpi) as i32;
            self.draw_thumb(draw.hDC, &key, (left, top, size));
            SetBkMode(draw.hDC, TRANSPARENT);
            let old = SelectObject(draw.hDC, self.font.into());
            SetTextColor(draw.hDC, COLORREF(0x003b3024));
            let mut r = draw.rcItem;
            r.left = left + size + (8. * self.dpi) as i32;
            r.top += (5. * self.dpi) as i32;
            r.bottom = r.top + (34. * self.dpi) as i32;
            let mut s: Vec<_> = label.encode_utf16().collect();
            DrawTextW(
                draw.hDC,
                &mut s,
                &mut r,
                DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            r.top = r.bottom;
            r.bottom = draw.rcItem.bottom;
            SetTextColor(draw.hDC, COLORREF(0x007d7168));
            let mut s: Vec<_> = category.encode_utf16().collect();
            DrawTextW(
                draw.hDC,
                &mut s,
                &mut r,
                DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(draw.hDC, old);
            if draw.itemState.0 & ODS_FOCUS.0 != 0 {
                let _ = DrawFocusRect(draw.hDC, &draw.rcItem);
            }
        }
    }
    pub(super) fn poll_thumbnails(&mut self) {
        if let Some(task) = &self.palette_state.task
            && let Some(result) = task.poll()
        {
            self.palette_state.task = None;
            if let Ok(images) = result {
                for (key, image) in images {
                    if let Ok(image) = image {
                        self.palette_state.order.push_back(key.clone());
                        self.palette_state.thumbs.insert(key, image);
                        while self.palette_state.thumbs.len() > 256 {
                            if let Some(old) = self.palette_state.order.pop_front() {
                                self.palette_state.thumbs.remove(&old);
                                self.palette_state.requested.remove(&old);
                            } else {
                                break;
                            }
                        }
                    }
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(self.palette), None, false);
            }
            self.invalidate_overlay();
        }
        if self.palette_state.task.is_none() && !self.palette_state.queue.is_empty() {
            let count = self.palette_state.queue.len().min(8);
            let batch = self.palette_state.queue.drain(..count).collect::<Vec<_>>();
            let renderer = self.renderer.clone();
            let size = (48. * self.dpi).ceil() as u32;
            self.palette_state.task = Some(yy_draw::jobs::Task::spawn(move |c| {
                let mut out = vec![];
                for (key, svg) in batch {
                    c.checkpoint(0, "一覧のアイコンを描画")?;
                    let image = renderer.thumbnail(&svg, size).map(|p| {
                        let mut pixels = p.data().to_vec();
                        let mut white = pixels.clone();
                        for (a, b) in pixels.chunks_exact_mut(4).zip(white.chunks_exact_mut(4)) {
                            a.swap(0, 2);
                            b[0] = a[0].saturating_add(255 - a[3]);
                            b[1] = a[1].saturating_add(255 - a[3]);
                            b[2] = a[2].saturating_add(255 - a[3]);
                            b[3] = 255;
                        }
                        Thumb {
                            pixels,
                            white,
                            size,
                        }
                    });
                    out.push((key, image));
                }
                Ok(out)
            }));
        }
    }
    pub(super) fn finish_palette_drag(&mut self, p: Point) -> bool {
        self.move_palette_drag(p);
        self.guides = Guides::default();
        let Some(drag) = self.palette_state.drag.take() else {
            return false;
        };
        let (l, t, w, h) = self.viewport();
        if drag.active
            && p.x >= l as f64
            && p.y >= t as f64
            && p.x < (l as f64 + w as f64)
            && p.y < (t as f64 + h as f64)
        {
            self.tool = drag.tool;
            let count = self.tabs[self.tab].doc.nodes.len();
            self.down(p, false);
            let doc = &mut self.tabs[self.tab].doc;
            if doc.nodes.len() > count {
                let n = doc.nodes.last().unwrap();
                if n.shape != Shape::Junction
                    && let Some(place) = drag.place
                {
                    let n = doc.nodes.last_mut().unwrap();
                    (n.rect.x, n.rect.y) = (place.x, place.y);
                }
            }
        }
        self.up(p);
        true
    }
    #[cfg(test)]
    pub(super) fn test_palette_image(&mut self) -> Vec<u8> {
        unsafe {
            let width = (248. * self.dpi) as i32;
            let row = (64. * self.dpi) as i32;
            let height = row * 3;
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: 40,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(dc, bitmap.into());
            for i in 0..3 {
                self.draw_palette_item(&DRAWITEMSTRUCT {
                    CtlID: u32::from(PALETTE),
                    itemID: i,
                    hDC: dc,
                    rcItem: RECT {
                        left: 0,
                        top: i as i32 * row,
                        right: width,
                        bottom: (i as i32 + 1) * row,
                    },
                    ..Default::default()
                });
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                self.poll_thumbnails();
                if (0..3).all(|i| {
                    self.palette_state
                        .thumbs
                        .contains_key(&self.palette_state.items[i].key)
                }) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            for i in 0..3 {
                self.draw_palette_item(&DRAWITEMSTRUCT {
                    CtlID: u32::from(PALETTE),
                    itemID: i,
                    hDC: dc,
                    rcItem: RECT {
                        left: 0,
                        top: i as i32 * row,
                        right: width,
                        bottom: (i as i32 + 1) * row,
                    },
                    ..Default::default()
                });
            }
            let _ = GdiFlush();
            let pixels =
                std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize)
                    .to_vec();
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            for i in 0..3 {
                let colored = (10..row - 12).any(|y| {
                    (6..(48. * self.dpi) as i32).any(|x| {
                        let p = ((i * row + y) * width + x) as usize * 4;
                        pixels[p..p + 3] != [255, 255, 255]
                    })
                });
                assert!(colored, "palette row {i} has no icon");
            }
            let mut bmp = vec![0u8; 54];
            bmp[..2].copy_from_slice(b"BM");
            bmp[2..6].copy_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
            bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
            bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
            bmp[18..22].copy_from_slice(&width.to_le_bytes());
            bmp[22..26].copy_from_slice(&(-height).to_le_bytes());
            bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
            bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
            bmp.extend(pixels);
            bmp
        }
    }
}
