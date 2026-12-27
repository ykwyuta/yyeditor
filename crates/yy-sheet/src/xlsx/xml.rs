//! 小さな XML の読み取り（順に読むだけで、木は作らない）。
//!
//! `.xlsx` に出てくる範囲の XML を扱う: 要素・属性・文字・CDATA・コメント・処理命令。名前空間の接頭辞は
//! 外して、要素は局所名で返す。文書型宣言（DTD）は受け付けないので、実体の展開で膨らむことはない。

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{self, Read};

use super::zip::invalid;

/// 入れ子の深さの上限。
const MAX_DEPTH: usize = 256;
/// 1 つのタグ・文字の並びの長さの上限。
const MAX_TOKEN: usize = 32 << 20;

/// 要素の始まり。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tag<'a> {
    /// 局所名
    pub name: &'a str,
    /// 接頭辞（なければ空）
    pub prefix: &'a str,
    attrs: &'a str,
}

/// 出来事。
#[derive(Clone, Copy, Debug)]
pub(crate) enum Event<'a> {
    Start(Tag<'a>),
    /// 要素の終わり（局所名）
    End(&'a str),
    /// 文字（実体を戻す前。[`unescape`]）
    Text(&'a str),
    /// CDATA の中身
    Raw(&'a str),
    Eof,
}

/// 属性（名前・実体を戻す前の値）。
pub(crate) struct Attrs<'a>(&'a str);

impl<'a> Iterator for Attrs<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let s = self.0.trim_start();
        let eq = s.find('=')?;
        let name = s[..eq].trim_end();
        let rest = s[eq + 1..].trim_start();
        let q = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = rest[1..].find(q)?;
        self.0 = &rest[end + 2..];
        Some((name, &rest[1..=end]))
    }
}

/// タグの全体（`<a b="c">`）の属性。
pub(crate) fn attrs_of(tag: &str) -> Attrs<'_> {
    let body = tag.trim_start_matches('<').trim_end_matches('>');
    let body = body.strip_suffix('/').unwrap_or(body);
    let end = body
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(body.len());
    Attrs(&body[end..])
}

impl<'a> Tag<'a> {
    pub(crate) fn attrs(&self) -> Attrs<'a> {
        Attrs(self.attrs)
    }

    /// 接頭辞のない属性の値（実体を戻す前）。
    pub(crate) fn raw(&self, name: &str) -> Option<&'a str> {
        self.attrs().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    pub(crate) fn attr(&self, name: &str) -> Option<Cow<'a, str>> {
        self.raw(name).map(unescape)
    }

    /// 関連の番号（`r:id`・`r:embed` など、接頭辞の付いた属性）。
    pub(crate) fn rel(&self, name: &str) -> Option<Cow<'a, str>> {
        self.attrs()
            .find(|(n, _)| n.split_once(':').is_some_and(|(_, l)| l == name))
            .map(|(_, v)| unescape(v))
    }

    pub(crate) fn num<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.raw(name)?.trim().parse().ok()
    }

    /// 真偽値の属性（`1`・`true`・`on`）。
    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.raw(name)
            .map(|v| matches!(v.trim(), "1" | "true" | "on"))
    }
}

/// 小さい部分を木にした要素（設定など、大きさの限られたところに使う）。
#[derive(Clone, Debug, Default)]
pub(crate) struct Elem {
    /// 局所名
    pub(crate) name: String,
    pub(crate) prefix: String,
    attrs: String,
    pub(crate) text: String,
    pub(crate) kids: Vec<Elem>,
}

/// 1 つの木の要素の数の上限。
const MAX_ELEMS: usize = 2_000_000;

impl Elem {
    pub(crate) fn of(t: &Tag<'_>) -> Elem {
        Elem {
            name: t.name.to_owned(),
            prefix: t.prefix.to_owned(),
            attrs: t.attrs.to_owned(),
            ..Elem::default()
        }
    }

    /// 文書の全体（一番外の要素）。
    pub(crate) fn parse(b: &[u8]) -> io::Result<Elem> {
        let mut x = Xml::new(b);
        loop {
            match x.next()? {
                Event::Start(t) => {
                    let head = Elem::of(&t);
                    return x.tree(head);
                }
                Event::Eof => return Ok(Elem::default()),
                _ => {}
            }
        }
    }

