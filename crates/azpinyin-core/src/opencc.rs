//! Zero-dependency OpenCC-compatible Simplified-to-Traditional Chinese converter.
//!
//! Uses official Apache-2.0 OpenCC tables (`STCharacters`, pruned exact-equivalent `STPhrases`,
//! `TWPhrases`, `TWVariants`) embedded cleanly at compile time and lazily initialized on first
//! Traditional-mode use (0 bytes heap overhead while in Simplified Chinese mode).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const ST_CHARS_TSV: &str = include_str!("../data/opencc/st_chars.tsv");
const ST_PHRASES_TSV: &str = include_str!("../data/opencc/st_phrases.tsv");
const TW_PHRASES_TSV: &str = include_str!("../data/opencc/tw_phrases.tsv");
const TW_VARIANTS_TSV: &str = include_str!("../data/opencc/tw_variants.tsv");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TraditionalStyle {
    /// Standard OpenCC Traditional Chinese (`s2t`).
    #[default]
    Standard,
    /// Taiwan Traditional Chinese with regional phrasing & variants (`s2twp`, e.g. 软件→軟體, 内存→記憶體).
    Taiwan,
}

impl TraditionalStyle {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "s2t",
            Self::Taiwan => "s2tw",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "s2tw" | "s2twp" | "tw" | "taiwan" => Self::Taiwan,
            _ => Self::Standard,
        }
    }
}

struct OpenCcTables {
    st_chars: HashMap<char, &'static str>,
    st_phrases: HashMap<&'static str, &'static str>,
    st_max_phrase_chars: usize,
    tw_phrases: HashMap<&'static str, &'static str>,
    tw_max_phrase_chars: usize,
    tw_variants: HashMap<char, &'static str>,
}

static TABLES: OnceLock<OpenCcTables> = OnceLock::new();

fn tables() -> &'static OpenCcTables {
    TABLES.get_or_init(|| {
        let mut st_chars = HashMap::with_capacity(4096);
        for line in ST_CHARS_TSV.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                if let Some(ch) = k.chars().next() {
                    if k.chars().count() == 1 && !v.is_empty() {
                        st_chars.insert(ch, v);
                    }
                }
            }
        }

        let mut st_phrases = HashMap::with_capacity(12000);
        let mut st_max_phrase_chars = 1usize;
        for line in ST_PHRASES_TSV.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                let len = k.chars().count();
                if len >= 2 && !v.is_empty() {
                    st_max_phrase_chars = st_max_phrase_chars.max(len);
                    st_phrases.insert(k, v);
                }
            }
        }

        let mut tw_phrases = HashMap::with_capacity(1024);
        let mut tw_max_phrase_chars = 1usize;
        for line in TW_PHRASES_TSV.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                let len = k.chars().count();
                if len >= 2 && !v.is_empty() {
                    tw_max_phrase_chars = tw_max_phrase_chars.max(len);
                    tw_phrases.insert(k, v);
                }
            }
        }

        let mut tw_variants = HashMap::with_capacity(64);
        for line in TW_VARIANTS_TSV.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                if let Some(ch) = k.chars().next() {
                    if k.chars().count() == 1 && !v.is_empty() {
                        tw_variants.insert(ch, v);
                    }
                }
            }
        }

        OpenCcTables {
            st_chars,
            st_phrases,
            st_max_phrase_chars,
            tw_phrases,
            tw_max_phrase_chars,
            tw_variants,
        }
    })
}

