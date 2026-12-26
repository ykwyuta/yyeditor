//! セルのコピー・切り取り・貼り付け（式・書式ごと）。
//!
//! クリップボードには文字を置き、写したシートの中身は手元に持つ。貼り付けるときにクリップボードが
//! 変わっていなければ手元の中身を、変わっていれば文字を使う。

use yy_sheet::paste::What;
use yy_sheet::style::Rect;

use super::paint::Range4;
use super::*;

/// コピー・切り取りした範囲。
pub(super) struct CellClip {
    /// 文字を置いたときのクリップボードの番号
    seq: u32,
    /// 写したときのシート
    from: yy_sheet::Sheet,
    sheet: usize,
    src: Range4,
    whole: (bool, bool),
    cut: bool,
    /// 枠を出しておく文書の番号（編集したら消す）
    stamp: u64,
}

fn sequence() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

impl App {
    /// 選択範囲をコピーする。`cut` なら、貼り付けたときに移す。
    pub(super) fn cells_copy(&mut self, cut: bool) {
        self.clip = None;
        self.invalidate();
        if !self.copy() {
            return;
        }
        let s = self.sheet();
        if s.fixed.is_some() || cut && s.view.rows.is_some() {
            // 固定長の項目は型に合わせて入れ直す。絞り込み中は、行がばらばらなので移せない
            if cut {
                self.clear_selection();
            }
            return;
        }
        let src = self.selection();
        if cut && self.cuts_merges_part(&src) {
            return;
        }
        self.clip = Some(CellClip {
            seq: sequence(),
            from: s.clone(),
            sheet: self.sheet,
            src,
            whole: self.whole,
            cut,
            stamp: self.doc.generation(),
        });
        set_status(if cut {
            "切り取りました。移す先を選び、Enter か Ctrl+V で移します（Esc でやめる）"
        } else {
            "コピーしました。貼り付け先を選び、Enter か Ctrl+V で貼り付けます（値だけは Ctrl+Shift+V）"
        });
    }

    /// 範囲の端で切れる結合があるか。
    fn cuts_merges_part(&self, r: &Range4) -> bool {
        let r = Rect::new(r.0, r.1, r.2, r.3);
        let inside = |m: &Rect| {
            m.top >= r.top && m.bottom <= r.bottom && m.left >= r.left && m.right <= r.right
        };
        let s = self.sheet();
        s.view.rows.is_none() && s.merges.iter().any(|m| m.intersects(&r) && !inside(m))
    }

    /// 写した範囲の枠（今のシートで、まだ使えるとき）。
    pub(super) fn clip_range(&self) -> Option<Range4> {
        self.clip
            .as_ref()
            .filter(|c| c.sheet == self.sheet && c.stamp == self.doc.generation())
            .map(|c| c.src)
    }

    fn clip_live(&self) -> bool {
        self.clip
            .as_ref()
            .is_some_and(|c| c.stamp == self.doc.generation() && c.seq == sequence())
    }

    /// Esc: 写した範囲の枠を消す。
    pub(super) fn clip_forget(&mut self) -> bool {
        if !self.clip_live() {
            return false;
        }
        self.clip = None;
        self.invalidate();
        set_status("準備完了");
        true
    }

    /// Enter: 枠が出ていれば貼り付けて終える。
    pub(super) fn clip_enter(&mut self) -> bool {
        if !self.clip_live() {
            return false;
        }
        self.cells_paste(What::All);
        self.clip = None;
        self.invalidate();
        true
    }