    pub(crate) fn tag(&self) -> Tag<'_> {
        Tag {
            name: &self.name,
            prefix: &self.prefix,
            attrs: &self.attrs,
        }
    }

    pub(crate) fn kid(&self, name: &str) -> Option<&Elem> {
        self.kids.iter().find(|k| k.name == name)
    }

    pub(crate) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Elem> + 'a {
        self.kids.iter().filter(move |k| k.name == name)
    }

    /// 属性の値（なければ空）。
    pub(crate) fn str(&self, name: &str) -> String {
        self.tag().attr(name).unwrap_or_default().into_owned()
    }

    /// 接頭辞のない属性の値を変える（なければ足す）。
    pub(crate) fn set(&mut self, name: &str, value: &str) {
        let mut out = String::new();
        let mut done = false;
        for (n, v) in self.tag().attrs() {
            if n == name {
                done = true;
                let _ = write!(out, " {n}=\"{}\"", esc(value));
            } else {
                let _ = write!(out, " {n}=\"{}\"", v.replace('"', "&quot;"));
            }
        }
        if !done {
            let _ = write!(out, " {name}=\"{}\"", esc(value));
        }
        self.attrs = out;
    }

    /// 名前（`x14:` などの接頭辞が付いていてもよい）だけの要素。
    pub(crate) fn named(name: &str) -> Elem {
        let (prefix, name) = name.split_once(':').unwrap_or(("", name));
        Elem {
            name: name.to_owned(),
            prefix: prefix.to_owned(),
            ..Elem::default()
        }
    }

    /// 属性を 1 つ持つ要素。
    pub(crate) fn with(name: &str, attr: &str, value: &(impl std::fmt::Display + ?Sized)) -> Elem {
        let mut e = Elem::named(name);
        let _ = write!(e.attrs, " {attr}=\"{}\"", esc(&value.to_string()));
        e
    }

    /// 属性を除く。
    pub(crate) fn unset(&mut self, name: &str) {
        let mut out = String::new();
        for (n, v) in self.tag().attrs().filter(|a| a.0 != name) {
            let _ = write!(out, " {n}=\"{}\"", v.replace('"', "&quot;"));
        }
        self.attrs = out;
    }

    /// 接頭辞の付いた属性を除く（宣言のない別の部品に移すとき）。
    pub(crate) fn unset_prefixed(&mut self) {
        let names = self
            .tag()
            .attrs()
            .map(|a| a.0)
            .filter(|n| n.contains(':') && !n.starts_with("xmlns"));
        for n in names.map(str::to_owned).collect::<Vec<_>>() {
            self.unset(&n);
        }
    }

    /// 要素の番号（`xr10:uid` など）を除く。
    pub(crate) fn unset_uid(&mut self) {
        let names = self.tag().attrs().map(|a| a.0);
        let names: Vec<String> = names
            .filter(|n| n.ends_with(":uid"))
            .map(str::to_owned)
            .collect();
        names.iter().for_each(|n| self.unset(n));
    }

    /// 属性を足す（` a="b"` の形。同じ名前がないこと）。
    pub(crate) fn add_attrs(&mut self, s: &str) {
        self.attrs.push_str(s);
    }

    pub(crate) fn on(&self, name: &str) -> bool {
        self.tag().flag(name) == Some(true)
    }
}

/// 読み取り器。
pub(crate) struct Xml<R> {
    r: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    eof: bool,
    /// 開いている要素の名前（接頭辞付き）をつないだものと、それぞれの長さ
    names: String,
    lens: Vec<usize>,
    /// 空の要素（`<a/>`）の、終わりをまだ返していない
    pending: bool,
    /// 直前に閉じた要素を次に外す
    pop: bool,
    started: bool,
}

fn local(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}

fn bad(msg: &str) -> io::Error {
    invalid(format!("ファイルの中の XML が正しくありません（{msg}）"))
}

fn utf8(b: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(b).map_err(|_| bad("文字コードが UTF-8 ではありません"))
}

impl<R: Read> Xml<R> {
    pub(crate) fn new(r: R) -> Xml<R> {
        Xml {
            r,
            buf: vec![0; 64 << 10],
            pos: 0,
            len: 0,
            eof: false,
            names: String::new(),
            lens: Vec::new(),
            pending: false,
            pop: false,
            started: false,
        }
    }

    pub(crate) fn inner(&self) -> &R {
        &self.r
    }

    /// 開いている要素の数。
    pub(crate) fn depth(&self) -> usize {
        self.lens.len() - usize::from(self.pop)
    }

