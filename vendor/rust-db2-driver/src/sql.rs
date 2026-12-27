//! SQL statements over a DRDA connection: dynamic SQL in the sections of
//! the NULLID.SYSSH200 package that Db2 provides for dynamic SQL.

use crate::bind::parameter_data;
use crate::client::{Connection, Error, Result, ebc_padded, hex};
use crate::ddm::{Dss, Object, cp};

/// The SQL communication area returned by the server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlCa {
    pub sqlcode: i32,
    pub sqlstate: String,
    pub errproc: String,
    pub errd: [i32; 6],
    pub warn: String,
    /// Message tokens (SQLERRMC).
    pub tokens: Vec<String>,
}

impl SqlCa {
    pub fn ok() -> SqlCa {
        SqlCa {
            sqlstate: "00000".into(),
            ..SqlCa::default()
        }
    }
}

/// Reads an SQLCARD (SQLCAGRP); `le`: integers are little-endian.
pub fn parse_sqlca(d: &[u8], le: bool) -> SqlCa {
    parse_sqlca_len(d, le).0
}

/// An SQLCA and the bytes it takes (with its null indicator).
fn parse_sqlca_len(d: &[u8], le: bool) -> (SqlCa, usize) {
    if d.first() != Some(&0) {
        return (SqlCa::ok(), 1);
    }
    if d.len() < 19 {
        return (SqlCa::ok(), d.len());
    }
    let int = |b: &[u8]| -> i32 {
        let a = [b[0], b[1], b[2], b[3]];
        if le {
            i32::from_le_bytes(a)
        } else {
            i32::from_be_bytes(a)
        }
    };
    let s = |b: &[u8]| String::from_utf8_lossy(b).to_string();
    let mut ca = SqlCa {
        sqlcode: int(&d[1..5]),
        sqlstate: s(&d[5..10]),
        errproc: s(&d[10..18]),
        ..SqlCa::default()
    };
    // SQLCAXGRP
    let mut i = 18;
    if d.get(i) == Some(&0) {
        i += 1;
        for k in 0..6 {
            if i + 4 <= d.len() {
                ca.errd[k] = int(&d[i..i + 4]);
            }
            i += 4;
        }
        if i + 11 <= d.len() {
            ca.warn = s(&d[i..i + 11]);
        }
        i += 11;
        // SQLRDBNAME, SQLERRMSG_m, SQLERRMSG_s: 2-byte length + data
        let vc = |i: &mut usize| -> Vec<u8> {
            if *i + 2 > d.len() {
                return Vec::new();
            }
            let n = u16::from_be_bytes([d[*i], d[*i + 1]]) as usize;
            let v = d[*i + 2..(*i + 2 + n).min(d.len())].to_vec();
            *i += 2 + n;
            v
        };
        let _rdb = vc(&mut i);
        let m = vc(&mut i);
        let sm = vc(&mut i);
        let msg = if m.is_empty() { sm } else { m };
        ca.tokens = msg.split(|&b| b == 0xFF).map(s).collect();
    } else {
        i += 1;
    }
    (ca, i.min(d.len()))
}

/// A section of the dynamic SQL package.
pub(crate) fn pkgnamcsn(c: &Connection, section: u16) -> Vec<u8> {
    let mut v = c.rdbnam_param();
    v.extend(ebc_padded("NULLID", 18));
    v.extend(ebc_padded("SYSSH200", 18));
    // the consistency token is binary: these packages have "SYSLVL01"
    v.extend(b"SYSLVL01");
    v.extend(section.to_be_bytes());
    v
}

/// The SQLSTT object for a statement (UTF-8 text as the mixed string).
pub(crate) fn sqlstt(sql: &str) -> Object {
    let b = sql.as_bytes();
    let mut d = vec![0u8];
    d.extend((b.len() as u32).to_be_bytes());
    d.extend(b);
    d.push(0xFF);
    Object {
        cp: cp::SQLSTT,
        data: d,
    }
}

impl Connection {
    pub(crate) fn little_endian(&self) -> bool {
        self.server_typdef == "QTDSQLX86"
    }

    /// The SQLCA of a reply chain (SQLCARD or the SQLCA in an SQLDARD).
    pub(crate) fn reply_sqlca(&self, r: &[Dss]) -> SqlCa {
        for d in r {
            if d.object.cp == cp::SQLCARD || d.object.cp == cp::SQLDARD {
                return parse_sqlca(&d.object.data, self.little_endian());
            }
        }
        SqlCa::ok()
    }

