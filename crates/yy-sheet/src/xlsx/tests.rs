//! 読み書きの試験。手で書いた最小の XML から読む試験と、書いて読み直す試験。
//!
//! 本物の Excel での確認は CI ではできないので、ここでは XML の形と往復だけを確かめる。

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use yy_formula::Edit;
use yy_numfmt::DateSystem;

use super::zip::{Zip, ZipWriter};
use super::{Loaded, open, save};
use crate::chart::{ChartKind, Legend, SeriesName, Stacking, from_selection, points};
use crate::formula::Formula;
use crate::sheet::Document;
use crate::style::{HAlign, Layer, Line, LineStyle, Rect, Style, TOP};
use crate::{CellError, Context, Value, Workbook};

const NS: &str = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 手で書いた部品から `.xlsx` を作る。
struct Book {
    dir: tempfile::TempDir,
    parts: Vec<(String, String)>,
    links: Vec<(String, String)>,
    sheets: Vec<String>,
    /// `<workbook>` の中の、シートの一覧の前と後
    before: String,
    after: String,
}

impl Book {
    fn new(sheet_data: &str) -> Book {
        let mut b = Book {
            dir: tempfile::tempdir().unwrap(),
            parts: Vec::new(),
            links: Vec::new(),
            sheets: Vec::new(),
            before: String::new(),
            after: String::new(),
        };
        b.sheet("Sheet1", &format!("<sheetData>{sheet_data}</sheetData>"));
        b
    }

    fn sheet(&mut self, name: &str, body: &str) -> &mut Book {
        let n = self.sheets.len() + 1;
        self.sheets.push(name.to_owned());
        self.links
            .push(("worksheet".into(), format!("worksheets/sheet{n}.xml")));
        self.part(
            &format!("xl/worksheets/sheet{n}.xml"),
            &format!("<worksheet {NS}>{body}</worksheet>"),
        )
    }

    fn part(&mut self, name: &str, xml: &str) -> &mut Book {
        self.parts.push((name.to_owned(), xml.to_owned()));
        self
    }

    fn linked(&mut self, kind: &str, file: &str, xml: &str) -> &mut Book {
        self.links.push((kind.to_owned(), file.to_owned()));
        self.part(&format!("xl/{file}"), xml)
    }

    fn strings(&mut self, si: &str) -> &mut Book {
        self.linked(
            "sharedStrings",
            "sharedStrings.xml",
            &format!("<sst {NS}>{si}</sst>"),
        )
    }

    fn write(&self) -> PathBuf {
        let path = self.dir.path().join("t.xlsx");
        let mut z = ZipWriter::new(File::create(&path).unwrap());
        let rels = |l: &[(String, String)]| {
            let items: String = l
                .iter()
                .enumerate()
                .map(|(i, (k, t))| {
                    format!(
                        "<Relationship Id=\"rId{}\" Type=\"{REL}/{k}\" Target=\"{t}\"/>",
                        i + 1
                    )
                })
                .collect();
            format!("<Relationships>{items}</Relationships>")
        };
        z.add(
            "_rels/.rels",
            rels(&[("officeDocument".into(), "xl/workbook.xml".into())]).as_bytes(),
        )
        .unwrap();
        z.add("xl/_rels/workbook.xml.rels", rels(&self.links).as_bytes())
            .unwrap();
        // シートの関連の番号を、部品の順から引く
        let list: String = self
            .sheets
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let file = format!("worksheets/sheet{}.xml", i + 1);
                let id = self.links.iter().position(|l| l.1 == file).unwrap() + 1;
                format!(
                    "<sheet name=\"{n}\" sheetId=\"{}\" r:id=\"rId{id}\"/>",
                    i + 1
                )
            })
            .collect();
        z.add(
            "xl/workbook.xml",
            format!(
                "<workbook {NS}>{}<sheets>{list}</sheets>{}</workbook>",
                self.before, self.after
            )
            .as_bytes(),
        )
        .unwrap();
        for (n, x) in &self.parts {
            z.add(n, x.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        path
    }

    fn try_open(&self) -> std::io::Result<(Arc<Context>, Loaded)> {
        let ctx = Context::for_tests();
        let l = open(&ctx, &self.write(), &mut |_, _| true)?;
        Ok((ctx, l))
    }

    fn open(&self) -> (Arc<Context>, Loaded) {
        self.try_open().unwrap()
    }
}

fn at(ctx: &Context, b: &Workbook, sheet: usize, r: u64, c: u32) -> Value {
    b.sheets[sheet].get(ctx, r, c).unwrap()
}

fn text_of(b: &Workbook, sheet: usize, r: u64, c: u32) -> String {
    b.sheets[sheet]
        .formula_at(r, c)
        .map(|f| f.text.to_string())
        .unwrap_or_default()
}

/// 保存して読み直す。
fn round(ctx: &Context, b: &Workbook) -> (Loaded, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("r.xlsx");
    let rep = save(ctx, b, 0, &p, &mut |_, _| true).unwrap();
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "一時ファイルが残っている"
    );
    (open(ctx, &p, &mut |_, _| true).unwrap(), rep.lost)
}

fn part(path: &Path, name: &str) -> String {
    let z = Zip::open(File::open(path).unwrap()).unwrap();
    String::from_utf8(z.read(name, 1 << 24).unwrap().unwrap()).unwrap()
}

#[test]
fn reads_every_value_type() {
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\"><v>1.5</v></c><c r=\"C1\" t=\"b\"><v>1</v></c>\
         <c r=\"D1\" t=\"e\"><v>#N/A</v></c><c r=\"E1\" t=\"inlineStr\"><is><r><t>赤</t></r><r><rPr><b/></rPr><t xml:space=\"preserve\"> 青</t></r><rPh sb=\"0\" eb=\"1\"><t>アカ</t></rPh></is></c>\
         <c r=\"F1\" t=\"d\"><v>2026-10-07T12:00:00Z</v></c><c r=\"G1\"/></row>\
         <row r=\"3\"><c r=\"B3\" t=\"s\"><v>1</v></c></row><row><c><v>7</v></c><c><v>8</v></c></row>",
    );
    b.strings("<si><t>品名</t><phoneticPr fontId=\"1\"/></si><si><r><t>a_x000D_</t></r><r><t>&lt;b&gt;</t></r></si>");
    let (ctx, l) = b.open();
    let v = |r, c| at(&ctx, &l.book, 0, r, c);
    assert_eq!(v(0, 0), "品名".into());
    assert_eq!(v(0, 1), 1.5.into());
    assert_eq!(v(0, 2), true.into());
    assert_eq!(v(0, 3), Value::Error(CellError::NA));
    assert_eq!(v(0, 4), "赤 青".into());
    assert_eq!(v(0, 5), 46302.5.into());
    assert_eq!(v(0, 6), Value::Empty);
    assert_eq!(v(2, 1), "a\r<b>".into());
    assert_eq!((v(3, 0), v(3, 1)), (7.0.into(), 8.0.into()));
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let rich = &l.book.sheets[0].rich[&(0, 4)];
    assert_eq!(&*rich.text, "赤 青");
    assert_eq!(rich.runs[1].0, 1);
    assert_eq!(rich.runs[1].1.as_ref().unwrap().bold, Some(true));
    // 書式のない区切りは持たない
    assert!(!l.book.sheets[0].rich.contains_key(&(2, 1)));
}

#[test]
fn keeps_furigana() {
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\"><f>PHONETIC(A1)</f><v>0</v></c></row>\
         <row r=\"2\"><c r=\"A2\" t=\"s\"><v>1</v></c><c r=\"B2\"><f>PHONETIC(A2)</f><v>0</v></c></row>\
         <row r=\"3\"><c r=\"A3\" t=\"s\"><v>2</v></c><c r=\"B3\"><f>PHONETIC(A3)</f><v>0</v></c></row>\
         <row r=\"4\"><c r=\"A4\" ph=\"1\" t=\"inlineStr\"><is><t>漢x</t><rPh sb=\"0\" eb=\"1\"><t>カン</t></rPh></is></c><c r=\"B4\"><f>PHONETIC(A4)</f><v>0</v></c></row>\
         <row r=\"5\"><c r=\"A5\" t=\"s\"><v>3</v></c><c r=\"B5\"><f>PHONETIC(A5)</f><v>0</v></c></row>",
    );
    b.strings(
        "<si><t>東</t><rPh sb=\"0\" eb=\"1\"><t>ヒガシ</t></rPh><phoneticPr fontId=\"1\"/></si>\
         <si><t>東</t></si>\
         <si><t>東</t><rPh sb=\"0\" eb=\"1\"><t>あずま&amp;</t></rPh><phoneticPr fontId=\"1\" type=\"Hiragana\" alignment=\"center\"/></si>\
         <si><t>壊</t><rPh sb=\"5\" eb=\"4294967295\"><t>ア</t></rPh><rPh><t/></rPh></si>",
    );
    let (ctx, l) = b.open();
    let check = |mut book: Workbook| {
        book.sheets[0].formulas.touch_all();
        crate::formula::recalc(&mut book, &ctx);
        let list = ["ヒガシ", "東", "あずま&", "カンx", "壊"];
        for (r, want) in list.into_iter().enumerate() {
            assert_eq!(at(&ctx, &book, 0, r as u64, 1), want.into());
        }
        book
    };
    let book = check(l.book);
    // 出す・出さないはセルごと、置き方は文字列ごと
    let looks = |b: &Workbook| {
        let look = |x: &Arc<crate::ruby::Ruby>| (x.look.show, x.look.align);
        b.sheets[0].rubies.values().map(look).collect::<Vec<_>>()
    };
    use crate::ruby::Align::{Center, Left};
    let want = [(false, Left), (false, Center), (true, Left)];
    assert_eq!(looks(&book), want);
    let (l, lost) = round(&ctx, &book);
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(looks(&l.book), want);
    check(l.book);
}

#[test]
fn reads_formulas_with_saved_values() {
    // 保存されていた値をそのまま見せる（わざと計算と違う値にしてある）
    let mut b = Book::new(
        "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><f>A1+1</f><v>100</v></c>\
         <c r=\"C1\" t=\"str\"><f>CUBESETCOUNT(A1)&amp;\"x\"</f><v>kept</v></c>\
         <c r=\"D1\"><f>SUM(表1[金額])</f><v>55</v></c>\
         <c r=\"E1\"><f>[1]Sheet1!$A$1*2</f><v>66</v></c>\
         <c r=\"F1\"><f>_xlfn.XLOOKUP(1,A1:A3,A1:A3)</f><v>1</v></c>\
         <c r=\"G1\"><f>D1+1</f><v>56</v></c>\
         <c r=\"H1\"><f>_xlfn.LAMBDA(_xlpm.x,_xlop.y,_xlpm.x)(3)</f><v>3</v></c></row>",
    );
    b.after = "<definedNames><definedName name=\"率\">Sheet1!$A$1</definedName><definedName name=\"_xlnm.Print_Area\" localSheetId=\"0\">Sheet1!$A$1</definedName></definedNames>".into();
    let (ctx, l) = b.open();
    assert_eq!(l.kept, 3);
    assert_eq!(at(&ctx, &l.book, 0, 0, 1), 100.0.into());
    assert_eq!(at(&ctx, &l.book, 0, 0, 2), "kept".into());
    assert_eq!(text_of(&l.book, 0, 0, 5), "=XLOOKUP(1,A1:A3,A1:A3)");
    assert!(l.lost.is_empty());
    assert_eq!(l.book.sheets[0].extra.print.area, [Rect::new(0, 0, 0, 0)]);
    // 参照先を変えると、計算できる式だけが変わる
    let mut d = Document::with_book(ctx.clone(), l.book);
    d.edit(|b, ctx| b.sheets[0].set(ctx, 0, 0, 5.0.into()))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 0, 1), 6.0.into());
    assert_eq!(at(&ctx, &d.book, 0, 0, 2), "kept".into());
    assert_eq!(at(&ctx, &d.book, 0, 0, 3), 55.0.into());
    assert_eq!(at(&ctx, &d.book, 0, 0, 6), 56.0.into());
    // 書き戻しても、式と値が残る
    let (l, lost) = round(&ctx, &d.book);
    // （ファイルにないテーブル・リンクを参照する式は、Excel が「修復」してしまうので値だけにする）
    assert_eq!(
        lost,
        ["参照先のないほかのブック・テーブルを使う式（値だけを保存します）（2 か所）"]
    );
    assert_eq!(l.kept, 1);
    assert_eq!(text_of(&l.book, 0, 0, 2), "=CUBESETCOUNT(A1)&\"x\"");
    assert_eq!(at(&ctx, &l.book, 0, 0, 3), 55.0.into());
    assert_eq!(at(&ctx, &l.book, 0, 0, 4), 66.0.into());
    assert_eq!(text_of(&l.book, 0, 0, 7), "=LAMBDA(x,[y],x)(3)");
    assert_eq!(&*l.book.names[0].name, "率");
}

