//! フォームのコントロールを新しく作る・設定を変える・写しに自分の設定を付ける。
//!
//! コントロールは、枠の図形（DrawingML）・設定の部品（`ctrlProps`）・前の版のための図形（VML）・
//! シートの `<control>` の 4 つで表す。どれも Excel の書くものに合わせる。

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;

use crate::chart::Corner;
use crate::controls::{Kind, Props, blob, tag};
use crate::extra::{Control, Extra, Frag};
use crate::formula::Formula;
use crate::geom::{PX, Placement};
use crate::shape::{Blob, Edit, Link, Look, Object, REL, Sort, Target};
use crate::xlsx::xml::{attrs_of, esc, unescape};
use crate::{Context, Workbook};

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 変えられる設定。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// 名前（文字のないコントロールなら `None`）
    pub text: Option<String>,
    /// 値を入れるセル・一覧の範囲（式の文字。空ならなし）
    pub link: String,
    pub range: String,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub page: i64,
    /// 横向き（スクロール バー）
    pub wide: bool,
}

/// 設定の名前と、VML の要素の名前。
const VML: [(&str, &str); 9] = [
    ("fmlaLink", "FmlaLink"),
    ("fmlaRange", "FmlaRange"),
    ("min", "Min"),
    ("max", "Max"),
    ("inc", "Inc"),
    ("page", "Page"),
    ("val", "Val"),
    ("sel", "Sel"),
    ("horiz", "Horiz"),
];

/// Excel の付ける名前・文字・種類・大きさ（ポイント）。
struct Look0 {
    kind: &'static str,
    vml: &'static str,
    name: &'static str,
    text: Option<&'static str>,
    size: (f32, f32),
}

fn known(k: Kind) -> Option<Look0> {
    let (kind, vml, name, text, size) = match k {
        Kind::Button => ("Button", "Button", "Button", Some("ボタン"), (72.0, 24.0)),
        Kind::Check => (
            "CheckBox",
            "Checkbox",
            "Check Box",
            Some("チェック"),
            (84.0, 18.0),
        ),
        Kind::Radio => (
            "Radio",
            "Radio",
            "Option Button",
            Some("オプション"),
            (84.0, 18.0),
        ),
        Kind::List(true) => ("Drop", "Drop", "Drop Down", None, (90.0, 18.0)),
        Kind::List(false) => ("List", "List", "List Box", None, (90.0, 72.0)),
        Kind::Spin => ("Spin", "Spin", "Spinner", None, (18.0, 36.0)),
        Kind::Scroll => ("Scroll", "Scroll", "Scroll Bar", None, (18.0, 108.0)),
        Kind::Group => ("GBox", "GBox", "Group Box", Some("グループ"), (144.0, 72.0)),
        Kind::Label => ("Label", "Label", "Label", Some("ラベル"), (72.0, 18.0)),
        _ => return None,
    };
    Some(Look0 {
        kind,
        vml,
        name,
        text,
        size,
    })
}

/// 決まった大きさ（ポイント）。
pub fn default_size(k: Kind) -> (f32, f32) {
    known(k).map_or((72.0, 24.0), |l| l.size)
}

/// `<x:Tag>` の値を変える（`None` なら消し、空なら中身のない要素にする）。
fn vml_set(xml: &str, name: &str, value: Option<&str>) -> String {
    let (open, empty) = (format!("<x:{name}>"), format!("<x:{name}/>"));
    let close = format!("</x:{name}>");
    let mut out = xml.to_owned();
    if let Some(i) = out.find(&open) {
        if let Some(n) = out[i..].find(&close) {
            out.replace_range(i..i + n + close.len(), "");
        }
    } else if let Some(i) = out.find(&empty) {
        out.replace_range(i..i + empty.len(), "");
    }
    let Some(v) = value else { return out };
    let new = if v.is_empty() {
        empty
    } else {
        format!("{open}{}{close}", esc(v))
    };
    if let Some(i) = out.find("</x:ClientData>") {
        out.insert_str(i, &new);
    }
    out
}