    /// Executes a statement that returns no rows (EXCSQLIMM).
    pub fn execute(&mut self, sql: &str) -> Result<SqlCa> {
        let cmd = Object::new(cp::EXCSQLIMM).param(cp::PKGNAMCSN, &pkgnamcsn(self, 1));
        let r = self.exchange(&[(cmd, vec![sqlstt(sql)])])?;
        crate::client::check_errors(&r)?;
        Ok(self.reply_sqlca(&r))
    }

    /// Prepares and executes SQL with positional `?` parameters sent as SQLDTA.
    /// SQL failures, including a marker-count mismatch, are returned in `SqlCa`.
    pub fn execute_params(&mut self, sql: &str, params: &[Value]) -> Result<SqlCa> {
        let data = parameter_data(params)?;
        let pkg = pkgnamcsn(self, 1);
        let prp = Object::new(cp::PRPSQLSTT).param(cp::PKGNAMCSN, &pkg);
        let r = self.exchange(&[(prp, vec![sqlstt(sql)])])?;
        crate::client::check_errors(&r)?;
        let ca = self.reply_sqlca(&r);
        if ca.sqlcode < 0 {
            return Ok(ca);
        }
        let cmd = Object::new(cp::EXCSQLSTT)
            .param(cp::PKGNAMCSN, &pkg)
            .param(cp::OUTEXP, &[0xF0]);
        let r = self.exchange(&[(cmd, data)])?;
        crate::client::check_errors(&r)?;
        Ok(self.reply_sqlca(&r))
    }

    pub fn commit(&mut self) -> Result<SqlCa> {
        let r = self.exchange(&[(Object::new(cp::RDBCMM), vec![])])?;
        crate::client::check_errors(&r)?;
        Ok(self.reply_sqlca(&r))
    }

    pub fn rollback(&mut self) -> Result<SqlCa> {
        let r = self.exchange(&[(Object::new(cp::RDBRLLBCK), vec![])])?;
        crate::client::check_errors(&r)?;
        Ok(self.reply_sqlca(&r))
    }

    /// Runs a query and returns all its rows (PRPSQLSTT, OPNQRY, then
    /// CNTQRY until the end of the data).
    pub fn query(&mut self, sql: &str) -> Result<Rows> {
        self.query_params(sql, &[])
    }