#[test]
fn reads_shared_formulas() {
    // 縦に続く共有式・横の共有式・途中で値に変わる列
    let mut rows = String::new();
    for r in 1..=40 {
        rows += &format!("<row r=\"{r}\"><c r=\"A{r}\"><v>{r}</v></c>");
        if r == 1 {
            rows += "<c r=\"B1\"><f t=\"shared\" ref=\"B1:C40\" si=\"0\">A1*2</f><v>2</v></c><c r=\"C1\"><f t=\"shared\" si=\"0\"/><v>4</v></c>";
        } else if r == 30 {
            rows +=
                "<c r=\"B30\"><v>-1</v></c><c r=\"C30\"><f t=\"shared\" si=\"0\"/><v>-2</v></c>";
        } else {
            rows += &format!(
                "<c r=\"B{r}\"><f t=\"shared\" si=\"0\"/><v>{}</v></c><c r=\"C{r}\"><f t=\"shared\" si=\"0\"/><v>{}</v></c>",
                r * 2,
                r * 4
            );
        }
        // 前の行を参照する（共有式にできない）
        rows += &if r == 1 {
            "<c r=\"D1\"><v>1</v></c></row>".to_owned()
        } else {
            format!("<c r=\"D{r}\"><f>D{}+1</f><v>{r}</v></c></row>", r - 1)
        };
    }
    let (ctx, l) = Book::new(&rows).open();
    let b = &l.book;
    assert_eq!(text_of(b, 0, 4, 1), "=A5*2");
    assert_eq!(text_of(b, 0, 4, 2), "=B5*2");
    assert_eq!(at(&ctx, b, 0, 29, 1), Value::Number(-1.0));
    assert_eq!(at(&ctx, b, 0, 39, 2), 160.0.into());
    assert_eq!(text_of(b, 0, 39, 3), "=D39+1");
    // B1:B29 と C1:C40 が共有式。B31 からの 10 行は個別の式
    let f = &b.sheets[0].formulas;
    assert_eq!(f.shared.len(), 2);
    assert_eq!(f.cells.len(), 10 + 39);
    let mut d = Document::with_book(ctx.clone(), l.book);
    d.edit(|b, ctx| b.sheets[0].set(ctx, 39, 0, 1.0.into()))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 39, 2), 4.0.into());
    let (l, _) = round(&ctx, &d.book);
    assert_eq!(l.book.sheets[0].formulas.shared.len(), 2);
    assert_eq!(text_of(&l.book, 0, 39, 2), "=B40*2");
    assert_eq!(at(&ctx, &l.book, 0, 39, 2), 4.0.into());
}

#[test]
fn reads_array_and_legacy_formulas() {
    let (ctx, l) = Book::new(
        "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><f>A1:A3*2</f><v>2</v></c>\
         <c r=\"C1\" cm=\"1\"><f t=\"array\" ref=\"C1:C3\">A1:A3*2</f><v>2</v></c><c r=\"D1\"><f t=\"array\" ref=\"D1\">SUM(A1:A3*A1:A3)</f><v>14</v></c>\
         <c r=\"E1\"><f t=\"array\" ref=\"E1\">SUM(表1[a]*表1[b])</f><v>9</v></c></row>\
         <row r=\"2\"><c r=\"A2\"><v>2</v></c><c r=\"C2\"><v>4</v></c></row>\
         <row r=\"3\"><c r=\"A3\"><v>3</v></c><c r=\"C3\"><v>6</v></c><c r=\"F3\"><v>1</v></c></row>",
    )
    .open();
    let b = &l.book;
    // ふつうの式の範囲は、同じ行の値になる
    assert_eq!(text_of(b, 0, 0, 1), "=@A1:A3*2");
    assert_eq!(text_of(b, 0, 0, 2), "=A1:A3*2");
    assert_eq!(at(&ctx, b, 0, 2, 2), 6.0.into());
    // スピルした分は値のセルにしない
    assert_eq!(b.sheets[0].cells.len(), 4);
    let mut d = Document::with_book(ctx.clone(), l.book);
    d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 0, 10.0.into()))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 0, 1), 2.0.into());
    assert_eq!(at(&ctx, &d.book, 0, 2, 2), 20.0.into());
    assert_eq!(at(&ctx, &d.book, 0, 0, 3), 105.0.into());
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.xlsx");
    save(&ctx, &d.book, 0, &p, &mut |_, _| true).unwrap();
    let x = part(&p, "xl/worksheets/sheet1.xml");
    assert!(x.contains("<c r=\"B1\"><f>A1:A3*2</f>"), "{x}");
    assert!(
        x.contains("<c r=\"C1\" cm=\"1\"><f t=\"array\" ref=\"C1:C3\">A1:A3*2</f><v>2</v></c>"),
        "{x}"
    );
    assert!(x.contains("<c r=\"E1\"><v>9</v></c>"), "{x}");
    assert!(part(&p, "xl/metadata.xml").contains("XLDAPR"));
}

#[test]
fn dates_follow_the_date_system() {
    let styles = format!(
        "<styleSheet {NS}><numFmts count=\"1\"><numFmt numFmtId=\"180\" formatCode=\"yyyy&quot;年&quot;m&quot;月&quot;\"/></numFmts>\
         <fonts><font/></fonts><fills><fill/></fills><borders><border/></borders>\
         <cellXfs><xf/><xf numFmtId=\"14\"/><xf numFmtId=\"180\"/></cellXfs></styleSheet>"
    );
    for (attr, sys, serial) in [
        ("", DateSystem::D1900, 46302.0),
        ("<workbookPr date1904=\"1\"/>", DateSystem::D1904, 44840.0),
    ] {
        let mut b = Book::new(&format!(
            "<row r=\"1\"><c r=\"A1\" s=\"1\"><v>{serial}</v></c><c r=\"B1\" s=\"2\"><f>A1</f></c><c r=\"C1\"><f>YEAR(A1)</f></c></row>"
        ));
        b.linked("styles", "styles.xml", &styles).before = attr.into();
        let (ctx, l) = b.open();
        assert_eq!(l.book.date_system, sys);
        let shown = |b: &Workbook, c| {
            let s = &b.sheets[0];
            let v = s.get(&ctx, 0, c).unwrap().as_number().unwrap();
            yy_numfmt::format_number(&s.format_at(0, c).unwrap(), v, b.date_system)
        };
        assert_eq!(shown(&l.book, 0), "2026/10/7");
        // 値の保存されていない式は計算する
        assert_eq!(shown(&l.book, 1), "2026年10月");
        assert_eq!(at(&ctx, &l.book, 0, 0, 2), 2026.0.into());
        let (l, _) = round(&ctx, &l.book);
        assert_eq!(l.book.date_system, sys);
        assert_eq!(shown(&l.book, 0), "2026/10/7");
    }
}

#[test]
fn styles_become_ranges() {
    let styles = format!(
        "<styleSheet {NS}><fonts><font><sz val=\"11\"/><color theme=\"1\"/><name val=\"A\"/></font><font><b/><i val=\"0\"/><sz val=\"11\"/><color rgb=\"FFFF0000\"/><name val=\"A\"/></font></fonts>\
         <fills><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>\
         <fill><patternFill patternType=\"solid\"><fgColor theme=\"4\" tint=\"0.5\"/><bgColor indexed=\"64\"/></patternFill></fill></fills>\
         <borders><border/><border><left/><right/><top style=\"thin\"><color auto=\"1\"/></top><bottom style=\"double\"><color indexed=\"10\"/></bottom></border></borders>\
         <cellXfs><xf/><xf fontId=\"1\"/><xf fillId=\"2\"/><xf borderId=\"1\"><alignment horizontal=\"center\" wrapText=\"1\"/></xf><xf/></cellXfs></styleSheet>"
    );
    let mut rows = String::new();
    for r in 1..=100 {
        rows += &format!(
            "<row r=\"{r}\"><c r=\"A{r}\" s=\"1\"><v>1</v></c><c r=\"B{r}\" s=\"2\"/><c r=\"C{r}\" s=\"2\"/><c r=\"D{r}\" s=\"4\"/><c r=\"E{r}\"/></row>"
        );
    }
    let mut b = Book::new("");
    b.sheet(
        "書式",
        &format!(
            "<sheetFormatPr defaultRowHeight=\"20\"/><cols><col min=\"5\" max=\"6\" width=\"12.5\" style=\"3\" customWidth=\"1\"/></cols>\
             <sheetData>{rows}<row r=\"200\" s=\"2\" customFormat=\"1\" ht=\"40\" customHeight=\"1\"/></sheetData>"
        ),
    );
    b.linked("styles", "styles.xml", &styles);
    let (ctx, l) = b.open();
    let check = |b: &Workbook| {
        let s = &b.sheets[1];
        let a = s.styles.at(50, 0);
        assert_eq!(
            (a.bold, a.italic, a.color),
            (Some(true), None, Some(0xFF0000))
        );
        assert_eq!(s.styles.at(99, 2).fill, Some(0xA2B8E1));
        assert_eq!(s.styles.at(100, 2).fill, None);
        assert!(s.styles.at(3, 3).is_empty());
        let e = s.styles.at(150, 5);
        assert_eq!(e.align, Some(HAlign::Center));
        assert_eq!(e.more.wrap, Some(true));
        assert_eq!(e.border[TOP].unwrap().style, LineStyle::Thin);
        assert_eq!(
            e.border[crate::style::BOTTOM].unwrap(),
            Line {
                style: LineStyle::Double,
                color: 0xFF0000
            }
        );
        // 列の書式の中の、書式のないセル
        assert!(s.styles.at(5, 4).is_empty());
        assert_eq!(s.styles.at(5, 5).align, Some(HAlign::Center));
        assert_eq!(s.styles.at(199, 9999).fill, Some(0xA2B8E1));
        assert_eq!(s.styles.at(199, 4).align, None);
        assert_eq!(s.row_heights.get(&199), Some(&2.0));
        assert_eq!(s.col_widths.get(&5), Some(&(12.5 - 5.0 / 8.0)));
        assert!(s.styles.layers().len() <= 6, "{:?}", s.styles.layers());
    };
    check(&l.book);
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    let (l, lost) = round(&ctx, &l.book);
    assert!(lost.is_empty(), "{lost:?}");
    check(&l.book);
}

#[test]
fn reports_what_is_not_read() {
    let mut b = Book::new("");
    b.sheet(
        "x",
        "<sheetViews><sheetView><pane xSplit=\"1\" ySplit=\"2\" topLeftCell=\"B3\" state=\"frozen\"/></sheetView></sheetViews>\
         <sheetData><row r=\"1\" hidden=\"1\"/></sheetData><autoFilter ref=\"A1:B2\"><filterColumn colId=\"0\"/></autoFilter>\
         <mergeCells><mergeCell ref=\"A1:B1\"/><mergeCell ref=\"A2:B2\"/></mergeCells><conditionalFormatting><cfRule/></conditionalFormatting>\
         <dataValidations><dataValidation/></dataValidations><hyperlinks><hyperlink ref=\"A1\"/></hyperlinks>",
    );
    b.links.push(("vbaProject".into(), "vbaProject.bin".into()));
    let (_, l) = b.open();
    assert!(l.macros);
    assert_eq!(l.book.sheets[1].frozen, (2, 1));
    let all = l.lost.join("\n");
    for w in ["マクロ", "条件付き書式の一部"] {
        assert!(all.contains(w), "{w}: {all}");
    }
    let s = &l.book.sheets[1];
    assert_eq!(s.merges.len(), 2);
    assert!(s.row_hidden(0) && !s.row_hidden(1));
}

