//! ファイルマスク（WinSCP と同じ書き方。転送・同期・検索・表示の絞り込みに使う）。
//!
//! - マスクは `;` か `,` で区切って並べる。最初の `|` より後ろは「除く」マスク。
//! - `*` は 0 文字以上、`?` は 1 文字、`[a-z]`・`[!a-z]`（`[^a-z]`）は文字の集まり。大文字と小文字は
//!   区別しない。`*` と `*.*` はすべて、`*.` は拡張子のない名前に合う。
//! - 末尾が `/`（または `\`）のマスクはフォルダのマスク（`.git/`）。`/` を含むマスクは、最後の `/` の前を
//!   入っているフォルダのパス、後ろを名前に当てる（`/var/log/*.log`）。`./` で始まると基準のフォルダからの
//!   相対（[`FileMask::with_roots`]）。
//! - 大きさ・更新日時の条件を名前の後ろに付けられる: `*.log>1M`（1 MiB より大きい）、`*<=100K`、
//!   `*>=2024-01-01`（その日時以降）、`*>=1D`（1 日以内）、`*<1Y`（1 年より前）、`>=today`、`>=yesterday`。
//!   日時の単位は `S`（秒）・`N`（分）・`H`（時）・`D`（日）・`Y`（年）で、`1DS` のように `S` を付けると
//!   その単位の始まり（`1DS` は昨日の 0 時）。大きさの単位は `K`・`M`・`G`（1024 倍）。

use std::fmt;

/// マスクの読み違い（どこが読めないか）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskError {
    pub mask: String,
    pub message: String,
}

impl fmt::Display for MaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "マスク「{}」を読めません: {}", self.mask, self.message)
    }
}

impl std::error::Error for MaskError {}

/// 比べる相手（1 つのファイルかフォルダ）。
#[derive(Clone, Debug, Default)]
pub struct Candidate<'a> {
    /// 名前（パスを含まない）
    pub name: &'a str,
    /// 入っているフォルダのパス（`/` 区切り。手元のパスは `\` を `/` にして渡す）
    pub dir: &'a str,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// 更新日時（UNIX 時刻・秒）
    pub mtime: Option<i64>,
    /// 手元のファイルか（`./` の基準を選ぶ）
    pub local: bool,
}

/// 条件の境界（開いた `<`・`>`、閉じた `<=`・`>=`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Time {
    /// UNIX 時刻（秒。手元の時刻として読んだもの）
    Absolute(i64),
    /// 今から `secs` 秒前（`start` ならその単位の始まりに切り下げる）
    Relative {
        amount: i64,
        unit: char,
        start: bool,
    },
}

#[derive(Clone, Debug)]
struct Mask {
    /// 名前に当てる型（`None` はすべて）
    name: Option<Pattern>,
    /// フォルダのパスに当てる型（`None` は問わない）
    dir: Option<Pattern>,
    /// `./` で始まる相対のパス（基準のフォルダからの残り）
    relative_dir: Option<String>,
    low_size: Option<(Bound, u64)>,
    high_size: Option<(Bound, u64)>,
    low_time: Option<(Bound, Time)>,
    high_time: Option<(Bound, Time)>,
    /// フォルダのマスク（末尾が `/`）
    directory: bool,
}

/// 読んだファイルマスク。
#[derive(Clone, Debug, Default)]
pub struct FileMask {
    text: String,
    include_files: Vec<Mask>,
    exclude_files: Vec<Mask>,
    include_dirs: Vec<Mask>,
    exclude_dirs: Vec<Mask>,
    local_root: Option<String>,
    remote_root: Option<String>,
    /// 手元の時刻と UTC の差（秒。日付の条件を読むとき）
    utc_offset: i64,
    /// 「今」（UNIX 時刻・秒。`None` なら実行時の時刻）
    now: Option<i64>,
}

impl fmt::Display for FileMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl FileMask {
    /// すべてに合うマスク。
    pub fn all() -> FileMask {
        FileMask::default()
    }

