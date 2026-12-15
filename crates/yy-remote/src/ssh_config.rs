//! 接続設定の解決（11 章 4.4）。
//!
//! 入力された接続先（`[ユーザー@]ホスト[:ポート]` または設定の名前）に、yyeditor の接続設定と
//! `~/.ssh/config` の内容を重ねて、接続に使う値を決める。`~/.ssh/config` はファイルを読むだけで、
//! OpenSSH のプログラムは使わない（16 で決定）。
//!
//! `~/.ssh/config` のうち解釈するのは `Host`・`HostName`・`User`・`Port`・`IdentityFile`・
//! `ProxyJump`・`ProxyCommand` だけで、`Match` ブロックは読み飛ばす。値は OpenSSH と同じく
//! 最初に現れたものが優先される（`IdentityFile` は重ねる）。外部プログラムを起動する
//! `ProxyCommand` は、よく使われる形だけを踏み台・プロキシに読み替える（[`crate::proxy`]）。
//!
//! 踏み台（11 章 4.5）は接続先ごとに解決して、最初に接続するものから順に
//! [`HostSpec::jumps`] に並べる。踏み台の指定は OpenSSH の `ProxyJump` と同じく
//! `[ユーザー@]ホスト[:ポート]` のカンマ区切りで、最初の踏み台への接続にはその踏み台自身の
//! 設定（踏み台・プロキシ）も使う。

use std::path::{Path, PathBuf};

use crate::proxy::{self, Proxy, Route};
use crate::uri::Target;
pub use yy_config::SshSettings as HostSpecSettings;

/// 踏み台をたどる深さの上限（設定の循環を止める）
const MAX_JUMP_DEPTH: usize = 8;

/// 接続に使う値。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSpec {
    pub ssh: yy_config::SshSettings,
    /// 接続先として入力された名前（履歴やタイトルに使う）
    pub target: Target,
    /// 実際に接続するホスト名
    pub hostname: String,
    pub port: u16,
    pub user: String,
    /// 試す秘密鍵（存在するものだけを使う）
    pub identity_files: Vec<PathBuf>,
    /// 経由する踏み台（最初に接続するものから順に。踏み台自身の `jumps` は空）
    pub jumps: Vec<HostSpec>,
    /// このホストへの TCP 接続に使うプロキシ（踏み台を経由する場合は最初の踏み台のものを使う）
    pub proxy: Option<Proxy>,
    /// 踏み台・プロキシの設定の誤り（接続するときにこの説明で失敗する）
    pub route_error: Option<String>,
    /// エージェントの配置先（`None` なら `~/.yyeditor/agent`）
    pub agent_dir: Option<String>,
    /// ポートフォワーディング（ターミナルだけが使う。yyeditor の設定、`~/.ssh/config` の順）
    pub forwards: Vec<crate::Forward>,
    /// 読めなかったポートフォワーディングの指定（ターミナルが警告する）
    pub forward_errors: Vec<String>,
    /// このホストを踏み台として使う際のリモート中継コマンド。
    pub jump_command: Option<String>,
    /// SFTPの起動方法（一覧・アップロード・ダウンロードで共通）。
    pub sftp: SftpStart,
}

/// PTYを使わずバイナリの標準入出力でSFTPサーバーを起動する。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SftpStart {
    Subsystem(String),
    Command(String),
}

impl Default for SftpStart {
    fn default() -> Self {
        Self::Subsystem("sftp".into())
    }
}

/// 中継コマンドの置換値はPOSIXシェルの1引数として引用する。
/// %h=次のホスト、%p=ポート、%%=リテラル%。未知の指定は拒否する。
pub fn jump_command(template: &str, host: &str, port: u16) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('h') => {
                out.push('\'');
                out.push_str(&host.replace('\'', "'\\''"));
                out.push('\'');
            }
            Some('p') => out.push_str(&port.to_string()),
            Some('%') => out.push('%'),
            _ => return Err("jump_commandでは%h、%p、%%だけを使用できます".into()),
        }
    }
    if out.trim().is_empty() || out.contains(['\0', '\r', '\n']) {
        return Err("jump_commandには空でない1行のコマンドを指定してください".into());
    }
    Ok(out)
}