    /// Runs a query with positional `?` parameters, without SQL interpolation.
    /// Cast markers in SQL when Db2 cannot infer their types, e.g.
    /// `VALUES CAST(? AS BIGINT)`. `Null` is sent as a nullable VARCHAR.
    pub fn query_params(&mut self, sql: &str, params: &[Value]) -> Result<Rows> {
        let data = parameter_data(params)?;
        self.section = if self.section >= 65 || self.section < 2 {
            2
        } else {
            self.section + 1
        };
        let pkg = pkgnamcsn(self, self.section);
        let prp = Object::new(cp::PRPSQLSTT)
            .param(cp::PKGNAMCSN, &pkg)
            .param(cp::RTNSQLDA, &[0xF1])
            .param(cp::TYPSQLDA, &[0]);
        let r = self.exchange(&[(prp, vec![sqlstt(sql)])])?;
        crate::client::check_errors(&r)?;
        let ca = self.reply_sqlca(&r);
        if ca.sqlcode < 0 {
            return Ok(Rows {
                sqlca: ca,
                ..Rows::default()
            });
        }
        let described = r
            .iter()
            .find(|d| d.object.cp == cp::SQLDARD)
            .map(|d| parse_sqldard(&d.object.data, self.little_endian()))
            .unwrap_or_default();
        let opn = Object::new(cp::OPNQRY)
            .param(cp::PKGNAMCSN, &pkg)
            .param(cp::QRYBLKSZ, &QRYBLKSZ.to_be_bytes());
        let mut r = self.exchange(&[(opn, data)])?;
        crate::client::check_errors(&r)?;
        let mut rows = Rows::default();
        let Some(rm) = r.iter().find(|d| d.object.cp == cp::OPNQRYRM) else {
            rows.sqlca = self.reply_sqlca(&r);
            return Ok(rows);
        };
        let insid = rm.object.get(cp::QRYINSID).map(|o| o.data);
        let result = (|| {
            let Some(dsc) = r.iter().find(|d| d.object.cp == cp::QRYDSC) else {
                return Err(Error("OPNQRY reply without QRYDSC".into()));
            };
            rows.columns = parse_qrydsc(&dsc.object.data)?;
            if described.len() == rows.columns.len() {
                for (c, name) in rows.columns.iter_mut().zip(described) {
                    c.name = name;
                }
            }
            let mut data = Vec::new();
            // large objects arrive after the rows that refer to them, in order
            let mut large = Vec::new();
            let mut next_large = 0;
            loop {
                for d in &r {
                    if d.object.cp == cp::QRYDTA {
                        data.extend(&d.object.data);
                    }
                }
                let extdta: Vec<Vec<u8>> = r
                    .iter_mut()
                    .filter(|d| d.object.cp == cp::EXTDTA)
                    .map(|d| std::mem::take(&mut d.object.data))
                    .collect();
                let warning = std::mem::take(&mut rows.sqlca);
                let (done, ca) = self.decode_rows(&mut data, &mut rows, &mut large)?;
                for bytes in extdta {
                    let Some(&(row, col, unknown)) = large.get(next_large) else {
                        return Err(Error("unexpected large object data".into()));
                    };
                    next_large += 1;
                    rows.rows[row][col] = large_value(&rows.columns[col], unknown, &bytes)?;
                }
                if rows.sqlca.sqlcode == 0 && warning.sqlcode > 0 {
                    rows.sqlca = warning;
                }
                if done {
                    if ca.sqlcode != 100 || rows.sqlca.sqlcode <= 0 {
                        rows.sqlca = ca;
                    }
                    break;
                }
                if r.iter().any(|d| d.object.cp == cp::ENDQRYRM) {
                    rows.sqlca = self.reply_sqlca(&r);
                    break;
                }
                // more rows: continue the query
                let mut c = Object::new(cp::CNTQRY)
                    .param(cp::PKGNAMCSN, &pkg)
                    .param(cp::QRYBLKSZ, &QRYBLKSZ.to_be_bytes())
                    .param(cp::RTNEXTDTA, &[RTNEXTALL]);
                if let Some(id) = &insid {
                    c = c.param(cp::QRYINSID, id);
                }
                r = self.exchange(&[(c, vec![])])?;
                crate::client::check_errors(&r)?;
                if !r.iter().any(|d| d.object.cp == cp::QRYDTA) {
                    rows.sqlca = self.reply_sqlca(&r);
                    break;
                }
            }
            if rows.sqlca.sqlcode == 100 {
                rows.sqlca = SqlCa::ok();
            }
            if next_large != large.len() && rows.sqlca.sqlcode >= 0 {
                return Err(Error("large object data is missing".into()));
            }
            Ok(rows)
        })();
        // SYSSH200 cursors can remain open after the end-of-data SQLCA.
        // Release them before returning buffered rows, including decoding errors.
        if !r.iter().any(|d| d.object.cp == cp::ENDQRYRM) {
            let mut close = Object::new(cp::CLSQRY).param(cp::PKGNAMCSN, &pkg);
            if let Some(id) = &insid {
                close = close.param(cp::QRYINSID, id);
            }
            let closed = self.exchange(&[(close, vec![])]).and_then(|reply| {
                crate::client::check_errors(&reply)?;
                let ca = self.reply_sqlca(&reply);
                if ca.sqlcode < 0 {
                    return Err(Error(format!("close query failed: {ca:?}")));
                }
                Ok(())
            });
            if result.is_ok() {
                closed?;
            }
        }
        result
    }

    /// Decodes the complete rows in `data`, adds them to `rows` and leaves an
    /// incomplete row in `data`; true when the end of the data was reached.
    /// `large` lists the values that follow as EXTDTA objects.
    fn decode_rows(
        &self,
        data: &mut Vec<u8>,
        rows: &mut Rows,
        large: &mut Vec<Large>,
    ) -> Result<(bool, SqlCa)> {
        let mut used = 0;
        let check = || self.check_cancelled();
        let result = decode_block(data, self.little_endian(), &check, rows, large, &mut used);
        data.drain(..used);
        result
    }
}