/// 書式・結合・非表示・条件付き書式が、`.xlsx` と `.yys` の往復で変わらない。
#[test]
fn keeps_every_format() {
    let styles = format!(
        "<styleSheet {NS}><fonts><font><sz val=\"11\"/><color theme=\"1\"/><name val=\"A\"/></font>\
         <font><strike/><u val=\"doubleAccounting\"/><vertAlign val=\"subscript\"/><sz val=\"14.5\"/><color theme=\"1\"/><name val=\"メイリオ\"/></font></fonts>\
         <fills><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>\
         <fill><patternFill patternType=\"darkGrid\"><fgColor rgb=\"FF112233\"/><bgColor rgb=\"FF445566\"/></patternFill></fill>\
         <fill><gradientFill degree=\"45\"><stop position=\"0\"><color rgb=\"FFFFFFFF\"/></stop><stop position=\"1\"><color rgb=\"FF0000FF\"/></stop></gradientFill></fill>\
         <fill><gradientFill type=\"path\" left=\"0.5\" right=\"0.5\" top=\"0.25\" bottom=\"0.25\"><stop position=\"0\"><color rgb=\"FFFF0000\"/></stop><stop position=\"1\"><color rgb=\"FF00FF00\"/></stop></gradientFill></fill></fills>\
         <borders><border/><border diagonalUp=\"1\"><left style=\"hair\"/><right style=\"slantDashDot\"><color rgb=\"FF010203\"/></right><top style=\"mediumDashDotDot\"/><bottom style=\"dashDot\"/><diagonal style=\"medium\"><color rgb=\"FF00FF00\"/></diagonal></border></borders>\
         <cellStyleXfs><xf fontId=\"0\"><alignment vertical=\"center\"/></xf></cellStyleXfs>\
         <cellXfs><xf><alignment vertical=\"center\"/></xf><xf fontId=\"1\" fillId=\"2\"><alignment vertical=\"top\" horizontal=\"distributed\" indent=\"2\" textRotation=\"255\"/></xf>\
         <xf fillId=\"3\" borderId=\"1\"/><xf fillId=\"4\"><alignment horizontal=\"centerContinuous\" vertical=\"center\" shrinkToFit=\"1\"/><protection locked=\"0\" hidden=\"1\"/></xf></cellXfs>\
         <cellStyles><cellStyle xfId=\"0\" builtinId=\"0\"/></cellStyles>\
         <dxfs><dxf><font><b/><color rgb=\"FF9C0006\"/></font><fill><patternFill><bgColor rgb=\"FFFFC7CE\"/></patternFill></fill></dxf><dxf><border><horizontal style=\"thin\"/></border></dxf></dxfs>\
         <tableStyles count=\"1\"><tableStyle name=\"自分\" count=\"2\"><tableStyleElement type=\"wholeTable\" dxfId=\"1\"/><tableStyleElement type=\"firstRowStripe\" size=\"2\" dxfId=\"0\"/></tableStyle></tableStyles></styleSheet>"
    );
    let mut b = Book::new("");
    b.sheet(
        "書式",
        "<sheetPr><tabColor rgb=\"FFABCDEF\"/></sheetPr><sheetViews><sheetView showGridLines=\"0\"/></sheetViews>\
         <cols><col min=\"3\" max=\"4\" width=\"9\" hidden=\"1\" customWidth=\"1\"/></cols>\
         <sheetData><row r=\"1\"><c r=\"A1\" s=\"1\" t=\"inlineStr\"><is><r><rPr><b/><sz val=\"14.5\"/><rFont val=\"メイリオ\"/></rPr><t>太字</t></r><r><t>ふつう</t></r></is></c><c r=\"B1\" s=\"2\"/><c r=\"C1\" s=\"3\"/></row>\
         <row r=\"3\" hidden=\"1\"/><row r=\"4\" hidden=\"1\"/><row r=\"9\" hidden=\"1\"/></sheetData><autoFilter ref=\"A7:B9\"/>\
         <mergeCells><mergeCell ref=\"A6:B7\"/><mergeCell ref=\"B7:C8\"/></mergeCells>\
         <conditionalFormatting sqref=\"A1:A9 C2\"><cfRule type=\"expression\" dxfId=\"0\" priority=\"2\"><formula>A1&gt;1</formula></cfRule><cfRule type=\"duplicateValues\" dxfId=\"0\" priority=\"1\" stopIfTrue=\"1\"/></conditionalFormatting>\
         <conditionalFormatting sqref=\"D1:D9\"><cfRule type=\"dataBar\" priority=\"3\"><dataBar showValue=\"0\"><cfvo type=\"min\"/><cfvo type=\"max\"/><color rgb=\"FF638EC6\"/></dataBar><extLst><ext uri=\"{B025F937-C7B1-47D3-B67F-A62EFF666E3E}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:id>{A}</x14:id></ext></extLst></cfRule></conditionalFormatting>\
         <extLst><ext uri=\"{78C0D931-6437-407d-A8EE-F0AAD7539E65}\" xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"><x14:conditionalFormattings><x14:conditionalFormatting xmlns:xm=\"http://schemas.microsoft.com/office/excel/2006/main\"><x14:cfRule type=\"dataBar\" id=\"{A}\"><x14:dataBar minLength=\"0\" maxLength=\"100\" gradient=\"0\"><x14:cfvo type=\"autoMin\"/><x14:cfvo type=\"autoMax\"/></x14:dataBar></x14:cfRule><xm:sqref>D1:D9</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>",
    );
    b.linked("styles", "styles.xml", &styles);
    let (ctx, l) = b.open();
    let first = l.book.clone();
    let check = |b: &Workbook, what: &str| {
        let s = &b.sheets[1];
        let old = &first.sheets[1];
        for c in 0..3 {
            assert_eq!(s.styles.at(0, c), old.styles.at(0, c), "{what} {c}");
        }
        assert_eq!(s.merges, old.merges, "{what}");
        assert_eq!(s.hidden_cols, old.hidden_cols, "{what}");
        assert_eq!(s.col_widths, old.col_widths, "{what}");
        assert_eq!(s.rich, old.rich, "{what}");
        assert_eq!((s.no_grid, s.tab), (true, Some(0xABCDEF)), "{what}");
        let conds = |s: &crate::Sheet| format!("{:?}", s.conds);
        assert_eq!(conds(s), conds(old), "{what}");
        assert_eq!(b.table_looks, first.table_looks, "{what}");
        assert!(
            (0..12).all(|r| s.row_hidden(r) == old.row_hidden(r)),
            "{what}"
        );
    };
    let s = &l.book.sheets[1];
    let a = s.styles.at(0, 0);
    assert_eq!(a.align, Some(HAlign::Distributed));
    assert_eq!(a.more.size, Some(14.5));
    assert_eq!(a.more.font.as_deref(), Some("メイリオ"));
    assert_eq!(a.more.valign, Some(crate::style::VAlign::Top));
    assert_eq!((a.more.indent, a.more.rotation), (Some(2), Some(255)));
    assert_eq!(s.styles.at(0, 2).more.valign, None);
    // 重なる結合は先のものだけ
    assert_eq!(s.merges.len(), 1);
    assert!(s.hidden_rows.contains(2) && s.filtered_rows.contains(8));
    assert_eq!(s.conds.len(), 3);
    // 値を隠す設定は、拡張の側になくても残る
    assert!(matches!(&s.conds[2].kind, crate::cond::Kind::Bar(b) if !b.show_value && !b.gradient));
    assert!(matches!(s.conds[0].kind, crate::cond::Kind::Duplicate));
    assert_eq!(s.conds[0].style.fill, Some(0xFFC7CE));
    // 途中の、書式のない文字は標準の大きさとフォントになる
    let plain = s.rich[&(0, 0)].runs[1].1.as_ref().unwrap();
    assert!(plain.more.size.is_some() && plain.more.font.is_some());
    let run = s.rich[&(0, 0)].runs[0].1.as_ref().unwrap();
    // セルの書式と同じ大きさ・フォントは持たない
    assert_eq!((run.more.size, run.more.font.is_none()), (None, true));
    check(&l.book, "読んだまま");
    let (l2, lost) = round(&ctx, &l.book);
    assert!(lost.is_empty(), "{lost:?}");
    let book = l2.book;
    // 絞り込みで隠れた行と、自分で隠した行の別も残る
    assert!(book.sheets[1].filtered_rows.contains(8));
    check(&book, "xlsx");
    let path = std::env::temp_dir().join(format!("yysheet-format-{}.yys", std::process::id()));
    let mut d = crate::Document::with_book(ctx.clone(), book);
    crate::yys::save(&mut d, &path, &mut |_, _| true).unwrap();
    drop(d);
    let d = crate::yys::open(ctx, &path).unwrap();
    check(&d.book, "yys");
    assert_eq!(
        d.book.sheets[1].filtered_rows,
        first.sheets[1].filtered_rows
    );
    drop(d);
    let _ = std::fs::remove_file(path);
}

/// 多いセルは表（列のチャンク）になり、見出し・離れたセル・共有式・空の行を保つ。
#[test]
fn big_sheets_become_tables() {
    let ctx = Context::for_tests();
    let mut b = Workbook::default();
    let n = 30_000u64;
    {
        let s = &mut b.sheets[0];
        let cells = Arc::make_mut(&mut s.cells);
        for (c, h) in ["番号", "名前", "量"].iter().enumerate() {
            cells.insert((0, c as u32), Value::text(h));
        }
        for r in 1..=n {
            cells.insert((r, 0), Value::Number(r as f64));
            if r % 3 != 0 {
                cells.insert((r, 1), Value::text(&format!("品 {}", r % 7)));
            }
            if !(5000..20_000).contains(&r) {
                cells.insert((r, 2), Value::Number(r as f64 / 4.0));
            }
        }
        cells.insert((n + 5, 0), "下".into());
        cells.insert((3, 700), "右".into());
        s.formulas.add_shared(crate::shared::Shared {
            col: 3,
            r0: 1,
            r1: n,
            formula: Formula::parse("=A2*2").unwrap(),
            results: None,
        });
    }
    crate::formula::recalc(&mut b, &ctx);
    let (l, lost) = round(&ctx, &b);
    assert!(lost.is_empty(), "{lost:?}");
    let check = |b: &Workbook| {
        let s = &b.sheets[0];
        assert!(s.table.header);
        assert_eq!((s.table.rows, s.table.cols()), (n + 5, 3));
        let v = |r, c| at(&ctx, b, 0, r, c);
        assert_eq!(v(0, 1), "名前".into());
        assert_eq!(v(1, 0), 1.0.into());
        assert_eq!(v(3, 1), Value::Empty);
        assert_eq!(v(4, 1), "品 4".into());
        assert_eq!(v(4999, 2), 1249.75.into());
        assert_eq!(v(10_000, 2), Value::Empty);
        assert_eq!(v(n, 2), 7500.0.into());
        assert_eq!(v(n + 5, 0), "下".into());
        assert_eq!(v(3, 700), "右".into());
        assert_eq!(v(n, 3), (n as f64 * 2.0).into());
        assert_eq!(s.formulas.shared.len(), 1);
    };
    check(&l.book);
    // 表の形から書いても同じ
    let (l, _) = round(&ctx, &l.book);
    check(&l.book);
}

