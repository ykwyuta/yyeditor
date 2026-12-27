//! 図の中身（SmartArt の項目など）の編集。

use yy_sheet::shape::Sort;
use yy_sheet::shape::smart::{self, Item, MAX_ITEMS};

use super::chartui::Pick;
use super::form::Form;
use super::*;

pub(super) const ID_CONTENT: u16 = 870;

/// 項目の中の改行の印。
const BREAK: char = '↵';
/// 文字のない項目（Excel が見本に出すものと同じ）。
const EMPTY: &str = "[テキスト]";

impl App {
    /// 中身を編集できる図を 1 つだけ選んでいれば、番号と種類。
    pub(super) fn picked_content(&self) -> Option<(usize, Sort)> {
        let [Pick::Shape(i)] = self.picked()[..] else {
            return None;
        };
        let sort = self.sheet().shapes[i].sort();
        matches!(sort, Sort::SmartArt).then_some((i, sort))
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

fn smart_art(i: usize) {
    let Some((frame, old)) = with(|a| {
        let list = smart::items(&a.sheet().shapes[i])?;
        Some((a.frame, list))
    })
    .flatten() else {
        return;
    };
    let mut f = Form::new("SmartArt の中身");
    let k = f.lines("項目（1 行に 1 つ）(&T):", &written(&old), 14);
    f.note(
        "行の頭の空白（全角 1 つ・半角 2 つ）ごとに 1 段下がります。項目の中の改行は「↵」と書きます。",
        2,
    );
    f.note(
        "項目の数や段を変えると、図の種類に合わせて並べ直します。細かい形・大きさは、Excel で開いたときに Excel が決めます。",
        2,
    );
    let check = |a: &super::form::Answers| match read(a.text(k)).len() {
        0 => Err("1 つ以上の項目を書いてください。".into()),
        n if n > MAX_ITEMS => Err(format!("項目は {MAX_ITEMS} 個までです。")),
        _ => Ok(()),
    };
    let Some(a) = f.show(frame, &check) else {
        return;
    };
    let new = read(a.text(k));
    if new == old {
        return;
    }
    with(|a| {
        let look = a.look();
        a.objects_edit("SmartArt を変えられ", |s| {
            smart::set_items(&mut Arc::make_mut(&mut s.shapes)[i], &new, &look);
        });
        a.charts.forget();
        a.invalidate();
    });
}

pub(super) fn command(id: u16) -> bool {
    if id != ID_CONTENT {
        return false;
    }
    if let Some((i, sort)) = with(|a| a.picked_content()).flatten() {
        match sort {
            Sort::SmartArt => smart_art(i),
            _ => {}
        }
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
}