    /// 何も指定していない（すべてに合う）か。
    pub fn is_empty(&self) -> bool {
        self.include_files.is_empty()
            && self.exclude_files.is_empty()
            && self.include_dirs.is_empty()
            && self.exclude_dirs.is_empty()
    }

    /// 書いたままの文字列。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// マスクを読む。
    pub fn parse(text: &str) -> Result<FileMask, MaskError> {
        let mut m = FileMask {
            text: text.to_owned(),
            ..FileMask::default()
        };
        let (include, exclude) = split_bar(text);
        for (part, include) in [(include, true), (exclude.unwrap_or(""), false)] {
            for item in split_list(part) {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let mask = parse_mask(item).map_err(|message| MaskError {
                    mask: item.to_owned(),
                    message,
                })?;
                let list = match (mask.directory, include) {
                    (false, true) => &mut m.include_files,
                    (false, false) => &mut m.exclude_files,
                    (true, true) => &mut m.include_dirs,
                    (true, false) => &mut m.exclude_dirs,
                };
                list.push(mask);
            }
        }
        Ok(m)
    }

    /// `./` で始まるマスクの基準のフォルダ（手元・接続先）を決める。
    pub fn with_roots(mut self, local: Option<&str>, remote: Option<&str>) -> FileMask {
        let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_owned();
        self.local_root = local.map(norm);
        self.remote_root = remote.map(norm);
        self
    }

    /// 日付の条件を読むときの「今」と時差（テスト・手元の時刻）を決める。
    pub fn with_clock(mut self, now: Option<i64>, utc_offset: i64) -> FileMask {
        self.now = now;
        self.utc_offset = utc_offset;
        self
    }