#[test]
fn writes_what_excel_accepts() {
    let ctx = Context::for_tests();
    let mut b = Workbook::default();
    b.sheets[0].name = "a/b:とても長いシートの名前とても長いシートの名前とても長い".into();
    b.sheets.push(crate::Sheet::new(
        "A_B:とても長いシートの名前とても長いシートの名前とても長い",
    ));
    let s = &mut b.sheets[1];
    s.set(&ctx, 0, 0, "<&>\"\u{1}_x0041_ ".into()).unwrap();
    s.set(&ctx, 0, 1, Value::text(&"あ".repeat(40_000)))
        .unwrap();
    s.set(&ctx, 0, 2, Value::Number(f64::INFINITY)).unwrap();
    s.set_formula(
        &ctx,
        1,
        0,
        "='a/b:とても長いシートの名前とても長いシートの名前とても長い'!A1+1",
    )
    .unwrap();
    s.set_formula(&ctx, 1, 1, "=CBL.LOW-VALUE()").unwrap();
    s.set_formula(&ctx, 1, 2, "=SORT(A1:A1)").unwrap();
    crate::formula::recalc(&mut b, &ctx);
    let (l, lost) = round(&ctx, &b);
    let names: Vec<&str> = l.book.sheets.iter().map(|s| &*s.name).collect();
    assert!(names.iter().all(|n| n.chars().count() <= 31), "{names:?}");
    assert_ne!(names[0], names[1]);
    assert_eq!(at(&ctx, &l.book, 1, 0, 0), "<&>\"\u{1}_x0041_ ".into());
    assert_eq!(at(&ctx, &l.book, 1, 0, 2), Value::Error(CellError::Num));
    assert_eq!(text_of(&l.book, 1, 1, 0), format!("={}!A1+1", names[0]));
    assert_eq!(text_of(&l.book, 1, 1, 1), "");
    assert_eq!(at(&ctx, &l.book, 1, 1, 1), Value::Error(CellError::Value));
    assert_eq!(text_of(&l.book, 1, 1, 2), "=SORT(A1:A1)");
    let lost = lost.join("\n");
    for w in ["シートの名前", "32,767", "CBL."] {
        assert!(lost.contains(w), "{w}: {lost}");
    }
}

