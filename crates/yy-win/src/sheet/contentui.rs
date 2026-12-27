//! 図の中身（SmartArt の項目・埋め込みオブジェクトのファイル）の編集。

use yy_sheet::controls::Kind;
use yy_sheet::ole::{self, Content};
use yy_sheet::shape::Sort;
use yy_sheet::shape::smart::{self, Item, MAX_ITEMS};

use super::chartui::Pick;
use super::form::Form;
use super::*;

pub(super) const ID_CONTENT: u16 = 870;
/// 新しい SmartArt
pub(super) const ID_SMART: u16 = 875;

/// 項目の中の改行の印。
const BREAK: char = '↵';
/// 文字のない項目（Excel が見本に出すものと同じ）。
const EMPTY: &str = "[テキスト]";

impl App {
    /// 中身を編集できる図を 1 つだけ選んでいれば、番号。
    pub(super) fn picked_content(&self) -> Option<usize> {
        let [Pick::Shape(i)] = self.picked()[..] else {
            return None;
        };
        let ole = || self.props(i).is_some_and(|p| p.kind == Kind::Ole);
        (self.sheet().shapes[i].sort() == Sort::SmartArt || ole()).then_some(i)
    }
}

/// 項目を、1 行に 1 つ・行の頭の空白で段を示す文字にする。
fn written(items: &[Item]) -> String {
    let lines = items.iter().map(|i| {
        let text = if i.text.trim().is_empty() {
            EMPTY.to_owned()
        } else {
            i.text.replace('\n', &BREAK.to_string())
        };
        format!("{}{text}", "\u{3000}".repeat(i.level))
    });
    lines.collect::<Vec<_>>().join("\r\n")
}

/// 書いた文字を項目にする。空の行は飛ばす。
fn read(text: &str) -> Vec<Item> {
    let lines = text.lines().filter(|l| !l.trim().is_empty());
    lines
        .map(|l| {
            let body = l.trim_start();
            // 全角の空白・タブは 1 つ、半角の空白は 2 つで 1 段
            let halves: usize = l[..l.len() - body.len()]
                .chars()
                .map(|c| if c == ' ' { 1 } else { 2 })
                .sum();
            Item {
                level: halves / 2,
                text: match body.trim_end() {
                    EMPTY => String::new(),
                    t => t.replace(BREAK, "\n"),
                },
            }
        })
        .collect()
}

/// 中身を書く画面を出す。`now` は今の種類（`None` は、選べない種類）。
fn ask(
    frame: HWND,
    title: &str,
    old: &[Item],
    now: Option<usize>,
) -> Option<(Option<usize>, Vec<Item>)> {
    let mut f = Form::new(title);
    let mut kinds: Vec<&str> = smart::LAYOUTS.iter().map(|l| l.2).collect();
    if now.is_none() {
        kinds.push("今の種類のまま");
    }
    let c = f.choice("図の種類(&K):", &kinds, now.unwrap_or(kinds.len() - 1));
    let k = f.lines("項目（1 行に 1 つ）(&T):", &written(old), 14);
    f.note(
        "行の頭の空白（全角 1 つ・半角 2 つ）ごとに 1 段下がります。項目の中の改行は「↵」と書きます。",
        2,
    );
    f.note(
        "種類や、項目の数・段を変えると並べ直します。細かい形・大きさは、Excel で開いたときに Excel が決めます。",
        2,
    );
    let check = |a: &super::form::Answers| match read(a.text(k)).len() {
        0 => Err("1 つ以上の項目を書いてください。".into()),
        n if n > MAX_ITEMS => Err(format!("項目は {MAX_ITEMS} 個までです。")),
        _ => Ok(()),
    };
    let a = f.show(frame, &check)?;
    let kind = Some(a.pick(c)).filter(|i| *i < smart::LAYOUTS.len());
    Some((kind, read(a.text(k))))
}

