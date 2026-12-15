//! Shared per-host SSH and file-transfer policy for all YY applications.
use crate::{
    listing::ListCommand,
    ssh_config::{HostKey, HostOverride, Resolver, find_host},
    uri::Target,
    xfer::Protocol,
};
use yy_config::{RemoteConfig, RemoteHost, TransferConfig, TransferProtocol};

/// `target` に使う接続先の設定（接続名か、ホスト名・ポートが同じもの。[`crate::ssh_config::find_host`]）。
pub fn host<'a>(config: &'a RemoteConfig, target: &Target) -> Option<&'a RemoteHost> {
    host_entry(config, target).map(|(_, h)| h)
}

/// [`host`] と、その接続名。
pub fn host_entry<'a>(
    config: &'a RemoteConfig,
    target: &Target,
) -> Option<(&'a str, &'a RemoteHost)> {
    lookup(config, target).unwrap_or_default()
}

/// 設定を選んだ結果（決められないときは候補の接続名。接続の記録に書く）。
pub fn lookup<'a>(
    config: &'a RemoteConfig,
    target: &Target,
) -> Result<Option<(&'a str, &'a RemoteHost)>, Vec<String>> {
    let entries: Vec<(&String, &RemoteHost)> = config.host.iter().collect();
    let keys: Vec<HostKey<'_>> = entries
        .iter()
        .map(|(name, h)| HostKey {
            name,
            hostname: h.hostname.as_deref(),
            user: h.user.as_deref(),
            port: h.port,
        })
        .collect();
    Ok(find_host(&keys, target)?.map(|i| (entries[i].0.as_str(), entries[i].1)))
}

pub fn protocol(config: &RemoteConfig, target: &Target, fallback: Protocol) -> Protocol {
    // シェル 1 本の方式（WinSCP の SCP と同じ）では SFTP を要求しない
    if host(config, target).is_some_and(|h| h.ssh.shell_session) {
        return Protocol::Scp;
    }
    match host(config, target).and_then(|h| h.protocol) {
        Some(TransferProtocol::Scp) => Protocol::Scp,
        Some(TransferProtocol::Sftp) => Protocol::Sftp,
        None => fallback,
    }
}

/// 接続先ごとの転送の調整（接続先の設定、なければ `[transfer]` の値）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    /// この接続先へ同時に転送する数（1〜8）
    pub parallel: usize,
    /// SCP のアップロードで 1 回に送る量（バイト）
    pub scp_chunk: u64,
    /// 速度の上限（バイト/秒。0 なら制限しない）
    pub speed_limit: u64,
    /// 進みがないまま再接続してよい回数
    pub retries: u32,
}

/// `target` への転送の調整。シェル 1 本の方式（`shell_session`）と exec を shell で行う接続先
/// （`exec_via_shell`）は、チャネルの数を限るゲートウェイのため、指定がなければ同時に 1 つだけ転送する。
pub fn tuning(config: &RemoteConfig, transfer: &TransferConfig, target: &Target) -> Tuning {
    let h = host(config, target);
    let gateway = h.is_some_and(|h| h.ssh.shell_session || h.ssh.exec_via_shell);
    let parallel =
        h.and_then(|h| h.parallel)
            .unwrap_or(if gateway { 1 } else { transfer.parallel });
    Tuning {
        parallel: (parallel as usize).clamp(1, 8),
        scp_chunk: u64::from(
            h.and_then(|h| h.scp_chunk_mb)
                .unwrap_or(transfer.scp_chunk_mb)
                .max(1),
        ) << 20,
        speed_limit: h
            .and_then(|h| h.speed_limit_kb)
            .unwrap_or(transfer.speed_limit_kb)
            .saturating_mul(1024),
        retries: h.and_then(|h| h.retries).unwrap_or(transfer.retries).max(1),
    }
}

/// An explicit transfer protocol always disables automatic agent deployment.
pub fn use_agent(config: &RemoteConfig, target: &Target, fallback: bool) -> bool {
    match host(config, target) {
        Some(h) if h.protocol.is_some() || h.ssh.shell_session => false,
        Some(h) => h.use_agent.unwrap_or(fallback),
        None => fallback,
    }
}

pub fn listing(config: &RemoteConfig, target: &Target) -> std::io::Result<Option<ListCommand>> {
    let h = host(config, target);
    ListCommand::from_settings(
        h.and_then(|h| h.list_command.as_deref()),
        h.and_then(|h| h.list_format.as_deref()),
    )
}

