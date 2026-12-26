//! 1 つの図形の XML の木。

use std::io;

use crate::xlsx::xml::{Event, Xml, unescape};

/// 1 つの図形の要素の数の上限。
const MAX_NODES: usize = 200_000;

#[derive(Debug, Default)]
pub(super) struct Node {
    /// 局所名
    pub(super) name: String,
    attrs: Vec<(String, String)>,
    pub(super) kids: Vec<Node>,
    pub(super) text: String,
}

impl Node {
    pub(super) fn parse(xml: &str) -> io::Result<Node> {
        let mut x = Xml::new(xml.as_bytes());
        let mut open = vec![Node::default()];
        let mut count = 0;
        loop {
            match x.next()? {
                Event::Eof => break,
                Event::Start(t) => {
                    count += 1;
                    if count > MAX_NODES {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "図形が複雑すぎます",
                        ));
                    }
                    open.push(Node {
                        name: t.name.to_owned(),
                        attrs: t
                            .attrs()
                            .map(|(k, v)| (k.to_owned(), unescape(v).into_owned()))
                            .collect(),
                        ..Node::default()
                    });
                }
                Event::End(_) => {
                    if open.len() > 1
                        && let Some(n) = open.pop()
                        && let Some(p) = open.last_mut()
                    {
                        p.kids.push(n);
                    }
                }
                Event::Text(t) => {
                    if let Some(n) = open.last_mut() {
                        n.text.push_str(&unescape(t));
                    }
                }
                Event::Raw(t) => {
                    if let Some(n) = open.last_mut() {
                        n.text.push_str(t);
                    }
                }
            }
        }
        Ok(open.swap_remove(0))
    }

    pub(super) fn kid(&self, name: &str) -> Option<&Node> {
        self.kids.iter().find(|n| n.name == name)
    }

    /// 子をたどる。
    pub(super) fn at(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |n, p| n.kid(p))
    }

    /// 属性（接頭辞はあってもなくてもよい）。
    pub(super) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name || k.rsplit_once(':').is_some_and(|x| x.1 == name))
            .map(|x| x.1.as_str())
    }

    pub(super) fn num(&self, name: &str) -> Option<f64> {
        let v: f64 = self.attr(name)?.trim().parse().ok()?;
        v.is_finite().then_some(v)
    }

    pub(super) fn on(&self, name: &str) -> Option<bool> {
        self.attr(name).map(|v| matches!(v, "1" | "true" | "on"))
    }
}
