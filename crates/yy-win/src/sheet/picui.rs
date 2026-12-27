//! 画像の挿入（ファイル・クリップボード）と、図形のグループ化・解除。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapFrameDecode, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{STATFLAG_NONAME, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::FOS_ALLOWMULTISELECT;

use yy_sheet::chart::{Corner, MAX_CHARTS};
use yy_sheet::geom::PT;
use yy_sheet::shape::{self, MAX_IMAGE, MAX_OBJECTS, Member, Object, Spot};

use super::chartui::{How, Pick};
use super::frame::Frame;
use super::shapeui::Item;
use super::*;

pub(super) const ID_PICTURE: u16 = 780;
pub(super) const ID_GROUP: u16 = 781;
pub(super) const ID_UNGROUP: u16 = 782;

const INCH: f64 = 72.0 * PT;
const EXTS: [&str; 15] = [
    "png", "jpg", "jpeg", "jfif", "gif", "bmp", "dib", "tif", "tiff", "emf", "wmf", "ico", "webp",
    "heic", "jpe",
];

/// 画像のファイルの名前か。
pub(super) fn is_image(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

unsafe fn decode(
    wic: &IWICImagingFactory,
    bytes: &[u8],
) -> windows::core::Result<IWICBitmapFrameDecode> {
    unsafe {
        let s = wic.CreateStream()?;
        s.InitializeFromMemory(bytes)?;
        wic.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?
            .GetFrame(0)
    }
}

/// 画像の、元の大きさ（EMU）。
fn natural(ext: &str, b: &[u8]) -> Option<(f64, f64)> {
    let i32_at = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let i16_at = |i: usize| Some(i16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
    let size = match ext {
        // 枠は 0.01 ミリ
        "emf" => {
            let k = INCH / 2540.0;
            let side = |a, b| Some(f64::from(i32_at(b)?) - f64::from(i32_at(a)?));
            (side(24, 32)? * k, side(28, 36)? * k)
        }
        "wmf" => {
            let k = INCH / f64::from(i16_at(14)?.max(1));
            let side = |a, b| Some(f64::from(i16_at(b)?) - f64::from(i16_at(a)?));
            (side(6, 10)?.abs() * k, side(8, 12)?.abs() * k)
        }
        _ => unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let f = decode(&wic, b).ok()?;
            let (mut w, mut h) = (0, 0);
            f.GetSize(&mut w, &mut h).ok()?;
            let (mut dx, mut dy) = (96.0, 96.0);
            let _ = f.GetResolution(&mut dx, &mut dy);
            let dpi = |d: f64| {
                if (10.0..=10_000.0).contains(&d) {
                    d
                } else {
                    96.0
                }
            };
            (f64::from(w) / dpi(dx) * INCH, f64::from(h) / dpi(dy) * INCH)
        },
    };
    (size.0 > 0.0 && size.1 > 0.0).then_some(size)
}

/// Excel が読めない形式の画像を、PNG にする。
fn to_png(bytes: &[u8]) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let from = decode(&wic, bytes)?;
        let (mut w, mut h) = (0, 0);
        from.GetSize(&mut w, &mut h)?;
        if u64::from(w) * u64::from(h) > 100_000_000 {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            &from,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let out = CreateStreamOnHGlobal(Default::default(), true)?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&out, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(windows::Win32::Foundation::E_FAIL)?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let (mut dx, mut dy) = (96.0, 96.0);
        if from.GetResolution(&mut dx, &mut dy).is_ok() {
            let _ = frame.SetResolution(dx, dy);
        }
        frame.SetPixelFormat(&mut GUID_WICPixelFormat32bppBGRA.clone())?;
        frame.WriteSource(&conv, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()?;
        let mut stat = Default::default();
        out.Stat(&mut stat, STATFLAG_NONAME)?;
        out.Seek(0, STREAM_SEEK_SET, None)?;
        let mut v = vec![0u8; stat.cbSize as usize];
        let mut got = 0;
        out.Read(v.as_mut_ptr().cast(), v.len() as u32, Some(&mut got))
            .ok()?;
        v.truncate(got as usize);
        Ok(v)
    }
}

/// 画像の中身から、置く図形と大きさ（EMU）。
fn picture(bytes: Vec<u8>, look: &shape::Look) -> Option<(Object, (f64, f64))> {
    let (ext, bytes) = match shape::image_type(&bytes) {
        Some(e) => (e, bytes),
        None => ("png", to_png(&bytes).ok()?),
    };
    let size = natural(ext, &bytes)?;
    // 表に入りきる大きさまで
    let k = (200.0 * INCH / size.0.max(size.1)).min(1.0);
    let size = (size.0 * k, size.1 * k);
    Some((shape::picture(ext, bytes, size, look), size))
}

/// 画像の元の大きさ（ポイント）。
pub(super) fn points(m: &shape::Media) -> Option<(f32, f32)> {
    let (w, h) = natural(&m.ext, &m.bytes)?;
    Some(((w / PT) as f32, (h / PT) as f32))
}

/// 画像のファイルを 1 つ選んで読む。
pub(super) fn choose_media(owner: HWND) -> Option<(Arc<shape::Media>, (f32, f32))> {
    let p = pick_images(owner)?.into_iter().next()?;
    let read = || -> std::result::Result<_, String> {
        let bytes = read_image(&p)?;
        let (ext, bytes) = match shape::image_type(&bytes) {
            Some(e) => (e, bytes),
            None => ("png", to_png(&bytes).map_err(|_| "読めない形式です")?),
        };
        let m = shape::Media {
            ext: ext.into(),
            bytes,
        };
        let size = points(&m).ok_or("読めない形式です")?;
        Ok((Arc::new(m), size))
    };
    match read() {
        Ok(x) => Some(x),
        Err(e) => {
            error_box(owner, &format!("{}\n{e}", p.display()));
            None
        }
    }
}

/// クリップボードの DIB を、BMP のファイルの形にする。
fn dib_file(dib: Vec<u8>) -> Option<Vec<u8>> {
    let n = |i: usize, len: usize| -> Option<u64> {
        let mut v = [0u8; 8];
        v[..len].copy_from_slice(dib.get(i..i + len)?);
        Some(u64::from_le_bytes(v))
    };
    let head = n(0, 4)?;
    if head < 40 {
        return None;
    }
    let (bits, method, used) = (n(14, 2)?, n(16, 4)?, n(32, 4)?);
    let colors = match used {
        0 if bits <= 8 => 1 << bits,
        c => c.min(256),
    };
    let masks = if method == 3 && head == 40 { 12 } else { 0 };
    let start = 14 + head + masks + colors * 4;
    let mut out = b"BM".to_vec();
    out.extend(u32::try_from(14 + dib.len()).ok()?.to_le_bytes());
    out.extend([0; 4]);
    out.extend(u32::try_from(start).ok()?.to_le_bytes());
    out.extend(dib);
    Some(out)
}

fn pick_images(owner: HWND) -> Option<Vec<PathBuf>> {
    unsafe {
        let d: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let spec = HSTRING::from(EXTS.map(|e| format!("*.{e}")).join(";"));
        let _ = d.SetFileTypes(&[
            COMDLG_FILTERSPEC {
                pszName: w!("画像"),
                pszSpec: PCWSTR(spec.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("すべてのファイル (*.*)"),
                pszSpec: w!("*.*"),
            },
        ]);
        d.SetOptions(d.GetOptions().ok()? | FOS_ALLOWMULTISELECT)
            .ok()?;
        d.Show(Some(owner)).ok()?;
        let r = d.GetResults().ok()?;
        (0..r.GetCount().ok()?)
            .map(|i| file_dialog_result(r.GetItemAt(i).ok()?))
            .collect()
    }
}

fn read_image(p: &Path) -> std::result::Result<Vec<u8>, String> {
    let size = std::fs::metadata(p).map_err(|e| e.to_string())?.len();
    if size > MAX_IMAGE {
        return Err(format!("{} MB より大きい画像は置けません", MAX_IMAGE >> 20));
    }
    std::fs::read(p).map_err(|e| e.to_string())
}

/// 画像のファイルを、今のセルの所に置く。
pub(super) fn insert_files(paths: &[PathBuf]) {
    let mut bad = Vec::new();
    let mut list = Vec::new();
    for p in paths {
        match read_image(p) {
            Ok(b) => list.push(b),
            Err(e) => bad.push(format!("{}: {e}", p.display())),
        }
    }
    let n = list.len();
    let ok = with(|a| a.place_images(list)).unwrap_or(0);
    if ok < n {
        bad.push(format!("{} 個の画像は、読めない形式でした", n - ok));
    }
    if !bad.is_empty()
        && let Some(f) = with(|a| a.frame)
    {
        error_box(f, &format!("画像を置けませんでした。\n{}", bad.join("\n")));
    }
}

/// クリップボードの画像を貼り付ける（文字もあるときは、文字の貼り付けに任せる）。
pub(super) fn paste() -> bool {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    let Some((frame, busy)) = with(|a| (a.frame, a.editor.is_some())) else {
        return false;
    };
    let has = |f: u32| unsafe { IsClipboardFormatAvailable(f) }.is_ok();
    const TEXT: u32 = 13;
    const DIB: u32 = 8;
    if busy || has(TEXT) {
        return false;
    }
    let png = crate::clipboard::named_format("PNG");
    let bytes = if has(png) {
        crate::clipboard::get_data(frame, png, MAX_IMAGE as usize)
    } else if has(DIB) {
        crate::clipboard::get_data(frame, DIB, 4 * MAX_IMAGE as usize)
            .and_then(dib_file)
            .and_then(|b| to_png(&b).ok())
    } else {
        return false;
    };
    if with(|a| a.denied("objects")) == Some(true) {
        return true;
    }
    if bytes.is_none_or(|b| with(|a| a.place_images(vec![b])) != Some(1)) {
        error_box(frame, "クリップボードの画像を読めませんでした。");
    }
    true
}

pub(super) fn command(id: u16) -> bool {
    match id {
        ID_PICTURE => {
            if with(|a| a.denied("objects")) == Some(false)
                && let Some(f) = with(|a| a.frame)
                && let Some(p) = pick_images(f)
            {
                insert_files(&p);
            }
        }
        ID_GROUP => drop(with(|a| a.group_picked())),
        ID_UNGROUP => drop(with(|a| a.ungroup_picked())),
        _ => return false,
    }
    true
}

impl App {
    /// 1 DIP の EMU。
    pub(super) fn dip_emu(&self) -> f64 {
        PT / f64::from(self.painter.point())
    }

    fn spot(&self, f: &Frame) -> Spot {
        let k = self.dip_emu();
        Spot {
            c: (f64::from(f.c.0) * k, f64::from(f.c.1) * k),
            w: f64::from(f.w) * k,
            h: f64::from(f.h) * k,
            angle: f64::from(f.angle),
            flip: f.flip,
        }
    }

    fn unspot(&self, s: &Spot) -> Frame {
        let k = self.dip_emu();
        let f = |v: f64| (v / k) as f32;
        Frame {
            c: (f(s.c.0), f(s.c.1)),
            w: f(s.w),
            h: f(s.h),
            angle: s.angle as f32,
            flip: s.flip,
        }
    }

    /// 画像を、今のセルの所に少しずつずらして置く。置いた数を返す。
    fn place_images(&mut self, list: Vec<Vec<u8>>) -> usize {
        self.end_edit(true);
        let look = self.look();
        let (t, l, ..) = self.selection();
        let (x, y) = self.chart_corner(&Corner {
            row: t,
            col: l,
            ..Corner::default()
        });
        let k = self.dip_emu();
        let mut items = Vec::new();
        for b in list {
            let Some((o, size)) = picture(b, &look) else {
                continue;
            };
            let (w, h) = ((size.0 / k) as f32, (size.1 / k) as f32);
            let d = items.len() as f32 * 12.0;
            let f = Frame {
                c: (x + d + w / 2.0, y + d + h / 2.0),
                w,
                h,
                ..Frame::default()
            };
            items.push((Item::Shape(Box::new(o)), f));
        }
        let n = items.len();
        if n > 0 && self.add_items(items, "画像を置け", &[]) {
            set_status("画像を置きました");
        }
        n
    }

    /// グループ化・解除のメニューを使えるか。
    pub(super) fn can_group(&self) -> (bool, bool) {
        let s = self.sheet();
        let p = self.picked();
        let shape = |p: &Pick| match *p {
            Pick::Shape(i) => Some(&s.shapes[i]),
            Pick::Chart(_) => None,
        };
        (
            p.len() > 1 && p.iter().all(|p| shape(p).is_none_or(shape::can_group)),
            p.iter().any(|p| shape(p).is_some_and(shape::is_group)),
        )
    }

    fn group_picked(&mut self) {
        if self.denied("objects") {
            return;
        }
        if !self.can_group().0 {
            set_status(if self.picked().len() < 2 {
                "グループにする図を、Ctrl を押しながら 2 つ以上選んでください"
            } else {
                "SmartArt・スライサー・手書き・フォームの部品は、グループにできません"
            });
            return;
        }
        let picks = self.picked();
        let order: Vec<Pick> = self
            .stacked()
            .into_iter()
            .filter(|p| picks.contains(p))
            .collect();
        let s = self.sheet();
        let list: Vec<(Member, Spot)> = order
            .iter()
            .map(|p| {
                let m = match *p {
                    Pick::Chart(i) => Member::Chart(Box::new(s.charts[i].clone())),
                    Pick::Shape(i) => Member::Shape(Box::new(s.shapes[i].clone())),
                };
                (m, self.spot(&self.frame_of(*p)))
            })
            .collect();
        let Some((mut o, at)) = shape::group(&list, &s.shapes, &self.look()) else {
            set_status("この図は、グループにできません");
            return;
        };
        let top = order.last().map_or(0, |p| match *p {
            Pick::Chart(i) => s.charts[i].z,
            Pick::Shape(i) => s.shapes[i].z,
        });
        (o.from, o.to) = self.corners(&self.unspot(&at));
        o.z = top;
        let kept = s.shapes.len() - order.iter().filter(|p| matches!(p, Pick::Shape(_))).count();
        self.charts.selected = vec![Pick::Shape(kept)];
        self.objects_edit("グループにでき", |s| {
            remove(s, &order);
            Arc::make_mut(&mut s.shapes).push(o);
        });
        set_status("グループにしました");
    }

    fn ungroup_picked(&mut self) {
        if self.denied("objects") {
            return;
        }
        let look = self.look();
        let mut gone = Vec::new();
        let mut made: Vec<(u32, Vec<(Member, Frame)>)> = Vec::new();
        for p in self.stacked() {
            let Pick::Shape(i) = p else { continue };
            if !self.picked().contains(&p) {
                continue;
            }
            let o = &self.sheet().shapes[i];
            let at = self.spot(&self.frame_of(p));
            if let Some(v) = shape::ungroup(o, &at, &look) {
                gone.push(p);
                let v = v.into_iter().map(|(m, s)| (m, self.unspot(&s)));
                made.push((o.z, v.collect()));
            }
        }
        if gone.is_empty() {
            set_status("グループを選んでください");
            return;
        }
        let s = self.sheet();
        let new: usize = made.iter().map(|x| x.1.len()).sum();
        if s.shapes.len() + new > MAX_OBJECTS || s.charts.len() + new > MAX_CHARTS {
            set_status("図が多すぎるため、グループを解除できません");
            return;
        }
        // 元の重なりの所に入れる
        type Placed = Vec<(Member, (Corner, Corner))>;
        let list: Vec<(u32, Placed)> = made
            .into_iter()
            .map(|(z, v)| {
                let v = v.into_iter().map(|(m, f)| (m, self.corners(&f)));
                (z, v.collect())
            })
            .collect();
        let (nc, ns) = (s.charts.len(), s.shapes.len() - gone.len());
        let mut picked = Vec::new();
        self.objects_edit("グループを解除でき", |s| {
            remove(s, &gone);
            let step = new as u32 + 1;
            for c in Arc::make_mut(&mut s.charts) {
                c.z = c.z.saturating_mul(step);
            }
            for c in Arc::make_mut(&mut s.shapes) {
                c.z = c.z.saturating_mul(step);
            }
            for (z, v) in list {
                for (k, (m, at)) in v.into_iter().enumerate() {
                    let z = z.saturating_mul(step).saturating_add(k as u32);
                    match m {
                        Member::Chart(mut c) => {
                            ((c.from, c.to), c.z) = (at, z);
                            Arc::make_mut(&mut s.charts).push(*c);
                        }
                        Member::Shape(mut o) => {
                            ((o.from, o.to), o.z) = (at, z);
                            Arc::make_mut(&mut s.shapes).push(*o);
                        }
                    }
                }
            }
            // 番号を詰める（増え続けないように）
            let mut order: Vec<(u32, Pick)> = Vec::new();
            order.extend(
                s.charts
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.z, Pick::Chart(i))),
            );
            order.extend(
                s.shapes
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.z, Pick::Shape(i))),
            );
            order.sort_by_key(|x| x.0);
            for (z, (_, p)) in order.into_iter().enumerate() {
                match p {
                    Pick::Chart(i) => Arc::make_mut(&mut s.charts)[i].z = z as u32,
                    Pick::Shape(i) => Arc::make_mut(&mut s.shapes)[i].z = z as u32,
                }
            }
            picked.extend((nc..s.charts.len()).map(Pick::Chart));
            picked.extend((ns..s.shapes.len()).map(Pick::Shape));
        });
        self.charts.selected = picked;
        self.invalidate();
        set_status("グループを解除しました");
    }
}

