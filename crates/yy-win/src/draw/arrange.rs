use super::*;
pub(super) const ITEMS: &[(u16, &str)] = &[
    (GROUP, "グループ化\tCtrl+G"),
    (UNGROUP, "グループ解除\tCtrl+Shift+G"),
    (FRONT, "最前面へ"),
    (BACK, "最背面へ"),
    (FLIP_H, "左右反転\tCtrl+Shift+H"),
    (FLIP_V, "上下反転\tCtrl+Shift+V"),
    (ALIGN_LEFT, "左揃え"),
    (CENTER_X, "左右中央揃え"),
    (ALIGN_RIGHT, "右揃え"),
    (ALIGN_TOP, "上揃え"),
    (CENTER_Y, "上下中央揃え"),
    (ALIGN_BOTTOM, "下揃え"),
    (DISTRIBUTE, "左右に均等配置"),
    (DISTRIBUTE_Y, "上下に均等配置"),
    (ALIGN_SELECTION, "選択したオブジェクトを基準に整列"),
    (ALIGN_PAGE, "ページを基準に整列"),
    (super::layers::EDIT_GROUP, "グループを編集\tCtrl+E"),
    (super::layers::EXIT_GROUP, "グループの編集を終了\tEsc"),
    (super::layers::UNLINK, "グループのリンクを解除"),
    (
        super::layers::CONTAIN,
        "いちばん大きい図形を容器にして中に入れる",
    ),
    (super::layers::LEAVE, "容器の外へ出す"),
    (super::layers::FOLD, "容器を折りたたむ・開く"),
];
fn action(id: u16) -> Option<layout::Align> {
    use layout::Align::*;
    Some(match id {
        ALIGN_LEFT => Left,
        CENTER_X => Center,
        ALIGN_RIGHT => Right,
        ALIGN_TOP => Top,
        CENTER_Y => Middle,
        ALIGN_BOTTOM => Bottom,
        DISTRIBUTE => Horizontal,
        DISTRIBUTE_Y => Vertical,
        _ => return None,
    })
}
pub(super) fn handle(_hwnd: HWND, id: u16) -> bool {
    if !matches!(
        id,
        GROUP | UNGROUP | FLIP_H | FLIP_V | ALIGN_SELECTION | ALIGN_PAGE
    ) && action(id).is_none()
    {
        return false;
    }
    with(|a| {
        if matches!(id, ALIGN_SELECTION | ALIGN_PAGE) {
            a.layout_reference = if id == ALIGN_PAGE {
                layout::Reference::Page
            } else {
                layout::Reference::Selection
            };
            a.status(if id == ALIGN_PAGE {
                "ページを基準に整列します"
            } else {
                "選択範囲を基準に整列します"
            });
            return;
        }
        let reference = a.layout_reference;
        let tab = a.current();
        let before = tab.doc.clone();
        let scope = tab.scope();
        let result = match id {
            GROUP => tab.doc.group_in(&tab.selected, scope).map(|ids| {
                tab.selected = ids;
            }),
            UNGROUP => {
                tab.selected = tab.doc.ungroup_in(&tab.selected, scope);
                Ok(())
            }
            FLIP_H | FLIP_V if tab.selected.is_empty() => {
                Err("反転するオブジェクトを選択してください".to_owned())
            }
            FLIP_H | FLIP_V => {
                tab.doc.flip_in(&tab.selected, id == FLIP_H, scope);
                Ok(())
            }
            _ => tab
                .doc
                .arrange_in(&tab.selected, action(id).unwrap(), reference, scope)
                .map(|_| ()),
        };
        if let Err(e) = result {
            a.status(&e);
            return;
        }
        tab.history.commit(before, &tab.doc);
        a.properties();
        a.refresh_tabs();
        a.invalidate();
    });
    true
}
/// 右クリックで選べる色の変更（区切りの後に出す）。
const COLOR_ITEMS: &[(u16, &str)] = &[
    (0, ""),
    (super::colors::FILL, "塗りの色…"),
    (super::colors::LINE, "線の色…"),
    (super::colors::TEXT, "文字の色…"),
    (super::colors::ICON, "アイコンの色…"),
    (super::colors::ICON_RESET, "アイコンを元の色に戻す"),
];
pub(super) fn context_menu(hwnd: HWND, screen: Point) {
    let target = with(|a| unsafe {
        if a.drag.is_some() {
            return None;
        }
        let (l, t, w, h) = a.viewport();
        let mut p = windows::Win32::Foundation::POINT {
            x: screen.x as i32,
            y: screen.y as i32,
        };
        if p.x == -1 && p.y == -1 {
            p.x = l + 80;
            p.y = t + 80;
        } else {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
        }
        if p.x < l || p.y < t || p.x >= l + w as i32 || p.y >= t + h as i32 {
            return None;
        }
        let q = a.document_point(Point::new(p.x as f64, p.y as f64));
        let tab = a.current();
        if let Some(hit) = geometry::hit_where(&tab.doc, q, 6. / tab.zoom, tab.allowed())
            && !tab.selected.contains(&hit)
        {
            tab.selected = tab.expand(&[hit]);
            a.properties();
            a.invalidate();
        }
        let menu = CreatePopupMenu().ok()?;
        for &(id, label) in ITEMS.iter().chain(COLOR_ITEMS) {
            let flags = if id == 0 { MF_SEPARATOR } else { MF_STRING };
            if AppendMenuW(menu, flags, id as usize, &HSTRING::from(label)).is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
        }
        a.update_menu(menu);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut p);
        Some((menu, p))
    })
    .flatten();
    if let Some((menu, p)) = target {
        unsafe {
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                Some(0),
                hwnd,
                None,
            )
            .0 as u16;
            let _ = DestroyMenu(menu);
            if id != 0 {
                command(hwnd, id);
            }
        }
    }
}