impl HostSpec {
    /// ホスト鍵の記録・照合に使う名前（OpenSSH と同じく、22 番以外は `[host]:port`）。
    pub fn known_hosts_name(&self) -> String {
        if self.port == 22 {
            self.hostname.clone()
        } else {
            format!("[{}]:{}", self.hostname, self.port)
        }
    }

    /// `ユーザー@ホスト` の表示。
    pub fn user_host(&self) -> String {
        format!("{}@{}", self.user, self.hostname)
    }

    /// `ユーザー@ホスト:ポート` の表示。
    pub fn address(&self) -> String {
        if self.hostname.contains(':') {
            format!("{}@[{}]:{}", self.user, self.hostname, self.port)
        } else {
            format!("{}@{}:{}", self.user, self.hostname, self.port)
        }
    }

    /// 解決した接続設定の説明（接続の記録に使う。パスワードは含めない）。
    pub fn describe(&self) -> Vec<String> {
        let mut out = vec![format!(
            "接続先: {}（入力: {}）",
            self.address(),
            self.target
        )];
        let keys: Vec<String> = self
            .identity_files
            .iter()
            .map(|f| {
                let state = if f.is_file() { "あり" } else { "なし" };
                format!("{}（{state}）", f.display())
            })
            .collect();
        if keys.is_empty() {
            out.push("秘密鍵: 指定なし".into());
        } else {
            out.push(format!("秘密鍵: {}", keys.join(", ")));
        }
        for (i, j) in self.jumps.iter().enumerate() {
            let via = match &j.proxy {
                Some(p) if i == 0 => format!("（プロキシ {p} 経由）"),
                _ => String::new(),
            };
            out.push(format!("踏み台 {}: {}{via}", i + 1, j.address()));
        }
        if let Some(p) = self.proxy.as_ref().filter(|_| self.jumps.is_empty()) {
            out.push(format!("プロキシ: {p}"));
        }
        if !self.forwards.is_empty() {
            let list: Vec<String> = self.forwards.iter().map(ToString::to_string).collect();
            out.push(format!(
                "ポートフォワーディング: {}（ターミナルだけが使う）",
                list.join("、")
            ));
        }
        if self.jumps.is_empty() && self.proxy.is_none() {
            out.push("経路: 直接接続".into());
        }
        for e in std::iter::once(self)
            .chain(&self.jumps)
            .filter_map(|h| h.route_error.as_ref())
        {
            out.push(format!("経路の設定の誤り: {e}"));
        }
        if let Some(d) = &self.agent_dir {
            out.push(format!("エージェントの配置先: {d}"));
        }
        out
    }
}

/// yyeditor の接続設定（`config.toml` の `[remote.host.<名前>]`）の 1 項目。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostOverride {
    pub ssh: yy_config::SshSettings,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    /// プロキシ（`http://…`・`socks5://…`・`none`）
    pub proxy: Option<String>,
    pub agent_dir: Option<String>,
    /// ポートフォワーディング（`L 8080:localhost:80`・`R 9000:localhost:3000`・`D 1080`）
    pub forward: Vec<String>,
    pub jump_command: Option<String>,
    pub sftp_subsystem: Option<String>,
    pub sftp_server: Option<String>,
}

/// 接続先の設定の候補（[`find_host`] に渡す）。
pub struct HostKey<'a> {
    /// 接続名
    pub name: &'a str,
    pub hostname: Option<&'a str>,
    pub user: Option<&'a str>,
    pub port: Option<u16>,
}