/// タグを除いた文字（空白は 1 つにまとめる）。
fn plain(xml: &str) -> String {
    let mut o = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        o.push_str(&rest[..i]);
        rest = rest[i..].find('>').map_or("", |n| &rest[i + n + 1..]);
    }
    o.push_str(rest);
    let o = unescape(&o).into_owned();
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// VML の図形の文字を、枠の図形の文字に合わせる。
pub(crate) fn sync_text(vml: &str, o: &Object) -> Option<String> {
    let text = crate::shape::text(o)?;
    let from = vml.find("<v:textbox")?;
    let start = from + vml[from..].find('>')? + 1;
    if vml[..start].ends_with("/>") {
        return None;
    }
    let end = start + vml[start..].find("</v:textbox>")?;
    let old = &vml[start..end];
    if plain(old) == text.split_whitespace().collect::<Vec<_>>().join(" ") {
        return None;
    }
    let tag = |n: &str| -> Option<&str> {
        let i = old.find(&format!("<{n}"))?;
        Some(&old[i..i + old[i..].find('>')? + 1])
    };
    let div = tag("div").filter(|t| !t.ends_with("/>")).unwrap_or("<div>");
    let font = tag("font").filter(|t| !t.ends_with("/>"));
    let mut body = String::new();
    for line in text.split('\n') {
        body.push_str(div);
        match font {
            Some(f) => {
                let _ = write!(body, "{f}{}</font>", esc(line));
            }
            None => body.push_str(&esc(line)),
        }
        body.push_str("</div>");
    }
    Some(format!("{}{body}{}", &vml[..start], &vml[end..]))
}

fn head_set(xml: &str, name: &str, value: Option<&str>) -> Option<String> {
    let (start, end) = tag(xml)?;
    let body = xml[start..end].trim_end_matches('/').trim_end();
    let head = body.split(|c: char| c.is_ascii_whitespace()).next()?;
    let mut new = head.to_owned();
    let mut done = false;
    for (k, v) in attrs_of(body) {
        if k != name {
            let _ = write!(new, " {k}=\"{}\"", v.replace('"', "&quot;"));
        } else if let Some(v) = value.filter(|_| !done) {
            let _ = write!(new, " {k}=\"{}\"", esc(v));
            done = true;
        }
    }
    if let Some(v) = value.filter(|_| !done) {
        let _ = write!(new, " {name}=\"{}\"", esc(v));
    }
    if body.len() < end - start {
        new.push('/');
    }
    Some(format!("{}{new}{}", &xml[..start], &xml[end..]))
}

/// ほかの形式から直したコントロールの、4 つの部品。
pub(crate) struct Made {
    pub shape: String,
    pub props: String,
    pub vml: String,
    /// `<control>`（`r:id` は空）
    pub control: String,
}