    fn now(&self) -> i64 {
        self.now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        })
    }

    /// `c` がマスクに合うか（含めるマスクのどれかに合い、除くマスクのどれにも合わない）。
    ///
    /// フォルダは、フォルダを含めるマスクがなければ含める（中身はそれぞれのマスクで選ぶ）。
    pub fn matches(&self, c: &Candidate<'_>) -> bool {
        let (include, exclude) = if c.is_dir {
            (&self.include_dirs, &self.exclude_dirs)
        } else {
            (&self.include_files, &self.exclude_files)
        };
        let included = include.is_empty() || include.iter().any(|m| self.mask_matches(m, c, true));
        included && !exclude.iter().any(|m| self.mask_matches(m, c, false))
    }

    /// フォルダ `c` が除くマスクで除かれているか（検索・同期でその中を辿らない）。
    pub fn excludes_dir(&self, c: &Candidate<'_>) -> bool {
        self.exclude_dirs
            .iter()
            .any(|m| self.mask_matches(m, c, false))
    }

    /// ファイルがフォルダのマスクも含めて合うか: 入っているフォルダ（の上のどれか）が除かれていたら
    /// 合わない。フォルダを含めるマスクがあれば、入っているフォルダのどれかが合う必要がある。
    pub fn matches_path(&self, c: &Candidate<'_>, base: &str) -> bool {
        if !self.matches(c) {
            return false;
        }
        let base = base.trim_end_matches('/');
        let rest = c.dir.strip_prefix(base).unwrap_or("");
        let mut dir = base.to_owned();
        let mut any_included = self.include_dirs.is_empty();
        for part in rest.split('/').filter(|p| !p.is_empty()) {
            let parent = if dir.is_empty() {
                "/".to_owned()
            } else {
                dir.clone()
            };
            let d = Candidate {
                name: part,
                dir: &parent,
                is_dir: true,
                size: None,
                mtime: None,
                local: c.local,
            };
            if self
                .exclude_dirs
                .iter()
                .any(|m| self.mask_matches(m, &d, false))
            {
                return false;
            }
            if self
                .include_dirs
                .iter()
                .any(|m| self.mask_matches(m, &d, true))
            {
                any_included = true;
            }
            dir = format!("{}/{part}", dir.trim_end_matches('/'));
        }
        any_included
    }

    fn mask_matches(&self, m: &Mask, c: &Candidate<'_>, include: bool) -> bool {
        let name_ok = m.name.as_ref().is_none_or(|p| p.matches(c.name));
        let dir_ok = match (&m.relative_dir, &m.dir) {
            (Some(rest), _) => {
                let root = if c.local {
                    self.local_root.as_deref()
                } else {
                    self.remote_root.as_deref()
                };
                match root {
                    Some(root) => {
                        let full = if rest.is_empty() {
                            root.to_owned()
                        } else {
                            format!("{root}/{rest}")
                        };
                        Pattern::new(&full).matches(&norm_dir(c.dir))
                    }
                    None => false,
                }
            }
            (None, Some(p)) => p.matches(&norm_dir(c.dir)),
            (None, None) => true,
        };
        let mut ok = name_ok && dir_ok;
        // フォルダを含めるマスクは、合ったフォルダの下のフォルダにも合う
        if !ok && include && c.is_dir && m.directory && c.dir != "/" && !c.dir.is_empty() {
            let dir = norm_dir(c.dir);
            if let Some(i) = dir.rfind('/') {
                let (parent, name) = (&dir[..i], &dir[i + 1..]);
                let parent = if parent.is_empty() { "/" } else { parent };
                ok = self.mask_matches(
                    m,
                    &Candidate {
                        name,
                        dir: parent,
                        ..c.clone()
                    },
                    include,
                );
            }
        }
        if !ok {
            return false;
        }
        if let Some((b, v)) = m.low_size {
            match c.size {
                Some(s) if cmp_low(b, s as i128, v as i128) => {}
                _ => return false,
            }
        }
        if let Some((b, v)) = m.high_size {
            match c.size {
                Some(s) if cmp_high(b, s as i128, v as i128) => {}
                _ => return false,
            }
        }
        if let Some((b, t)) = &m.low_time {
            match c.mtime {
                Some(s) if cmp_low(*b, s as i128, self.resolve(t) as i128) => {}
                _ => return false,
            }
        }
        if let Some((b, t)) = &m.high_time {
            match c.mtime {
                Some(s) if cmp_high(*b, s as i128, self.resolve(t) as i128) => {}
                _ => return false,
            }
        }
        true
    }

    /// 日時の条件を UNIX 時刻にする。
    fn resolve(&self, t: &Time) -> i64 {
        match *t {
            Time::Absolute(local) => local - self.utc_offset,
            Time::Relative {
                amount,
                unit,
                start,
            } => {
                let now = self.now();
                let mut t = match unit {
                    'S' => now - amount,
                    'N' => now - amount * 60,
                    'H' => now - amount * 3600,
                    'D' => now - amount * 86400,
                    _ => {
                        // 年（同じ月日の前の年）
                        let local = now + self.utc_offset;
                        let (y, mo, d, secs) = civil(local);
                        days_from_civil(y - amount, mo, d) * 86400 + secs - self.utc_offset
                    }
                };
                if start {
                    let local = t + self.utc_offset;
                    let floored = match unit {
                        'S' => local,
                        'N' => local - local.rem_euclid(60),
                        'H' => local - local.rem_euclid(3600),
                        'D' => local - local.rem_euclid(86400),
                        _ => {
                            let (y, _, _, _) = civil(local);
                            days_from_civil(y, 1, 1) * 86400
                        }
                    };
                    t = floored - self.utc_offset;
                }
                t
            }
        }
    }
}

fn cmp_low(b: Bound, v: i128, limit: i128) -> bool {
    match b {
        Bound::Open => v > limit,
        Bound::Closed => v >= limit,
    }
}

fn cmp_high(b: Bound, v: i128, limit: i128) -> bool {
    match b {
        Bound::Open => v < limit,
        Bound::Closed => v <= limit,
    }
}

fn norm_dir(d: &str) -> String {
    let d = d.replace('\\', "/");
    if d.len() > 1 {
        d.trim_end_matches('/').to_owned()
    } else {
        d
    }
}