/// `target` に使う接続先の設定（`keys` の位置）を選ぶ。
///
/// 1. 接続名が同じもの（大文字と小文字は区別しない）。
/// 2. なければ、ホスト名（`hostname`）とポート（省略は 22）が同じもの。ユーザー名も同じものがあればそれを
///    優先する。それでも 2 つ以上あれば、どれを使うか決められないので使わない（`Err` に候補の名前）。
///
/// ゲートウェイの設定（シェル 1 本の方式など）を、接続名ではなく実際のホスト名・IP アドレスで接続したときや、
/// ワークスペース・履歴に実際のホスト名で残っているときにも使うため。
pub fn find_host(keys: &[HostKey<'_>], target: &Target) -> Result<Option<usize>, Vec<String>> {
    if let Some(i) = keys
        .iter()
        .position(|k| k.name.eq_ignore_ascii_case(&target.host))
    {
        return Ok(Some(i));
    }
    let port = target.port.unwrap_or(22);
    let same: Vec<usize> = keys
        .iter()
        .enumerate()
        .filter(|(_, k)| {
            k.hostname
                .is_some_and(|h| !h.contains('%') && h.eq_ignore_ascii_case(&target.host))
                && k.port.unwrap_or(22) == port
        })
        .map(|(i, _)| i)
        .collect();
    let narrowed: Vec<usize> = match &target.user {
        Some(u) if same.len() > 1 => {
            let by_user: Vec<usize> = same
                .iter()
                .copied()
                .filter(|&i| keys[i].user == Some(u.as_str()))
                .collect();
            if by_user.is_empty() { same } else { by_user }
        }
        _ => same,
    };
    match narrowed.as_slice() {
        [] => Ok(None),
        [i] => Ok(Some(*i)),
        many => Err(many.iter().map(|&i| keys[i].name.to_owned()).collect()),
    }
}

/// 接続先を解決するための材料。
#[derive(Clone, Debug, Default)]
pub struct Resolver {
    /// yyeditor の接続設定（名前 → 値）
    pub hosts: Vec<(String, HostOverride)>,
    /// すべての接続先に共通のエージェントの配置先
    pub agent_dir: Option<String>,
    /// すべての接続先に共通のプロキシ（踏み台を経由しない接続、または最初の踏み台への接続に使う）
    pub proxy: Option<String>,
    /// `~/.ssh/config` の内容（読まない設定なら空）
    pub ssh_config: String,
    /// 端末のホームフォルダ（`~` の展開に使う）
    pub local_home: Option<PathBuf>,
    /// 既定のユーザー名（端末にログインしているユーザー）
    pub local_user: String,
}

impl Resolver {
    /// 端末の環境（ホームフォルダ・ユーザー名・`~/.ssh/config`）から作る。
    pub fn from_environment(read_ssh_config: bool) -> Resolver {
        let local_home = std::env::home_dir();
        let ssh_config = match (&local_home, read_ssh_config) {
            (Some(h), true) => {
                std::fs::read_to_string(h.join(".ssh").join("config")).unwrap_or_default()
            }
            _ => String::new(),
        };
        let local_user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_default();
        Resolver {
            hosts: Vec::new(),
            agent_dir: None,
            proxy: None,
            ssh_config,
            local_home,
            local_user,
        }
    }

    /// `target` に使う接続先の設定の位置（[`find_host`]。決められなければ `None`）。
    pub fn find(&self, target: &Target) -> Option<usize> {
        let keys: Vec<HostKey<'_>> = self
            .hosts
            .iter()
            .map(|(name, h)| HostKey {
                name,
                hostname: h.hostname.as_deref(),
                user: h.user.as_deref(),
                port: h.port,
            })
            .collect();
        find_host(&keys, target).ok().flatten()
    }

    /// 接続先を解決する。
    pub fn resolve(&self, target: &Target) -> HostSpec {
        self.resolve_at(target, 0)
    }

    fn resolve_at(&self, target: &Target, depth: usize) -> HostSpec {
        let own = self
            .find(target)
            .map(|i| self.hosts[i].1.clone())
            .unwrap_or_default();
        let sc = parse_for_host(&self.ssh_config, &target.host);
        let hostname = own
            .hostname
            .clone()
            .or_else(|| sc.hostname.clone())
            .unwrap_or_else(|| target.host.clone());
        let hostname = hostname.replace("%h", &target.host);
        let user = target
            .user
            .clone()
            .or_else(|| own.user.clone())
            .or_else(|| sc.user.clone())
            .unwrap_or_else(|| self.local_user.clone());
        let port = target.port.or(own.port).or(sc.port).unwrap_or(22);
        let mut identity_files: Vec<PathBuf> = Vec::new();
        let expand = |s: &str| self.expand(s, &hostname, &user);
        if let Some(f) = &own.identity_file {
            identity_files.push(expand(f));
        }
        identity_files.extend(sc.identity_files.iter().map(|f| expand(f)));
        if identity_files.is_empty()
            && let Some(h) = &self.local_home
        {
            for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
                identity_files.push(h.join(".ssh").join(name));
            }
        }
        let mut spec = HostSpec {
            ssh: own.ssh.clone(),
            target: target.clone(),
            hostname,
            port,
            user,
            identity_files,
            jumps: Vec::new(),
            proxy: None,
            route_error: None,
            agent_dir: own.agent_dir.clone().or_else(|| self.agent_dir.clone()),
            forwards: Vec::new(),
            forward_errors: Vec::new(),
            jump_command: own.jump_command.clone(),
            sftp: SftpStart::default(),
        };
        // ポートフォワーディング: yyeditor の設定と ~/.ssh/config の両方（同じものは 1 つに）
        let (own_forwards, mut errors) = crate::forward::parse_all(&own.forward);
        errors.extend(sc.forward_errors.iter().cloned());
        for f in own_forwards.into_iter().chain(sc.forwards.iter().cloned()) {
            if !spec.forwards.contains(&f) {
                spec.forwards.push(f);
            }
        }
        spec.forward_errors = errors;

        // yyeditor の設定（proxy_jump・proxy のどちらか）があれば ~/.ssh/config の
        // ProxyJump・ProxyCommand は使わない
        let own_route = own.proxy_jump.is_some() || own.proxy.is_some();
        let route: Result<Option<Route>, String> = if own_route {
            match (&own.proxy_jump, &own.proxy) {
                (Some(j), _) if !proxy::is_none(j) => Ok(Some(Route::Jump(j.trim().to_owned()))),
                (_, Some(p)) => Proxy::parse(p).map(|p| p.map(Route::Proxy)),
                _ => Ok(None),
            }
        } else {
            match sc.route {
                Some(SshRoute::Jump(j)) => Ok(Some(Route::Jump(j))),
                Some(SshRoute::Command(c)) => proxy::translate_command(&c).map(Some),
                None => Ok(None),
            }
        };
        match route {
            Ok(Some(Route::Jump(j))) => self.resolve_jumps(&mut spec, &j, depth),
            Ok(Some(Route::Proxy(p))) => spec.proxy = Some(p),
            // 個別の proxy = "none" は共通のプロキシも使わない
            Ok(None) if own.proxy.is_some() => {}
            Ok(None) => match self.proxy.as_deref().map(Proxy::parse) {
                Some(Ok(p)) => spec.proxy = p,
                Some(Err(e)) => spec.route_error = Some(e),
                None => {}
            },
            Err(e) => spec.route_error = Some(e),
        }
        let invalid = |s: &str| s.trim().is_empty() || s.contains(['\0', '\r', '\n']);
        match (&own.sftp_subsystem, &own.sftp_server) {
            (Some(_), Some(_)) => {
                spec.route_error = Some("sftp_subsystemとsftp_serverは同時に指定できません".into())
            }
            (Some(s), None) if !invalid(s) => spec.sftp = SftpStart::Subsystem(s.clone()),
            (None, Some(s)) if !invalid(s) => spec.sftp = SftpStart::Command(s.clone()),
            (None, None) => {}
            _ => {
                spec.route_error =
                    Some("SFTPの起動設定には空でない1行の値を指定してください".into())
            }
        }
        if let Some(template) = &spec.jump_command
            && let Err(e) = jump_command(template, "host.invalid", 22)
        {
            spec.route_error = Some(e);
        }
        spec
    }

    /// `a,b,c` の踏み台を解決して `spec.jumps` に並べる（OpenSSH の `-J a,b,c` と同じく、
    /// 最初の踏み台 `a` だけが自身の踏み台・プロキシの設定を使う）。
    fn resolve_jumps(&self, spec: &mut HostSpec, list: &str, depth: usize) {
        if depth >= MAX_JUMP_DEPTH {
            spec.route_error = Some(format!(
                "踏み台の設定が循環しているか、多すぎます（{}）",
                spec.target
            ));
            return;
        }
        for (i, entry) in list.split(',').enumerate() {
            let entry = entry.trim();
            let Some(t) = Target::parse(entry.strip_prefix("ssh://").unwrap_or(entry)) else {
                spec.route_error = Some(format!("踏み台の指定（{entry}）を読めません"));
                return;
            };
            let mut hop = self.resolve_at(&t, depth + 1);
            if i == 0 {
                spec.jumps.append(&mut hop.jumps);
                if spec.route_error.is_none() {
                    spec.route_error = hop.route_error.take();
                }
            } else {
                hop.jumps.clear();
                hop.proxy = None;
                hop.route_error = None;
            }
            // 踏み台ではポートフォワーディングをしない
            hop.forwards.clear();
            hop.forward_errors.clear();
            spec.jumps.push(hop);
        }
    }

    /// `~` と `%d`・`%h`・`%r`・`%u`・`%%` を展開する。
    fn expand(&self, s: &str, host: &str, user: &str) -> PathBuf {
        let home = self
            .local_home
            .as_deref()
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut out = String::new();
        let mut rest = s;
        if let Some(r) = rest.strip_prefix("~/").or_else(|| rest.strip_prefix("~\\")) {
            out.push_str(&home);
            out.push(std::path::MAIN_SEPARATOR);
            rest = r;
        } else if rest == "~" {
            return PathBuf::from(home);
        }
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('d') => out.push_str(&home),
                Some('h') => out.push_str(host),
                Some('r') => out.push_str(user),
                Some('u') => out.push_str(&self.local_user),
                Some('%') => out.push('%'),
                Some(o) => {
                    out.push('%');
                    out.push(o);
                }
                None => out.push('%'),
            }
        }
        PathBuf::from(out)
    }
}