    /// 手元に写したものを貼り付ける。使えなければ `false`（文字を貼り付ける）。
    pub(super) fn cells_paste(&mut self, what: What) -> bool {
        self.end_edit(true);
        let now = self.doc.generation();
        let Some(clip) = self.clip.take_if(|c| c.seq == sequence()) else {
            return false;
        };
        if self.sheet().fixed.is_some() {
            self.clip = Some(clip);
            return false;
        }
        let cut = clip.cut && clip.stamp == now;
        let src = clip.src;
        let (h, w) = (src.2 - src.0 + 1, src.3 - src.1 + 1);
        let sel = self.selection();
        let (sh, sw) = (sel.2 - sel.0 + 1, sel.3 - sel.1 + 1);
        let at = (
            if clip.whole.0 { 0 } else { sel.0 },
            if clip.whole.1 { 0 } else { sel.1 },
        );
        // 選択範囲が元の大きさの倍数なら、繰り返して埋める
        let fill = !cut && !self.one_cell() && sh % h == 0 && sw % w == 0;
        let (rows, cols) = if fill { (sh, sw) } else { (h, w) };
        let dst = (at.0, at.1, at.0 + rows - 1, at.1.saturating_add(cols - 1));
        let refuse = |a: &mut App, text: &str| {
            info_box(a.frame, text);
            true
        };
        let too_big = rows * u64::from(cols) > CLIP_LIMIT;
        let keep = |a: &mut App, clip| a.clip = Some(clip);
        if dst.3 > yy_formula::MAX_COL {
            keep(self, clip);
            return refuse(
                self,
                "貼り付け先が右の端を越えます。左の列を選んでください。",
            );
        }
        if too_big {
            keep(self, clip);
            let n = crate::util::group_digits(CLIP_LIMIT);
            return refuse(self, &format!("貼り付けられるのは {n} セルまでです。"));
        }
        // 結合したセル 1 つへの、結合のないセル 1 つの貼り付けはできる
        let single = h == 1 && w == 1 && self.one_cell();
        if !single && self.cuts_merges_part(&dst) {
            keep(self, clip);
            return refuse(
                self,
                "貼り付け先に、結合したセルの一部が入っています。結合を解くか、範囲を変えてください。",
            );
        }
        if cut && self.sheet().view.rows.is_some() {
            keep(self, clip);
            return refuse(
                self,
                "絞り込み・並べ替えの表示中は移せません。解除してから行ってください。",
            );
        }
        let to = self.sheet;
        let moves = cut && what == What::All;
        let res = self.doc.edit(|b, ctx| {
            if moves {
                b.move_cells(ctx, clip.sheet, src, clip.whole, to, at)
            } else {
                b.paste(ctx, &clip.from, src, to, dst, what)
            }
        });
        if let Err(e) = res {
            error_box(self.frame, &format!("貼り付けられませんでした: {e}"));
        } else if !moves {
            self.clip = Some(CellClip {
                stamp: self.doc.generation(),
                cut: false,
                ..clip
            });
        }
        let whole = clip_whole(self.whole, fill);
        self.select((dst.0, dst.1), (dst.2, dst.3));
        self.whole = whole;
        self.after_edit();
        if self.sheet().view.rows.is_none() && what != What::Formats && whole == (false, false) {
            let area = yy_sheet::style::Rect::new(dst.0, dst.1, dst.2, dst.3);
            self.table_follow(area, false);
        }
        set_status(match (moves, what) {
            (true, _) => "移しました",
            (_, What::Values) => "値だけを貼り付けました",
            (_, What::Formats) => "書式だけを貼り付けました",
            _ => "貼り付けました（値だけは Ctrl+Shift+V）",
        });
        true
    }

    /// Ctrl+Enter: 入力したセルの中身を、選択範囲のすべてのセルに入れる。
    pub(super) fn fill_entry(&mut self) {
        let before = self.doc.generation();
        if !self.commit_or_reopen() || self.one_cell() || self.doc.generation() == before {
            return;
        }
        let (r, c) = self.cur;
        let sel = self.selection();
        if (sel.2 - sel.0 + 1) * u64::from(sel.3 - sel.1 + 1) > CLIP_LIMIT
            || self.sheet().fixed.is_some()
            || self.cuts_merges(&Rect::new(sel.0, sel.1, sel.2, sel.3))
        {
            set_status("この範囲には、まとめて入力できません");
            return;
        }
        let (sheet, from) = (self.sheet, self.sheet().clone());
        let res = self
            .doc
            .edit(|b, ctx| b.paste(ctx, &from, (r, c, r, c), sheet, sel, What::Contents));
        match res {
            Ok(()) => self.doc.join_last(),
            Err(e) => error_box(self.frame, &format!("入力できませんでした: {e}")),
        }
        self.after_edit();
    }
}

/// 貼り付けたあとも、列全体・行全体の選択のままにするか。
fn clip_whole(now: (bool, bool), filled: bool) -> (bool, bool) {
    if filled { now } else { (false, false) }
}
