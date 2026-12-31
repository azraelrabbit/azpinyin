use azpinyin_lm::Lexicon;

use crate::pinyin::{
    is_standalone_only_syllable, is_valid_initial, is_valid_syllable, normalize_syllable,
    FuzzyConfig,
};

const MAX_SYLLABLE_LEN: usize = 6;
const MAX_ENGLISH_LEN: usize = 20;

#[derive(Debug, Clone)]
pub enum AtomKind {
    /// Complete Mandarin syllable (exact or fuzzy-expanded).
    FullSyllable {
        syllable: String,
        penalty: f32,
        /// True when this zero-initial vowel syllable was carved out of a longer valid syllable
        /// without an apostrophe (e.g. `an` inside `yuan`). Penalized for isolated single-char splits
        /// (`与+按+生`) while preserving genuine multi-syllable dictionary words (`西安` in `quxianlvyou`).
        internal_vowel_split: bool,
    },
    /// Jianpin initial (1 letter like "n", "z", "w" or 2 letters "zh"/"ch"/"sh").
    JianpinInitial {
        initial: String,
        penalty: f32,
    },
    /// Exact English word match from lexicon (e.g. "rust" -> "Rust", "vscode" -> "VSCode").
    EnglishExact {
        word_id: u32,
        canonical: String,
        weight: f32,
    },
}

#[derive(Debug, Clone)]
pub struct AtomEdge {
    pub start: usize,
    pub end: usize,
    /// Raw slice end before skipping trailing apostrophe separator.
    pub next_pos: usize,
    pub kind: AtomKind,
}

#[derive(Debug, Clone)]
pub struct InputLattice {
    pub raw: String,
    /// `edges_from[pos]` holds outgoing edges starting at byte offset `pos`.
    pub edges_from: Vec<Vec<AtomEdge>>,
}