/// `~/.ssh/config` から読み取った値。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshConfigEntry {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    /// `ProxyJump`・`ProxyCommand` のうち先に現れたもの（`none` なら直接接続）
    pub route: Option<SshRoute>,
    /// `LocalForward`・`RemoteForward`・`DynamicForward`（すべて。`ClearAllForwardings yes` で消す）
    pub forwards: Vec<crate::Forward>,
    pub forward_errors: Vec<String>,
}

/// `~/.ssh/config` の踏み台・プロキシの指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshRoute {
    /// `ProxyJump`（カンマ区切りの踏み台）
    Jump(String),
    /// `ProxyCommand`（コマンド全体）
    Command(String),
}

/// `~/.ssh/config` の内容のうち、`host` に当てはまる値を集める。
pub fn parse_for_host(text: &str, host: &str) -> SshConfigEntry {
    let mut out = SshConfigEntry::default();
    // ProxyJump・ProxyCommand はどちらか先に現れたもの（none を含む）だけを使う
    let mut route_seen = false;
    // 最初の Host 行より前は全ホストに当てはまる
    let mut active = true;
    let mut clear_forwards = false;
    for line in text.lines() {
        let Some((key, value)) = split_line(line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => active = host_matches(&value, host),
            // Match の条件は評価しない（読み飛ばす）
            "match" => active = false,
            _ if !active => {}
            "hostname" => {
                out.hostname.get_or_insert(first_word(&value));
            }
            "user" => {
                out.user.get_or_insert(first_word(&value));
            }
            "port" => {
                if out.port.is_none() {
                    out.port = first_word(&value).parse().ok();
                }
            }
            "identityfile" => out.identity_files.push(unquote(value.trim())),
            k @ ("localforward" | "remoteforward" | "dynamicforward") => {
                match crate::Forward::parse_config(k, &value) {
                    Ok(f) => out.forwards.push(f),
                    Err(e) => out.forward_errors.push(format!("~/.ssh/config: {e}")),
                }
            }
            "clearallforwardings" if first_word(&value).eq_ignore_ascii_case("yes") => {
                clear_forwards = true;
            }
            "proxyjump" if !route_seen => {
                route_seen = true;
                let v = first_word(&value);
                out.route = (!proxy::is_none(&value)).then_some(SshRoute::Jump(v));
            }
            "proxycommand" if !route_seen => {
                route_seen = true;
                out.route = (!proxy::is_none(&value)).then(|| SshRoute::Command(value.clone()));
            }
            _ => {}
        }
    }
    if clear_forwards {
        out.forwards.clear();
        out.forward_errors.clear();
    }
    out
}