#[test]
fn refuses_sheets_larger_than_excel_and_keeps_the_old_file() {
    let ctx = Context::for_tests();
    let mut b = Workbook::default();
    b.sheets[0].set(&ctx, 1_048_576, 0, 1.0.into()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.xlsx");
    std::fs::write(&p, "old").unwrap();
    let e = save(&ctx, &b, 0, &p, &mut |_, _| true).unwrap_err();
    assert!(e.to_string().contains("1,048,576"), "{e}");
    // 中止しても元のファイルは残る
    let e = save(&ctx, &Workbook::default(), 0, &p, &mut |_, _| false);
    let mut one = Workbook::default();
    one.sheets[0].set(&ctx, 0, 0, 1.0.into()).unwrap();
    let e2 = save(&ctx, &one, 0, &p, &mut |_, _| false).unwrap_err();
    assert_eq!(e2.kind(), std::io::ErrorKind::Interrupted);
    if e.is_err() {
        assert_eq!(std::fs::read(&p).unwrap(), b"old");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

const CHART: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><c:chart>
<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr b="1"/><a:t>売上</a:t></a:r><a:r><a:t>と率</a:t></a:r></a:p></c:rich></c:tx></c:title>
<c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="stacked"/>
<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>売上</c:v></c:pt></c:strCache></c:strRef></c:tx>
<c:spPr><a:solidFill><a:schemeClr val="accent2"><a:lumMod val="50000"/></a:schemeClr></a:solidFill><a:ln><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill></a:ln></c:spPr>
<c:cat><c:strRef><c:f>Sheet1!$A$2:$A$3</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Sheet1!$B$2:$B$3</c:f></c:numRef></c:val></c:ser>
<c:axId val="1"/><c:axId val="2"/></c:barChart>
<c:lineChart><c:grouping val="standard"/><c:ser><c:idx val="1"/><c:order val="1"/><c:tx><c:v>率</c:v></c:tx><c:marker><c:symbol val="none"/></c:marker>
<c:val><c:numRef><c:f>[1]他!$C$2:$C$4</c:f><c:numCache><c:formatCode>0%</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>0.5</c:v></c:pt><c:pt idx="2"><c:v>0.7</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>
<c:marker val="1"/><c:axId val="3"/><c:axId val="4"/></c:lineChart>
<c:catAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:title><c:tx><c:rich><a:p><a:r><a:t>月</a:t></a:r></a:p></c:rich></c:tx></c:title></c:catAx>
<c:valAx><c:axId val="2"/><c:axPos val="l"/></c:valAx><c:valAx><c:axId val="4"/><c:crosses val="max"/></c:valAx></c:plotArea>
<c:legend><c:legendPos val="b"/></c:legend></c:chart>
<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#;

fn chart_book() -> Book {
    let mut b = Book::new("");
    b.parts[0].1 = format!(
        "<worksheet {NS}><sheetData><row r=\"1\"><c r=\"B1\" t=\"inlineStr\"><is><t>売上</t></is></c></row>\
         <row r=\"2\"><c r=\"A2\" t=\"inlineStr\"><is><t>4月</t></is></c><c r=\"B2\"><v>10</v></c></row>\
         <row r=\"3\"><c r=\"A3\" t=\"inlineStr\"><is><t>5月</t></is></c><c r=\"B3\"><v>20</v></c></row></sheetData><drawing r:id=\"rId1\"/></worksheet>"
    );
    b.part("xl/worksheets/_rels/sheet1.xml.rels", &format!("<Relationships><Relationship Id=\"rId1\" Type=\"{REL}/drawing\" Target=\"/xl/drawings/drawing1.xml\"/></Relationships>"));
    b.part("xl/drawings/_rels/drawing1.xml.rels", &format!("<Relationships><Relationship Id=\"rId7\" Type=\"{REL}/chart\" Target=\"../charts/chart1.xml\"/></Relationships>"));
    b.part("xl/drawings/drawing1.xml", "<xdr:wsDr xmlns:xdr=\"x\" xmlns:a=\"a\" xmlns:c=\"c\" xmlns:r=\"r\"><xdr:twoCellAnchor><xdr:from><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>119063</xdr:rowOff></xdr:from><xdr:to><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>15</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id=\"2\" name=\"売上の図\"/></xdr:nvGraphicFramePr><a:graphic><a:graphicData><c:chart r:id=\"rId7\"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor><xdr:twoCellAnchor><xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"3\" name=\"p\"/></xdr:nvPicPr></xdr:pic></xdr:twoCellAnchor></xdr:wsDr>");
    b.part("xl/charts/chart1.xml", CHART);
    b
}

#[test]
fn reads_and_keeps_charts() {
    let (ctx, l) = chart_book().open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    // 中身のない画像も、枠として残る
    assert_eq!(l.book.sheets[0].shapes.len(), 1);
    let c = l.book.sheets[0].charts[0].clone();
    assert_eq!((c.kind, c.stacking), (ChartKind::Column, Stacking::Stacked));
    assert_eq!(
        (&*c.title, &*c.x_title, &*c.y_title),
        ("売上と率", "月", "")
    );
    assert_eq!((c.legend, &*c.name), (Legend::Bottom, "売上の図"));
    assert_eq!((c.from.row, c.from.col), (1, 3));
    assert!((c.from.y - 0.5).abs() < 1e-4);
    assert_eq!(c.series[0].color, Some(0x843C0B));
    let p = points(&l.book, &ctx, 0, &c.series[0]);
    assert_eq!((p.name.as_str(), p.cats.len()), ("売上", 2));
    assert_eq!(p.vals, [Some(10.0), Some(20.0)]);
    let s = &c.series[1];
    assert_eq!(
        (s.kind, s.secondary, s.markers),
        (Some(ChartKind::Line), true, false)
    );
    assert!(matches!(&s.name, SeriesName::Text(t) if &**t == "率"));
    // ほかのブックの値は、保存されていた点
    assert_eq!(
        points(&l.book, &ctx, 0, s).vals,
        [Some(0.5), None, Some(0.7)]
    );
    // 行を挿入して保存すると、元の XML の参照だけが動く
    let mut d = Document::with_book(ctx.clone(), l.book);
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(1, 3)))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.xlsx");
    save(&ctx, &d.book, 0, &path, &mut |_, _| true).unwrap();
    let x = part(&path, "xl/charts/chart1.xml");
    assert!(x.contains("<c:f>Sheet1!$B$5:$B$6</c:f>"), "{x}");
    assert!(x.contains("<c:f>[1]他!$C$2:$C$4</c:f>"), "{x}");
    assert!(x.contains("<a:rPr b=\"1\"/>") && !x.contains("externalData"));
    let l = open(&ctx, &path, &mut |_, _| true).unwrap();
    let c = &l.book.sheets[0].charts[0];
    assert_eq!(c.from.row, 4);
    assert_eq!(
        points(&l.book, &ctx, 0, &c.series[0]).vals,
        [Some(10.0), Some(20.0)]
    );
}

#[test]
fn writes_every_chart_kind() {
    let (ctx, l) = chart_book().open();
    let mut b = l.book;
    let area = yy_formula::Area {
        r1: 2,
        c1: 1,
        ..yy_formula::Area::cell(0, 0)
    };
    let mut charts = Vec::new();
    for k in ChartKind::ALL {
        if matches!(k, ChartKind::Stock | ChartKind::Surface) {
            // 列が足りない（株価・等高線は stock_surface_and_split_pies で確かめる）
            assert!(from_selection(&b, &ctx, 0, area, k).is_err());
            continue;
        }
        let mut c = from_selection(&b, &ctx, 0, area, k).unwrap();
        c.x_title = "横 <軸>".into();
        charts.push(c);
    }
    // 読んだグラフを作り直す（元の XML を捨てる）
    let mut combo = (*b.sheets[0].charts)[0].clone();
    combo.raw = None;
    combo.z = 100;
    charts.push(combo);
    b.sheets[0].charts = Arc::new(charts);
    let (l, lost) = round(&ctx, &b);
    assert!(lost.is_empty() && l.lost.is_empty(), "{:?}", l.lost);
    for (old, new) in b.sheets[0]
        .charts
        .iter()
        .zip(l.book.sheets[0].charts.iter())
    {
        assert_eq!(
            (old.kind, old.stacking, old.legend),
            (new.kind, new.stacking, new.legend)
        );
        assert_eq!((&old.title, old.auto_title), (&new.title, new.auto_title));
        if !old.kind.is_round()
            && !matches!(
                old.kind,
                ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Map
            )
        {
            assert_eq!(old.x_title, new.x_title);
        }
        assert_eq!(old.series.len(), new.series.len());
        for (a, b) in old.series.iter().zip(&new.series) {
            assert_eq!(a.vals.text, b.vals.text);
            assert_eq!(
                (a.kind, a.secondary, a.color, a.markers, a.lines),
                (b.kind, b.secondary, b.color, b.markers, b.lines)
            );
        }
    }
}

#[test]
fn malformed_files_are_errors() {
    let row = |s: &str| Book::new(s).try_open().map(|_| ()).unwrap_err().to_string();
    for s in [
        "<row r=\"0\"/>",
        "<row r=\"2\"/><row r=\"1\"/>",
        "<row r=\"1048577\"/>",
        "<row r=\"1\"><c r=\"XFE1\"/></row>",
        "<row r=\"1\"><c r=\"B1\"/><c r=\"A1\"/></row>",
        "<row r=\"1\"><c r=\"A2\"/></row>",
        "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>5</v></c></row>",
        "<row r=\"1\"><c>",
    ] {
        assert!(
            row(s).contains("壊れ") || row(s).contains("正しく"),
            "{s}: {}",
            row(s)
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_tests();
    let p = dir.path().join("x.xlsx");
    for (bytes, want) in [
        (&b""[..], "ではない"),
        (b"PK\x03\x04", "ではない"),
        (b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1", "壊れて"),
    ] {
        std::fs::write(&p, bytes).unwrap();
        let e = open(&ctx, &p, &mut |_, _| true).unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
}

/// 部品の XML を 1 か所ずつ壊しても、パニックせず、エラーか読めた結果になる。
#[test]
fn damaged_parts_do_not_panic() {
    let mut base = shape_book();
    base.strings("<si><t>a</t></si>");
    base.sheet(
        "二",
        "<cols><col min=\"1\" max=\"3\" width=\"9\" style=\"1\"/></cols><sheetData><row r=\"1\" ht=\"30\"><c r=\"A1\" s=\"1\"><f t=\"shared\" ref=\"A1:A2\" si=\"0\">B1+1</f><v>1</v></c><c r=\"B1\" t=\"s\"><v>0</v></c></row>\
         <row r=\"2\"><c r=\"A2\"><f t=\"shared\" si=\"0\"/><v>1</v></c><c r=\"C2\"><f t=\"array\" ref=\"C2:D3\">A1:B2</f><v>1</v></c></row></sheetData>",
    );
    let ctx = Context::for_tests();
    let mut seed = 12345u64;
    let mut ok = 0;
    for round in 0..600 {
        let i = round % base.parts.len();
        let keep = base.parts[i].1.clone();
        let mut b = keep.clone().into_bytes();
        for _ in 0..1 + round % 3 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(99);
            let at = (seed >> 33) as usize % b.len();
            match seed >> 20 & 3 {
                0 => b[at] = b"0123456789<>/\"&;= A"[(seed >> 40) as usize % 19],
                1 => {
                    b.remove(at);
                }
                2 => b.insert(at, b'9'),
                _ => b.truncate(at.max(1)),
            }
        }
        base.parts[i].1 = String::from_utf8_lossy(&b).into_owned();
        let p = base.write();
        if let Ok(l) = open(&ctx, &p, &mut |_, _| true) {
            ok += 1;
            // 読めたものは、描けて書ける
            for (k, s) in l.book.sheets.iter().enumerate() {
                for c in s.charts.iter() {
                    c.series.iter().for_each(|x| {
                        points(&l.book, &ctx, k, x);
                    });
                }
                for o in s.shapes.iter() {
                    crate::shape::layout(o, (300.0, 200.0), 1.0);
                }
            }
            let _ = save(
                &ctx,
                &l.book,
                0,
                &p.with_file_name("o.xlsx"),
                &mut |_, _| true,
            );
        }
        base.parts[i].1 = keep;
    }
    assert!(ok > 50, "{ok}");
}

#[test]
fn whole_rows_and_columns_keep_their_styles() {
    let ctx = Context::for_tests();
    let mut b = Workbook::default();
    let fill = |rect, c| Layer {
        rect,
        clear: false,
        style: Style {
            fill: Some(c),
            ..Style::default()
        },
    };
    let s = &mut b.sheets[0];
    s.styles = crate::style::Styles::from_layers(vec![
        fill(Rect::new(0, 1, u64::MAX, 2), 1),
        fill(Rect::new(3, 0, 4, u32::MAX), 2),
        fill(Rect::new(2, 0, 6, 3), 3),
        Layer {
            rect: Rect::new(5, 1, 5, 1),
            clear: true,
            style: Style::default(),
        },
        fill(Rect::new(10, 5, u64::MAX, 5), 4),
    ]);
    s.set(&ctx, 5, 1, 1.0.into()).unwrap();
    s.set(&ctx, 8, 2, 1.0.into()).unwrap();
    let (l, lost) = round(&ctx, &b);
    assert!(lost.is_empty(), "{lost:?}");
    for r in (0..14).chain([900_000]) {
        for c in (0..8).chain([16_000]) {
            assert_eq!(
                b.sheets[0].styles.at(r, c),
                l.book.sheets[0].styles.at(r, c),
                "{r},{c}"
            );
        }
    }
}

/// テーブル・ほかのブックの値・3 次元の参照を持つブック（部品の形は Excel が書いたもの）。
fn linked_book() -> Book {
    let line = "表1[[#This Row],[単価]]*表1[[#This Row],[数量]]";
    let mut b = Book::new(&format!(
        r#"<row r="1"><c r="A1"><v>5</v></c></row>
<row r="3"><c r="B3" t="str"><v>品名</v></c><c r="C3" t="str"><v>単価</v></c><c r="D3" t="str"><v>数量</v></c><c r="E3" t="str"><v>金額</v></c></row>
<row r="4"><c r="B4" t="str"><v>りんご</v></c><c r="C4"><v>100</v></c><c r="D4"><v>3</v></c><c r="E4"><f>{line}</f><v>300</v></c></row>
<row r="5"><c r="B5" t="str"><v>みかん</v></c><c r="C5"><v>50</v></c><c r="D5"><v>10</v></c><c r="E5"><f>{line}</f><v>500</v></c></row>
<row r="6"><c r="B6" t="str"><v>もも</v></c><c r="C6"><v>300</v></c><c r="D6"><v>2</v></c><c r="E6"><f>{line}</f><v>600</v></c></row>
<row r="7"><c r="B7" t="str"><v>集計</v></c><c r="E7"><f>SUBTOTAL(109,表1[金額])</f><v>1400</v></c></row>"#
    ));
    b.parts[0].1 = b.parts[0].1.replace(
        "</worksheet>",
        r#"<tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#,
    );
    b.sheet(
        "Sheet2",
        r#"<sheetData><row r="1"><c r="A1"><v>21</v></c><c r="B1"><f>SUM(表1[金額])</f><v>1400</v></c></row>
<row r="2"><c r="B2"><f>SUM(Sheet1:Sheet2!A1)</f><v>26</v></c></row>
<row r="3"><c r="B3"><f>SUM('[1]売上 1'!A1:A3)*[1]!率</f><v>750</v></c></row>
<row r="4"><c r="B4"><f>SUM(表1[])</f><v>1865</v></c></row>
<row r="5"><c r="B5"><f>SUM([1]!範囲)</f><v>300</v></c></row>
<row r="6"><c r="B6"><f>'[1]売上 1'!B1</f><v>k1</v></c></row></sheetData>"#,
    );
    let rel = |id: &str, kind: &str, rest: &str| {
        format!(
            r#"<Relationships><Relationship Id="{id}" Type="{REL}/{kind}" {rest}/></Relationships>"#
        )
    };
    b.part(
        "xl/worksheets/_rels/sheet1.xml.rels",
        &rel("rId1", "table", r#"Target="../tables/table1.xml""#),
    );
    b.part(
        "xl/tables/table1.xml",
        &format!(
            r#"<table {NS} id="1" name="表1" displayName="表1" ref="B3:E7" totalsRowCount="1"><autoFilter ref="B3:E6"/><tableColumns count="4"><tableColumn id="1" name="品名" totalsRowLabel="集計"/><tableColumn id="2" name="単価"/><tableColumn id="3" name="数量"/><tableColumn id="4" name="金額" totalsRowFunction="sum"><calculatedColumnFormula>{line}</calculatedColumnFormula></tableColumn></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
        ),
    );
    b.linked(
        "externalLink",
        "externalLinks/externalLink1.xml",
        &format!(
            r##"<externalLink {NS}><externalBook r:id="rId9"><sheetNames><sheetName val="売上 1"/></sheetNames><definedNames><definedName name="範囲" refersTo="='売上 1'!$A$1:$A$2"/><definedName name="率" refersTo="#REF!"/></definedNames><sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1"><v>100</v></cell><cell r="B1" t="str"><v>k1</v></cell></row><row r="2"><cell r="A2"><v>200</v></cell></row><row r="3"><cell r="A3" t="b"><v>1</v></cell></row></sheetData></sheetDataSet></externalBook></externalLink>"##
        ),
    );
    b.part(
        "xl/externalLinks/_rels/externalLink1.xml.rels",
        &rel(
            "rId9",
            "externalLinkPath",
            r#"Target="file:///C:\x\Book%202.xlsx" TargetMode="External""#,
        ),
    );
    // シート 2 枚の次の関連
    b.after = r#"<externalReferences><externalReference r:id="rId3"/></externalReferences>"#.into();
    b
}

#[test]
fn tables_external_books_and_sheet_ranges_round_trip() {
    let (ctx, l) = linked_book().open();
    assert!(l.lost.is_empty(), "{:?}", l.lost);
    // 値を持たない名前（率）を使う式だけは計算できない
    assert_eq!(l.kept, 1);
    let check = |b: &Workbook| {
        assert_eq!(text_of(b, 0, 3, 4), "=表1[@単価]*表1[@数量]");
        assert_eq!(text_of(b, 1, 1, 1), "=SUM(Sheet1:Sheet2!A1)");
        assert_eq!(
            text_of(b, 1, 2, 1),
            "=SUM('[Book 2.xlsx]売上 1'!A1:A3)*'[Book 2.xlsx]'!率"
        );
        assert_eq!(text_of(b, 1, 3, 1), "=SUM(表1)");
        assert_eq!(text_of(b, 1, 4, 1), "=SUM('[Book 2.xlsx]'!範囲)");
        assert_eq!(&*b.links[0].target, "file:///C:\\x\\Book%202.xlsx");
        let t = &b.sheets[0].tables[0];
        assert_eq!((t.table.r0, t.table.c0, t.table.r1), (2, 1, 6));
        assert!(t.table.totals && t.filter);
        assert_eq!(t.info[3].total.as_deref(), Some("sum"));
        assert_eq!(
            &*t.info[3].formula.as_ref().unwrap().text,
            "=表1[@単価]*表1[@数量]"
        );
    };
    check(&l.book);
    let mut b = l.book;
    b.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
    crate::formula::recalc(&mut b, &ctx);
    let values = |b: &Workbook| -> Vec<Value> { (0..6).map(|r| at(&ctx, b, 1, r, 1)).collect() };
    let want: Vec<Value> = vec![
        1400.0.into(),
        26.0.into(),
        750.0.into(),
        1865.0.into(),
        300.0.into(),
        "k1".into(),
    ];
    assert_eq!(values(&b), want);
    let (l, lost) = round(&ctx, &b);
    assert!(
        lost.is_empty() && l.lost.is_empty(),
        "{lost:?} {:?}",
        l.lost
    );
    check(&l.book);
    assert_eq!(values(&l.book), want);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.xlsx");
    save(&ctx, &b, 0, &p, &mut |_, _| true).unwrap();
    let x = part(&p, "xl/tables/table1.xml");
    for want in [
        r#"ref="B3:E7" totalsRowCount="1"><autoFilter ref="B3:E6"/>"#,
        r#"name="品名" totalsRowLabel="集計"/>"#,
        r#"totalsRowFunction="sum"><calculatedColumnFormula>表1[[#This Row],[単価]]*表1[[#This Row],[数量]]<"#,
    ] {
        assert!(x.contains(want), "{want}\n{x}");
    }
    let x = part(&p, "xl/worksheets/sheet2.xml");
    for want in ["SUM(表1[])", "'[1]売上 1'!B1", "SUM([1]!範囲)", "[1]!率"] {
        assert!(x.replace("&apos;", "'").contains(want), "{want}\n{x}");
    }
    // yysheet の形式でも残る
    let p = dir.path().join("t.yys");
    let mut d = Document::with_book(ctx.clone(), b);
    crate::yys::save(&mut d, &p, &mut |_, _| true).unwrap();
    let d = crate::yys::open(ctx.clone(), &p).unwrap();
    check(&d.book);
    assert_eq!(values(&d.book), want);
}

#[test]
fn table_references_follow_edits() {
    let (ctx, l) = linked_book().open();
    let mut d = Document::with_book(ctx.clone(), l.book);
    let total = |d: &Document| at(&ctx, &d.book, 1, 0, 1);
    let t = |d: &Document| d.book.sheets[0].tables[0].table.clone();
    d.edit(|b, ctx| b.sheets[0].set(ctx, 3, 3, 4.0.into()))
        .unwrap();
    assert_eq!(total(&d), 1500.0.into());
    // 見出しを変えると、列の名前と式も変わる。重なる名前・空・数値は直してセルに書く
    d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 4, "合計 [円]".into()))
        .unwrap();
    assert_eq!(text_of(&d.book, 1, 0, 1), "=SUM(表1[合計 '[円']])");
    assert_eq!(total(&d), 1500.0.into());
    d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 2, "数量".into()))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 2, 2), "数量2".into());
    assert_eq!(text_of(&d.book, 0, 4, 4), "=表1[@数量2]*表1[@数量]");
    d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 2, Value::Empty))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 2, 2), "数量2".into());
    d.edit(|b, ctx| b.sheets[0].set(ctx, 2, 2, 2026.0.into()))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 2, 2), "2026".into());
    // 行・列の挿入と削除
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(4, 2)))
        .unwrap();
    assert_eq!((t(&d).r0, t(&d).r1), (2, 8));
    d.edit(|b, ctx| b.sheets[0].set(ctx, 4, 4, 1000.0.into()))
        .unwrap();
    assert_eq!(total(&d), 2500.0.into());
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteRows(3, 2)))
        .unwrap();
    assert_eq!(total(&d), 1100.0.into());
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertCols(2, 1)))
        .unwrap();
    assert_eq!(at(&ctx, &d.book, 0, 2, 2), "列1".into());
    assert_eq!(total(&d), 1100.0.into());
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteCols(5, 1)))
        .unwrap();
    assert_eq!(t(&d).columns.len(), 4);
    assert_eq!(total(&d), Value::Error(CellError::Ref));
    assert!(d.undo());
    assert_eq!(total(&d), 1100.0.into());
    // テーブルの中では、テーブルの名前を省いて書ける
    d.edit(|b, ctx| {
        b.sheets[0]
            .set_formula(ctx, 4, 2, "=[@数量]*2")
            .map_err(std::io::Error::other)
    })
    .unwrap();
    assert_eq!(text_of(&d.book, 0, 4, 2), "=表1[@数量]*2");
    // なくなったテーブルを使う式は、`#REF!` として保存する
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteRows(0, 20)))
        .unwrap();
    assert!(d.book.sheets[0].tables.is_empty());
    let (l, _) = round(&ctx, &d.book);
    assert_eq!(text_of(&l.book, 1, 0, 1), "=SUM(#REF!)");
}

