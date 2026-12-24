//! Native color palette with RGB entry and sixteen custom swatches.
use super::*;
use windows::Win32::{Foundation::COLORREF, Graphics::Gdi::*, UI::Controls::Dialogs::*};
// メニューの 40～42（線の矢印・破線の切り替え）と重ならない番号にする
pub const FILL: u16 = 73;
pub const LINE: u16 = 74;
pub const TEXT: u16 = 75;
pub const ICON: u16 = 76;
/// アイコンの色を素材の元の色に戻すボタン。
pub const ICON_RESET: u16 = 77;
/// 色の入力欄（プロパティの番号）。
pub fn field(target: u16) -> usize {
    match target {
        FILL => 5,
        LINE => 6,
        ICON => 15,
        _ => 13,
    }
}
pub fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 255) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 255))
}
pub fn rgb(color: COLORREF) -> u32 {
    let c = color.0;
    ((c & 255) << 16) | (c & 0xff00) | ((c >> 16) & 255)
}
/// 色の選択画面を出す。
pub fn pick(hwnd: HWND, initial: u32) -> Option<u32> {
    let mut custom = with(|a| a.custom_colors)?;
    let mut dialog = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: colorref(initial),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    if !unsafe { ChooseColorW(&mut dialog) }.as_bool() {
        return None;
    }
    let color = rgb(dialog.rgbResult);
    with(|a| a.custom_colors = custom);
    Some(color)
}
pub fn choose(hwnd: HWND, target: u16) {
    let initial = with(|a| {
        if target == 67 {
            a.export_color
        } else {
            a.active_color(target)
        }
    });
    if let Some(color) = initial.and_then(|c| pick(hwnd, c)) {
        with(|a| {
            if target == 67 {
                a.export_color = color;
                a.transparent = false;
                a.status("背景色を変更しました");
            } else {
                a.apply_chosen_color(target, color);
            }
        });
    }
}
impl App {
    pub(super) fn active_color(&self, target: u16) -> u32 {
        u32::from_str_radix(text(self.fields[field(target)]).trim_start_matches('#'), 16)
            .ok()
            .filter(|v| *v <= 0xffffff)
            .unwrap_or(match target {
                FILL => self.fill_color,
                LINE => self.line_color,
                // 空欄（元の色）は白い見本にする
                ICON => 0xffffff,
                _ => self.text_color,
            })
    }
    pub(super) fn apply_chosen_color(&mut self, target: u16, color: u32) -> bool {
        if color > 0xffffff {
            return false;
        }
        if target == ICON && !self.icon_selected() {
            self.status("色を変えるアイコンを選んでください");
            return false;
        }
        let index = field(target);
        unsafe {
            let _ = SetWindowTextW(self.fields[index], &HSTRING::from(format!("{color:06X}")));
        }
        self.property_dirty = true;
        if !self.apply_properties() {
            return false;
        }
        match target {
            FILL => self.fill_color = color,
            LINE => self.line_color = color,
            // アイコンの色は選んだアイコンだけに使い、新しく置くアイコンは元の色のまま
            ICON => {}
            _ => self.text_color = color,
        }
        self.properties();
        self.invalidate();
        true
    }
    fn icon_selected(&self) -> bool {
        let tab = &self.tabs[self.tab];
        tab.doc
            .nodes
            .iter()
            .any(|n| n.shape == Shape::Icon && tab.selected.contains(&n.id))
    }
    /// 選択中のアイコンを素材の元の色に戻す。
    pub(super) fn reset_icon_color(&mut self) {
        if !self.icon_selected() {
            self.status("元の色に戻すアイコンを選んでください");
            return;
        }
        unsafe {
            let _ = SetWindowTextW(self.fields[field(ICON)], w!(""));
        }
        self.property_dirty = true;
        if self.apply_properties() {
            self.properties();
            self.invalidate();
        }
    }
    pub(super) fn draw_color_button(&self, item: &DRAWITEMSTRUCT) {
        unsafe {
            FillRect(item.hDC, &item.rcItem, GetSysColorBrush(COLOR_BTNFACE));
            let mut r = item.rcItem;
            r.left += 4;
            r.top += 4;
            r.right = r.left + 18;
            r.bottom -= 4;
            let brush = CreateSolidBrush(colorref(self.active_color(item.CtlID as u16)));
            FillRect(item.hDC, &r, brush);
            FrameRect(item.hDC, &r, GetSysColorBrush(COLOR_BTNSHADOW));
            let _ = DeleteObject(brush.into());
            r.left = r.right + 3;
            r.right = item.rcItem.right;
            let old = SelectObject(item.hDC, self.font.into());
            SetTextColor(item.hDC, COLORREF(0x243044));
            SetBkMode(item.hDC, TRANSPARENT);
            let mut label: Vec<u16> = "色".encode_utf16().collect();
            DrawTextW(
                item.hDC,
                &mut label,
                &mut r,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER,
            );
            SelectObject(item.hDC, old);
            if item.itemState.0 & ODS_FOCUS.0 != 0 {
                let _ = DrawFocusRect(item.hDC, &item.rcItem);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_roundtrips_rgb_and_windows_bgr() {
        assert_eq!(colorref(0x123456).0, 0x563412);
        assert_eq!(rgb(colorref(0x123456)), 0x123456);
    }
}