/// 図を取り除く（番号がずれないよう、後ろから）。
fn remove(s: &mut yy_sheet::Sheet, list: &[Pick]) {
    let mut list = list.to_vec();
    list.sort_unstable();
    for p in list.iter().rev() {
        match *p {
            Pick::Chart(i) => drop(Arc::make_mut(&mut s.charts).remove(i)),
            Pick::Shape(i) => drop(Arc::make_mut(&mut s.shapes).remove(i)),
        }
    }
}

// ---- 線を図形につなぐ --------------------------------------------------------------------

/// 線の端をつなぐ所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Joint {
    /// 図形の番号（XML の）と、つなぐ場所の番号
    pub(super) id: u32,
    pub(super) site: usize,
    /// 位置（DIP）
    pub(super) at: (f32, f32),
    /// 線が上下に出る
    pub(super) upright: bool,
}

/// 線の端が吸い付く距離（DIP）。
const NEAR: f32 = 14.0;

impl App {
    /// 図形 `i` の、つなげる場所（DIP）。
    fn sites_of(&self, i: usize) -> Vec<Joint> {
        let o = &self.sheet().shapes[i];
        let f = self.frame_of(Pick::Shape(i));
        let list = shape::join_sites(o, (f.w, f.h));
        let Some(id) = (!list.is_empty())
            .then(|| shape::joins(o).ids.first().copied())
            .flatten()
        else {
            return Vec::new();
        };
        list.into_iter()
            .enumerate()
            .map(|(site, p)| Joint {
                id,
                site,
                at: f.at(p),
                upright: shape::leaves_upright(p, (f.w, f.h), f.angle),
            })
            .collect()
    }