impl InputLattice {
    pub fn build(
        raw_input: &str,
        lex: &Lexicon,
        fuzzy: &FuzzyConfig,
        enable_jianpin: bool,
        enable_mixed_english: bool,
        enable_auto_correct: bool,
    ) -> Self {
        let orig_bytes = raw_input.as_bytes();
        let raw = raw_input.to_ascii_lowercase();
        let bytes = raw.as_bytes();
        let n = bytes.len();
        let mut edges_from = vec![Vec::new(); n + 1];

        for start in 0..n {
            if bytes[start] == b'\'' {
                continue;
            }
            // Allow +1 byte length for single repeat-key typo auto-correction (e.g. `zhuangg` -> `zhuang`, `zhonng` -> `zhong`).
            let mut max_end = (start + MAX_SYLLABLE_LEN + 1).min(n);
            if let Some(rel_apos) = raw[start..max_end].find('\'') {
                max_end = start + rel_apos;
            }

            // 1. Full syllables (longest to shortest)
            for end in (start + 1..=max_end).rev() {
                let slice = &raw[start..end];
                if !slice.bytes().all(|b| b.is_ascii_alphabetic()) {
                    continue;
                }
                if end - start <= MAX_SYLLABLE_LEN && is_valid_syllable(slice) {
                    let norm = normalize_syllable(slice);
                    if is_standalone_only_syllable(&norm) {
                        let left_delim = start == 0 || bytes[start - 1] == b'\'';
                        let right_delim = end == n || bytes[end] == b'\'';
                        if !(left_delim && right_delim) {
                            continue;
                        }
                    }
                    let next_pos = skip_apostrophes(&raw, end);
                    let internal_vowel_split = is_unseparated_internal_vowel_split(&raw, start, end);
                    for (variant, penalty) in fuzzy.expand_syllable(&norm) {
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::FullSyllable {
                                syllable: variant,
                                penalty,
                                internal_vowel_split,
                            },
                        });
                    }
                } else if enable_auto_correct {
                    let followed_by_vowel = end < n && is_unseparated_vowel(bytes, end);
                    if let Some((fixed, pen)) = auto_correct_syllable(slice, followed_by_vowel) {
                        let next_pos = skip_apostrophes(&raw, end);
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::FullSyllable {
                                syllable: fixed,
                                penalty: pen,
                                internal_vowel_split: false,
                            },
                        });
                    }
                }
            }

            // 2. Partial jianpin initials ("zh"/"ch"/"sh" and single-letter initials).
            // Phonological pruning: a jianpin initial cannot immediately precede an unseparated vowel (a/e/i/o/u/v).
            if enable_jianpin {
                // Two-letter retroflex initial
                if start + 2 <= max_end && !is_unseparated_vowel(bytes, start + 2) {
                    let s2 = &raw[start..start + 2];
                    if matches!(s2, "zh" | "ch" | "sh") {
                        let next_pos = skip_apostrophes(&raw, start + 2);
                        for (init_var, fz_pen) in fuzzy.expand_initial(s2) {
                            edges_from[start].push(AtomEdge {
                                start,
                                end: start + 2,
                                next_pos,
                                kind: AtomKind::JianpinInitial {
                                    initial: init_var.to_string(),
                                    penalty: -1.35 + fz_pen,
                                },
                            });
                        }
                    }
                }
                // Single-letter initial (only if it is a valid consonant initial, e.g. w, m, z, g, n, h...)
                // Phonological pruning:
                // 1. Never steal the coda `n`/`g` (or `r` of `er`) of an unseparated valid full syllable.
                // 2. Never split a retroflex digraph (`zh`/`ch`/`sh`) followed by an unseparated vowel
                //    into `z`/`c`/`s` + `h...` (e.g. `huozhe` must NEVER become `huo`+`z`+`he` -> "或者和").
                if start + 1 <= max_end && !is_unseparated_vowel(bytes, start + 1) {
                    let s1 = &raw[start..start + 1];
                    let splits_retroflex_syllable = matches!(s1, "z" | "c" | "s")
                        && bytes.get(start + 1) == Some(&b'h')
                        && is_unseparated_vowel(bytes, start + 2);
                    if is_valid_initial(s1)
                        && !splits_retroflex_syllable
                        && !is_nasal_coda_of_prev_syllable(&raw, start)
                    {
                        let next_pos = skip_apostrophes(&raw, start + 1);
                        for (init_var, fz_pen) in fuzzy.expand_initial(s1) {
                            edges_from[start].push(AtomEdge {
                                start,
                                end: start + 1,
                                next_pos,
                                kind: AtomKind::JianpinInitial {
                                    initial: init_var.to_string(),
                                    penalty: -1.65 + fz_pen,
                                },
                            });
                        }
                    }
                }
            }

            // 3. Mixed English exact word edges & explicit CamelCase/uppercase developer identifiers
            if enable_mixed_english {
                let mut en_max = (start + MAX_ENGLISH_LEN).min(n);
                if let Some(rel_apos) = raw[start..en_max].find('\'') {
                    en_max = start + rel_apos;
                }
                let starts_upper = orig_bytes[start].is_ascii_uppercase();
                let mut matched_ends = Vec::new();
                for end in (start + 2..=en_max).rev() {
                    let slice = &raw[start..end];
                    if !slice.bytes().all(|b| b.is_ascii_alphabetic()) {
                        continue;
                    }
                    if let Some(entry) = lex.lookup_english_exact(slice) {
                        let next_pos = skip_apostrophes(&raw, end);
                        let canonical = if starts_upper {
                            raw_input[start..end].to_string()
                        } else {
                            entry.text.to_string()
                        };
                        let bonus = if starts_upper { 1.8 } else { 0.0 };
                        matched_ends.push(end);
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::EnglishExact {
                                word_id: entry.id,
                                canonical,
                                weight: entry.weight + bonus,
                            },
                        });
                    }
                }
                // Explicit CamelCase / ALL-CAPS identifier typed mid-sentence via Shift (e.g. `baMyService`, `baMyServicegaiyixia`):
                // preserve user-cased identifier tokens while respecting word boundaries so trailing lowercase pinyin
                // (e.g. `baGitHubshang` -> `把 GitHub 上`, `yongOpenAIxie` -> `用 OpenAI 写`) is never swallowed!
                if starts_upper {
                    for end in (start + 2..=en_max).rev() {
                        if matched_ends.contains(&end) {
                            continue;
                        }
                        let orig_slice = &raw_input[start..end];
                        if !orig_slice.bytes().all(|b| b.is_ascii_alphabetic()) {
                            continue;
                        }
                        // Never swallow lowercase pinyin directly after an already-matched known English word
                        // (e.g. `GitHub` + `shang` must stay separate unless another uppercase starts, like `GitHubActions`).
                        if matched_ends.iter().any(|&m| {
                            m < end
                                && !raw_input[m..end]
                                    .bytes()
                                    .any(|b| b.is_ascii_uppercase())
                        }) {
                            continue;
                        }
                        let upper_count = orig_slice
                            .bytes()
                            .filter(|b| b.is_ascii_uppercase())
                            .count();
                        if upper_count >= 2 || end == en_max {
                            // Inspect the trailing CamelCase segment (from the last uppercase transition to `end`)
                            let seg_start = last_camel_segment_start(orig_slice);
                            let last_seg = &orig_slice[seg_start..];
                            let last_seg_lower = last_seg.to_ascii_lowercase();
                            let clean_boundary = (last_seg.len() >= 2
                                && last_seg.bytes().all(|b| b.is_ascii_uppercase()))
                                || lex.lookup_english_exact(&last_seg_lower).is_some();

                            let weight = if upper_count >= 2 && clean_boundary {
                                -4.0
                            } else {
                                // Charge per-byte OOV cost on unrecognized trailing segment so valid trailing
                                // Chinese pinyin (`xie`, `shang`, `de`) splits off cleanly, while pure OOV
                                // identifiers (`MyXyz`) still win when no Chinese parse exists.
                                -6.5 - 1.8 * (last_seg.len() as f32)
                            };
                            let next_pos = skip_apostrophes(&raw, end);
                            edges_from[start].push(AtomEdge {
                                start,
                                end,
                                next_pos,
                                kind: AtomKind::EnglishExact {
                                    word_id: u32::MAX,
                                    canonical: orig_slice.to_string(),
                                    weight,
                                },
                            });
                        }
                    }
                }
            }
        }

        // Rime Syllabifier-style SpellingType dominance:
        // When the entire input already has a complete valid Full-Pinyin segmentation (e.g. `huozhe`,
        // `delixidianqi`, `shanghai`, `womenxianzaikaishi`), prune inferior unseparated JianpinInitial
        // edges so full pinyin strictly dominates abbreviations and never splits valid full syllables.
        // Inputs with incomplete tails (`huoz`, `hunjl`), pure/mixed jianpin (`nh`, `zgrm`, `wmen`),
        // or explicit apostrophe splits (`huo'z'he`) do NOT satisfy `full_reach[n]` and keep full jianpin support.
        if enable_jianpin && n > 0 {
            let mut full_reach = vec![false; n + 1];
            full_reach[0] = true;
            for pos in 0..n {
                if !full_reach[pos] {
                    continue;
                }
                for e in &edges_from[pos] {
                    if matches!(e.kind, AtomKind::FullSyllable { penalty, .. } if penalty > -1.1) {
                        full_reach[e.next_pos] = true;
                    }
                }
            }
            if full_reach[n] {
                for pos in 0..n {
                    edges_from[pos].retain(|e| !matches!(e.kind, AtomKind::JianpinInitial { .. }));
                }
            }
        }

        Self { raw, edges_from }
    }

    pub fn len(&self) -> usize {
        self.raw.len()
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
}

