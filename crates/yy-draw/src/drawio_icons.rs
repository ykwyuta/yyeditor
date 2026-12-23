//! draw.io のクラウドのアイコンの名前から、同梱のアイコンを探す。
use crate::{catalog, drawio_import::Style};
use std::{collections::HashMap, sync::OnceLock};

/// draw.io の略した名前と、カタログの名前（英数字だけの小文字）。
const ALIASES: &[(&str, &str)] = &[
    ("s3", "simplestorageservice"),
    ("sns", "simplenotificationservice"),
    ("sqs", "simplequeueservice"),
    ("ses", "simpleemailservice"),
    ("vpc", "virtualprivatecloud"),
    ("vpc2", "virtualprivatecloudvpc"),
    ("ecs", "elasticcontainerservice"),
    ("eks", "elastickubernetesservice"),
    ("ecr", "elasticcontainerregistry"),
    ("efs", "elasticfilesystem"),
    ("ebs", "elasticblockstore"),
    ("iam", "identityandaccessmanagement"),
    ("kms", "keymanagementservice"),
    ("acm", "certificatemanager"),
    ("dms", "databasemigrationservice"),
    ("documentdbwithmongodbcompatibility", "documentdb"),
    ("elasticsearchservice", "opensearchservice"),
    ("kinesisdatafirehose", "datafirehose"),
    ("managedstreamingforkafka", "managedstreamingforapachekafka"),
    ("cloudwatchevent", "cloudwatcheventeventbased"),
    ("nicedcv", "dcv"),
    ("instance", "ec2instance"),
    ("instances", "ec2instances"),
    ("instancewithcloudwatch", "ec2instancewithcloudwatch"),
    ("dboninstance", "ec2dbinstance"),
    ("internetgateway", "vpcinternetgateway"),
    ("natgateway", "vpcnatgateway"),
    ("endpoints", "vpcendpoints"),
    (
        "applicationloadbalancer",
        "elasticloadbalancingapplicationloadbalancer",
    ),
    (
        "networkloadbalancer",
        "elasticloadbalancingnetworkloadbalancer",
    ),
    ("awscloud", "awscloudlogo"),
    ("awscloudalt", "awscloudlogo"),
    ("onpremise", "servercontents"),
];
fn key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
type Names = HashMap<&'static str, HashMap<String, usize>>;
fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut out = Names::new();
        for legacy in [false, true] {
            for (i, e) in catalog::all().iter().enumerate() {
                if e.category.starts_with("Legacy") != legacy {
                    continue;
                }
                let map = out.entry(e.vendor.as_str()).or_default();
                let full = key(&e.name);
                for prefix in ["amazon", "aws", "azure", "cloud"] {
                    if let Some(short) = full.strip_prefix(prefix).filter(|s| s.len() > 1) {
                        map.entry(short.to_owned()).or_insert(i);
                    }
                }
                map.entry(full).or_insert(i);
            }
        }
        out
    })
}
fn find(vendor: &str, name: &str) -> Option<usize> {
    let map = names().get(vendor)?;
    let name = key(name);
    let short = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let alias = |name: &str| ALIASES.iter().find(|a| a.0 == name).map(|a| a.1);
    [Some(name.as_str()), alias(&name), Some(short), alias(short)]
        .into_iter()
        .flatten()
        .filter(|n| !n.is_empty())
        .find_map(|n| map.get(n).copied())
        .or_else(|| {
            // 「topic」のように、サービス名を略した名前。一つに決まるときだけ使う
            if short.len() < 5 {
                return None;
            }
            let mut found = map.iter().filter(|(k, _)| k.ends_with(short));
            let first = *found.next()?.1;
            found.all(|(_, i)| *i == first).then_some(first)
        })
        .or_else(|| {
            (vendor == "AWS" && short.ends_with("instance"))
                .then(|| map.get("ec2instance").copied())?
        })
}
/// AWS のグループの枠の左上に付くアイコン。
pub(crate) fn group(s: &Style) -> Option<usize> {
    let name = s.get("grIcon")?.strip_prefix("mxgraph.aws4.")?;
    find("AWS", name.strip_prefix("group_").unwrap_or(name))
}
/// `shape=mxgraph.aws4.lambda` などの図形のアイコン。
pub(crate) fn shape(name: &str, s: &Style) -> Option<usize> {
    let rest = name.strip_prefix("mxgraph.")?;
    let (library, name) = rest.split_once('.')?;
    let vendor = match library {
        "aws3" | "aws4" => "AWS",
        "azure" | "azure2" | "mscae" => "Azure",
        "gcp" | "gcp2" => "Google Cloud",
        _ => return None,
    };
    let name = if matches!(name, "resourceIcon" | "productIcon") {
        s.get("resIcon").or(s.get("prIcon"))?
    } else {
        name
    };
    find(vendor, name.rsplit('.').next()?)
}
/// draw.io に付属する画像（`img/lib/azure2/compute/Virtual_Machine.svg` など）のアイコン。
pub(crate) fn image(uri: &str) -> Option<usize> {
    let path = uri.trim_start_matches('/').strip_prefix("img/lib/")?;
    let vendor = match path.split('/').next()? {
        "azure2" | "mscae" => "Azure",
        "gcp2" | "gcp" => "Google Cloud",
        "aws4" | "aws3" => "AWS",
        _ => return None,
    };
    let file = path.rsplit('/').next()?;
    find(vendor, file.rsplit_once('.').map_or(file, |f| f.0))
}

/// アイコンの代わりの札を作るライブラリ。
const LIBRARIES: &[&str] = &[
    "aws",
    "aws2",
    "aws3",
    "aws3d",
    "aws4",
    "azure",
    "azure2",
    "mscae",
    "gcp",
    "gcp2",
    "ibm",
    "ibm_cloud",
    "alibaba_cloud",
    "kubernetes",
    "kubernetes2",
    "cisco",
    "cisco19",
    "cisco_safe",
    "networks",
    "networks2",
    "office",
    "openstack",
    "vvd",
    "citrix",
    "citrix2",
    "veeam",
    "salesforce",
];
/// 同梱のアイコンにないアイコンの略称。複数の語は頭文字、1 語は先頭の 3 文字。
pub(crate) fn tile(name: &str, s: &Style) -> Option<String> {
    let (library, name) = match name.strip_prefix("mxgraph.") {
        Some(rest) => {
            let (library, name) = rest.split_once('.')?;
            let inner = ["resIcon", "prIcon"].iter().find_map(|k| s.get(k));
            let icon = matches!(
                name,
                "resourceIcon" | "productIcon" | "icon" | "icon2" | "rect"
            );
            (library, inner.filter(|_| icon).unwrap_or(name))
        }
        None => {
            let path = s.get("image")?.trim_start_matches('/');
            let (library, file) = path.strip_prefix("img/lib/")?.split_once('/')?;
            let file = file.rsplit('/').next()?;
            (library, file.rsplit_once('.').map_or(file, |f| f.0))
        }
    };
    let name = name.rsplit('.').next()?;
    if !LIBRARIES.contains(&library) || name.starts_with("group") {
        return None;
    }
    let words: Vec<&str> = name
        .split(['_', '-', ' '])
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect();
    let short: String = match words[..] {
        [] => return None,
        [one] => one.chars().take(3).collect(),
        _ => words
            .iter()
            .filter_map(|w| w.chars().next())
            .take(4)
            .collect(),
    };
    Some(short.to_uppercase())
}