/// 1 行を `(キーワード, 値)` に分ける（`Key value` と `Key=value` の両方）。
fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = &line[..end];
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
    Some((key.to_owned(), rest.to_owned()))
}

fn unquote(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
        .to_owned()
}

fn first_word(s: &str) -> String {
    let s = s.trim();
    if let Some(q) = s.strip_prefix('"') {
        return q.split('"').next().unwrap_or("").to_owned();
    }
    s.split_whitespace().next().unwrap_or("").to_owned()
}

/// `Host` 行のパターン（空白区切り、`*`・`?`、`!` で否定）に `host` が当てはまるか。
fn host_matches(patterns: &str, host: &str) -> bool {
    let mut matched = false;
    for p in patterns.split_whitespace() {
        let p = p.trim_matches('"');
        if let Some(neg) = p.strip_prefix('!') {
            if wildcard(neg, host) {
                return false;
            }
        } else if wildcard(p, host) {
            matched = true;
        }
    }
    matched
}

/// `*` と `?` のワイルドカード（大文字小文字を区別しない）。
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// 端末のホームフォルダの `.ssh/known_hosts`（読むだけ）。
pub fn user_known_hosts(home: &Path) -> PathBuf {
    home.join(".ssh").join("known_hosts")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_settings_preserve_user_and_select_sftp_startup() {
        let mut r = Resolver::default();
        r.hosts.push((
            "gw".into(),
            HostOverride {
                user: Some("operator@target-user@internal-host".into()),
                jump_command: Some("nc -- %h %p".into()),
                sftp_subsystem: Some("gateway-sftp".into()),
                ..Default::default()
            },
        ));
        let spec = r.resolve(&Target::parse("gw").unwrap());
        assert_eq!(spec.user, "operator@target-user@internal-host");
        assert_eq!(spec.sftp, SftpStart::Subsystem("gateway-sftp".into()));
        assert!(spec.route_error.is_none());
        r.hosts.push((
            "db".into(),
            HostOverride {
                proxy_jump: Some("gw".into()),
                sftp_server: Some("/usr/lib/openssh/sftp-server".into()),
                ..Default::default()
            },
        ));
        let spec = r.resolve(&Target::parse("db").unwrap());
        assert_eq!(
            spec.sftp,
            SftpStart::Command("/usr/lib/openssh/sftp-server".into())
        );
        assert_eq!(spec.jumps[0].jump_command.as_deref(), Some("nc -- %h %p"));
        assert_eq!(
            jump_command("nc -- %h %p; echo %%", "x'; echo bad", 2022).unwrap(),
            "nc -- 'x'\\''; echo bad' 2022; echo %"
        );
        assert!(jump_command("nc %x %p", "host", 22).is_err());
        r.hosts[1].1.sftp_subsystem = Some("sftp".into());
        assert!(
            r.resolve(&Target::parse("db").unwrap())
                .route_error
                .is_some()
        );
        r.hosts[1].1.sftp_subsystem = None;
        r.hosts[1].1.sftp_server = Some("\n".into());
        assert!(
            r.resolve(&Target::parse("db").unwrap())
                .route_error
                .is_some()
        );
    }

    const CONFIG: &str = r#"
# comment
IdentityFile ~/.ssh/global_key

Host build-server build
    HostName build01.example.co.jp
    User yamada
    Port 2222
    IdentityFile "~/.ssh/id_build"
    ProxyJump bastion

Host *.example.co.jp !secret.example.co.jp
    User=ops
    Port 2200

Match host foo
    User matched

Host *
    User fallback
    HostName %h.internal
"#;

    fn resolver() -> Resolver {
        Resolver {
            ssh_config: CONFIG.into(),
            local_home: Some(PathBuf::from("/home/me")),
            local_user: "me".into(),
            ..Resolver::default()
        }
    }

    #[test]
    fn first_value_wins() {
        let e = parse_for_host(CONFIG, "build");
        assert_eq!(e.hostname.as_deref(), Some("build01.example.co.jp"));
        assert_eq!(e.user.as_deref(), Some("yamada"));
        assert_eq!(e.port, Some(2222));
        assert_eq!(e.identity_files, ["~/.ssh/global_key", "~/.ssh/id_build"]);
        assert_eq!(e.route, Some(SshRoute::Jump("bastion".into())));

        let e = parse_for_host(CONFIG, "web.example.co.jp");
        assert_eq!(e.user.as_deref(), Some("ops"));
        assert_eq!(e.port, Some(2200));
        let e = parse_for_host(CONFIG, "secret.example.co.jp");
        assert_eq!(e.user.as_deref(), Some("fallback"));
        assert_eq!(e.port, None);
        // Match ブロックは使わない
        assert_eq!(
            parse_for_host(CONFIG, "foo").user.as_deref(),
            Some("fallback")
        );
    }

    #[test]
    fn collects_port_forwardings() {
        let config = "\
Host db
    LocalForward 5432 localhost:5432
    DynamicForward 1080
    RemoteForward 9000 localhost:3000
    LocalForward nonsense
Host quiet
    LocalForward 8080 localhost:80
    ClearAllForwardings yes
Host jump
    LocalForward 7000 localhost:7000
";
        let mut r = Resolver {
            ssh_config: config.into(),
            local_user: "me".into(),
            ..Resolver::default()
        };
        r.hosts.push((
            "db".into(),
            HostOverride {
                forward: vec!["L 8080:localhost:80".into(), "D 1080".into(), "Q 1".into()],
                proxy_jump: Some("jump".into()),
                ..HostOverride::default()
            },
        ));
        let s = r.resolve(&Target::parse("db").unwrap());
        let shown: Vec<String> = s.forwards.iter().map(ToString::to_string).collect();
        // yyeditor の設定が先、同じものは 1 つ
        assert_eq!(
            shown,
            [
                "-L 8080:localhost:80",
                "-D 1080",
                "-L 5432:localhost:5432",
                "-R 9000:localhost:3000"
            ]
        );
        assert_eq!(s.forward_errors.len(), 2, "{:?}", s.forward_errors);
        // 踏み台ではしない
        assert!(s.jumps[0].forwards.is_empty());
        let s = r.resolve(&Target::parse("quiet").unwrap());
        assert!(s.forwards.is_empty());
    }

    #[test]
    fn resolves_with_overrides() {
        let r = resolver();
        let s = r.resolve(&Target::parse("build").unwrap());
        assert_eq!(s.hostname, "build01.example.co.jp");
        assert_eq!((s.user.as_str(), s.port), ("yamada", 2222));
        assert_eq!(
            s.identity_files,
            [
                PathBuf::from("/home/me/.ssh/global_key"),
                PathBuf::from("/home/me/.ssh/id_build")
            ]
        );
        assert_eq!(s.known_hosts_name(), "[build01.example.co.jp]:2222");

        // 入力した値が最優先、次に yyeditor の接続設定
        let mut r = resolver();
        r.hosts.push((
            "Build".into(),
            HostOverride {
                user: Some("override".into()),
                agent_dir: Some("/work/agent".into()),
                ..HostOverride::default()
            },
        ));
        let s = r.resolve(&Target::parse("root@build:22").unwrap());
        assert_eq!((s.user.as_str(), s.port), ("root", 22));
        let s = r.resolve(&Target::parse("build").unwrap());
        assert_eq!(s.user, "override");
        assert_eq!(s.agent_dir.as_deref(), Some("/work/agent"));

        let s = r.resolve(&Target::parse("other").unwrap());
        assert_eq!(s.hostname, "other.internal");
        assert_eq!(s.user, "fallback");
    }

    #[test]
    fn defaults_without_ssh_config() {
        let r = Resolver {
            local_home: Some(PathBuf::from("/home/me")),
            local_user: "me".into(),
            ..Resolver::default()
        };
        let s = r.resolve(&Target::parse("10.0.0.5").unwrap());
        assert_eq!(
            (s.hostname.as_str(), s.user.as_str(), s.port),
            ("10.0.0.5", "me", 22)
        );
        assert_eq!(s.identity_files.len(), 3);
        assert_eq!(s.known_hosts_name(), "10.0.0.5");
    }

    const ROUTES: &str = r#"
Host target
    ProxyJump gw1,admin@gw2:2022
Host gw1
    HostName gw1.example.com
    User jumper
    ProxyCommand nc -X connect -x proxy:3128 %h %p
Host gw2
    ProxyJump ignored
Host viacmd
    ProxyCommand ssh -W %h:%p -l ops gw1
Host bad
    ProxyCommand /usr/local/bin/my-proxy %h %p
Host loop
    ProxyJump loop
Host direct
    ProxyJump none
    ProxyCommand nc -x socks %h %p
Host broken
    ProxyJump ssh://
"#;

    fn route_resolver() -> Resolver {
        Resolver {
            ssh_config: ROUTES.into(),
            local_home: Some(PathBuf::from("/home/me")),
            local_user: "me".into(),
            ..Resolver::default()
        }
    }

    fn resolve(r: &Resolver, host: &str) -> HostSpec {
        r.resolve(&Target::parse(host).unwrap())
    }

    #[test]
    fn resolves_jump_chains() {
        let r = route_resolver();
        let s = resolve(&r, "target");
        assert_eq!(s.route_error, None);
        assert_eq!(s.proxy, None);
        let hops: Vec<String> = s
            .jumps
            .iter()
            .map(|h| format!("{}:{}", h.user_host(), h.port))
            .collect();
        assert_eq!(hops, ["jumper@gw1.example.com:22", "admin@gw2:2022"]);
        // 最初の踏み台は自身のプロキシを使い、2 番目の踏み台の ProxyJump は使わない
        assert_eq!(
            s.jumps[0].proxy.as_ref().map(|p| p.to_string()).as_deref(),
            Some("http://proxy:3128")
        );
        assert!(s.jumps[1].jumps.is_empty());
        assert_eq!(s.jumps[1].proxy, None);

        // ProxyCommand ssh -W は踏み台と同じ
        let s = resolve(&r, "viacmd");
        assert_eq!(s.jumps.len(), 1);
        assert_eq!(s.jumps[0].user_host(), "ops@gw1.example.com");
        assert!(s.jumps[0].proxy.is_some());

        // 先に現れた ProxyJump none が優先される
        let s = resolve(&r, "direct");
        assert!(s.jumps.is_empty() && s.proxy.is_none() && s.route_error.is_none());

        assert!(resolve(&r, "bad").route_error.unwrap().contains("my-proxy"));
        assert!(resolve(&r, "loop").route_error.unwrap().contains("循環"));
        assert!(resolve(&r, "broken").route_error.is_some());
    }

    #[test]
    fn own_settings_choose_the_route() {
        let mut r = route_resolver();
        r.proxy = Some("socks5://corp-socks:1080".into());
        // ~/.ssh/config に経路の指定がなければ共通のプロキシを使う
        let s = resolve(&r, "plain");
        assert_eq!(
            s.proxy.map(|p| p.to_string()).as_deref(),
            Some("socks5://corp-socks:1080")
        );
        r.hosts = vec![
            (
                "target".into(),
                HostOverride {
                    proxy_jump: Some("none".into()),
                    ..HostOverride::default()
                },
            ),
            (
                "viacmd".into(),
                HostOverride {
                    proxy: Some("none".into()),
                    ..HostOverride::default()
                },
            ),
            (
                "plain".into(),
                HostOverride {
                    proxy_jump: Some("gw2".into()),
                    ..HostOverride::default()
                },
            ),
            (
                "typo".into(),
                HostOverride {
                    proxy: Some("socks5:/x".into()),
                    ..HostOverride::default()
                },
            ),
        ];
        // proxy_jump = "none" は ~/.ssh/config の踏み台を使わず、共通のプロキシで接続する
        let s = resolve(&r, "target");
        assert!(s.jumps.is_empty());
        assert!(s.proxy.is_some());
        // proxy = "none" は直接接続
        let s = resolve(&r, "viacmd");
        assert!(s.jumps.is_empty() && s.proxy.is_none());
        // 踏み台 gw2 の ~/.ssh/config の ProxyJump（ignored）をたどる
        let s = resolve(&r, "plain");
        let hops: Vec<&str> = s.jumps.iter().map(|h| h.hostname.as_str()).collect();
        assert_eq!(hops, ["ignored", "gw2"]);
        assert!(s.jumps[0].proxy.is_some());
        assert!(s.proxy.is_none());
        assert!(resolve(&r, "typo").route_error.is_some());
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*", "x"));
        assert!(wildcard("*.example.com", "a.b.EXAMPLE.com"));
        assert!(wildcard("h?st", "host"));
        assert!(!wildcard("h?st", "hoost"));
        assert!(wildcard("a*b*c", "aXXbYYc"));
        assert!(!wildcard("a*b*c", "aXXbYY"));
    }
}