    /// `at` の近くの図形（手前から）の、つなげる場所。
    fn sites_near(&self, at: (f32, f32), but: Option<usize>) -> Option<Vec<Joint>> {
        self.stacked().into_iter().rev().find_map(|p| {
            let Pick::Shape(i) = p else { return None };
            let b = self.frame_of(p).bounds();
            let near = (b.0 - NEAR..=b.2 + NEAR).contains(&at.0)
                && (b.1 - NEAR..=b.3 + NEAR).contains(&at.1);
            if !near || but == Some(i) {
                return None;
            }
            Some(self.sites_of(i)).filter(|s| !s.is_empty())
        })
    }

    /// 線の端が吸い付く所。
    pub(super) fn joint_at(&self, at: (f32, f32), but: Option<usize>) -> Option<Joint> {
        let far = |j: &Joint| (j.at.0 - at.0).hypot(j.at.1 - at.1);
        self.sites_near(at, but)?
            .into_iter()
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .filter(|j| far(j) <= NEAR)
    }

    /// 線の端を動かしている・線を引こうとしている所の、つなげる場所を出す。
    pub(super) fn show_sites(&mut self, at: Option<(f32, f32)>, but: Option<usize>) {
        let list: Vec<(f32, f32)> = at
            .and_then(|at| self.sites_near(at, but))
            .unwrap_or_default()
            .iter()
            .map(|j| j.at)
            .collect();
        if self.charts.sites != list {
            self.charts.sites = list;
            self.invalidate();
        }
    }