/// 最初の `|`（`[]` の外）で分ける。
fn split_bar(s: &str) -> (&str, Option<&str>) {
    let mut depth = false;
    for (i, ch) in s.char_indices() {
        match ch {
            '[' => depth = true,
            ']' => depth = false,
            '|' if !depth => return (&s[..i], Some(&s[i + 1..])),
            _ => {}
        }
    }
    (s, None)
}

/// `;`・`,` で分ける（`[]` の外。`"…"` で囲めば区切りを含められる）。
fn split_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut bracket, mut quote) = (false, false);
    for ch in s.chars() {
        match ch {
            '"' if !bracket => quote = !quote,
            '[' if !quote => {
                bracket = true;
                cur.push(ch);
            }
            ']' if !quote => {
                bracket = false;
                cur.push(ch);
            }
            ';' | ',' if !bracket && !quote => out.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

fn parse_mask(item: &str) -> Result<Mask, String> {
    // 名前と、< > の条件に分ける
    let mut parts: Vec<(Option<char>, String)> = vec![(None, String::new())];
    let mut bracket = false;
    for ch in item.chars() {
        match ch {
            '[' => {
                bracket = true;
                parts.last_mut().unwrap().1.push(ch);
            }
            ']' => {
                bracket = false;
                parts.last_mut().unwrap().1.push(ch);
            }
            '<' | '>' if !bracket => parts.push((Some(ch), String::new())),
            _ => parts.last_mut().unwrap().1.push(ch),
        }
    }
    let mut m = Mask {
        name: None,
        dir: None,
        relative_dir: None,
        low_size: None,
        high_size: None,
        low_time: None,
        high_time: None,
        directory: false,
    };
    let name = parts[0].1.trim().to_owned();
    for (delim, text) in parts.iter().skip(1) {
        let low = *delim == Some('>');
        let text = text.trim();
        let (bound, value) = match text.strip_prefix('=') {
            Some(rest) => (Bound::Closed, rest.trim()),
            None => (Bound::Open, text),
        };
        if value.is_empty() {
            return Err("条件の値がありません".into());
        }
        if let Some(t) = parse_time(value) {
            let slot = if low {
                &mut m.low_time
            } else {
                &mut m.high_time
            };
            if slot.is_some() {
                return Err("日時の条件が重なっています".into());
            }
            *slot = Some((bound, t));
        } else if let Some(size) = parse_size(value) {
            let slot = if low {
                &mut m.low_size
            } else {
                &mut m.high_size
            };
            if slot.is_some() {
                return Err("大きさの条件が重なっています".into());
            }
            *slot = Some((bound, size));
        } else {
            return Err(format!("「{value}」は大きさでも日時でもありません"));
        }
    }
    let mut name = name.replace('\\', "/");
    if name.len() > 1 && name.ends_with('/') {
        m.directory = true;
        while name.len() > 1 && name.ends_with('/') {
            name.pop();
        }
    } else if name == "/" {
        m.directory = true;
    }
    if m.directory
        && (m.low_size.is_some()
            || m.high_size.is_some()
            || m.low_time.is_some()
            || m.high_time.is_some())
    {
        return Err("フォルダのマスクには大きさ・日時の条件を付けられません".into());
    }
    let (dir, file) = match name.rfind('/') {
        Some(i) => (Some(&name[..i]), &name[i + 1..]),
        None => (None, name.as_str()),
    };
    if let Some(d) = dir {
        let d = if d.is_empty() { "/" } else { d };
        if d == "." {
            m.relative_dir = Some(String::new());
        } else if let Some(rest) = d.strip_prefix("./") {
            m.relative_dir = Some(rest.to_owned());
        } else if d != "*" {
            m.dir = Some(Pattern::new(d));
        }
    }
    m.name = match file {
        "" | "*" | "*.*" => None,
        f => Some(Pattern::new(f)),
    };
    Ok(m)
}

/// 大きさ（`100`・`10K`・`1M`・`2G`）。
fn parse_size(s: &str) -> Option<u64> {
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let n: u64 = s[..digits].parse().ok()?;
    match s[digits..].trim().to_ascii_uppercase().as_str() {
        "" => Some(n),
        "K" => n.checked_mul(1 << 10),
        "M" => n.checked_mul(1 << 20),
        "G" => n.checked_mul(1 << 30),
        _ => None,
    }
}

/// 日時（`2024-01-31`・`2024-01-31 12:00[:00]`・`1D`・`1DS`・`today`・`yesterday`）。
fn parse_time(s: &str) -> Option<Time> {
    let s = s.trim();
    let rel = match s.to_ascii_lowercase().as_str() {
        "today" => "0DS".to_owned(),
        "yesterday" => "1DS".to_owned(),
        _ => s.to_owned(),
    };
    let digits = rel.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < rel.len() {
        let unit_text = rel[digits..].trim().to_ascii_uppercase();
        let (unit, start) = match unit_text.as_str() {
            u if u.len() == 1 => (u.chars().next()?, false),
            u if u.len() == 2 && u.ends_with('S') => (u.chars().next()?, true),
            _ => ('?', false),
        };
        // K・M・G は大きさ（M は分ではなく MiB。分は N）
        if matches!(unit, 'S' | 'N' | 'H' | 'D' | 'Y') {
            let amount: i64 = rel[..digits].parse().ok()?;
            return Some(Time::Relative {
                amount,
                unit,
                start,
            });
        }
        // 絶対の日時へ
    }
    // YYYY-MM-DD[ HH:MM[:SS]]（/ 区切りも）
    let s = s.replace('/', "-").replace('T', " ");
    let (date, time) = match s.split_once(' ') {
        Some((d, t)) => (d, Some(t.trim())),
        None => (s.as_str(), None),
    };
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let mo: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&day) || y < 1000 {
        return None;
    }
    let mut secs = 0;
    if let Some(t) = time {
        let mut p = t.split(':');
        let h: i64 = p.next()?.parse().ok()?;
        let mi: i64 = p.next().unwrap_or("0").parse().ok()?;
        let se: i64 = p.next().unwrap_or("0").parse().ok()?;
        if h > 23 || mi > 59 || se > 60 {
            return None;
        }
        secs = h * 3600 + mi * 60 + se;
    }
    Some(Time::Absolute(days_from_civil(y, mo, day) * 86400 + secs))
}

/// 年月日から 1970-01-01 からの日数（先発グレゴリオ暦）。
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// UNIX 時刻（秒）から年・月・日・その日の秒。
pub fn civil(t: i64) -> (i64, i64, i64, i64) {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, secs)
}

