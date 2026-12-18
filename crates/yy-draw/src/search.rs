//! 図形・アイコンの検索。全角・半角、ひらがな・カタカナ、大文字・小文字を区別せず、
//! 空白で区切った言葉をすべて含むものを、名前の完全一致・前方一致、別名の完全一致、
//! 名前の部分一致、別名の部分一致、分類の順に並べられる点数で返す。

/// 比べる前に表記をそろえる（全角英数字→半角、カタカナ→ひらがな、小文字）。
pub fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// 検索の結果: 並べる順（大きいほど先）と、名前以外で一致した言葉。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub score: u32,
    /// 名前に含まれない言葉が一致したとき、その言葉（「〜に一致」と見せる）
    pub matched: Option<String>,
}

/// `query` の言葉がすべて、名前・別名・分類のどれかに含まれるか。
pub fn find(query: &str, name: &str, keywords: &str, category: &str) -> Option<Hit> {
    let query = normalize(query);
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return Some(Hit {
            score: 0,
            matched: None,
        });
    }
    let name_n = normalize(name);
    let words: Vec<(String, &str)> = keywords
        .split_whitespace()
        .map(|w| (normalize(w), w))
        .collect();
    let category_n = normalize(category);
    let mut score = 0;
    let mut matched = None;
    for term in terms {
        let s = if name_n == term {
            100
        } else if name_n.starts_with(term) {
            70
        } else if name_n.contains(term) {
            50
        } else if let Some((_, w)) = words.iter().find(|(n, _)| n == term) {
            matched.get_or_insert_with(|| (*w).to_owned());
            // 別名そのものの一致は、名前の一部に含まれるだけのものより先に出す。
            60
        } else if let Some((_, w)) = words.iter().find(|(n, _)| n.contains(term)) {
            matched.get_or_insert_with(|| (*w).to_owned());
            25
        } else if category_n.contains(term) {
            10
        } else {
            return None;
        };
        score += s;
    }
    Some(Hit { score, matched })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_across_scripts_and_ranks_names_first() {
        assert_eq!(normalize("ＡＢＣ　カタカナ"), "abc かたかな");
        let name = find(
            "ふきだし",
            "四角形の吹き出し",
            "吹き出し ふきだし コメント",
            "基本図形 / 吹き出し",
        )
        .unwrap();
        assert_eq!(name.matched.as_deref(), Some("ふきだし"));
        assert!(find("四角", "四角形の吹き出し", "", "").unwrap().score > name.score);
        assert!(name.score > find("吹き出し", "四角形の吹き出し", "", "").unwrap().score);
        // 記号でも、別名に「+」を持つ図形が名前に「+」を含むアイコンより先に出る。
        assert!(
            find("+", "十字", "+ プラス", "").unwrap().score
                > find("+", "Web App + Database", "", "Azure").unwrap().score
        );
        assert!(find("コメント 四角", "四角形の吹き出し", "コメント", "").is_some());
        assert!(find("コメント 円", "四角形の吹き出し", "コメント", "").is_none());
        assert!(find("DB", "データベース", "db", "").is_some());
        assert!(find("でーたべーす", "データベース", "", "").is_some());
    }
}