fn convert_stage(
    input: &str,
    phrases: &HashMap<&'static str, &'static str>,
    max_phrase_chars: usize,
    chars_map: Option<&HashMap<char, &'static str>>,
) -> String {
    if input.is_ascii() {
        return input.to_string();
    }
    // Collect byte offsets of each Unicode scalar boundary for zero-allocation slicing
    let mut offsets: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
    offsets.push(input.len());
    let n = offsets.len() - 1;

    let mut out = String::with_capacity(input.len() + 8);
    let mut i = 0usize;
    while i < n {
        let mut matched = false;
        let max_len = max_phrase_chars.min(n - i);
        if max_len >= 2 {
            for len in (2..=max_len).rev() {
                let slice = &input[offsets[i]..offsets[i + len]];
                if let Some(&rep) = phrases.get(slice) {
                    out.push_str(rep);
                    i += len;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            let slice = &input[offsets[i]..offsets[i + 1]];
            let ch = slice.chars().next().unwrap();
            if let Some(cmap) = chars_map {
                if let Some(&rep) = cmap.get(&ch) {
                    out.push_str(rep);
                } else {
                    out.push(ch);
                }
            } else {
                out.push(ch);
            }
            i += 1;
        }
    }
    out
}

static TRAD_ONLY_CHARS: OnceLock<HashSet<char>> = OnceLock::new();

fn traditional_only_char_set() -> &'static HashSet<char> {
    TRAD_ONLY_CHARS.get_or_init(|| {
        let mut sources: HashSet<char> = HashSet::with_capacity(4096);
        let mut targets: HashSet<char> = HashSet::with_capacity(4500);
        for line in ST_CHARS_TSV.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                if k.chars().count() == 1 {
                    let src = k.chars().next().unwrap();
                    sources.insert(src);
                    if v.chars().count() == 1 {
                        let dst = v.chars().next().unwrap();
                        if dst != src {
                            targets.insert(dst);
                        }
                    }
                }
            }
        }
        // Also collect secondary 1-to-many Traditional characters from `st_phrases.tsv` and
        // `tw_variants.tsv` (e.g. `髮`, `複`, `鐘`, `鬆`, `錶`, `係`, `繫`, `製`, `裡`, `爲`).
        for table in [TW_VARIANTS_TSV, ST_PHRASES_TSV] {
            for line in table.lines() {
                if let Some((k, v)) = line.split_once('\t') {
                    if k.chars().count() == v.chars().count() {
                        for (a, b) in k.chars().zip(v.chars()) {
                            if a != b && !b.is_ascii() {
                                targets.insert(b);
                            }
                        }
                    }
                }
            }
        }
        // Include rare Traditional variants absent from the one-way S->T tables.
        targets.insert('衞');
        targets.insert('眞');

        // Keep every Simplified source character and every standard Simplified character from
        // GB/8105 (e.g. `吒` in 哪吒, `著` in 著名, `覆` in 覆盖, `乾` in 乾坤, `藉` in 慰藉,
        // `瞭` in 瞭望, `才`, `核`, `梁`, `像`, `座`, `待`) strictly allowed in Simplified mode.
        const STANDARD_SIMPLIFIED_KEEP: &str =
            "乾俱像剋劄吒哩座彷待徵才昇核梁檵氾澂濛爇甦甯瞭脩著蒐薰薳薹藉覆谿";
        targets.retain(|ch| !sources.contains(ch) && !STANDARD_SIMPLIFIED_KEEP.contains(*ch));
        targets
    })
}

/// Returns `true` if `ch` is a Traditional-only character (e.g. `詞`, `後`, `帶`, `餘`, `於`)
/// that has a distinct Simplified form and is not itself a standard Simplified character.
pub fn is_traditional_only_char(ch: char) -> bool {
    !ch.is_ascii() && traditional_only_char_set().contains(&ch)
}

/// Returns `true` if `s` contains any Traditional-only character.
pub fn contains_traditional_only_char(s: &str) -> bool {
    !s.is_ascii() && s.chars().any(is_traditional_only_char)
}

/// Convert Simplified Chinese text into Traditional Chinese (`Standard` s2t or `Taiwan` s2twp).
pub fn convert_to_traditional(input: &str, style: TraditionalStyle) -> String {
    if input.is_empty() || input.is_ascii() {
        return input.to_string();
    }
    let t = tables();
    let trad = convert_stage(input, &t.st_phrases, t.st_max_phrase_chars, Some(&t.st_chars));
    match style {
        TraditionalStyle::Standard => trad,
        TraditionalStyle::Taiwan => {
            let tw_phrased =
                convert_stage(&trad, &t.tw_phrases, t.tw_max_phrase_chars, None);
            // Apply Taiwan orthography character variants (e.g. 裏→裡, 着→著, 爲→為)
            let mut out = String::with_capacity(tw_phrased.len());
            for ch in tw_phrased.chars() {
                if let Some(&rep) = t.tw_variants.get(&ch) {
                    out.push_str(rep);
                } else {
                    out.push(ch);
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencc_s2t_handles_disambiguation_phrases() {
        assert_eq!(convert_to_traditional("头发", TraditionalStyle::Standard), "頭髮");
        assert_eq!(convert_to_traditional("发现", TraditionalStyle::Standard), "發現");
        assert_eq!(convert_to_traditional("皇后", TraditionalStyle::Standard), "皇后");
        assert_eq!(convert_to_traditional("以后", TraditionalStyle::Standard), "以後");
        assert_eq!(convert_to_traditional("干净", TraditionalStyle::Standard), "乾淨");
        assert_eq!(convert_to_traditional("干活", TraditionalStyle::Standard), "幹活");
        assert_eq!(convert_to_traditional("用 Rust 写输入法", TraditionalStyle::Standard), "用 Rust 寫輸入法");
    }

    #[test]
    fn opencc_s2tw_applies_taiwan_phrasing_and_variants() {
        assert_eq!(convert_to_traditional("软件", TraditionalStyle::Standard), "軟件");
        assert_eq!(convert_to_traditional("软件", TraditionalStyle::Taiwan), "軟體");
        assert_eq!(convert_to_traditional("内存", TraditionalStyle::Taiwan), "記憶體");
        assert_eq!(convert_to_traditional("鼠标", TraditionalStyle::Taiwan), "滑鼠");
        assert_eq!(convert_to_traditional("里面", TraditionalStyle::Taiwan), "裡面");
        assert_eq!(convert_to_traditional("网络服务器", TraditionalStyle::Taiwan), "網路伺服器");
    }
}