#[test]
fn malformed_tables_and_links_do_not_fail() {
    for (part, from, to) in [
        ("table1", "ref=\"B3:E7\"", "ref=\"B3\""),
        ("table1", "ref=\"B3:E7\"", "ref=\"A1:XFD1048577\""),
        ("table1", "count=\"4\"", "count=\"x\""),
        ("table1", "ref=\"B3:E7\"", "ref=\"B3:E3\""),
        ("table1", "name=\"単価\"", "name=\"品名\""),
        ("table1.xml", "</table>", ""),
        ("externalLink1.xml", "sheetId=\"0\"", "sheetId=\"99\""),
        ("externalLink1.xml", "r=\"A1\"", "r=\"ZZZ0\""),
        ("externalLink1.xml", "externalBook", "ddeLink"),
        ("externalLink1.xml.rels", "rId9", "rId8"),
        ("sheet2.xml", "Sheet1:Sheet2!", "Sheet1:Sheet9!"),
        ("sheet2.xml", "[1]", "[7]"),
        ("sheet2.xml", "表1[]", "表1[[#Foo],[x]"),
    ] {
        let mut b = linked_book();
        for p in b.parts.iter_mut().filter(|p| p.0.contains(part)) {
            p.1 = p.1.replace(from, to);
        }
        let Ok((ctx, l)) = b.try_open() else { continue };
        let mut book = l.book;
        book.sheets.iter_mut().for_each(|s| s.formulas.touch_all());
        book.sheets[0].formulas.touch_all();
        crate::formula::recalc(&mut book, &ctx);
        let (l, _) = round(&ctx, &book);
        assert_eq!(l.book.sheets.len(), 2, "{part} {to}");
    }
}

#[test]
fn deleting_every_table_row_keeps_a_blank_one() {
    let (ctx, l) = linked_book().open();
    let start = l.book;
    let edit = |at: u64, n: u64| {
        let mut d = Document::with_book(ctx.clone(), start.clone());
        d.edit(|b, ctx| {
            b.sheets[0].set(ctx, 3, 8, "横".into())?;
            b.sheets[0].set(ctx, 10, 1, "下".into())
        })
        .unwrap();
        d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::DeleteRows(at, n)))
            .unwrap();
        d
    };
    let t = |d: &Document| {
        let t = &d.book.sheets[0].tables[0].table;
        (t.r0, t.r1, t.header, t.totals)
    };
    let before = {
        let t = &start.sheets[0].tables[0].table;
        (t.r0, t.r1, t.header, t.totals)
    };
    assert_eq!(before, (2, 6, true, true));
    // データの行だけ: 空の行と集計行が残る（Excel と同じ）
    let d = edit(3, 3);
    assert_eq!(t(&d), (2, 4, true, true));
    assert_eq!(at(&ctx, &d.book, 1, 0, 1), 0.0.into());
    assert_eq!(at(&ctx, &d.book, 0, 3, 8), Value::Empty);
    assert_eq!(at(&ctx, &d.book, 0, 3, 1), Value::Empty);
    assert_eq!(at(&ctx, &d.book, 0, 8, 1), "下".into());
    // 集計行も: 空の行だけが残る
    let d = edit(3, 4);
    assert_eq!(t(&d), (2, 3, true, false));
    assert_eq!(at(&ctx, &d.book, 0, 7, 1), "下".into());
    // 一部だけなら、ふつうに消える
    let d = edit(4, 6);
    assert_eq!(t(&d), (2, 3, true, false));
    assert_eq!(at(&ctx, &d.book, 0, 4, 1), "下".into());
    let mut d = edit(3, 3);
    assert!(d.undo());
    assert_eq!(t(&d), before);
}

#[test]
fn linked_books_keep_their_values_in_excel() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("l.xlsx");
    let write = |b: &Workbook, ctx: &Context| {
        save(ctx, b, 0, &p, &mut |_, _| true).unwrap();
        (
            part(&p, "xl/workbook.xml"),
            part(&p, "xl/worksheets/sheet1.xml"),
        )
    };
    // ほかのブックを使うときは、全体の計算し直しを頼まない
    let (ctx, l) = linked_book().open();
    let mut book = l.book;
    let (w, _) = write(&book, &ctx);
    assert!(w.contains("calcFeatures") && !w.contains("fullCalcOnLoad"));
    // 計算できない関数・値として書けないエラーは、その式だけ計算してもらう
    for (r, f) in [(20, "=FOO(1)"), (21, "=FILTER(A1:A2,A1:A2>1E9)")] {
        book.sheets[0].set_formula(&ctx, r, 0, f).unwrap();
    }
    book.sheets[0]
        .set_formula(&ctx, 22, 0, "=INDIRECT(\"A1:A2\")&\"x\"")
        .unwrap();
    crate::formula::recalc(&mut book, &ctx);
    let (w, x) = write(&book, &ctx);
    assert!(!w.contains("fullCalcOnLoad"));
    assert!(x.contains("ref=\"A21\" ca=\"1\">FOO(1)</f>"), "{x}");
    assert!(x.contains("aca=\"1\" ref=\"A22\" ca=\"1\">"), "{x}");
    assert!(x.contains("aca=\"1\" ref=\"A23:A24\" ca=\"1\">"), "{x}");
    // スピルした先の文字列は、共有文字列にしない
    assert!(x.contains("<c r=\"A24\" t=\"str\">"), "{x}");
    // 計算のたびに変わる式には印を付ける（共有式にも）
    let mut s = crate::Sheet::new("S");
    s.set_formula(&ctx, 0, 1, "=TODAY()+1").unwrap();
    s.set_formula(&ctx, 0, 2, "=ABS(A1)").unwrap();
    s.set_formula(&ctx, 0, 3, "=OFFSET(A1,0,0)").unwrap();
    s.fill_down(&ctx, 0, 40, 3, 3).unwrap();
    let mut book = Workbook {
        sheets: vec![s],
        ..Workbook::default()
    };
    crate::formula::recalc(&mut book, &ctx);
    let (w, x) = write(&book, &ctx);
    assert!(w.contains("fullCalcOnLoad"));
    assert!(x.contains("<f ca=\"1\">TODAY()+1</f>") && x.contains("<f>ABS(A1)</f>"));
    assert_eq!(x.matches(" ca=\"1\"").count(), 42, "{x}");
}

/// 図形・画像・線とグラフを重ねたブック。
fn shape_book() -> Book {
    let mut b = chart_book();
    let sdml = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
    let main = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let at = |c0: u32, r0: u32, c1: u32, r1: u32| {
        format!(
            "<xdr:from><xdr:col>{c0}</xdr:col><xdr:colOff>100000</xdr:colOff><xdr:row>{r0}</xdr:row><xdr:rowOff>12345</xdr:rowOff></xdr:from><xdr:to><xdr:col>{c1}</xdr:col><xdr:colOff>654321</xdr:colOff><xdr:row>{r1}</xdr:row><xdr:rowOff>54321</xdr:rowOff></xdr:to>"
        )
    };
    let (a, c, d, e) = (
        at(1, 2, 3, 6),
        at(3, 1, 9, 15),
        at(4, 4, 6, 9),
        at(0, 0, 2, 3),
    );
    b.part(
        "xl/drawings/drawing1.xml",
        &format!(
            r##"<xdr:wsDr xmlns:xdr="{sdml}" xmlns:a="{main}" xmlns:r="{REL}" xmlns:q="urn:unused">
<xdr:twoCellAnchor editAs="oneCell">{a}<xdr:sp macro="[0]!Run" textlink="$B$2"><xdr:nvSpPr><xdr:cNvPr id="2" name="箱"><a:hlinkClick r:id="rId2"/></xdr:cNvPr><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="10" cy="10"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 25000"/></a:avLst></a:prstGeom><a:solidFill><a:schemeClr val="accent2"><a:lumMod val="50000"/></a:schemeClr></a:solidFill></xdr:spPr><xdr:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></xdr:style><xdr:txBody><a:bodyPr anchor="ctr"/><a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="1200" b="1"/><a:t>A &amp; B</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData fPrintsWithSheet="0"/></xdr:twoCellAnchor>
<xdr:twoCellAnchor>{c}<xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="3" name="図"/></xdr:nvGraphicFramePr><a:graphic><a:graphicData><c:chart xmlns:c="c" r:id="rId7"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>
<xdr:twoCellAnchor editAs="absolute">{d}<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="4" name="組"/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="200" cy="100"/><a:chOff x="0" y="0"/><a:chExt cx="200" cy="100"/></a:xfrm></xdr:grpSpPr><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="5" name="絵"/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId3"/><a:srcRect l="10000"/></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="100" y="50"/><a:ext cx="100" cy="50"/></a:xfrm><a:prstGeom prst="rect"/></xdr:spPr></xdr:pic><xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="6" name="線"/><xdr:cNvCxnSpPr><a:stCxn id="2" idx="0"/></xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr><a:xfrm flipV="1"><a:off x="0" y="0"/><a:ext cx="100" cy="50"/></a:xfrm><a:prstGeom prst="straightConnector1"/><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:tailEnd type="triangle"/></a:ln></xdr:spPr></xdr:cxnSp></xdr:grpSp><xdr:clientData/></xdr:twoCellAnchor>
<xdr:twoCellAnchor>{e}<xdr:graphicFrame><a:graphic><a:graphicData><dgm:relIds xmlns:dgm="d" r:dm="rId9"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>
</xdr:wsDr>"##
        ),
    );
    b.part("xl/drawings/_rels/drawing1.xml.rels", &format!("<Relationships><Relationship Id=\"rId7\" Type=\"{REL}/chart\" Target=\"../charts/chart1.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/hyperlink\" Target=\"https://example.com/?a=1&amp;b=2\" TargetMode=\"External\"/><Relationship Id=\"rId3\" Type=\"{REL}/image\" Target=\"../media/image1.png\"/></Relationships>"));
    b.part("xl/media/image1.png", "PNG でない中身");
    b
}