/// `used` is set to the end of the last complete row.
fn decode_block(
    data: &[u8],
    le: bool,
    check: &dyn Fn() -> Result<()>,
    rows: &mut Rows,
    large: &mut Vec<Large>,
    used: &mut usize,
) -> Result<(bool, SqlCa)> {
    let mut i = 0;
    while i < data.len() {
        check()?;
        *used = i;
        match data[i] {
            // an SQLCA for the row: the end of the data, an error, or
            // a warning on the row that follows
            0x00 => {
                let (ca, n) = parse_sqlca_len(&data[i..], le);
                if ca.sqlcode == 100 || ca.sqlcode < 0 {
                    return Ok((true, ca));
                }
                i += n;
                // a null SQLDIAGGRP
                if data.get(i) == Some(&0xFF) && data.get(i + 1) == Some(&0) {
                    i += 1;
                }
                if rows.sqlca.sqlcode == 0 {
                    rows.sqlca = ca;
                }
            }
            0xFF => i += 1,
            b => return Err(Error(format!("unexpected row indicator {b:02X}"))),
        }
        // the row (group) is present
        let Some(&group) = data.get(i) else {
            return Ok((false, SqlCa::ok()));
        };
        i += 1;
        if group != 0 {
            continue;
        }
        let mut row = Vec::with_capacity(rows.columns.len());
        let mut pending = Vec::new();
        for (col, c) in rows.columns.iter().enumerate() {
            if c.nullable {
                // a row continued in the next query block
                let Some(&ind) = data.get(i) else {
                    return Ok((false, SqlCa::ok()));
                };
                i += 1;
                if ind != 0 {
                    row.push(Value::Null);
                    continue;
                }
            }
            match decode_value(c, data.get(i..).unwrap_or(&[]), le) {
                Ok((v, n)) => {
                    // a length other than 0: the data is in an EXTDTA
                    if is_large(c.drda_type) && data[i..i + n].iter().any(|&b| b != 0) {
                        let unknown = data[i..i + n].iter().all(|&b| b == 0xFF);
                        pending.push((rows.rows.len(), col, unknown));
                    }
                    row.push(v);
                    i += n;
                }
                Err(e) if e.0 == TRUNCATED => return Ok((false, SqlCa::ok())),
                Err(e) => return Err(e),
            }
        }
        rows.rows.push(row);
        large.append(&mut pending);
    }
    *used = i;
    Ok((false, SqlCa::ok()))
}

/// The error of a row whose data continues in the next query block.
const TRUNCATED: &str = "row data truncated";

/// Return all large object data with the rows (RTNEXTDTA).
const RTNEXTALL: u8 = 2;

/// The row and column of a large object, and whether its length is unknown.
type Large = (usize, usize, bool);

/// Large object: binary, single-byte, double-byte and mixed characters.
fn is_large(drda_type: u8) -> bool {
    matches!(drda_type, 0xC8 | 0xCA | 0xCC | 0xCE)
}

/// The value in an EXTDTA (with its null indicator when nullable). XML is
/// described as a BLOB: only its unknown length and XML declaration differ.
fn large_value(c: &Column, unknown: bool, d: &[u8]) -> Result<Value> {
    let d = match (c.nullable, d) {
        (true, [0, rest @ ..]) => rest,
        (true, [_, ..]) => return Ok(Value::Null),
        (true, []) => return Err(Error("empty large object data".into())),
        (false, d) => d,
    };
    Ok(match c.drda_type {
        0xCC => Value::Str(utf16(d)),
        0xC8 if !unknown || !d.starts_with(b"<?xml ") => Value::Bytes(d.to_vec()),
        _ => Value::Str(String::from_utf8_lossy(d).into_owned()),
    })
}