/// ワイルドカードの型（大文字・小文字を区別しない）。
#[derive(Clone, Debug)]
struct Pattern {
    tokens: Vec<Token>,
    /// `*.`（拡張子のない名前）
    no_ext: bool,
}

#[derive(Clone, Debug)]
enum Token {
    Any,
    One,
    Set {
        negate: bool,
        ranges: Vec<(char, char)>,
    },
    Lit(char),
}

impl Pattern {
    fn new(s: &str) -> Pattern {
        if s == "*." {
            return Pattern {
                tokens: Vec::new(),
                no_ext: true,
            };
        }
        let chars: Vec<char> = s.chars().collect();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '*' => {
                    if !matches!(tokens.last(), Some(Token::Any)) {
                        tokens.push(Token::Any);
                    }
                }
                '?' => tokens.push(Token::One),
                '[' => {
                    if let Some(end) = chars[i + 1..].iter().position(|&c| c == ']') {
                        let body = &chars[i + 1..i + 1 + end];
                        let (negate, body) = match body.first() {
                            Some('!' | '^') => (true, &body[1..]),
                            _ => (false, body),
                        };
                        let mut ranges = Vec::new();
                        let mut j = 0;
                        while j < body.len() {
                            if j + 2 < body.len() && body[j + 1] == '-' {
                                ranges.push((lower(body[j]), lower(body[j + 2])));
                                j += 3;
                            } else {
                                ranges.push((lower(body[j]), lower(body[j])));
                                j += 1;
                            }
                        }
                        tokens.push(Token::Set { negate, ranges });
                        i += end + 2;
                        continue;
                    }
                    tokens.push(Token::Lit('['));
                }
                c => tokens.push(Token::Lit(lower(c))),
            }
            i += 1;
        }
        Pattern {
            tokens,
            no_ext: false,
        }
    }

    fn matches(&self, s: &str) -> bool {
        if self.no_ext {
            return !s.contains('.');
        }
        let s: Vec<char> = s.chars().map(lower).collect();
        // 後戻りつきの照合（`*` の位置を覚える）
        let (mut p, mut i) = (0usize, 0usize);
        let mut star: Option<(usize, usize)> = None;
        while i < s.len() {
            if p < self.tokens.len() {
                match &self.tokens[p] {
                    Token::Any => {
                        star = Some((p, i));
                        p += 1;
                        continue;
                    }
                    Token::One => {
                        p += 1;
                        i += 1;
                        continue;
                    }
                    Token::Lit(c) if *c == s[i] => {
                        p += 1;
                        i += 1;
                        continue;
                    }
                    Token::Set { negate, ranges }
                        if ranges.iter().any(|(a, b)| (*a..=*b).contains(&s[i])) != *negate =>
                    {
                        p += 1;
                        i += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            match star {
                Some((sp, si)) => {
                    p = sp + 1;
                    i = si + 1;
                    star = Some((sp, si + 1));
                }
                None => return false,
            }
        }
        self.tokens[p..].iter().all(|t| matches!(t, Token::Any))
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file<'a>(name: &'a str, dir: &'a str) -> Candidate<'a> {
        Candidate {
            name,
            dir,
            size: Some(0),
            mtime: Some(0),
            ..Candidate::default()
        }
    }

    fn folder<'a>(name: &'a str, dir: &'a str) -> Candidate<'a> {
        Candidate {
            name,
            dir,
            is_dir: true,
            ..Candidate::default()
        }
    }

    #[test]
    fn wildcards() {
        let m = FileMask::parse("*.txt; *.LOG, data?.[a-c]sv").unwrap();
        assert!(m.matches(&file("a.txt", "/")));
        assert!(m.matches(&file("A.TXT", "/")));
        assert!(m.matches(&file("x.log", "/")));
        assert!(m.matches(&file("data1.bsv", "/")));
        assert!(!m.matches(&file("data1.dsv", "/")));
        assert!(!m.matches(&file("data12.csv", "/")));
        assert!(!m.matches(&file("a.txt.bak", "/")));
        // フォルダはフォルダのマスクがなければ含める
        assert!(m.matches(&folder("src", "/")));
        let m = FileMask::parse("[!a]*").unwrap();
        assert!(!m.matches(&file("abc", "/")));
        assert!(m.matches(&file("bcd", "/")));
        let m = FileMask::parse("*.").unwrap();
        assert!(m.matches(&file("Makefile", "/")));
        assert!(!m.matches(&file("a.c", "/")));
        assert!(
            FileMask::parse("*.*")
                .unwrap()
                .matches(&file("Makefile", "/"))
        );
        assert!(FileMask::parse("").unwrap().is_empty());
        let m = FileMask::parse("a*b*c").unwrap();
        assert!(m.matches(&file("aXbYbZc", "/")));
        assert!(!m.matches(&file("aXbYbZ", "/")));
    }

    #[test]
    fn include_exclude_and_folders() {
        let m = FileMask::parse("*.c; *.h | test_*; .git/; build/").unwrap();
        assert!(m.matches(&file("main.c", "/src")));
        assert!(!m.matches(&file("test_main.c", "/src")));
        assert!(!m.matches(&file("README", "/src")));
        assert!(!m.matches(&folder(".git", "/src")));
        assert!(m.matches(&folder("lib", "/src")));
        // 除かれたフォルダの中のファイルも除く
        assert!(!m.matches_path(&file("x.c", "/p/build/sub"), "/p"));
        assert!(m.matches_path(&file("x.c", "/p/src/sub"), "/p"));
        // 除くだけ
        let m = FileMask::parse("| *.bak").unwrap();
        assert!(m.matches(&file("a.txt", "/")));
        assert!(!m.matches(&file("a.bak", "/")));
        // フォルダを含めるマスクはその下にも効く
        let m = FileMask::parse("docs/").unwrap();
        assert!(m.matches(&folder("docs", "/p")));
        assert!(m.matches(&folder("img", "/p/docs")));
        assert!(!m.matches(&folder("src", "/p")));
        assert!(m.matches_path(&file("a.png", "/p/docs/img"), "/p"));
        assert!(!m.matches_path(&file("a.rs", "/p/src"), "/p"));
    }

    #[test]
    fn paths() {
        let m = FileMask::parse("/var/log/*.log").unwrap();
        assert!(m.matches(&file("syslog.log", "/var/log")));
        assert!(!m.matches(&file("syslog.log", "/var/tmp")));
        let m = FileMask::parse("*/cache/").unwrap();
        assert!(m.matches(&folder("cache", "/home/a")));
        let m = FileMask::parse("./out/*.o")
            .unwrap()
            .with_roots(Some("C:\\work"), Some("/srv/w"));
        assert!(m.matches(&Candidate {
            local: true,
            ..file("a.o", "C:/work/out")
        }));
        assert!(m.matches(&file("a.o", "/srv/w/out")));
        assert!(!m.matches(&file("a.o", "/srv/w/other")));
    }

    #[test]
    fn size_and_time() {
        let now = days_from_civil(2026, 12, 14) * 86400 + 12 * 3600;
        let m = FileMask::parse("*>1K<=1M")
            .unwrap()
            .with_clock(Some(now), 0);
        let sized = |n| Candidate {
            size: Some(n),
            ..file("a", "/")
        };
        assert!(!m.matches(&sized(1024)));
        assert!(m.matches(&sized(1025)));
        assert!(m.matches(&sized(1 << 20)));
        assert!(!m.matches(&sized((1 << 20) + 1)));
        let m = FileMask::parse("*>=1D").unwrap().with_clock(Some(now), 0);
        let at = |t| Candidate {
            mtime: Some(t),
            ..file("a", "/")
        };
        assert!(m.matches(&at(now - 3600)));
        assert!(!m.matches(&at(now - 2 * 86400)));
        let m = FileMask::parse("*>=today")
            .unwrap()
            .with_clock(Some(now), 0);
        assert!(m.matches(&at(now - 11 * 3600)));
        assert!(!m.matches(&at(now - 13 * 3600)));
        let m = FileMask::parse("*<2026-01-01")
            .unwrap()
            .with_clock(Some(now), 9 * 3600);
        // 手元の時刻（UTC+9）の 2026-01-01 0:00 は UTC の 2025-12-31 15:00
        let boundary = days_from_civil(2026, 1, 1) * 86400 - 9 * 3600;
        assert!(m.matches(&at(boundary - 1)));
        assert!(!m.matches(&at(boundary)));
        let m = FileMask::parse("*<1Y").unwrap().with_clock(Some(now), 0);
        assert!(m.matches(&at(days_from_civil(2025, 12, 13) * 86400)));
        assert!(!m.matches(&at(days_from_civil(2025, 12, 15) * 86400)));
        assert!(FileMask::parse("*>1X").is_err());
        assert!(FileMask::parse("dir/>1K").is_err());
        assert!(FileMask::parse("*>1K>2K").is_err());
    }

    #[test]
    fn calendar() {
        for t in [0i64, 86399, 951_782_400, 1_700_000_000, -86400] {
            let (y, m, d, s) = civil(t);
            assert_eq!(days_from_civil(y, m, d) * 86400 + s, t);
        }
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0));
    }
}