fn smart_art(i: usize) {
    let Some((frame, old, now)) = with(|a| {
        let o = &a.sheet().shapes[i];
        Some((a.frame, smart::items(o)?, smart::kind_of(o)))
    })
    .flatten() else {
        return;
    };
    let Some((kind, new)) = ask(frame, "SmartArt の中身", &old, now) else {
        return;
    };
    if new == old && kind == now {
        return;
    }
    with(|a| {
        let look = a.look();
        a.objects_edit("SmartArt を変えられ", |s| {
            let o = &mut Arc::make_mut(&mut s.shapes)[i];
            smart::set_items(o, &new, &look);
            if let Some(k) = kind {
                smart::set_kind(o, k, &look);
            }
        });
        a.charts.forget();
        a.invalidate();
    });
}

/// 新しい SmartArt を、選んでいるセルの所に置く。
fn new_smart_art() {
    let Some(frame) = with(|a| {
        a.end_edit(true);
        a.frame
    }) else {
        return;
    };
    let sample = [1, 2, 3].map(|n| Item {
        level: 0,
        text: format!("項目 {n}"),
    });
    let Some((Some(kind), list)) = ask(frame, "SmartArt の挿入", &sample, Some(0)) else {
        return;
    };
    with(|a| {
        /// 枠の大きさ（DIP）
        const SIZE: (f32, f32) = (480.0, 288.0);
        let k = a.dip_emu();
        let size = (f64::from(SIZE.0) * k, f64::from(SIZE.1) * k);
        let o = smart::create(kind, &list, size, &a.look());
        let (t, l, ..) = a.selection();
        let (x, y) = a.chart_corner(&yy_sheet::chart::Corner {
            row: t,
            col: l,
            ..Default::default()
        });
        let f = super::frame::Frame {
            c: (x + SIZE.0 / 2.0, y + SIZE.1 / 2.0),
            w: SIZE.0,
            h: SIZE.1,
            ..Default::default()
        };
        let item = super::shapeui::Item::Shape(Box::new(o));
        if a.add_items(vec![(item, f)], "SmartArt を作れ", &[]) {
            set_status("SmartArt を作りました（ダブルクリックか F2 で中身を編集）");
        }
    });
}

/// 関連付けられたアプリで開いてよい種類（プログラムやマクロを動かさないもの）。
const OPENS: [&str; 22] = [
    "docx", "doc", "rtf", "odt", "xlsx", "xls", "ods", "pptx", "ppt", "odp", "vsdx", "vsd", "pdf",
    "txt", "csv", "tsv", "png", "jpg", "jpeg", "gif", "bmp", "tif",
];

/// 取り出すファイルの名前（使えない文字は `_`）。
fn file_name(c: &Content) -> String {
    let name = c.name.as_deref().unwrap_or("埋め込みオブジェクト");
    let mut s: String = (name.chars().take(120))
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let len = s.trim_end_matches(['.', ' ']).len();
    s.truncate(len);
    if !c.ext.is_empty() && !s.to_lowercase().ends_with(&format!(".{}", c.ext)) {
        s = format!("{s}.{}", c.ext);
    }
    s
}