#[test]
fn shapes_and_pictures_round_trip_in_place() {
    use crate::geom::Placement;
    use crate::shape::{Geometry, HeadKind, Target};
    let (ctx, l) = shape_book().open();
    assert_eq!(l.lost, ["ほかの部品を使う図形"]);
    let check = |s: &crate::Sheet, row: u64| {
        assert_eq!((s.shapes.len(), s.charts.len()), (2, 1));
        let (a, g) = (&s.shapes[0], &s.shapes[1]);
        // 重なりの順: 箱・グラフ・組
        assert!(a.z < s.charts[0].z && s.charts[0].z < g.z);
        assert_eq!((&*a.name, a.place), ("箱", Placement::OneCell));
        assert_eq!((g.from.row, g.place), (4, Placement::Absolute));
        assert_eq!((a.from.row, a.from.col, a.to.col), (row, 1, 3));
        assert_eq!(a.client, " fPrintsWithSheet=\"0\"");
        assert!(a.xml.contains("macro=\"\"") && !a.xml.contains("urn:unused"));
        let p = &a.view.parts[0];
        assert_eq!(p.turn.angle, 90.0);
        assert_eq!(p.fill, Some((0x843C0B, 1.0)));
        assert_eq!(p.line.unwrap().width, 1.0);
        assert!(
            matches!(&p.geometry, Geometry::Preset(n, v) if n == "roundRect" && v[0].1 == 25_000.0)
        );
        let t = p.text.as_ref().unwrap();
        assert_eq!((t.anchor, t.paras[0].align), (1, 1));
        let r = &t.paras[0].runs[0];
        assert_eq!(
            (&*r.text, r.size, r.bold, r.color),
            ("A & B", 12.0, true, 0xFF_FFFF)
        );
        let [pic, line] = &g.view.parts[..] else {
            panic!()
        };
        assert_eq!(pic.turn.at, (0.5, 0.5, 0.5, 0.5));
        let i = pic.image.as_ref().unwrap();
        assert_eq!(
            (&i.media.bytes[..], i.crop.0),
            ("PNG でない中身".as_bytes(), 0.1)
        );
        assert!(line.turn.flip_v && line.line.unwrap().heads[1].kind == HeadKind::Triangle);
        assert!(
            matches!(&a.links[0].to, Target::Url { target, external: true } if target == "https://example.com/?a=1&b=2")
        );
    };
    check(&l.book.sheets[0], 2);
    let link = |b: &Workbook| b.sheets[0].shapes[0].text_links[0].text.to_string();
    assert_eq!(link(&l.book), "=$B$2");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.xlsx");
    save(&ctx, &l.book, 0, &path, &mut |_, _| true).unwrap();
    let x = part(&path, "xl/drawings/drawing1.xml");
    // 角の位置は、読んだ値のまま
    for v in [
        "<xdr:colOff>100000<",
        "<xdr:rowOff>12345<",
        "<xdr:colOff>654321<",
        "<xdr:rowOff>54321<",
    ] {
        assert!(x.matches(v).count() >= 2, "{v} {x}");
    }
    assert!(!x.contains("yy:") && x.contains("r:id=\"rId2\"") && x.contains("r:embed=\"rId3\""));
    assert!(x.contains("<a:stCxn id=\"2\" idx=\"0\"/>") && x.contains("textlink=\"$B$2\""));
    assert!(!part(&path, "xl/workbook.xml").contains("defaultThemeVersion"));
    let types = part(&path, "[Content_Types].xml");
    assert_eq!(types.matches("Extension=\"png\"").count(), 1);
    // 行を入れると、大きさを保つ図形は動き、固定の図形は動かない
    let mut d = Document::with_book(ctx.clone(), l.book);
    d.edit(|b, ctx| b.edit_rows_cols(ctx, 0, Edit::InsertRows(1, 3)))
        .unwrap();
    assert_eq!(link(&d.book), "=$B$5");
    let y = dir.path().join("s.yys");
    crate::yys::save(&mut d, &y, &mut |_, _| true).unwrap();
    for b in [
        open(&ctx, &path, &mut |_, _| true)
            .map(|l| (l.book, 2))
            .unwrap(),
        (d.book.clone(), 5),
        (crate::yys::open(ctx.clone(), &y).unwrap().book, 5),
        (round(&ctx, &d.book).0.book, 5),
    ] {
        check(&b.0.sheets[0], b.1);
    }
}

#[test]
fn default_font_and_sizes_are_kept() {
    let mut b = Book::new("<row r=\"3\" ht=\"15.75\" customHeight=\"1\"/>");
    b.parts[0].1 = b.parts[0].1.replacen(
        "<sheetData>",
        "<sheetFormatPr defaultColWidth=\"12.7109375\" defaultRowHeight=\"15\"/><cols><col min=\"2\" max=\"2\" width=\"20.7109375\" customWidth=\"1\"/></cols><sheetData>",
        1,
    );
    let theme = "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"T\"><a:themeElements><a:clrScheme name=\"T\"><a:accent1><a:srgbClr val=\"123456\"/></a:accent1></a:clrScheme><a:fmtScheme><a:lnStyleLst><a:ln w=\"12700\"/><a:ln w=\"19050\"/></a:lnStyleLst><a:bgFillStyleLst><a:blipFill><a:blip/></a:blipFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>";
    b.linked("theme", "theme/theme1.xml", theme);
    b.linked("styles", "styles.xml", &format!("<styleSheet {NS}><fonts count=\"2\"><font><sz val=\"9\"/><name val=\"X\"/></font><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/><scheme val=\"minor\"/></font></fonts><cellStyleXfs count=\"2\"><xf fontId=\"0\"/><xf fontId=\"1\"/></cellStyleXfs><cellXfs count=\"1\"><xf fontId=\"1\"/></cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"1\" builtinId=\"0\"/></cellStyles></styleSheet>"));
    let (ctx, l) = b.open();
    let again = round(&ctx, &l.book).0;
    for l in [&l, &again] {
        let s = &l.book.sheets[0];
        let g = s.base.as_ref().unwrap();
        assert_eq!(
            (&*g.font.name, g.font.size, g.digit),
            ("Calibri", 11.0, 7.0)
        );
        assert!(g.font.minor && g.font.theme.contains("123456") && !g.font.theme.contains("blip"));
        assert_eq!((g.row_pt, g.col_set), (15.0, true));
        // 幅は余白を除いた文字数
        assert!((g.col - 12.0).abs() < 0.005 && (s.col_widths[&1] - 20.0).abs() < 0.005);
        assert!((s.row_lines(2) - 1.05).abs() < 1e-4);
        assert_eq!(s.col_emu(0), 89.0 * crate::geom::PX);
    }
}

#[path = "roundtrip.rs"]
mod roundtrip;

#[path = "oldtests.rs"]
mod oldtests;

/// 株価・等高線・補助円のグラフを作り、保存して読み直しても同じ設定になる。書き出した物を Excel で開いて
/// 確かめるときは `YY_CHART_OUT` に置き場所を入れる（`YY_CHART_IN` のブックも、題名を変えて書き出す）。
#[test]
fn stock_surface_and_split_pies() {
    use super::change_chart;
    use crate::chart::{Chart, Split, from_selection};
    let ctx = Context::for_tests();
    let mut book = Workbook::default();
    let s = &mut book.sheets[0];
    s.name = "S".into();
    for c in 0..6u32 {
        s.set(
            &ctx,
            0,
            c,
            Value::text(["日", "量", "始", "高", "安", "終"][c as usize]),
        )
        .unwrap();
        for r in 1..10u64 {
            let v = match c {
                0 => Value::text(&format!("d{r}")),
                1 => Value::Number(1000.0 + r as f64 * 50.0),
                _ => Value::Number(
                    100.0 + (r * 7 % 11) as f64 + [3.0, 14.0, -5.0, 6.0][c as usize - 2],
                ),
            };
            s.set(&ctx, r, c, v).unwrap();
        }
    }
    let area = |c0, c1| yy_formula::Area {
        r0: 0,
        c0,
        r1: 9,
        c1,
        ..yy_formula::Area::cell(0, 0)
    };
    let mut charts = Vec::new();
    for (kind, a) in [
        (ChartKind::Stock, area(0, 5)),
        (ChartKind::Stock, area(2, 5)),
        (ChartKind::Stock, area(3, 5)),
        (ChartKind::Surface, area(0, 5)),
        (ChartKind::Surface, area(2, 5)),
        (ChartKind::OfPie, area(0, 1)),
        (ChartKind::OfPie, area(0, 1)),
        (ChartKind::OfPie, area(0, 1)),
    ] {
        let mut c = from_selection(&book, &ctx, 0, a, kind).unwrap();
        c.from.row = charts.len() as u64 * 16;
        c.to.row = c.from.row + 15;
        match charts.len() {
            3 => c.plus.rot = [30.0, 60.0],
            4 => (c.plus.flat, c.plus.wire) = (true, true),
            6 => (c.plus.bar, c.plus.split) = (true, Split::Below(1200.0)),
            7 => c.plus.split = Split::Picked(vec![1, 4]),
            _ => {}
        }
        charts.push(c);
    }
    assert!(from_selection(&book, &ctx, 0, area(0, 1), ChartKind::Stock).is_err());
    assert_eq!(charts[0].series[0].kind, Some(ChartKind::Column));
    assert!(charts[2].series[2].markers && !charts[2].plus.updown);
    book.sheets[0].charts = Arc::new(charts);
    let dir = tempfile::tempdir().unwrap();
    let show = |b: &Workbook| -> Vec<String> {
        let c = b.sheets[0].charts.iter();
        c.map(|c| {
            let mut p = c.plus.clone();
            // 上がった日・下がった日の色は、既定の色を書く
            (p.up, p.down) = (None, None);
            if p.flat {
                (p.rot, p.view) = ([90.0, 0.0], 0.0);
            }
            if c.kind == ChartKind::Stock {
                p.gap = 150;
            }
            let s: Vec<_> = c
                .series
                .iter()
                .map(|s| (s.kind, s.secondary, s.markers))
                .collect();
            format!("{:?} {s:?} {p:?}", c.kind)
        })
        .collect()
    };
    let write = |b: &Workbook, name: &str| -> Workbook {
        let p = dir.path().join(name);
        save(&ctx, b, 0, &p, &mut |_, _| true).unwrap();
        if let Ok(d) = std::env::var("YY_CHART_OUT") {
            std::fs::copy(&p, std::path::Path::new(&d).join(name)).unwrap();
        }
        open(&ctx, &p, &mut |_, _| true).unwrap().book
    };
    let retitle = |b: &mut Workbook| {
        for i in 0..b.sheets.len() {
            let list: Vec<Chart> = b.sheets[i]
                .charts
                .iter()
                .map(|c| {
                    let mut n = c.clone();
                    n.title = "新しい題名".into();
                    change_chart(c, n, b, &ctx, i)
                })
                .collect();
            b.sheets[i].charts = Arc::new(list);
        }
    };
    let was = show(&book);
    let mut again = write(&book, "one1.xlsx");
    assert_eq!(was, show(&again));
    retitle(&mut again);
    let again = write(&again, "one2.xlsx");
    assert_eq!(was, show(&again));
    // 種類を変える
    let mut b = again.clone();
    let mut list: Vec<Chart> = b.sheets[0].charts.to_vec();
    list[3].plus.wire = true;
    let mut c = list[4].clone();
    c.kind = ChartKind::Column;
    list[4] = c;
    let old = again.sheets[0].charts.clone();
    let list: Vec<Chart> = (old.iter().zip(list))
        .map(|(o, n)| change_chart(o, n, &b, &ctx, 0))
        .collect();
    b.sheets[0].charts = Arc::new(list);
    let b = write(&b, "one3.xlsx");
    assert!(b.sheets[0].charts[3].plus.wire);
    assert_eq!(b.sheets[0].charts[4].kind, ChartKind::Column);
    if let Ok(p) = std::env::var("YY_CHART_IN") {
        let mut b = open(&ctx, std::path::Path::new(&p), &mut |_, _| true)
            .unwrap()
            .book;
        retitle(&mut b);
        let b = write(&b, "one4.xlsx");
        let maps = b
            .sheets
            .iter()
            .flat_map(|s| s.charts.iter())
            .filter(|c| c.kind == ChartKind::Map);
        assert!(maps.clone().count() > 0 && maps.clone().all(|c| c.geo.is_some()));
    }
}