/// `text` は文字、`at` は位置（セルとピクセル）、`list` は設定（`ctrlProps` の名前）。
pub(crate) fn made(
    kind: Kind,
    id: u32,
    n: usize,
    text: Option<&str>,
    first: bool,
    at: [i64; 8],
    list: &[(&'static str, String)],
) -> Option<Made> {
    let l = known(kind)?;
    let mut o = Made {
        shape: xml_of(kind, &l, id, u64::from(id), n, (0.0, 0.0)),
        props: props_of(kind, &l, first),
        vml: vml_of(kind, &l, id, n, first, at),
        control: format!(
            "<control shapeId=\"{id}\" r:id=\"\" name=\"{} {n}\">{}</control>",
            l.name,
            control_pr(kind)
        ),
    };
    if let Some(t) = l.text {
        let (old, new) = (
            format!(">{t} {n}<"),
            format!(">{}<", esc(text.unwrap_or(""))),
        );
        o.shape = o.shape.replacen(&old, &new, 1);
        o.vml = o.vml.replacen(&old, &new, 1);
    }
    for (k, v) in list {
        o.props = head_set(&o.props, k, Some(v))?;
        o.vml = match *k {
            "checked" => vml_set(
                &o.vml,
                "Checked",
                Some(if v == "Mixed" { "2" } else { "1" }),
            ),
            "horiz" => vml_set(&o.vml, "Horiz", Some("")),
            _ => match VML.iter().find(|x| x.0 == *k) {
                Some(x) => vml_set(&o.vml, x.1, Some(v)),
                None => continue,
            },
        };
    }
    Some(o)
}

fn control_pr(kind: Kind) -> String {
    format!(
        "<controlPr defaultSize=\"0\"{} autoPict=\"0\"><anchor moveWithCells=\"1\" xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\"><from></from><to></to></anchor></controlPr>",
        match kind {
            Kind::Button => " print=\"0\" autoFill=\"0\"",
            Kind::Check | Kind::Radio => " autoFill=\"0\" autoLine=\"0\"",
            Kind::Label | Kind::List(true) => " autoFill=\"0\"",
            _ => "",
        }
    )
}

/// 設定の 1 つの項目を変える（VML にも書く）。
pub(crate) fn put(x: &mut Extra, id: u32, name: &str, value: Option<&str>) {
    let Some(c) = x.controls.iter_mut().find(|c| c.id == id) else {
        return;
    };
    for l in &mut c.frag.links {
        let Target::Part(b) = &mut l.to else { continue };
        if !b.name.contains("ctrlProp") {
            continue;
        }
        let xml = std::str::from_utf8(&b.bytes).ok();
        let Some(new) = xml.and_then(|xml| head_set(xml, name, value)) else {
            continue;
        };
        *b = Arc::new(Blob {
            name: b.name.clone(),
            ext: b.ext.clone(),
            ctype: b.ctype.clone(),
            links: b.links.clone(),
            bytes: new.into_bytes(),
        });
    }
    let Some((_, f)) = x.vml.iter_mut().find(|v| v.0 == id) else {
        return;
    };
    let new = match name {
        "checked" => {
            let v = value.map(|v| if v == "Mixed" { "2" } else { "1" });
            vml_set(&f.xml, "Checked", v)
        }
        "horiz" => vml_set(&f.xml, "Horiz", value.map(|_| "")),
        _ => match VML.iter().find(|v| v.0 == name) {
            Some(v) => vml_set(&f.xml, v.1, value),
            None => return,
        },
    };
    f.xml = new.into();
}

/// コントロールの式（つながるセル・一覧の範囲）を渡し、変わったら書き戻す。
pub(crate) fn each_formula(x: &mut Extra, f: &mut dyn FnMut(&mut Formula)) {
    let mut new = Vec::new();
    for c in x.controls.iter().filter(|c| !c.ole) {
        let xml = blob(c).and_then(|b| std::str::from_utf8(&b.bytes).ok());
        let Some((xml, (a, b))) = xml.and_then(|x| Some((x, tag(x)?))) else {
            continue;
        };
        for (k, v) in attrs_of(&xml[a..b]) {
            let v = unescape(v);
            if !matches!(k, "fmlaLink" | "fmlaRange") || v.trim().is_empty() {
                continue;
            }
            let mut e = Formula::parse_kept(&format!("={}", v.trim()));
            let old = e.text.clone();
            f(&mut e);
            if e.text != old {
                let t = e.text.trim_start_matches('=').to_owned();
                new.push((c.id, k.to_owned(), t));
            }
        }
    }
    for (id, k, t) in new {
        put(x, id, &k, Some(&t));
    }
}

fn xml_of(k: Kind, l: &Look0, id: u32, shape: u64, n: usize, size: (f64, f64)) -> String {
    const NS: &str = "xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\"";
    let line = match k {
        Kind::Check | Kind::Radio => "<a:ln><a:noFill/></a:ln>",
        _ => {
            "<a:ln w=\"9525\"><a:prstDash val=\"solid\"/><a:miter lim=\"800000\"/><a:headEnd/><a:tailEnd/></a:ln>"
        }
    };
    let body = l.text.map_or(String::new(), |t| {
        let (props, align, font, size) = match k {
            Kind::Button => (
                "wrap=\"square\" lIns=\"45720\" tIns=\"27432\" rIns=\"45720\" bIns=\"27432\" anchor=\"ctr\"",
                "ctr",
                "游ゴシック",
                1100,
            ),
            Kind::Group => (
                "wrap=\"none\" lIns=\"45720\" tIns=\"36576\" rIns=\"0\" bIns=\"0\" anchor=\"t\"",
                "l",
                "Meiryo UI",
                900,
            ),
            Kind::Label => (
                "wrap=\"square\" lIns=\"45720\" tIns=\"36576\" rIns=\"0\" bIns=\"0\" anchor=\"t\"",
                "l",
                "Meiryo UI",
                900,
            ),
            _ => (
                "wrap=\"square\" lIns=\"45720\" tIns=\"36576\" rIns=\"0\" bIns=\"36576\" anchor=\"ctr\"",
                "l",
                "Meiryo UI",
                900,
            ),
        };
        format!(
            "<xdr:txBody><a:bodyPr vertOverflow=\"clip\" {props} upright=\"1\"/><a:lstStyle/><a:p><a:pPr algn=\"{align}\" rtl=\"0\"><a:defRPr sz=\"1000\"/></a:pPr><a:r><a:rPr lang=\"ja-JP\" altLang=\"en-US\" sz=\"{size}\" b=\"0\" i=\"0\" u=\"none\" strike=\"noStrike\" baseline=\"0\"><a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill><a:latin typeface=\"{font}\"/><a:ea typeface=\"{font}\"/></a:rPr><a:t>{t} {n}</a:t></a:r></a:p></xdr:txBody>"
        )
    });
    format!(
        "<xdr:sp {NS} macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{shape}\" name=\"{} {n}\" hidden=\"1\"><a:extLst><a:ext uri=\"{{63B3BB69-23CF-44E3-9099-C40C66FF867C}}\"><a14:compatExt spid=\"_x0000_s{id}\"/></a:ext></a:extLst></xdr:cNvPr><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr bwMode=\"auto\"><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{:.0}\" cy=\"{:.0}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/>{line}</xdr:spPr>{body}</xdr:sp>",
        l.name, size.0, size.1
    )
}

fn props_of(k: Kind, l: &Look0, first: bool) -> String {
    let own = match k {
        Kind::Button | Kind::Label => " lockText=\"1\"",
        Kind::Check => " lockText=\"1\" noThreeD=\"1\"",
        Kind::Radio if first => " firstButton=\"1\" lockText=\"1\" noThreeD=\"1\"",
        Kind::Radio => " lockText=\"1\" noThreeD=\"1\"",
        Kind::Group => " noThreeD=\"1\"",
        Kind::List(true) => " dropStyle=\"combo\" dx=\"39\" noThreeD=\"1\" sel=\"0\" val=\"0\"",
        Kind::List(false) => " dx=\"39\" noThreeD=\"1\" sel=\"0\" val=\"0\"",
        Kind::Spin => " dx=\"39\" max=\"30000\" page=\"10\" val=\"0\"",
        _ => " dx=\"39\" max=\"100\" page=\"10\" val=\"0\"",
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<formControlPr xmlns=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\" objectType=\"{}\"{own}/>",
        l.kind
    )
}

fn vml_of(k: Kind, l: &Look0, id: u32, n: usize, first: bool, at: [i64; 8]) -> String {
    let (style, data) = match k {
        Kind::Button => (
            "fillcolor=\"buttonFace [67]\"",
            "<x:PrintObject>False</x:PrintObject><x:AutoFill>False</x:AutoFill><x:TextHAlign>Center</x:TextHAlign><x:TextVAlign>Center</x:TextVAlign>",
        ),
        Kind::Check | Kind::Radio => (
            "filled=\"f\" fillcolor=\"windowText [64]\" stroked=\"f\" strokecolor=\"window [65]\"",
            "<x:SizeWithCells/><x:AutoFill>False</x:AutoFill><x:AutoLine>False</x:AutoLine><x:TextVAlign>Center</x:TextVAlign><x:NoThreeD/>",
        ),
        Kind::Group => (
            "fillcolor=\"window [65]\" strokecolor=\"windowText [64]\"",
            "<x:SizeWithCells/><x:NoThreeD/>",
        ),
        Kind::Label => (
            "filled=\"f\" fillcolor=\"windowText [64]\" strokecolor=\"windowText [64]\"",
            "<x:AutoFill>False</x:AutoFill>",
        ),
        Kind::List(true) => (
            "filled=\"f\" fillcolor=\"windowText [64]\" strokecolor=\"windowText [64]\"",
            "<x:SizeWithCells/><x:AutoFill>False</x:AutoFill><x:Val>0</x:Val><x:Min>0</x:Min><x:Max>0</x:Max><x:Inc>1</x:Inc><x:Page>10</x:Page><x:Dx>39</x:Dx><x:Sel>0</x:Sel><x:NoThreeD2/><x:SelType>Single</x:SelType><x:LCT>Normal</x:LCT><x:DropStyle>Combo</x:DropStyle><x:DropLines>8</x:DropLines>",
        ),
        Kind::List(false) => (
            "fillcolor=\"window [65]\" strokecolor=\"windowText [64]\"",
            "<x:SizeWithCells/><x:Val>0</x:Val><x:Min>0</x:Min><x:Max>0</x:Max><x:Inc>1</x:Inc><x:Page>4</x:Page><x:Dx>39</x:Dx><x:Sel>0</x:Sel><x:NoThreeD2/><x:SelType>Single</x:SelType><x:LCT>Normal</x:LCT>",
        ),
        Kind::Spin => (
            "",
            "<x:Val>0</x:Val><x:Min>0</x:Min><x:Max>30000</x:Max><x:Inc>1</x:Inc><x:Page>10</x:Page><x:Dx>39</x:Dx>",
        ),
        _ => (
            "",
            "<x:SizeWithCells/><x:Val>0</x:Val><x:Min>0</x:Min><x:Max>100</x:Max><x:Inc>1</x:Inc><x:Page>10</x:Page><x:Dx>39</x:Dx>",
        ),
    };
    let text = l.text.map_or(String::new(), |t| {
        let (align, font) = match k {
            Kind::Button => (
                "center",
                "<font face=\"游ゴシック\" size=\"220\" color=\"#000000\">",
            ),
            _ => (
                "left",
                "<font face=\"Meiryo UI\" size=\"180\" color=\"auto\">",
            ),
        };
        format!(
            "<v:textbox style='mso-direction-alt:auto' o:singleclick=\"f\"><div style='text-align:{align}'>{font}{t} {n}</font></div></v:textbox>"
        )
    });
    let anchor = at.map(|v| v.to_string()).join(", ");
    let first = if first { "<x:FirstButton/>" } else { "" };
    format!(
        "<v:shape id=\"_x0000_s{id}\" type=\"#_x0000_t201\" style='position:absolute;z-index:{n}' {style} o:insetmode=\"auto\"><o:lock v:ext=\"edit\" rotation=\"t\"/>{text}<x:ClientData ObjectType=\"{}\"><x:Anchor>{anchor}</x:Anchor>{data}{first}</x:ClientData></v:shape>",
        l.vml
    )
}

impl Workbook {
    /// 空いているコントロールの番号（シートごとに、1024 個ずつの組を使う）。
    fn free_control(&self, sheet: usize) -> u32 {
        let ids = |x: &Extra| -> Vec<u32> {
            let v = x.vml.iter().map(|v| v.0);
            v.chain(x.controls.iter().map(|c| c.id)).collect()
        };
        let all: HashSet<u32> = self.sheets.iter().flat_map(|s| ids(&s.extra)).collect();
        let s = &self.sheets[sheet];
        // ほかの図形の番号とも重ならないようにする
        let drawn: HashSet<u32> = crate::shape::ids(&s.shapes).into_iter().collect();
        if let Some(own) = ids(&s.extra).into_iter().max()
            && let Some(n) = (own.saturating_add(1)..)
                .take_while(|n| n % 1024 != 0)
                .find(|n| !all.contains(n) && !drawn.contains(n))
        {
            return n;
        }
        let all: HashSet<u32> = all.union(&drawn).copied().collect();
        let used: HashSet<u32> = all.iter().map(|n| n / 1024).collect();
        let block = (1..).find(|b| !used.contains(b)).unwrap_or(1);
        block * 1024 + 1
    }

    /// コントロールを作って一番手前に置く。図形の番号を返す。
    pub fn add_control(
        &mut self,
        sheet: usize,
        kind: Kind,
        (from, to): (Corner, Corner),
        look: &Look,
    ) -> Option<usize> {
        let l = known(kind)?;
        let id = self.free_control(sheet);
        let s = &mut self.sheets[sheet];
        let n = 1 + s.extra.controls.iter().filter(|c| !c.ole).count();
        let (_, _, w, h) = s.object_box(&from, &to);
        let xml = xml_of(kind, &l, id, u64::from(id), n, (w, h));
        let px = |part: f32, all: f64| (f64::from(part) * all / PX).round() as i64;
        let at = |c: &Corner| {
            let (r, k) = (c.row, c.col);
            [
                i64::from(k),
                px(c.x, s.col_emu(k)),
                r as i64,
                px(c.y, s.row_emu(r)),
            ]
        };
        let (a, b) = (at(&from), at(&to));
        let place = [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]];
        let o = Object {
            name: format!("{} {n}", l.name).into(),
            from,
            to,
            place: Placement::OneCell,
            z: s.top_z(),
            view: Arc::new(crate::shape::view(&xml, &[], look)),
            xml: xml.into(),
            links: Vec::new(),
            client: String::new(),
            text_links: Vec::new(),
            charts: Vec::new(),
        };
        let name = o.name.clone();
        Arc::make_mut(&mut s.shapes).push(o);
        let index = s.shapes.len() - 1;
        let props = |first| {
            Arc::new(Blob {
                name: "ctrlProps/ctrlProp".into(),
                ext: "xml".into(),
                ctype: "application/vnd.ms-excel.controlproperties+xml".into(),
                bytes: props_of(kind, &l, first).into_bytes(),
                links: Vec::new(),
            })
        };
        let frag = Frag {
            xml: format!(
                "<control shapeId=\"{id}\" r:id=\"{REL}0\" name=\"{name}\">{}</control>",
                control_pr(kind)
            )
            .into(),
            links: vec![Link {
                kind: format!("{RELS}/ctrlProp"),
                to: Target::Part(props(false)),
            }],
        };
        let x = Arc::make_mut(&mut s.extra);
        x.controls.push(Control {
            id,
            ole: false,
            frag,
        });
        // オプション ボタンの組の始めには、印を付ける
        let first = kind == Kind::Radio && {
            let s = &self.sheets[sheet];
            self.radios(sheet, &s.shapes[index]).len() == 1
        };
        let x = Arc::make_mut(&mut self.sheets[sheet].extra);
        if first && let Some(c) = x.controls.last_mut() {
            c.frag.links[0].to = Target::Part(props(true));
        }
        let vml = Frag {
            xml: vml_of(kind, &l, id, n, first, place).into(),
            links: Vec::new(),
        };
        x.vml.push((id, vml));
        // 横に長く引いたら、横向き
        if kind == Kind::Scroll && w > h {
            put(x, id, "horiz", Some("1"));
        }
        Some(index)
    }

    /// 今の設定。
    pub fn control_setup(&self, ctx: &Context, sheet: usize, o: &Object) -> Option<(Kind, Setup)> {
        let p: Props = self.control_props(ctx, sheet, o)?;
        if matches!(p.kind, Kind::Ole | Kind::Other) {
            return None;
        }
        let has = known(p.kind)?.text.is_some();
        let f = |f: &Option<Formula>| {
            let t = f.as_ref().map_or("", |f| &*f.text);
            t.trim_start_matches('=').to_owned()
        };
        let setup = Setup {
            text: has.then(|| crate::shape::text(o)).flatten(),
            link: f(&p.link),
            range: f(&p.range),
            min: p.min,
            max: p.max,
            step: p.step,
            page: p.page,
            wide: p.wide,
        };
        Some((p.kind, setup))
    }

    /// 設定を変える。
    pub fn set_control_setup(
        &mut self,
        ctx: &Context,
        sheet: usize,
        shape: usize,
        new: &Setup,
        look: &Look,
    ) {
        let o = self.sheets[sheet].shapes[shape].clone();
        let (Some((kind, old)), Sort::Control(id)) = (self.control_setup(ctx, sheet, &o), o.sort())
        else {
            return;
        };
        if let Some(t) = &new.text
            && Some(t) != old.text.as_ref()
        {
            let o = &mut Arc::make_mut(&mut self.sheets[sheet].shapes)[shape];
            crate::shape::edit(o, look, &Edit::Text(t.clone()));
        }
        // オプション ボタンのつながるセルは、組の始めのものが持つ
        let group: Vec<u32> = if kind == Kind::Radio {
            let s = &self.sheets[sheet];
            let ids = self.radios(sheet, &o).into_iter();
            ids.filter_map(|i| match s.shapes[i].sort() {
                Sort::Control(id) => Some(id),
                _ => None,
            })
            .collect()
        } else {
            vec![id]
        };
        let x = Arc::make_mut(&mut self.sheets[sheet].extra);
        let some = |t: &str| Some(t.trim().to_owned()).filter(|t| !t.is_empty());
        if new.link != old.link {
            for (i, id) in group.iter().enumerate() {
                put(
                    x,
                    *id,
                    "fmlaLink",
                    some(&new.link).filter(|_| i == 0).as_deref(),
                );
            }
        }
        if new.range != old.range {
            put(x, id, "fmlaRange", some(&new.range).as_deref());
        }
        for (name, a, b) in [
            ("min", old.min, new.min),
            ("max", old.max, new.max),
            ("inc", old.step, new.step),
            ("page", old.page, new.page),
        ] {
            if a != b {
                put(x, id, name, Some(&b.to_string()));
            }
        }
        if old.wide != new.wide {
            put(x, id, "horiz", new.wide.then_some("1"));
        }
        if matches!(kind, Kind::Spin | Kind::Scroll)
            && let Some(p) = self.control_props(ctx, sheet, &o)
        {
            let v = p.value.clamp(new.min, new.max.max(new.min));
            let x = Arc::make_mut(&mut self.sheets[sheet].extra);
            put(x, id, "val", Some(&v.to_string()));
        }
    }

    /// 写したコントロールに自分の設定を付ける。設定の見つからないものは除く。
    pub fn tidy_controls(&mut self) {
        for i in 0..self.sheets.len() {
            let s = &self.sheets[i];
            let mut seen = HashSet::new();
            let mut todo = Vec::new();
            for (k, o) in s.shapes.iter().enumerate() {
                if let Sort::Control(id) = o.sort()
                    && (!seen.insert(id) || !s.extra.controls.iter().any(|c| c.id == id))
                {
                    todo.push((k, id));
                }
            }
            let look = if todo.is_empty() {
                continue;
            } else {
                crate::shape::look(self)
            };
            let mut lost = Vec::new();
            for (k, id) in todo {
                // このシートのものを先に探す
                let own = std::iter::once(&self.sheets[i]).chain(self.sheets.iter());
                let from = (own.clone())
                    .find_map(|s| s.extra.controls.iter().find(|c| c.id == id).cloned());
                let vml = own
                    .clone()
                    .find_map(|s| s.extra.vml.iter().find(|v| v.0 == id).cloned());
                let (Some(mut c), Some((_, mut v))) = (from, vml) else {
                    lost.push(k);
                    continue;
                };
                let new = self.free_control(i);
                let (a, b) = (format!("_x0000_s{id}\""), format!("_x0000_s{new}\""));
                v.xml = v.xml.replace(&a, &b).into();
                let shape_id = |n: u32| format!("shapeId=\"{n}\"");
                c.frag.xml = c.frag.xml.replace(&shape_id(id), &shape_id(new)).into();
                c.id = new;
                let s = &mut self.sheets[i];
                let o = &mut Arc::make_mut(&mut s.shapes)[k];
                let xml = o.xml.replace(&a, &b);
                o.xml = crate::shape::set_id(&xml, new).unwrap_or(xml).into();
                o.view = Arc::new(crate::shape::view(&o.xml, &o.links, &look));
                let x = Arc::make_mut(&mut s.extra);
                x.controls.push(c);
                x.vml.push((new, v));
            }
            for k in lost.into_iter().rev() {
                Arc::make_mut(&mut self.sheets[i].shapes).remove(k);
            }
        }
    }
}