fn embedded(id: u32) {
    let found = with(|a| {
        let list = &a.sheet().extra.controls;
        let c = ole::content(list.iter().find(|c| c.id == id)?);
        Some((a.frame, c))
    });
    let Some((frame, c)) = found.flatten() else {
        return;
    };
    let Some(c) = c else {
        error_box(
            frame,
            "このオブジェクトの中身は取り出せません（ほかのファイルへのリンクか、作ったアプリだけが読める形です）。",
        );
        return;
    };
    let name = file_name(&c);
    let opens = OPENS.contains(&&*c.ext);
    let mut f = Form::new("埋め込みオブジェクトの中身");
    f.note(&format!("{name}（{} バイト）", c.bytes.len()), 1);
    let mut all = Vec::new();
    if opens {
        all.push("アプリで開いて編集する");
    }
    all.push("ファイルに取り出す");
    all.push("ファイルの内容で置き換える");
    let k = f.choice("操作(&A):", &all, 0);
    if !opens {
        f.note(
            "この種類のファイルは、安全のため、ここからは開きません。",
            1,
        );
    }
    f.note(
        "中身を替えると、シートに見える絵を、その種類のアプリ（Word・Excel など）に描き直してもらいます。アプリがないときと、アイコンで見せているときは、絵は変わりません。",
        3,
    );
    let Some(a) = f.show(frame, &|_| Ok(())) else {
        return;
    };
    match a.pick(k) + usize::from(!opens) {
        0 => open_embedded(frame, id, &c, &name),
        1 => {
            if let Some(p) = pick_target(frame, &name, &c.ext) {
                match std::fs::write(&p, &c.bytes) {
                    Ok(()) => set_status(&format!("{} に取り出しました", p.display())),
                    Err(e) => error_box(frame, &format!("取り出せませんでした: {e}")),
                }
            }
        }
        _ => {
            let pattern = match &*c.ext {
                "" => "*.*".to_owned(),
                e => format!("*.{e}"),
            };
            if let Some(p) = super::fixedui::pick_file(frame, &[("同じ種類のファイル", &pattern)])
            {
                take(frame, id, &c, &p);
            }
        }
    }
}

/// 取り出して開き、編集が終わったら取り込む。
fn open_embedded(frame: HWND, id: u32, c: &Content, name: &str) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yysheet-object-{}-{n}", std::process::id()));
    let path = dir.join(name);
    let made = std::fs::create_dir(&dir).and_then(|()| std::fs::write(&path, &c.bytes));
    if let Err(e) = made {
        error_box(frame, &format!("一時ファイルを作れませんでした: {e}"));
        return;
    }
    let r = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            Some(frame),
            w!("open"),
            &HSTRING::from(path.as_path()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if r.0 as usize <= 32 {
        error_box(
            frame,
            &format!("「{name}」を開くアプリがありませんでした。"),
        );
    } else {
        let mut f = Form::new("埋め込みオブジェクトの編集");
        f.note(
            &format!("「{name}」をアプリで開きました。編集が終わったら、上書き保存してアプリを閉じ、「取り込む」を押してください。"),
            3,
        );
        f.ok("取り込む");
        if f.show(frame, &|_| Ok(())).is_some() {
            take(frame, id, c, &path);
        }
    }
    // 自分で作ったものだけを消す（まだ開いていれば残る）
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
}