/// ヘッダーの画像を足したブックを書く（`YY_HEAD` のフォルダーの `end.xlsx` から。Excel で確かめる）。
#[test]
fn adds_header_pictures() {
    use super::headpic::{Spot, list, put};
    let Ok(dir) = std::env::var("YY_HEAD") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let mut l = open(&ctx, &dir.join("end.xlsx"), &mut |_, _| true).unwrap();
    let x = Arc::make_mut(&mut l.book.sheets[0].extra);
    let old = list(x.head_images.as_ref());
    assert_eq!(old.len(), 3);
    let at = Spot {
        page: 2,
        footer: true,
        side: 1,
    };
    let m = old[1].media.clone();
    x.head_images = put(x.head_images.as_ref(), at, Some((m.clone(), (90.0, 30.0))));
    x.head_images = put(x.head_images.as_ref(), old[0].at, None);
    x.print.first = true;
    x.print.heads[2].1 = "&Cfirst &G".into();
    save(&ctx, &l.book, 0, &dir.join("one1.xlsx"), &mut |_, _| true).unwrap();
    let mut b = l.book;
    let x = Arc::make_mut(&mut b.sheets[0].extra);
    x.head_images = put(None, Spot::default(), Some((m, (50.0, 50.0))));
    x.print.heads[0].0 = "&L&G".into();
    save(&ctx, &b, 0, &dir.join("one2.xlsx"), &mut |_, _| true).unwrap();
}

/// コントロールを作り、設定・写し・行の挿入を、保存しても残す（`YY_FORM` のフォルダーに、Excel で確かめる
/// ブックも書く）。
#[test]
fn makes_form_controls() {
    use crate::chart::Corner;
    use crate::controls::Kind;
    let kinds = [
        Kind::Button,
        Kind::Check,
        Kind::Radio,
        Kind::Radio,
        Kind::List(true),
        Kind::List(false),
        Kind::Spin,
        Kind::Scroll,
        Kind::Group,
        Kind::Label,
    ];
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let build = |b: &mut Workbook| -> Vec<usize> {
        let look = crate::shape::look(b);
        let mut at = Vec::new();
        for (n, k) in kinds.into_iter().enumerate() {
            let c = |row, col| Corner {
                row,
                col,
                x: 0.25,
                y: 0.5,
            };
            let r = 2 + 3 * n as u64;
            let i = b.add_control(0, k, (c(r, 8), c(r + 2, 10)), &look).unwrap();
            let o = b.sheets[0].shapes[i].clone();
            let (kind, mut s) = b.control_setup(&ctx, 0, &o).unwrap();
            assert_eq!(kind, k);
            if s.text.is_some() {
                s.text = Some(format!("名前 {n}\n<2>"));
            }
            match k {
                Kind::Check | Kind::Radio => s.link = format!("$F${}", n + 10),
                Kind::List(_) => {
                    (s.link, s.range) = (format!("$F${}", n + 10), "$A$1:$A$6".into());
                }
                Kind::Spin | Kind::Scroll => {
                    s.link = format!("$F${}", n + 10);
                    (s.min, s.max, s.step, s.page, s.wide) = (3, 50, 2, 7, k == Kind::Scroll);
                }
                _ => {}
            }
            b.set_control_setup(&ctx, 0, i, &s, &look);
            at.push(i);
        }
        at
    };
    let check = |b: &Workbook, at: &[usize]| {
        for (n, (k, i)) in kinds.iter().zip(at).enumerate() {
            let o = &b.sheets[0].shapes[*i];
            let (kind, s) = b.control_setup(&ctx, 0, o).unwrap();
            assert_eq!(kind, *k);
            assert_eq!(
                s.text.is_some(),
                !matches!(k, Kind::List(_) | Kind::Spin | Kind::Scroll)
            );
            if let Some(t) = s.text {
                assert_eq!(t, format!("名前 {n}\n<2>"));
            }
            match k {
                // 後から決めたほう（組で 1 つ）。1 行目の前に 1 行足してある
                Kind::Radio => assert_eq!(s.link, "$F$14"),
                Kind::Check | Kind::List(_) | Kind::Spin | Kind::Scroll => {
                    assert_eq!(s.link, format!("$F${}", n + 11));
                }
                _ => assert_eq!(s.link, ""),
            }
            if matches!(k, Kind::List(_)) {
                assert_eq!(s.range, "$A$2:$A$7");
            }
            if matches!(k, Kind::Spin | Kind::Scroll) {
                assert_eq!((s.min, s.max, s.step, s.page), (3, 50, 2, 7));
                assert_eq!(s.wide, *k == Kind::Scroll);
            }
        }
    };
    let mut src = Book::new("");
    src.sheet("S", "<sheetData/>");
    let mut books = vec![(src.open().1.book, None)];
    if let Ok(dir) = std::env::var("YY_FORM") {
        let dir = std::path::PathBuf::from(dir);
        for (f, to) in [("ctl", "one1"), ("end", "one2")] {
            let l = open(&ctx, &dir.join(format!("{f}.xlsx")), &mut |_, _| true).unwrap();
            books.push((l.book, Some(dir.join(format!("{to}.xlsx")))));
        }
    }
    for (mut b, out) in books {
        let had = b.sheets[0].shapes.len();
        // 元からあるオプション ボタンとは、組になる
        let alone = b.sheets[0].extra.controls.is_empty();
        let at = build(&mut b);
        b.edit_rows_cols(&ctx, 0, yy_formula::Edit::InsertRows(0, 1))
            .unwrap();
        if alone {
            check(&b, &at);
        }
        // 写しは、自分の設定を持つ
        let mut copy = b.sheets[0].shapes[at[1]].clone();
        copy.from.col += 4;
        copy.to.col += 4;
        copy.z = b.sheets[0].top_z();
        Arc::make_mut(&mut b.sheets[0].shapes).push(copy);
        b.tidy_controls();
        let ids: std::collections::HashSet<u32> =
            b.sheets[0].extra.controls.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), b.sheets[0].extra.controls.len());
        let last = b.sheets[0].shapes.len() - 1;
        assert_eq!(last, had + kinds.len());
        let id = format!(
            "cNvPr id=\"{}\"",
            b.sheets[0].extra.controls.last().unwrap().id
        );
        let same = b.sheets[0].shapes.iter().filter(|o| o.xml.contains(&id));
        assert_eq!(same.count(), 1);
        let look = crate::shape::look(&b);
        let o = b.sheets[0].shapes[last].clone();
        let (_, mut s) = b.control_setup(&ctx, 0, &o).unwrap();
        assert_eq!(s.link, "$F$12");
        s.link = "$F$30".into();
        b.set_control_setup(&ctx, 0, last, &s, &look);
        b.set_control(&ctx, 0, last, 1).unwrap();
        b.set_control(&ctx, 0, at[7], 21).unwrap();

        let path = out.unwrap_or_else(|| {
            std::env::temp_dir().join(format!("yysheet-form-{}.xlsx", std::process::id()))
        });
        save(&ctx, &b, 0, &path, &mut |_, _| true).unwrap();
        let again = open(&ctx, &path, &mut |_, _| true).unwrap();
        assert_eq!(again.book.sheets[0].shapes.len(), last + 1);
        let o = &again.book.sheets[0].shapes[last];
        assert_eq!(again.book.control_props(&ctx, 0, o).unwrap().value, 1);
        if alone {
            check(&again.book, &at);
        }
    }
}

/// 新しい SmartArt を書いて読む（`YY_SMART_NEW` のフォルダーがあれば残す。Excel で確かめる）。
#[test]
fn makes_new_smart_art() {
    use crate::shape::smart::{Item, LAYOUTS, create, items, set_kind};
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let mut b = Workbook::default();
    let look = crate::shape::look(&b);
    let list: Vec<Item> = [
        (0, "社長"),
        (1, "営業部"),
        (1, "開発部"),
        (2, "試験"),
        (1, "総務部"),
    ]
    .into_iter()
    .map(|(level, t)| Item {
        level,
        text: t.into(),
    })
    .collect();
    let mut all = Vec::new();
    for i in 0..LAYOUTS.len() * 2 {
        let n = LAYOUTS.len();
        let mut o = create(i % n, &list, (3_810_000.0, 2_286_000.0), &look);
        if i >= n {
            set_kind(&mut o, (i + 3) % n, &look);
        }
        let (row, col) = ((i / 4) as u64 * 14, (i % 4) as u32 * 6);
        o.name = format!("{i}").into();
        (o.from.row, o.from.col) = (row, col);
        (o.to.row, o.to.col) = (row + 12, col + 5);
        o.z = i as u32;
        all.push(o);
    }
    crate::shape::renumber(&mut all, &[], &look);
    b.sheets[0].shapes = Arc::new(all);
    let dir = std::env::var("YY_SMART_NEW");
    let own = std::env::temp_dir().join(format!("yy-smart-new-{}.xlsx", std::process::id()));
    let path = dir
        .as_ref()
        .map_or(own.clone(), |d| std::path::Path::new(d).join("one1.xlsx"));
    save(&ctx, &b, 0, &path, &mut |_, _| true).unwrap();
    let again = open(&ctx, &path, &mut |_, _| true).unwrap();
    let _ = std::fs::remove_file(own);
    assert!(again.lost.is_empty(), "{:?}", again.lost);
    let s = &again.book.sheets[0].shapes;
    assert_eq!(s.len(), LAYOUTS.len() * 2);
    assert!(s.iter().all(|o| items(o).as_ref() == Some(&list)));
}

/// Excel の作った SmartArt（`YY_SMART` のフォルダーの `sa.xlsx`）の項目を変えて書く（Excel で確かめる）。
#[test]
fn edits_smart_art() {
    use crate::shape::smart::{Item, items, set_items};
    let Ok(dir) = std::env::var("YY_SMART") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    let l = open(&ctx, &dir.join("sa.xlsx"), &mut |_, _| true).unwrap();
    let look = crate::shape::look(&l.book);
    for (n, whole) in [(1, true), (2, false)] {
        let mut b = l.book.clone();
        let mut want = Vec::new();
        for o in Arc::make_mut(&mut b.sheets[0].shapes) {
            let mut list = items(o).unwrap();
            let last = list.len() - 1;
            list[last].text = "変えた文字".into();
            if whole {
                list.insert(
                    1,
                    Item {
                        level: 1,
                        text: "足した項目".into(),
                    },
                );
                list.push(Item {
                    level: 0,
                    text: "最後".into(),
                });
            }
            assert!(set_items(o, &list, &look), "{}", o.name);
            want.push(items(o).unwrap());
        }
        let path = dir.join(format!("one{n}.xlsx"));
        save(&ctx, &b, 0, &path, &mut |_, _| true).unwrap();
        let again = open(&ctx, &path, &mut |_, _| true).unwrap();
        let now: Vec<_> = again.book.sheets[0]
            .shapes
            .iter()
            .map(|o| items(o).unwrap())
            .collect();
        assert_eq!(now, want);
        assert!(
            again.book.sheets[0]
                .shapes
                .iter()
                .all(|o| o.view.parts.len() > 2)
        );
    }
}

/// `YY_OLE` のブックの、埋め込みオブジェクトの中身を差し替える（`one_` を付けて書く）。
#[test]
fn replaces_embedded_objects() {
    let Some(dir) = std::env::var_os("YY_OLE").map(std::path::PathBuf::from) else {
        return;
    };
    let ctx = Context::new(1 << 30, std::env::temp_dir());
    for f in std::fs::read_dir(&dir).unwrap() {
        let f = f.unwrap().path();
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        if !name.starts_with("in_") {
            continue;
        }
        let mut b = open(&ctx, &f, &mut |_, _| true).unwrap().book;
        for s in &mut b.sheets {
            let x = Arc::make_mut(&mut s.extra);
            for c in x.controls.iter_mut().filter(|c| c.ole) {
                let old = crate::ole::content(c);
                let Some(old) = old else {
                    println!("{name} {}: 読めない", c.id);
                    continue;
                };
                let new = std::fs::read(dir.join(format!("new.{}", old.ext)));
                println!(
                    "{name} {}: {:?} .{} {}",
                    c.id,
                    old.name,
                    old.ext,
                    old.bytes.len()
                );
                assert!(crate::ole::set_content(c, new.unwrap()));
            }
        }
        let out = dir.join(format!("one_{name}"));
        save(&ctx, &b, 0, &out, &mut |_, _| true).unwrap();
    }
}
