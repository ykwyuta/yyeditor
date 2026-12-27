//! References between a worksheet and a drawing saved in separate files.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drawing {
    pub path: PathBuf,
    pub page: String,
}

/// Store a path relative to the containing document when both files share a root.
pub fn relative_to(path: &Path, document: &Path) -> PathBuf {
    let Some(dir) = document.parent() else {
        return path.to_owned();
    };
    if !path.is_absolute() || !dir.is_absolute() {
        return path.to_owned();
    }
    let target: Vec<_> = path.components().collect();
    let base: Vec<_> = dir.components().collect();
    let shared = target.iter().zip(&base).take_while(|(a, b)| a == b).count();
    if shared == 0
        || base[shared..]
            .iter()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return path.to_owned();
    }
    let mut result = PathBuf::new();
    for _ in &base[shared..] {
        result.push("..");
    }
    result.extend(&target[shared..]);
    result
}

pub fn resolve(path: &Path, document: &Path) -> PathBuf {
    let parent = document.parent().unwrap_or_else(|| Path::new(""));
    std::path::absolute(parent.join(path)).unwrap_or_else(|_| parent.join(path))
}