pub fn resolver(config: &RemoteConfig) -> Resolver {
    let mut r = Resolver::from_environment(config.read_ssh_config);
    r.hosts = config
        .host
        .iter()
        .map(|(name, h)| {
            (
                name.clone(),
                HostOverride {
                    ssh: h.ssh.clone(),
                    hostname: h.hostname.clone(),
                    user: h.user.clone(),
                    port: h.port,
                    identity_file: h.identity_file.clone(),
                    proxy_jump: h.proxy_jump.clone(),
                    jump_command: h.jump_command.clone(),
                    sftp_subsystem: h.sftp_subsystem.clone(),
                    sftp_server: h.sftp_server.clone(),
                    proxy: h.proxy.clone(),
                    agent_dir: h.agent_dir.clone(),
                    forward: h.forward.clone(),
                },
            )
        })
        .collect();
    r.agent_dir = Some(config.agent_dir.clone()).filter(|d| !d.trim().is_empty());
    r.proxy = Some(config.proxy.clone()).filter(|p| !p.trim().is_empty());
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_share_resolution_and_explicit_protocol_wins_over_agent_defaults() {
        let config = yy_config::Config::from_toml(
            r#"
            [remote]
            read_ssh_config = false
            [remote.host.gateway]
            hostname = "gateway.example"
            user = "operator@target-user@target-host"
            protocol = "scp"
            use_agent = true
            list_command = "ls -la"
            list_format = "ls"
            [remote.host.sftp]
            protocol = "sftp"
            [remote.host.agent]
            use_agent = true
            [remote.host.shell]
            protocol = "sftp"
            use_agent = true
            [remote.host.shell.ssh]
            shell_session = true
        "#,
        )
        .unwrap()
        .remote;
        let target = Target::parse("GATEWAY").unwrap();
        assert_eq!(protocol(&config, &target, Protocol::Sftp), Protocol::Scp);
        assert!(!use_agent(&config, &target, true));
        assert!(listing(&config, &target).unwrap().is_some());
        let spec = resolver(&config).resolve(&target);
        assert_eq!(spec.user, "operator@target-user@target-host");
        assert_eq!(spec.hostname, "gateway.example");
        let sftp = Target::parse("sftp").unwrap();
        assert_eq!(protocol(&config, &sftp, Protocol::Scp), Protocol::Sftp);
        assert!(!use_agent(&config, &sftp, true));
        assert!(use_agent(&config, &Target::parse("agent").unwrap(), false));
        // シェル 1 本の方式は SFTP・エージェントを使わない
        let shell = Target::parse("shell").unwrap();
        assert_eq!(protocol(&config, &shell, Protocol::Sftp), Protocol::Scp);
        assert!(!use_agent(&config, &shell, true));
        assert!(resolver(&config).resolve(&shell).ssh.shell_session);
        // 実際のホスト名で接続しても、同じホストの設定を使う
        let real = Target::parse("gateway.example").unwrap();
        assert!(listing(&config, &real).unwrap().is_some());
        assert_eq!(protocol(&config, &real, Protocol::Sftp), Protocol::Scp);
        assert_eq!(
            resolver(&config).resolve(&real).user,
            "operator@target-user@target-host"
        );
        // ポートが違えば別の接続先
        let other_port = Target::parse("gateway.example:2222").unwrap();
        assert!(listing(&config, &other_port).unwrap().is_none());
    }

    #[test]
    fn tunes_transfers_per_host() {
        let config = yy_config::Config::from_toml(
            r#"
            [transfer]
            parallel = 4
            scp_chunk_mb = 32
            speed_limit_kb = 0
            retries = 10
            [remote]
            read_ssh_config = false
            [remote.host.gw]
            hostname = "gw.example"
            scp_chunk_mb = 4
            speed_limit_kb = 512
            [remote.host.gw.ssh]
            shell_session = true
            [remote.host.exec]
            [remote.host.exec.ssh]
            exec_via_shell = true
            [remote.host.fast]
            parallel = 6
            retries = 3
            [remote.host.gw2]
            parallel = 2
            [remote.host.gw2.ssh]
            shell_session = true
        "#,
        )
        .unwrap();
        let t = |s: &str| tuning(&config.remote, &config.transfer, &Target::parse(s).unwrap());
        // 設定のない接続先は [transfer] の値
        assert_eq!(
            t("plain"),
            Tuning {
                parallel: 4,
                scp_chunk: 32 << 20,
                speed_limit: 0,
                retries: 10
            }
        );
        // ゲートウェイは 1 つずつ、接続先の値が優先（ホスト名で接続しても同じ）
        for name in ["gw", "gw.example"] {
            assert_eq!(
                t(name),
                Tuning {
                    parallel: 1,
                    scp_chunk: 4 << 20,
                    speed_limit: 512 << 10,
                    retries: 10
                }
            );
        }
        assert_eq!(t("exec").parallel, 1);
        assert_eq!(t("fast").parallel, 6);
        assert_eq!(t("fast").retries, 3);
        // 明示すればゲートウェイでも同時に
        assert_eq!(t("gw2").parallel, 2);
    }

    #[test]
    fn finds_settings_by_host_name_and_refuses_ambiguity() {
        let config = yy_config::Config::from_toml(
            r#"
            [remote]
            read_ssh_config = false
            [remote.host.gw-a]
            hostname = "10.0.0.5"
            user = "alice"
            [remote.host.gw-a.ssh]
            shell_session = true
            [remote.host.gw-b]
            hostname = "10.0.0.5"
            user = "bob"
            [remote.host.web]
            hostname = "web.example"
            port = 2222
            [remote.host.web.ssh]
            shell_session = true
        "#,
        )
        .unwrap()
        .remote;
        let t = |s: &str| Target::parse(s).unwrap();
        // ユーザー名で決まる
        assert_eq!(host_entry(&config, &t("alice@10.0.0.5")).unwrap().0, "gw-a");
        assert_eq!(host_entry(&config, &t("bob@10.0.0.5")).unwrap().0, "gw-b");
        assert!(
            resolver(&config)
                .resolve(&t("alice@10.0.0.5"))
                .ssh
                .shell_session
        );
        assert!(
            !resolver(&config)
                .resolve(&t("bob@10.0.0.5"))
                .ssh
                .shell_session
        );
        // 決められないときは使わず、候補を返す
        assert_eq!(
            lookup(&config, &t("10.0.0.5")).unwrap_err(),
            ["gw-a", "gw-b"]
        );
        assert!(host(&config, &t("carol@10.0.0.5")).is_none());
        // ポートを省略すると 22 なので、2222 の設定は使わない
        assert!(host(&config, &t("web.example")).is_none());
        assert_eq!(
            host_entry(&config, &t("web.example:2222")).unwrap().0,
            "web"
        );
        assert_eq!(
            protocol(&config, &t("web.example:2222"), Protocol::Sftp),
            Protocol::Scp
        );
        // 接続名がいちばん優先
        assert_eq!(host_entry(&config, &t("GW-A")).unwrap().0, "gw-a");
    }
}