    /// 続きを読み込む（終わりなら `false`）。
    fn fill(&mut self) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 {
            self.buf.copy_within(self.pos..self.len, 0);
            self.len -= self.pos;
            self.pos = 0;
        }
        if self.len == self.buf.len() {
            if self.len >= MAX_TOKEN {
                return Err(bad("1 つの要素が長すぎます"));
            }
            self.buf.resize(self.len * 2, 0);
        }
        loop {
            match self.r.read(&mut self.buf[self.len..]) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(n) => {
                    self.len += n;
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// `pos` から `pat` を探す（見つかった位置の、`pos` からの長さ）。
    fn find(&mut self, from: usize, pat: &[u8]) -> io::Result<Option<usize>> {
        let mut start = from;
        loop {
            let hay = &self.buf[self.pos..self.len];
            if start < hay.len()
                && let Some(i) = memchr::memmem::find(&hay[start..], pat)
            {
                return Ok(Some(start + i));
            }
            start = hay.len().saturating_sub(pat.len() - 1).max(from);
            if !self.fill()? {
                return Ok(None);
            }
        }
    }

    /// タグの終わりの `>` の位置（引用符の中を除く）。
    fn tag_end(&mut self) -> io::Result<usize> {
        let mut i = 1;
        let mut quote = 0u8;
        loop {
            let hay = &self.buf[self.pos..self.len];
            while i < hay.len() {
                let c = hay[i];
                if quote != 0 {
                    match memchr::memchr(quote, &hay[i..]) {
                        Some(k) => {
                            i += k;
                            quote = 0;
                        }
                        None => {
                            i = hay.len();
                            continue;
                        }
                    }
                } else if c == b'>' {
                    return Ok(i);
                } else if c == b'"' || c == b'\'' {
                    quote = c;
                }
                i += 1;
            }
            if !self.fill()? {
                return Err(bad("途中で終わっています"));
            }
        }
    }

    pub(crate) fn next(&mut self) -> io::Result<Event<'_>> {
        if self.pop {
            self.pop = false;
            let n = self.lens.pop().unwrap_or(0);
            self.names.truncate(self.names.len() - n);
        }
        if self.pending {
            self.pending = false;
            self.pop = true;
            let n = self.lens.last().copied().unwrap_or(0);
            return Ok(Event::End(local(&self.names[self.names.len() - n..]).1));
        }
        if !self.started {
            self.started = true;
            while self.len < 3 && self.fill()? {}
            if self.buf[..self.len].starts_with(&[0xEF, 0xBB, 0xBF]) {
                self.pos = 3;
            } else if self.buf[..self.len].starts_with(&[0xFF, 0xFE])
                || self.buf[..self.len].starts_with(&[0xFE, 0xFF])
            {
                return Err(bad("UTF-16 の XML には対応していません"));
            }
        }
        loop {
            if self.pos == self.len && !self.fill()? {
                if !self.lens.is_empty() {
                    return Err(bad("途中で終わっています"));
                }
                return Ok(Event::Eof);
            }
            if self.buf[self.pos] != b'<' {
                let n = match self.find(0, b"<")? {
                    Some(n) => n,
                    None => self.len - self.pos,
                };
                let t = self.pos..self.pos + n;
                self.pos += n;
                if self.lens.is_empty() {
                    continue;
                }
                return Ok(Event::Text(utf8(&self.buf[t])?));
            }
            while self.len - self.pos < 9 && self.fill()? {}
            let head = &self.buf[self.pos..self.len];
            if head.starts_with(b"<!--") {
                let n = self.find(4, b"-->")?.ok_or_else(|| bad("コメント"))?;
                self.pos += n + 3;
                continue;
            }
            if head.starts_with(b"<?") {
                let n = self.find(2, b"?>")?.ok_or_else(|| bad("処理命令"))?;
                self.pos += n + 2;
                continue;
            }
            if head.starts_with(b"<![CDATA[") {
                let n = self.find(9, b"]]>")?.ok_or_else(|| bad("CDATA"))?;
                let t = self.pos + 9..self.pos + n;
                self.pos += n + 3;
                return Ok(Event::Raw(utf8(&self.buf[t])?));
            }
            if head.starts_with(b"<!") {
                return Err(bad("文書型宣言は使えません"));
            }
            let n = self.tag_end()?;
            let t = self.pos + 1..self.pos + n;
            self.pos += n + 1;
            let body = utf8(&self.buf[t])?;
            if let Some(name) = body.strip_prefix('/') {
                let name = name.trim_end();
                let n = self.lens.last().copied().unwrap_or(0);
                if self.lens.is_empty() || self.names[self.names.len() - n..] != *name {
                    return Err(bad("要素の対応が合いません"));
                }
                self.pop = true;
                return Ok(Event::End(local(name).1));
            }
            let (body, empty) = match body.strip_suffix('/') {
                Some(b) => (b, true),
                None => (body, false),
            };
            let end = body
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(body.len());
            let name = &body[..end];
            if name.is_empty() {
                return Err(bad("要素の名前がありません"));
            }
            if self.lens.len() >= MAX_DEPTH {
                return Err(bad("入れ子が深すぎます"));
            }
            self.names.push_str(name);
            self.lens.push(name.len());
            self.pending = empty;
            let (prefix, name) = local(name);
            return Ok(Event::Start(Tag {
                name,
                prefix,
                attrs: &body[end..],
            }));
        }
    }

    /// 今開いた要素の中身を読み飛ばす（`Start` を受け取った直後に呼ぶ）。
    pub(crate) fn skip(&mut self) -> io::Result<()> {
        let mut open = 1usize;
        while open > 0 {
            match self.next()? {
                Event::Start(_) => open += 1,
                Event::End(_) => open -= 1,
                Event::Eof => break,
                _ => {}
            }
        }
        Ok(())
    }

    /// 今開いた要素（`head`）の中身を木にする。
    pub(crate) fn tree(&mut self, head: Elem) -> io::Result<Elem> {
        let mut open = vec![head];
        let mut count = 0;
        loop {
            match self.next()? {
                Event::Start(t) => {
                    count += 1;
                    if count > MAX_ELEMS {
                        return Err(bad("要素が多すぎます"));
                    }
                    open.push(Elem::of(&t));
                }
                Event::Text(t) => {
                    if let Some(e) = open.last_mut()
                        && (e.kids.is_empty() || !t.trim().is_empty())
                    {
                        e.text.push_str(&unescape(t));
                    }
                }
                Event::Raw(t) => {
                    if let Some(e) = open.last_mut() {
                        e.text.push_str(t);
                    }
                }
                Event::End(_) | Event::Eof => {
                    let done = open.pop().unwrap_or_default();
                    match open.last_mut() {
                        Some(p) => p.kids.push(done),
                        None => return Ok(done),
                    }
                }
            }
        }
    }

    /// 今開いた要素の中の文字をつなげたもの（中の要素の文字も含む）。
    pub(crate) fn text(&mut self) -> io::Result<String> {
        let mut open = 1usize;
        let mut out = String::new();
        while open > 0 {
            match self.next()? {
                Event::Start(_) => open += 1,
                Event::End(_) => open -= 1,
                Event::Text(t) => out.push_str(&unescape(t)),
                Event::Raw(t) => out.push_str(t),
                Event::Eof => break,
            }
            if out.len() > MAX_TOKEN {
                return Err(bad("文字列が長すぎます"));
            }
        }
        Ok(out)
    }
}

/// 実体（`&amp;`・`&#10;`）と改行を戻す。知らない実体はそのまま残す。
pub(crate) fn unescape(s: &str) -> Cow<'_, str> {
    if memchr::memchr2(b'&', b'\r', s.as_bytes()).is_none() {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = memchr::memchr2(b'&', b'\r', rest.as_bytes()) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix('\r') {
            out.push('\n');
            rest = r.strip_prefix('\n').unwrap_or(r);
            continue;
        }
        let hit = rest.as_bytes()[..rest.len().min(12)]
            .iter()
            .position(|b| *b == b';')
            .and_then(|end| {
                let c = match &rest[1..end] {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    e => {
                        let n = match e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                            Some(h) => u32::from_str_radix(h, 16).ok()?,
                            None => e.strip_prefix('#')?.parse().ok()?,
                        };
                        char::from_u32(n)?
                    }
                };
                Some((c, end + 1))
            });
        match hit {
            Some((c, n)) => {
                out.push(c);
                rest = &rest[n..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// 文字列の `_xHHHH_`（XML に書けない文字）を戻す。
pub(crate) fn decode_x(s: &str) -> Cow<'_, str> {
    if !s.contains("_x") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut units: Vec<u16> = Vec::new();
    let mut rest = s;
    let flush = |out: &mut String, units: &mut Vec<u16>| {
        out.push_str(&String::from_utf16_lossy(units));
        units.clear();
    };
    while !rest.is_empty() {
        let b = rest.as_bytes();
        if b.len() >= 7
            && b.starts_with(b"_x")
            && b[6] == b'_'
            && b[2..6].iter().all(u8::is_ascii_hexdigit)
        {
            units.push(u16::from_str_radix(&rest[2..6], 16).unwrap_or(0));
            rest = &rest[7..];
            continue;
        }
        flush(&mut out, &mut units);
        let c = rest.chars().next().unwrap_or('_');
        let next = rest[c.len_utf8()..]
            .find('_')
            .map_or(rest.len(), |i| i + c.len_utf8());
        out.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    flush(&mut out, &mut units);
    Cow::Owned(out)
}

/// XML の文字にする（属性の値にも使える）。セルの文字列では、書けない文字と `_xHHHH_` に見える並びも
/// Excel の書き方にする。
pub(crate) fn escape(s: &str, cell: bool, out: &mut String) {
    let b = s.as_bytes();
    for (i, c) in s.char_indices() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' if cell => out.push(c),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\0'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => {
                if cell {
                    out.push_str(&format!("_x{:04X}_", c as u32));
                }
            }
            '_' if cell
                && b[i..].starts_with(b"_x")
                && b.get(i + 6) == Some(&b'_')
                && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit) =>
            {
                out.push_str("_x005F_");
            }
            c => out.push(c),
        }
    }
}

/// 数の書き方。とても大きい・小さい数は指数にする（桁を並べて書くと、Excel がファイルごと開かない）。
pub(crate) struct Num(pub f64);

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let a = self.0.abs();
        if a == 0.0 || (1e-5..1e15).contains(&a) {
            write!(f, "{}", self.0)
        } else {
            write!(f, "{:E}", self.0)
        }
    }
}