pub fn skip_apostrophes(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() && bytes[pos] == b'\'' {
        pos += 1;
    }
    pos
}

/// Find the byte index where the final CamelCase word or trailing ALL-CAPS acronym begins:
/// - `"MyService"` -> index of `"Service"`
/// - `"OpenAI"` -> index of `"AI"`
/// - `"HTTPServer"` -> index of `"Server"`
/// - `"GitHubshang"` -> index of `"Hubshang"`
fn last_camel_segment_start(s: &str) -> usize {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    if bytes[bytes.len() - 1].is_ascii_uppercase() {
        let mut i = bytes.len() - 1;
        while i > 0 && bytes[i - 1].is_ascii_uppercase() {
            i -= 1;
        }
        return i;
    }
    for i in (0..bytes.len()).rev() {
        if bytes[i].is_ascii_uppercase() {
            return i;
        }
    }
    0
}

fn is_unseparated_vowel(bytes: &[u8], pos: usize) -> bool {
    matches!(
        bytes.get(pos),
        Some(b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
    )
}

/// Returns true when `raw[start]` is `'n'`/`'g'` (coda of `-n`/`-ng` syllable) or `'r'` (coda of
/// standalone/apostrophe-initial `er`) immediately following an unseparated valid syllable prefix
/// (e.g. `hu` + `n` = `hun`, `shan` + `g` = `shang`, `yua` + `n` = `yuan`, `e` + `r` = `er`).
fn is_nasal_coda_of_prev_syllable(raw: &str, start: usize) -> bool {
    let bytes = raw.as_bytes();
    if start == 0 || bytes[start - 1] == b'\'' {
        return false;
    }
    if bytes[start] == b'r' {
        return bytes[start - 1] == b'e' && (start == 1 || bytes[start - 2] == b'\'');
    }
    if !matches!(bytes[start], b'n' | b'g') {
        return false;
    }
    let min_prev = start.saturating_sub(MAX_SYLLABLE_LEN - 1);
    for prev in (min_prev..start).rev() {
        if bytes[prev] == b'\'' {
            break;
        }
        if is_valid_syllable(&raw[prev..=start]) {
            return true;
        }
    }
    false
}

/// Returns true when a zero-initial vowel syllable `raw[start..end]` starts directly after a vowel
/// without a preceding `'` inside a longer valid single syllable (e.g. `yu`+`an` / `yu`+`a` inside `yuan`).
/// Deliberately excludes consonant-to-vowel boundaries like `fang`+`an` (`方案`) or `tian`+`an` (`天安`).
fn is_unseparated_internal_vowel_split(raw: &str, start: usize, end: usize) -> bool {
    let bytes = raw.as_bytes();
    if start == 0 || !is_unseparated_vowel(bytes, start - 1) {
        return false;
    }
    if !matches!(bytes[start], b'a' | b'e' | b'o') {
        return false;
    }
    let min_prev = start.saturating_sub(MAX_SYLLABLE_LEN - 1);
    let max_ext = (end + 2).min(bytes.len());
    for prev in (min_prev..start).rev() {
        if bytes[prev] == b'\'' {
            break;
        }
        for ext in end..=max_ext {
            if raw[prev..ext].contains('\'') {
                break;
            }
            if is_valid_syllable(&raw[prev..ext]) {
                return true;
            }
        }
    }
    false
}

/// Auto-correct common fast-typing Mandarin pinyin mistakes:
/// 1. Nasal/medial typos (`gn`->`ng`, `mg`->`ng`, `iou`->`iu`, `uei`->`ui`, `uen`->`un`)
/// 2. Unambiguous vowel/final transpositions (`ain`->`ian`, `aun`->`uan`, `aing`->`iang`,
///    `aung`->`uang`, `oing`->`iong`, `eu`->`ue`, `jei/qei/xei`->`jie/qie/xie`)
/// 3. Retroflex initial swaps (`hz`->`zh`, `hc`->`ch`, `hs`->`sh`)
/// 4. Single accidental repeat-key collapse (`zhonng`->`zhong`, `shuu`->`shu`, `nii`->`ni`)
fn auto_correct_syllable(slice: &str, followed_by_vowel: bool) -> Option<(String, f32)> {
    if slice.len() < 3 {
        return None;
    }

    // 1 & 2. Unambiguous suffix/final transpositions & medial fixes
    let suffix_fixes: [(&str, &str); 11] = [
        ("gn", "ng"),
        ("mg", "ng"),
        ("iou", "iu"),
        ("uei", "ui"),
        ("uen", "un"),
        ("aing", "iang"),
        ("aung", "uang"),
        ("oing", "iong"),
        ("ain", "ian"),
        ("aun", "uan"),
        ("eu", "ue"),
    ];
    for (bad, good) in suffix_fixes {
        if let Some(prefix) = slice.strip_suffix(bad) {
            if !prefix.is_empty() {
                let cand = format!("{prefix}{good}");
                if is_valid_syllable(&cand) {
                    return Some((normalize_syllable(&cand), -0.95));
                }
            }
        }
    }
    // `jei/qei/xei` -> `jie/qie/xie` (unambiguous since j/q/x never take `ei`)
    if let Some(rest) = slice.strip_suffix("ei") {
        if matches!(rest, "j" | "q" | "x") {
            let cand = format!("{rest}ie");
            if is_valid_syllable(&cand) {
                return Some((normalize_syllable(&cand), -0.95));
            }
        }
    }

    // 3. Retroflex initial swaps (`hz`->`zh`, `hc`->`ch`, `hs`->`sh`)
    for (bad, good) in [("hz", "zh"), ("hc", "ch"), ("hs", "sh")] {
        if let Some(rest) = slice.strip_prefix(bad) {
            if !rest.is_empty() {
                let cand = format!("{good}{rest}");
                if is_valid_syllable(&cand) {
                    return Some((normalize_syllable(&cand), -1.05));
                }
            }
        }
    }

    // 4. Single accidental repeat-key collapse (e.g. `zhonng`->`zhong`, `nni`->`ni`, `shuu`->`shu`)
    let bytes = slice.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == bytes[i + 1] {
            // Do not collapse a trailing doubled consonant (`n`/`g`) when followed by an unseparated vowel
            // (e.g. `jinnan` = `jin`+`nan` must NOT be misread as `jinn`->`jin` + `an`).
            if i + 2 == bytes.len() && followed_by_vowel && matches!(bytes[i], b'n' | b'g') {
                continue;
            }
            let mut collapsed = String::with_capacity(slice.len() - 1);
            collapsed.push_str(&slice[..i]);
            collapsed.push_str(&slice[i + 1..]);
            if collapsed.len() >= 2 && is_valid_syllable(&collapsed) {
                return Some((normalize_syllable(&collapsed), -1.35));
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use azpinyin_lm::seed::build_seed_lexicon;

    #[test]
    fn builds_full_and_apostrophe_edges() {
        let lex = build_seed_lexicon();
        let lat = InputLattice::build("xi'an", &lex, &FuzzyConfig::none(), true, true, true);
        let has_xi = lat.edges_from[0].iter().any(|e| {
            matches!(&e.kind, AtomKind::FullSyllable { syllable, .. } if syllable == "xi")
                && e.next_pos == 3
        });
        let has_an = lat.edges_from[3].iter().any(|e| {
            matches!(&e.kind, AtomKind::FullSyllable { syllable, .. } if syllable == "an")
                && e.next_pos == 5
        });
        assert!(has_xi);
        assert!(has_an);
    }

    #[test]
    fn builds_mixed_english_edge() {
        let lex = build_seed_lexicon();
        let lat = InputLattice::build("yongrust", &lex, &FuzzyConfig::none(), true, true, true);
        let has_rust = lat.edges_from[4].iter().any(|e| {
            matches!(&e.kind, AtomKind::EnglishExact { canonical, .. } if canonical == "Rust")
                && e.next_pos == 8
        });
        assert!(has_rust);
    }

    #[test]
    fn auto_corrects_common_transpositions() {
        let lex = build_seed_lexicon();
        let lat = InputLattice::build("zhognguo", &lex, &FuzzyConfig::none(), true, true, true);
        let has_zhong = lat.edges_from[0].iter().any(|e| {
            matches!(&e.kind, AtomKind::FullSyllable { syllable, penalty, .. } if syllable == "zhong" && *penalty < 0.0)
                && e.next_pos == 5
        });
        assert!(has_zhong);
    }

    #[test]
    fn blocks_nasal_coda_jianpin_stealing_and_penalizes_internal_vowel_splits() {
        let lex = build_seed_lexicon();
        // `hunjl`: 'n' at offset 2 is coda of `hun`, must NOT become JianpinInitial("n")
        let lat_hun = InputLattice::build("hunjl", &lex, &FuzzyConfig::none(), true, true, true);
        let has_stolen_n = lat_hun.edges_from[2]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "n"));
        assert!(!has_stolen_n, "coda 'n' of `hun` must not be stolen as jianpin initial");

        // Explicit apostrophe `hu'njl` still allows jianpin 'n'
        let lat_apos = InputLattice::build("hu'njl", &lex, &FuzzyConfig::none(), true, true, true);
        let has_explicit_n = lat_apos.edges_from[3]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "n"));
        assert!(has_explicit_n);

        // `yuansheng`: 'n' at offset 3 must NOT be jianpin, and `an` at offset 2 must be penalized
        let lat_ys = InputLattice::build("yuansheng", &lex, &FuzzyConfig::none(), true, true, true);
        let ys_stolen_n = lat_ys.edges_from[3]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "n"));
        assert!(!ys_stolen_n);
        let an_marked_split = lat_ys.edges_from[2]
            .iter()
            .any(|e| matches!(
                &e.kind,
                AtomKind::FullSyllable { syllable, internal_vowel_split: true, .. } if syllable == "an"
            ));
        assert!(an_marked_split, "unseparated internal split `yu`+`an` should be flagged");
    }

    #[test]
    fn blocks_retroflex_digraph_splitting_and_bare_nasal_midword_syllables() {
        let lex = build_seed_lexicon();

        // `huozhe`: 'z' at offset 3 is part of retroflex `zhe`, must NOT become JianpinInitial("z") -> `huo'z'he`
        let lat_hz = InputLattice::build("huozhe", &lex, &FuzzyConfig::none(), true, true, true);
        let splits_zhe = lat_hz.edges_from[3]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "z"));
        assert!(!splits_zhe, "`huozhe` must not split `zhe` into jianpin `z` + `he`");

        // Mid-typing `huoz` (no following `h`+vowel) still allows jianpin `z`
        let lat_huoz = InputLattice::build("huoz", &lex, &FuzzyConfig::none(), true, true, true);
        let allows_huoz = lat_huoz.edges_from[3]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "z"));
        assert!(allows_huoz, "mid-typing `huoz` should still emit jianpin `z`");

        // Pure jianpin `zh` still allows `z` + `h` (e.g. 之后/综合)
        let lat_zh = InputLattice::build("zh", &lex, &FuzzyConfig::none(), true, true, true);
        let allows_zh_split = lat_zh.edges_from[0]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "z"));
        assert!(allows_zh_split);

        // Explicit apostrophe `huo'z'he` still allows jianpin `z`
        let lat_apos = InputLattice::build("huo'z'he", &lex, &FuzzyConfig::none(), true, true, true);
        let allows_apos = lat_apos.edges_from[4]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "z"));
        assert!(allows_apos);

        // `erqie`: 'r' at offset 1 is coda of `er`, must NOT become JianpinInitial("r")
        let lat_er = InputLattice::build("erqie", &lex, &FuzzyConfig::none(), true, true, true);
        let steals_r = lat_er.edges_from[1]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::JianpinInitial { initial, .. } if initial == "r"));
        assert!(!steals_r, "`erqie` must not steal `r` from `er` as jianpin");

        // Bare interjection `n` must NOT be emitted as a 0-penalty FullSyllable inside `yuansheng`
        let lat_ys = InputLattice::build("yuansheng", &lex, &FuzzyConfig::none(), true, true, true);
        let bare_n = lat_ys.edges_from[3]
            .iter()
            .any(|e| matches!(&e.kind, AtomKind::FullSyllable { syllable, .. } if syllable == "n"));
        assert!(!bare_n, "bare `n` must not be emitted as FullSyllable mid-word");
    }

    #[test]
    fn auto_corrects_repeat_keys_transpositions_and_initial_swaps() {
        let lex = build_seed_lexicon();
        for (input, expected_syl, end_pos) in [
            ("zhonngguo", "zhong", 6usize),
            ("xainzai", "xian", 4usize),
            ("hsiqing", "shi", 3usize),
            ("yaun", "yuan", 4usize),
        ] {
            let lat = InputLattice::build(input, &lex, &FuzzyConfig::none(), true, true, true);
            let ok = lat.edges_from[0].iter().any(|e| {
                e.next_pos == end_pos
                    && matches!(&e.kind, AtomKind::FullSyllable { syllable, penalty, .. } if syllable == expected_syl && *penalty < 0.0)
            });
            assert!(ok, "expected `{input}` -> `{expected_syl}` (0..{end_pos})");
        }
    }
}