/// Graphic data: UTF-16, big-endian (CCSID 1200).
fn utf16(d: &[u8]) -> String {
    let units = d.as_chunks().0.iter().map(|b| u16::from_be_bytes(*b));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// The name of each column described by an SQLDARD. Empty when
/// the description is not understood: the names are only informative.
fn parse_sqldard(d: &[u8], le: bool) -> Vec<String> {
    let (_, n) = parse_sqlca_len(d, le);
    // after the SQLERRMSG fields: SQLDIAGGRP (always null here)
    let n = if d.first() == Some(&0) { n + 1 } else { n };
    let mut r = Reader { d, i: n, le };
    r.sqlda().unwrap_or_default()
}

struct Reader<'a> {
    d: &'a [u8],
    i: usize,
    le: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let v = self.d.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(v)
    }

    fn short(&mut self) -> Option<u16> {
        let b = self.take(2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    /// A string: 2-byte big-endian length and data.
    fn text(&mut self) -> Option<&'a [u8]> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().ok()?);
        self.take(n.into())
    }

    /// A string sent as mixed or as single-byte characters.
    fn either(&mut self) -> Option<&'a [u8]> {
        let (m, s) = (self.text()?, self.text()?);
        Some(if m.is_empty() { s } else { m })
    }

    /// Whether the nullable group is present.
    fn group(&mut self) -> Option<bool> {
        Some(self.take(1)? == [0])
    }

    /// SQLDHGRP, SQLNUMROW and each SQLDAGRP.
    fn sqlda(&mut self) -> Option<Vec<String>> {
        if self.group()? {
            // hold, return, scroll, sensitive, function code, key type
            self.take(12)?;
            self.text()?;
            self.either()?;
        }
        let n = self.short()?;
        let mut out = Vec::new();
        for _ in 0..n {
            // precision, scale, length
            self.take(2 + 2 + 8)?;
            let _type_and_ccsid = self.take(2 + 2)?;
            let mut name = String::new();
            if self.group()? {
                let _unnamed = self.short()?;
                name = String::from_utf8_lossy(self.either()?).into_owned();
                let _label = self.either()?;
                let _comments = self.either()?;
                if self.group()? {
                    // SQLUDTGRP: type, database, schema, name
                    self.take(4)?;
                    self.text()?;
                    self.either()?;
                    self.either()?;
                }
            }
            if self.group()? {
                // SQLDXGRP: member of key, updatable, generated, mode, then
                // database, correlation, base table, schema and column names
                self.take(8)?;
                self.text()?;
                for _ in 0..4 {
                    self.either()?;
                }
            }
            out.push(name);
        }
        Some(out)
    }
}

/// Query block size requested (bytes).
const QRYBLKSZ: u32 = 32767;

/// A column of a query result (FD:OCA description).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// DRDA data type (the nullable form is the odd code).
    pub drda_type: u8,
    pub nullable: bool,
    /// Length; for DECIMAL precision (high byte) and scale (low byte).
    pub len: u16,
    /// The column name, when the server describes it (else empty).
    pub name: String,
}

/// A SQL input parameter or output column value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    /// A decimal number as text: `-1234.50`.
    Dec(String),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rows {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
    pub sqlca: SqlCa,
}

/// The column descriptions of a QRYDSC: X'76' and continuation X'7F'
/// triplets list columns as (type, length) entries.
fn parse_qrydsc(d: &[u8]) -> Result<Vec<Column>> {
    let mut cols = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        let len = d[i] as usize;
        if len < 3 || i + len > d.len() {
            break;
        }
        if matches!(d[i + 1], 0x76 | 0x7f) {
            let mut k = i + 3;
            while k + 3 <= i + len {
                let t = d[k];
                cols.push(Column {
                    drda_type: t & 0xFE,
                    nullable: t & 1 == 1,
                    len: u16::from_be_bytes([d[k + 1], d[k + 2]]),
                    name: String::new(),
                });
                k += 3;
            }
        }
        i += len;
    }
    if cols.is_empty() {
        return Err(Error(format!("no columns in QRYDSC {}", hex(d))));
    }
    Ok(cols)
}

fn packed_text(b: &[u8], scale: usize) -> String {
    let mut digits = String::new();
    for (k, &x) in b.iter().enumerate() {
        digits.push((b'0' + (x >> 4)) as char);
        if k + 1 < b.len() {
            digits.push((b'0' + (x & 0x0F)) as char);
        }
    }
    let neg = matches!(b.last().map(|x| x & 0x0F), Some(0x0D | 0x0B));
    let digits = digits.trim_start_matches('0');
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = digits.split_at(digits.len() - scale);
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    s.push_str(int);
    if scale > 0 {
        s.push('.');
        s.push_str(frac);
    }
    s
}