/// ファイルの内容を、オブジェクトの中身にする。
fn take(frame: HWND, id: u32, old: &Content, path: &Path) {
    /// 取り込む大きさの上限。
    const MOST: u64 = 256 << 20;
    let read = || -> std::result::Result<Vec<u8>, String> {
        let ext = path.extension().unwrap_or_default().to_string_lossy();
        if !ext.eq_ignore_ascii_case(&old.ext) {
            return Err(format!(
                "元と同じ種類（.{}）のファイルを選んでください。",
                old.ext
            ));
        }
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > MOST {
            return Err("ファイルが大きすぎます（256 MB まで）。".into());
        }
        if size == 0 && !old.bytes.is_empty() {
            return Err("ファイルが空です。".into());
        }
        std::fs::read(path).map_err(|e| e.to_string())
    };
    let bytes = match read() {
        Ok(b) => b,
        Err(e) => {
            error_box(frame, &format!("取り込めませんでした: {e}"));
            return;
        }
    };
    if bytes == old.bytes {
        set_status("中身は変わっていません");
        return;
    }
    // 見えている絵
    let shown = with(|a| {
        let c = a.sheet().extra.controls.iter().find(|c| c.id == id)?;
        ole::picture(c).cloned()
    })
    .flatten();
    let new = match &shown {
        Some(_) if super::olepic::can(&old.ext) => {
            set_status("アプリに絵を描き直してもらっています...");
            let was = unsafe { SetCursor(LoadCursorW(None, IDC_WAIT).ok()) };
            let r = super::olepic::render(path);
            unsafe { SetCursor(Some(was)) };
            r.ok().map(Arc::new)
        }
        _ => None,
    };
    let redrawn = new.is_some();
    let mut done = false;
    with(|a| {
        let shapes = &a.sheet().shapes;
        let i = shapes.iter().position(|o| o.sort() == Sort::Control(id));
        // 新しい絵の形に合わせて、枠の大きさを変える（倍率はそのまま）
        let frame = (|| {
            let (i, old, new) = (i?, shown.as_ref()?, new.as_ref()?);
            let (a0, b0) = super::picui::points(old)?;
            let (a1, b1) = super::picui::points(new)?;
            let mut f = a.frame_of(Pick::Shape(i));
            let (l, t) = (f.c.0 - f.w / 2.0, f.c.1 - f.h / 2.0);
            (f.w, f.h) = (f.w * a1 / a0, f.h * b1 / b0);
            f.c = (l + f.w / 2.0, t + f.h / 2.0);
            Some((i, a.corners(&f)))
        })();
        a.objects_edit("オブジェクトの中身を変えられ", |s| {
            let x = Arc::make_mut(&mut s.extra);
            let Some(c) = x.controls.iter_mut().find(|c| c.id == id) else {
                return;
            };
            done = ole::set_content(c, bytes);
            if !done {
                return;
            }
            if let Some(m) = &new {
                ole::set_picture(x, id, m);
            }
            if let Some((i, (from, to))) = frame {
                let o = &mut Arc::make_mut(&mut s.shapes)[i];
                (o.from, o.to) = (from, to);
            }
        });
        a.charts.forget();
        a.invalidate();
    });
    if done {
        set_status(match (redrawn, shown) {
            (false, Some(_)) => "オブジェクトの中身を変えました（絵は描き直せませんでした）",
            _ => "オブジェクトの中身を変えました",
        });
    } else {
        error_box(
            frame,
            "このファイルの内容は、オブジェクトの中身にできませんでした。",
        );
    }
}

fn pick_target(owner: HWND, name: &str, ext: &str) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        if !ext.is_empty() {
            let _ = d.SetDefaultExtension(&HSTRING::from(ext));
        }
        let _ = d.SetFileName(&HSTRING::from(name));
        d.Show(Some(owner)).ok()?;
        file_dialog_result(d.GetResult().ok()?)
    }
}

pub(super) fn command(id: u16) -> bool {
    if id == ID_SMART {
        new_smart_art();
        return true;
    }
    if id != ID_CONTENT {
        return false;
    }
    let picked = with(|a| {
        let i = a.picked_content()?;
        Some((i, a.sheet().shapes[i].sort()))
    });
    match picked.flatten() {
        Some((i, Sort::SmartArt)) => smart_art(i),
        Some((_, Sort::Control(id))) => embedded(id),
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_an_outline() {
        let items = read("a\r\n  b \r\n\r\n\u{3000}\u{3000}c↵d\r\n\te\r\n[テキスト]");
        let l: Vec<(usize, &str)> = items.iter().map(|i| (i.level, &*i.text)).collect();
        assert_eq!(l, [(0, "a"), (1, "b"), (2, "c\nd"), (1, "e"), (0, "")]);
        assert_eq!(read(&written(&items)), items);
    }

    #[test]
    fn names_taken_files_safely() {
        let name = |n: Option<&str>, ext: &str| {
            file_name(&Content {
                name: n.map(str::to_owned),
                ext: ext.into(),
                bytes: Vec::new(),
            })
        };
        assert_eq!(name(Some("a:b|c.txt"), "txt"), "a_b_c.txt");
        assert_eq!(name(Some("メモ.TXT. "), "txt"), "メモ.TXT");
        assert_eq!(name(None, "docx"), "埋め込みオブジェクト.docx");
        assert_eq!(name(Some(".."), "txt"), ".txt");
    }
}