/// 属性の値・要素の文字。
pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    escape(s, false, &mut o);
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 バイトずつ渡す（境目の処理を確かめる）。
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(1).min(b.len());
            b[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    fn events(s: &str) -> io::Result<String> {
        fn run(r: impl Read) -> io::Result<String> {
            let mut x = Xml::new(r);
            let mut out = String::new();
            loop {
                match x.next()? {
                    Event::Start(t) => {
                        out += &format!("<{}", t.name);
                        for (k, v) in t.attrs() {
                            out += &format!(" {k}={}", unescape(v));
                        }
                        out += ">";
                    }
                    Event::End(n) => out += &format!("</{n}>"),
                    Event::Text(t) => out += &unescape(t),
                    Event::Raw(t) => out += t,
                    Event::Eof => return Ok(out),
                }
            }
        }
        let a = run(s.as_bytes());
        let b = run(Slow(s.as_bytes()));
        assert_eq!(a.as_ref().ok(), b.as_ref().ok());
        a
    }

    #[test]
    fn reads_events() {
        assert_eq!(
            events(
                "\u{FEFF}<?xml version=\"1.0\"?>\n<!-- a > b --><x:a r:id='1&amp;' b=\"x>y\"><b/>t&lt;&#x3042;&foo;<![CDATA[<&>]]></x:a>"
            )
            .unwrap(),
            "<a r:id=1& b=x>y><b></b>t<あ&foo;<&></a>"
        );
        for s in [
            "<a>",
            "<a></b>",
            "<a",
            "<!DOCTYPE a [<!ENTITY x \"y\">]><a>&x;</a>",
            "</a>",
            "<a><!-- ",
            "< a/>",
        ] {
            assert!(events(s).is_err(), "{s}");
        }
        assert!(events(&"<a>".repeat(1000)).is_err());
        assert_eq!(events("").unwrap(), "");
    }

    #[test]
    fn unknown_entities_stay() {
        for s in ["&#x110000;漢字", "&漢字漢字漢字", "&あ;", "&;", "&"] {
            assert_eq!(unescape(s), s);
        }
        assert_eq!(unescape("&#x6F22;&amp;字"), "漢&字");
    }

    #[test]
    fn cell_text_escapes() {
        for s in [
            "a\u{1}b",
            "_x0041_",
            "_x",
            "あ_x3042",
            "a\r\nb",
            "𠮷<&>\"",
            "__x0041__",
        ] {
            let mut o = String::new();
            escape(s, true, &mut o);
            assert_eq!(decode_x(&unescape(&o)), *s, "{o}");
        }
        assert_eq!(decode_x("_x3042__xD842__xDFB7_x"), "あ𠮷x");
    }
}