    /// 折れ線・曲線のコネクタの、つないだ端の向きに合う形と傾き。
    pub(super) fn route(
        &self,
        preset: &str,
        ends: [Option<Joint>; 2],
    ) -> Option<(&'static str, f32)> {
        let ends = match ends.map(|e| e.map(|e| e.upright)) {
            [Some(a), Some(b)] => [a, b],
            [Some(a), None] | [None, Some(a)] => [a, a],
            [None, None] => return None,
        };
        shape::route(preset, ends)
    }

    /// 線 `i` の端がつながっている所。
    pub(super) fn joint_of(&self, i: usize, end: usize) -> Option<Joint> {
        let shapes = &self.sheet().shapes;
        let j = shape::joins(&shapes[i]);
        let id = j.ends[end]?;
        let owner = shapes.iter().position(|o| {
            o.xml.contains(&format!("\"{id}\"")) && shape::joins(o).ids.first() == Some(&id)
        })?;
        self.sites_of(owner).into_iter().nth(j.sites[end])
    }

    /// 線の端を動かした結果の、つなぐ変更。
    pub(super) fn end_edits(&self, i: usize, how: How) -> Vec<shape::Edit> {
        let How::End(n) = how else { return Vec::new() };
        let mut out = Vec::new();
        if let Some((p, _)) = self.charts.route
            && self.sheet().shapes[i].view.preset() != Some(p)
        {
            out.push(shape::Edit::Preset(p));
        }
        match self.charts.joint {
            Some(j) => out.push(shape::Edit::Join(n, j.id, j.site)),
            None => out.push(shape::Edit::Loose(n == 0, n == 1)),
        }
        out
    }
}
