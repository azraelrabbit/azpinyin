use azpinyin_lm::Lexicon;

use crate::pinyin::{is_valid_initial, is_valid_syllable, normalize_syllable, FuzzyConfig};

const MAX_SYLLABLE_LEN: usize = 6;
const MAX_ENGLISH_LEN: usize = 20;

#[derive(Debug, Clone)]
pub enum AtomKind {
    /// Complete Mandarin syllable (exact or fuzzy-expanded).
    FullSyllable {
        syllable: String,
        penalty: f32,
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
        let raw = raw_input.to_ascii_lowercase();
        let bytes = raw.as_bytes();
        let n = bytes.len();
        let mut edges_from = vec![Vec::new(); n + 1];

        for start in 0..n {
            if bytes[start] == b'\'' {
                continue;
            }
            // Only allow starting an edge at 0, after '\'', or at positions reachable by some earlier edge.
            // (We compute forward reachability by checking start == 0 || has_incoming; simpler: build from 0..n
            // and track reachable array.)
            let mut max_end = (start + MAX_SYLLABLE_LEN).min(n);
            if let Some(rel_apos) = raw[start..max_end].find('\'') {
                max_end = start + rel_apos;
            }

            // 1. Full syllables (longest to shortest)
            for end in (start + 1..=max_end).rev() {
                let slice = &raw[start..end];
                if !slice.bytes().all(|b| b.is_ascii_alphabetic()) {
                    continue;
                }
                if is_valid_syllable(slice) {
                    let norm = normalize_syllable(slice);
                    let next_pos = skip_apostrophes(&raw, end);
                    for (variant, penalty) in fuzzy.expand_syllable(&norm) {
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::FullSyllable {
                                syllable: variant,
                                penalty,
                            },
                        });
                    }
                } else if enable_auto_correct {
                    if let Some(fixed) = auto_correct_syllable(slice) {
                        let next_pos = skip_apostrophes(&raw, end);
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::FullSyllable {
                                syllable: fixed,
                                penalty: -0.95,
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
                if start + 1 <= max_end && !is_unseparated_vowel(bytes, start + 1) {
                    let s1 = &raw[start..start + 1];
                    if is_valid_initial(s1) {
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

            // 3. Mixed English exact word edges (length >= 2, does not cross '\'')
            if enable_mixed_english {
                let mut en_max = (start + MAX_ENGLISH_LEN).min(n);
                if let Some(rel_apos) = raw[start..en_max].find('\'') {
                    en_max = start + rel_apos;
                }
                for end in (start + 2..=en_max).rev() {
                    let slice = &raw[start..end];
                    if !slice.bytes().all(|b| b.is_ascii_alphabetic()) {
                        continue;
                    }
                    if let Some(entry) = lex.lookup_english_exact(slice) {
                        let next_pos = skip_apostrophes(&raw, end);
                        edges_from[start].push(AtomEdge {
                            start,
                            end,
                            next_pos,
                            kind: AtomKind::EnglishExact {
                                word_id: entry.id,
                                canonical: entry.text.to_string(),
                                weight: entry.weight,
                            },
                        });
                    }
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

fn is_unseparated_vowel(bytes: &[u8], pos: usize) -> bool {
    matches!(
        bytes.get(pos),
        Some(b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
    )
}

/// Auto-correct common fast-typing Mandarin pinyin mistakes (`gn`->`ng`, `mg`->`ng`, `iou`->`iu`, `uei`->`ui`, `uen`->`un`).
fn auto_correct_syllable(slice: &str) -> Option<String> {
    if slice.len() < 3 {
        return None;
    }
    let candidates = [
        slice.strip_suffix("gn").map(|p| format!("{p}ng")),
        slice.strip_suffix("mg").map(|p| format!("{p}ng")),
        slice.strip_suffix("iou").map(|p| format!("{p}iu")),
        slice.strip_suffix("uei").map(|p| format!("{p}ui")),
        slice.strip_suffix("uen").map(|p| format!("{p}un")),
    ];
    for cand in candidates.into_iter().flatten() {
        if is_valid_syllable(&cand) {
            return Some(normalize_syllable(&cand));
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
            matches!(&e.kind, AtomKind::FullSyllable { syllable, penalty } if syllable == "zhong" && *penalty < 0.0)
                && e.next_pos == 5
        });
        assert!(has_zhong);
    }
}