/// Decodes one value; returns it and the bytes used.
fn decode_value(c: &Column, d: &[u8], le: bool) -> Result<(Value, usize)> {
    let need = |n: usize| -> Result<()> {
        if d.len() < n {
            Err(Error(TRUNCATED.into()))
        } else {
            Ok(())
        }
    };
    let int = |n: usize| -> i64 {
        let mut b = [0u8; 8];
        if le {
            b[..n].copy_from_slice(&d[..n]);
            let v = i64::from_le_bytes(b);
            let shift = 64 - 8 * n as u32;
            (v << shift) >> shift
        } else {
            b[8 - n..].copy_from_slice(&d[..n]);
            let v = i64::from_be_bytes(b);
            let shift = 64 - 8 * n as u32;
            (v << shift) >> shift
        }
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();
    Ok(match c.drda_type {
        0x02 => {
            need(4)?;
            (Value::Int(int(4)), 4)
        }
        0x04 => {
            need(2)?;
            (Value::Int(int(2)), 2)
        }
        0x16 => {
            need(8)?;
            (Value::Int(int(8)), 8)
        }
        0x0E => {
            let p = (c.len >> 8) as usize;
            let s = (c.len & 0xFF) as usize;
            let n = p / 2 + 1;
            need(n)?;
            (Value::Dec(packed_text(&d[..n], s)), n)
        }
        0x0A => {
            need(8)?;
            let b = [d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]];
            let v = if le {
                f64::from_le_bytes(b)
            } else {
                f64::from_be_bytes(b)
            };
            (Value::Float(v), 8)
        }
        0x0C => {
            need(4)?;
            let b = [d[0], d[1], d[2], d[3]];
            let v = if le {
                f32::from_le_bytes(b)
            } else {
                f32::from_be_bytes(b)
            };
            (Value::Float(v as f64), 4)
        }
        // fixed-length character, dates and times
        0x30 | 0x3C | 0x20 | 0x22 | 0x24 => {
            let n = c.len as usize;
            need(n)?;
            (Value::Str(text(&d[..n])), n)
        }
        0x26 => {
            let n = c.len as usize;
            need(n)?;
            (Value::Bytes(d[..n].to_vec()), n)
        }
        // varying-length character / binary: 2-byte length
        0x32 | 0x3E | 0x28 | 0x34 | 0x40 => {
            need(2)?;
            let n = u16::from_be_bytes([d[0], d[1]]) as usize;
            need(2 + n)?;
            let v = if c.drda_type == 0x28 {
                Value::Bytes(d[2..2 + n].to_vec())
            } else {
                Value::Str(text(&d[2..2 + n]))
            };
            (v, 2 + n)
        }
        // graphic: the length counts 2-byte characters
        0x36 => {
            let n = c.len as usize * 2;
            need(n)?;
            (Value::Str(utf16(&d[..n])), n)
        }
        0x38 | 0x3A => {
            need(2)?;
            let n = u16::from_be_bytes([d[0], d[1]]) as usize * 2;
            need(2 + n)?;
            (Value::Str(utf16(&d[2..2 + n])), 2 + n)
        }
        // large objects: the length; the data follows in an EXTDTA
        t if is_large(t) => {
            let n = (c.len & 0x7FFF) as usize;
            need(n)?;
            let v = match t {
                0xC8 => Value::Bytes(Vec::new()),
                _ => Value::Str(String::new()),
            };
            (v, n)
        }
        t => {
            return Err(Error(format!(
                "column type X'{t:02X}' (length {}) is not supported yet",
                c.len
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_decimals() {
        assert_eq!(packed_text(&[0x00, 0x00, 0x01, 0x23, 0x4C], 2), "12.34");
        assert_eq!(packed_text(&[0x00, 0x00, 0x00, 0x50, 0x0D], 2), "-5.00");
        assert_eq!(packed_text(&[0x0C], 0), "0");
    }

    /// The reply of Db2 12.1 to `SELECT id 番号, 店 ... FROM "売上"`, shortened.
    #[test]
    fn column_names() {
        let hex = "0000000000303030303053514C3132303135000000000000000000040000000700000000000000000000002020202020202020202020001259595445535420202020202020202020202000000000FF000100000000000000550000000000000000000200000000000400000000000000F10100000000000006E795AAE58FB700000000000000000000FF00000000000000000000065959544553540006E5A3B2E4B88A00000006E5A3B2E4B88A00000008444232494E5354310000000249440000000000003C00000000000000C10104B80000000003E5BA9700000000000000000000FF00000000000000000000065959544553540006E5A3B2E4B88A00000006E5A3B2E4B88A00000008444232494E53543100000003E5BA970000";
        let d: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let names = parse_sqldard(&d, true);
        assert_eq!(names, ["番号", "店"]);
        // cut anywhere: no names, no panic
        for n in 0..d.len() {
            assert!(parse_sqldard(&d[..n], true).is_empty(), "{n}");
        }
    }

    /// Query blocks may end anywhere in a row.
    #[test]
    fn rows_continue_in_the_next_block() {
        let column = |drda_type, len| Column {
            drda_type,
            nullable: true,
            len,
            name: String::new(),
        };
        let columns = vec![column(0x02, 4), column(0x32, 9), column(0xCE, 0x8004)];
        let mut data = Vec::new();
        for n in 1u8..4 {
            data.extend([0xFF, 0, 0, n, 0, 0, 0]);
            data.extend([0, 0, n]);
            data.extend(vec![b'a'; n.into()]);
            data.extend([0, 0, 0, 0, n - 1]);
        }
        data.extend([0xFF, 0xFF]);
        let read = |parts: &[&[u8]]| {
            let mut rows = Rows {
                columns: columns.clone(),
                ..Rows::default()
            };
            let (mut large, mut rest) = (Vec::new(), Vec::new());
            for p in parts {
                rest.extend(*p);
                let mut used = 0;
                let r = decode_block(&rest, true, &|| Ok(()), &mut rows, &mut large, &mut used);
                assert_eq!(r.unwrap(), (false, SqlCa::ok()));
                rest.drain(..used);
            }
            assert!(rest.is_empty());
            (rows.rows, large)
        };
        let (rows, large) = read(&[&data]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2][..2], [Value::Int(3), Value::Str("aaa".into())]);
        assert_eq!(large, [(1, 2, false), (2, 2, false)]);
        for i in 0..=data.len() {
            let (a, b) = data.split_at(i);
            assert_eq!(read(&[a, b]), (rows.clone(), large.clone()), "{i}");
        }
        let bytes: Vec<&[u8]> = data.chunks(1).collect();
        assert_eq!(read(&bytes), (rows, large));
    }

    #[test]
    fn graphic_and_large_values() {
        let mut c = Column {
            drda_type: 0x38,
            nullable: true,
            len: 20,
            name: String::new(),
        };
        let d = [0, 2, 0x67, 0x71, 0x4E, 0xAC, 9];
        assert_eq!(
            decode_value(&c, &d, true).unwrap(),
            (Value::Str("東京".into()), 6)
        );
        assert!(decode_value(&c, &d[..5], true).is_err());
        c.drda_type = 0xCC;
        let v = large_value(&c, false, &[0, 0x67, 0x71]).unwrap();
        assert_eq!(v, Value::Str("東".into()));
        c.drda_type = 0xC8;
        let v = |unknown, d: &[u8]| large_value(&c, unknown, d).unwrap();
        assert_eq!(v(false, b"\0a"), Value::Bytes(b"a".to_vec()));
        assert_eq!(v(true, b"\0a"), Value::Bytes(b"a".to_vec()));
        assert_eq!(v(true, b"\0<?xml ?>"), Value::Str("<?xml ?>".into()));
        assert_eq!(v(true, &[0xFF]), Value::Null);
        assert!(large_value(&c, true, &[]).is_err());
    }

    #[test]
    fn query_description() {
        let d = [
            0x18, 0x76, 0xD0, 0x02, 0x00, 0x04, 0x3F, 0x00, 0x14, 0x0F, 0x09, 0x02, 0x3D, 0x00,
            0x03, 0x21, 0x00, 0x0A, 0x05, 0x00, 0x02, 0x17, 0x00, 0x08, 0x09, 0x71, 0xE0, 0x54,
            0x00, 0x01, 0xD0, 0x00, 0x01,
        ];
        let c = parse_qrydsc(&d).unwrap();
        assert_eq!(c.len(), 7);
        assert_eq!(
            c[2],
            Column {
                drda_type: 0x0E,
                nullable: true,
                len: 0x0902,
                name: String::new(),
            }
        );
    }

    #[test]
    fn query_description_continues_after_84_columns() {
        let mut d = vec![255, 0x76, 0xd0];
        for _ in 0..84 {
            d.extend([0x03, 0, 4]);
        }
        d.extend([6, 0x7f, 0, 0x17, 0, 8]);
        let columns = parse_qrydsc(&d).unwrap();
        assert_eq!(columns.len(), 85);
        assert_eq!(columns[84].drda_type, 0x16);
        assert!(columns[84].nullable);
        assert_eq!(columns[84].len, 8);
    }
}
