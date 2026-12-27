//! 埋め込みオブジェクトの絵を、その種類のアプリ（OLE のサーバー）に描いてもらう。

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Graphics::Gdi::{
    CloseEnhMetaFile, CreateEnhMetaFileW, DeleteEnhMetaFile, GetEnhMetaFileBits, HENHMETAFILE,
};
use windows::Win32::System::Com::StructuredStorage::StgCreateDocfile;
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGM_CREATE, STGM_DELETEONRELEASE, STGM_READWRITE,
    STGM_SHARE_EXCLUSIVE, TYMED_ENHMF,
};
use windows::Win32::System::Ole::{
    CF_ENHMETAFILE, IOleObject, IViewObject2, OLECLOSE_NOSAVE, OLERENDER_DRAW, OleCreateFromFile,
    OleInitialize, OleUninitialize, ReleaseStgMedium,
};
use windows::core::{GUID, HSTRING, Interface, Result};
use yy_sheet::shape::Media;

/// 絵の大きさの上限（バイト）。
const MOST: u32 = 64 << 20;

/// 描いてもらえる種類。
pub(super) fn can(ext: &str) -> bool {
    matches!(
        ext,
        "docx" | "doc" | "xlsx" | "xls" | "pptx" | "ppt" | "vsdx" | "vsd"
    )
}

unsafe fn bytes(emf: HENHMETAFILE) -> Option<Vec<u8>> {
    unsafe {
        let n = GetEnhMetaFileBits(emf, None);
        if n == 0 || n > MOST {
            return None;
        }
        let mut b = vec![0; n as usize];
        (GetEnhMetaFileBits(emf, Some(&mut b)) == n).then_some(b)
    }
}

/// 相手が渡すメタファイル。
unsafe fn given(o: &IOleObject) -> Option<Vec<u8>> {
    unsafe {
        let f = FORMATETC {
            cfFormat: CF_ENHMETAFILE.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_ENHMF.0 as u32,
        };
        let mut m = o.cast::<IDataObject>().ok()?.GetData(&f).ok()?;
        let b = (m.tymed == TYMED_ENHMF.0 as u32)
            .then(|| bytes(m.u.hEnhMetaFile))
            .flatten();
        ReleaseStgMedium(&mut m);
        b
    }
}

/// 画面に描くものを、メタファイルに記録する。
unsafe fn drawn(o: &IOleObject) -> Option<Vec<u8>> {
    unsafe {
        let v = o.cast::<IViewObject2>().ok()?;
        // 0.01 ミリ
        let size = v.GetExtent(DVASPECT_CONTENT, -1, std::ptr::null()).ok()?;
        if !(1..=100_000).contains(&size.cx) || !(1..=100_000).contains(&size.cy) {
            return None;
        }
        let area = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: size.cx,
            bottom: size.cy,
        };
        let dc = CreateEnhMetaFileW(None, None, Some(&area), None);
        if dc.is_invalid() {
            return None;
        }
        let px = |v: i32| (f64::from(v) * 96.0 / 2540.0).round() as i32;
        let at = windows::Win32::Foundation::RECTL {
            left: 0,
            top: 0,
            right: px(size.cx),
            bottom: px(size.cy),
        };
        let done = v.Draw(
            DVASPECT_CONTENT,
            -1,
            std::ptr::null_mut(),
            None,
            None,
            dc,
            Some(&at),
            None,
            None,
            0,
        );
        let emf = CloseEnhMetaFile(dc);
        let b = done.is_ok().then(|| bytes(emf)).flatten();
        let _ = DeleteEnhMetaFile(Some(emf));
        b
    }
}

/// ファイルの絵を描いてもらう。その種類のアプリがなければ失敗する。
pub(super) fn render(path: &Path) -> Result<Media> {
    struct Ole;
    impl Drop for Ole {
        fn drop(&mut self) {
            unsafe { OleUninitialize() }
        }
    }
    unsafe {
        OleInitialize(None)?;
        let _ole = Ole;
        let mode = STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE | STGM_DELETEONRELEASE;
        let store = StgCreateDocfile(None, mode, None)?;
        let mut p: *mut c_void = std::ptr::null_mut();
        OleCreateFromFile(
            &GUID::zeroed(),
            &HSTRING::from(path),
            &IOleObject::IID,
            OLERENDER_DRAW,
            std::ptr::null(),
            None,
            &store,
            &mut p,
        )?;
        let o = IOleObject::from_raw(p);
        let b = given(&o).or_else(|| drawn(&o));
        let _ = o.Close(OLECLOSE_NOSAVE);
        Ok(Media {
            ext: "emf".into(),
            bytes: b.ok_or(windows::Win32::Foundation::E_FAIL)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `YY_OLE_PIC` のファイル（`;` 区切り）の絵を、隣に `.emf` で書く。
    #[test]
    fn draws_office_files() {
        let Ok(list) = std::env::var("YY_OLE_PIC") else {
            return;
        };
        for f in list.split(';') {
            let m = render(Path::new(f)).unwrap();
            println!("{f}: {} バイト", m.bytes.len());
            std::fs::write(format!("{f}.emf"), m.bytes).unwrap();
        }
    }
}
