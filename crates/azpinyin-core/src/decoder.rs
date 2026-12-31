use std::collections::{HashMap, HashSet};

use azpinyin_lm::{GramModel, Lexicon, UserDict};

use crate::lattice::{AtomEdge, AtomKind, InputLattice};
use crate::pinyin::{can_be_pure_pinyin, FuzzyConfig};

const MAX_PHRASE_SYLLABLES: usize = 6;
const MAX_JIANPIN_SYLLABLES: usize = 4;
const BEAM_WIDTH: usize = 12;
const MAX_CANDIDATES: usize = 120;
const MAX_DECODE_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct DecoderConfig {
    pub fuzzy: FuzzyConfig,
    pub enable_jianpin: bool,
    pub enable_mixed_english: bool,
    pub enable_auto_correct: bool,
    /// Enable dynamic frequency/recency boosting from UserDict.
    pub enable_dynamic_rank: bool,
    /// Automatically insert a space between adjacent Chinese and English tokens.
    pub auto_space_cn_en: bool,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            fuzzy: FuzzyConfig::none(),
            enable_jianpin: true,
            enable_mixed_english: true,
            enable_auto_correct: true,
            enable_dynamic_rank: true,
            auto_space_cn_en: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub text: String,
    /// Normalized pinyin key for learning into UserDict (empty for pure English/special).
    pub pinyin: String,
    /// How many bytes of raw input this candidate consumes (full length = full sentence, < len = partial).
    pub consumed_bytes: usize,
    pub score: f32,
    pub is_full_match: bool,
    pub is_english: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DecodeResult {
    /// Formatted segmented preedit display (e.g. "wo'men kai'fa").
    pub preedit: String,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone)]
struct WordSpan {
    next_pos: usize,
    text: String,
    pinyin: String,
    display_seg: String,
    word_id: Option<u32>,
    base_score: f32,
    is_english: bool,
}

#[derive(Debug, Clone)]
struct BeamPath {
    score: f32,
    last_word_id: Option<u32>,
    last_text: String,
    last_is_english: bool,
    text: String,
    pinyin_parts: Vec<String>,
    display_parts: Vec<String>,
    all_english: bool,
    segment_count: u8,
    has_uncollocated_join: bool,
}

#[derive(Debug, Default)]
pub struct DecodeCache {
    raw: String,
    prev_committed: String,
    cfg: Option<DecoderConfig>,
    spans_from: Vec<Vec<WordSpan>>,
    beams: Vec<Vec<BeamPath>>,
}

impl DecodeCache {
    pub fn clear(&mut self) {
        self.raw.clear();
        self.prev_committed.clear();
        self.cfg = None;
        self.spans_from.clear();
        self.beams.clear();
    }
}

pub fn decode(
    raw_input: &str,
    lex: &Lexicon,
    gram: Option<&GramModel>,
    user_dict: &UserDict,
    cfg: &DecoderConfig,
    prev_committed: Option<&str>,
    now_ts: u64,
) -> DecodeResult {
    let mut cache = DecodeCache::default();
    decode_cached(raw_input, lex, gram, user_dict, cfg, prev_committed, now_ts, &mut cache)
}

#[allow(clippy::too_many_arguments)]
pub fn decode_cached(
    raw_input: &str,
    lex: &Lexicon,
    gram: Option<&GramModel>,
    user_dict: &UserDict,
    cfg: &DecoderConfig,
    prev_committed: Option<&str>,
    now_ts: u64,
    cache: &mut DecodeCache,
) -> DecodeResult {
    if raw_input.is_empty() {
        cache.clear();
        return DecodeResult {
            preedit: String::new(),
            candidates: Vec::new(),
        };
    }

    if raw_input.len() > MAX_DECODE_LEN {
        cache.clear();
        return DecodeResult {
            preedit: raw_input.to_string(),
            candidates: vec![Candidate {
                text: raw_input.to_string(),
                pinyin: String::new(),
                consumed_bytes: raw_input.len(),
                score: -100.0,
                is_full_match: true,
                is_english: true,
                comment: Some("原文".to_string()),
            }],
        };
    }

    let prev_ctx_str = prev_committed.unwrap_or_default();
    let lower_raw = raw_input.to_ascii_lowercase();
    let common_prefix = if cache.cfg.as_ref() == Some(cfg) && cache.prev_committed == prev_ctx_str {
        cache
            .raw
            .bytes()
            .zip(lower_raw.bytes())
            .take_while(|(a, b)| a == b)
            .count()
    } else {
        0
    };
    // Any span starting at `pos` with `pos + 24 <= common_prefix` (and `pos > 0`) is strictly unaffected
    // by trailing edits; likewise beams up to `safe_reuse` are strictly identical (since `is_rear` was false).
    let safe_reuse = if common_prefix > 26 && cache.spans_from.len() > common_prefix.saturating_sub(24) {
        common_prefix - 24
    } else {
        0
    };

    let lattice = InputLattice::build(
        raw_input,
        lex,
        &cfg.fuzzy,
        cfg.enable_jianpin,
        cfg.enable_mixed_english,
        cfg.enable_auto_correct,
    );
    let n = lattice.len();
    let empty_user = UserDict::new();
    let active_user = if cfg.enable_dynamic_rank {
        user_dict
    } else {
        &empty_user
    };
    let spans_from = build_word_spans_reusing(
        &lattice,
        lex,
        active_user,
        now_ts,
        if safe_reuse > 0 {
            Some((&cache.spans_from, safe_reuse))
        } else {
            None
        },
    );

    // Beam Viterbi forward pass (reusing invariant prefix beams when typing long sentences incrementally)
    let mut beams: Vec<Vec<BeamPath>> = vec![Vec::new(); n + 1];
    let beam_start_pos = if safe_reuse > 0 && cache.beams.len() > safe_reuse {
        for pos in 0..=safe_reuse {
            beams[pos] = cache.beams[pos].clone();
        }
        // Re-expand only spans from `0..safe_reuse` that cross into `> safe_reuse`
        for pos in 0..safe_reuse {
            if beams[pos].is_empty() {
                continue;
            }
            let current_paths = beams[pos].clone();
            for span in &spans_from[pos] {
                if span.next_pos <= safe_reuse {
                    continue;
                }
                expand_span_into_beam(
                    &current_paths,
                    span,
                    n,
                    lex,
                    gram,
                    active_user,
                    cfg.auto_space_cn_en,
                    &mut beams[span.next_pos],
                );
            }
        }
        safe_reuse
    } else {
        beams[0].push(BeamPath {
            score: 0.0,
            last_word_id: None,
            last_text: prev_ctx_str.to_string(),
            last_is_english: false,
            text: String::new(),
            pinyin_parts: Vec::new(),
            display_parts: Vec::new(),
            all_english: true,
            segment_count: 0,
            has_uncollocated_join: false,
        });
        0
    };

    for pos in beam_start_pos..n {
        if beams[pos].is_empty() {
            continue;
        }
        // Keep top BEAM_WIDTH unique paths at `pos`
        prune_beam(&mut beams[pos], BEAM_WIDTH);
        let current_paths = beams[pos].clone();

        for span in &spans_from[pos] {
            expand_span_into_beam(
                &current_paths,
                span,
                n,
                lex,
                gram,
                active_user,
                cfg.auto_space_cn_en,
                &mut beams[span.next_pos],
            );
        }
    }

    // Find furthest reached position (supports smooth mid-typing prefixes like "yongrustx")
    let best_end = (1..=n)
        .rev()
        .find(|&p| !beams[p].is_empty())
        .unwrap_or(0);

    let mut candidates = Vec::new();
    let mut seen_texts = HashSet::new();

    if best_end > 0 {
        prune_beam(&mut beams[best_end], BEAM_WIDTH);
    }

    let preedit = if best_end > 0 {
        let top = &beams[best_end][0];
        let mut disp = top.display_parts.join("'");
        if best_end < n {
            if !disp.is_empty() {
                disp.push('\'');
            }
            disp.push_str(&lattice.raw[best_end..]);
        }
        disp
    } else {
        lattice.raw.clone()
    };

    // 1. Add top full-reach sentence candidates using Rime Poet-style cutoff & prefix diversity
    //    so noisy non-Top-1 multi-segment splits never clutter Page 1.
    if best_end > 0 {
        let top = &beams[best_end][0];
        let top_score = top.score;
        let top_is_single = top.segment_count <= 1;
        let top_has_uncollocated = top.has_uncollocated_join;
        let mut multi_seg_alts = 0usize;
        let mut last_kept_score = top_score;

        for (idx, path) in beams[best_end].iter().enumerate() {
            if idx > 0 && path.segment_count >= 2 {
                if top_is_single && best_end <= 10 {
                    // For short word inputs where Top-1 is already a real dictionary word,
                    // suppress uncollocated or weak 1+1/2+1 splits so slots 2-5 stay clean.
                    if path.has_uncollocated_join || path.score < top_score - 3.0 {
                        continue;
                    }
                } else {
                    // For longer sentences, keep up to 3 plausible full-sentence alternatives
                    // within a tight score window so prefix phrases stay reachable on page 1.
                    if multi_seg_alts >= 3
                        || path.score < top_score - 4.2
                        || path.score < last_kept_score - 2.8
                    {
                        continue;
                    }
                    if path.has_uncollocated_join
                        && !top_has_uncollocated
                        && path.score < top_score - 2.0
                    {
                        continue;
                    }
                }
                multi_seg_alts += 1;
                last_kept_score = path.score;
            }
            if seen_texts.insert(path.text.clone()) {
                candidates.push(Candidate {
                    text: path.text.clone(),
                    pinyin: path.pinyin_parts.join("'"),
                    consumed_bytes: best_end,
                    score: path.score,
                    is_full_match: best_end == n,
                    is_english: path.all_english,
                    comment: None,
                });
            }
        }
    }

    // 1b. Expose additional direct full-span matches (e.g. jianpin "nb" / full single word) beyond BEAM_WIDTH
    //     so users can page through all high-frequency candidates (like "牛逼" under "nb").
    let mut full_spans: Vec<&WordSpan> = spans_from[0]
        .iter()
        .filter(|s| s.next_pos == n && !s.is_english)
        .collect();
    full_spans.sort_by(|a, b| b.base_score.total_cmp(&a.base_score));
    for span in full_spans {
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
        if seen_texts.insert(span.text.clone()) {
            candidates.push(Candidate {
                text: span.text.clone(),
                pinyin: span.pinyin.clone(),
                consumed_bytes: n,
                score: span.base_score,
                is_full_match: true,
                is_english: false,
                comment: None,
            });
        }
    }

    // 2. Add exact/prefix English matches carefully so short pinyin/jianpin (e.g. "ri", "nb")
    //    never get hijacked by noisy English prefix completions like "Rime/rib/ribbon" or "NBA/NBC".
    if cfg.enable_mixed_english && lattice.raw.bytes().all(|b| b.is_ascii_alphabetic()) {
        let has_cn_full = candidates.iter().any(|c| c.is_full_match && !c.is_english);
        let is_pure_py = can_be_pure_pinyin(&lattice.raw);

        if lattice.raw.len() <= 2 {
            // For 2-letter inputs (e.g. "ri", "nb", "go", "js"): ONLY allow exact English match, never prefixes.
            if let Some(entry) = lex.lookup_english_exact(&lattice.raw) {
                if seen_texts.insert(entry.text.to_string()) {
                    let score = if has_cn_full || is_pure_py {
                        // Keep behind Chinese candidates so "ri" stays "日" first and "nb" keeps Chinese jianpin on top
                        entry.weight.min(-7.2)
                    } else {
                        entry.weight + 0.6
                    };
                    candidates.push(Candidate {
                        text: entry.text.to_string(),
                        pinyin: String::new(),
                        consumed_bytes: n,
                        score,
                        is_full_match: true,
                        is_english: true,
                        comment: Some("EN".to_string()),
                    });
                }
            }
        } else {
            // Length >= 3: exact matches always allowed; prefix completions capped & demoted if Chinese matches exist
            let prefix_limit = if has_cn_full { 1 } else { 4 };
            let mut prefix_added = 0usize;
            for entry in lex.lookup_english_prefix(&lattice.raw, 4) {
                let is_exact = entry.pinyin == lattice.raw;
                if !is_exact {
                    if prefix_added >= prefix_limit {
                        continue;
                    }
                    prefix_added += 1;
                }
                if seen_texts.insert(entry.text.to_string()) {
                    let score = if is_exact {
                        if is_pure_py && has_cn_full {
                            entry.weight.min(-6.8)
                        } else {
                            entry.weight + 1.4
                        }
                    } else if has_cn_full {
                        entry.weight.min(-8.2)
                    } else {
                        entry.weight - 0.8
                    };
                    candidates.push(Candidate {
                        text: entry.text.to_string(),
                        pinyin: String::new(),
                        consumed_bytes: n,
                        score,
                        is_full_match: true,
                        is_english: true,
                        comment: Some("EN".to_string()),
                    });
                }
            }
        }
    }

    // 3. Add partial prefix word candidates starting at 0 (for incremental selection: pick first word, keep remaining pinyin)
    let mut prefix_spans: Vec<&WordSpan> = spans_from[0]
        .iter()
        .filter(|s| s.next_pos < n || best_end < n)
        .collect();
    prefix_spans.sort_by(|a, b| {
        b.next_pos
            .cmp(&a.next_pos)
            .then_with(|| b.base_score.total_cmp(&a.base_score))
    });
    let has_common_prefix_spans = prefix_spans
        .iter()
        .any(|s| s.next_pos < n && !s.is_english && s.base_score > -6.5);
    for span in prefix_spans {
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
        if seen_texts.insert(span.text.clone()) {
            candidates.push(Candidate {
                text: span.text.clone(),
                pinyin: span.pinyin.clone(),
                consumed_bytes: span.next_pos,
                score: span.base_score - 10.0,
                is_full_match: span.next_pos == n,
                is_english: span.is_english,
                comment: None,
            });
        }
    }

    // Tiered final sort:
    // - Tier 3: Top-1 & common full matches (real modern words / collocated sentences / exact English)
    // - Tier 2: Common prefix words/chars (when Top-1 is a common multi-syllable word, keeps slots 2-5
    //           clean instead of surfacing ultra-rare encyclopedic/chemistry homophones like `烯酮`/`津田`)
    // - Tier 1: Ultra-rare full matches (still reachable on Page 2+ when paging!)
    // - Tier 0: Remaining partial prefix candidates
    let best_full_cn_score = candidates
        .iter()
        .filter(|c| c.is_full_match && !c.is_english)
        .map(|c| c.score)
        .fold(f32::NEG_INFINITY, f32::max);
    let demote_ultra_rare = has_common_prefix_spans && best_full_cn_score > -6.5;

    let rank_tier = |c: &Candidate| -> u8 {
        if c.is_full_match {
            if demote_ultra_rare
                && !c.is_english
                && c.comment.is_none()
                && c.score < -7.8
                && c.score < best_full_cn_score - 3.4
            {
                1
            } else {
                3
            }
        } else if demote_ultra_rare && !c.is_english && c.score > -16.2 {
            // Note: prefix candidates have `-10.0` offset applied above, so `> -16.2` == `base_score > -6.2`
            2
        } else {
            0
        }
    };

    candidates.sort_by(|a, b| {
        rank_tier(b)
            .cmp(&rank_tier(a))
            .then_with(|| {
                if a.is_full_match && b.is_full_match {
                    b.score.total_cmp(&a.score)
                } else {
                    b.consumed_bytes
                        .cmp(&a.consumed_bytes)
                        .then_with(|| b.score.total_cmp(&a.score))
                }
            })
    });
    candidates.truncate(MAX_CANDIDATES);

    // Always provide a raw-text fallback candidate when no pinyin/English match exists
    // (e.g. long gibberish ASCII runs like "ljajlasdlfj...") so Space / 1 / Enter never get stuck.
    if candidates.is_empty() {
        candidates.push(Candidate {
            text: raw_input.to_string(),
            pinyin: String::new(),
            consumed_bytes: raw_input.len(),
            score: -100.0,
            is_full_match: true,
            is_english: true,
            comment: Some("原文".to_string()),
        });
    }

    // Save state into incremental prefix cache for the next keystroke
    cache.raw = lower_raw;
    cache.prev_committed = prev_ctx_str.to_string();
    cache.cfg = Some(cfg.clone());
    cache.spans_from = spans_from;
    cache.beams = beams;

    DecodeResult {
        preedit,
        candidates,
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_span_into_beam(
    current_paths: &[BeamPath],
    span: &WordSpan,
    n: usize,
    lex: &Lexicon,
    gram: Option<&GramModel>,
    active_user: &UserDict,
    auto_space_cn_en: bool,
    target_beam: &mut Vec<BeamPath>,
) {
    for path in current_paths {
        let mut lex_bg = 0.0f32;
        if let (Some(pid), Some(nid)) = (path.last_word_id, span.word_id) {
            lex_bg = lex.bigram_bonus(pid, nid);
        }
        let mut gram_score = 0.0f32;
        let mut gram_non_colloc = false;
        let cn_en_boundary = !path.text.is_empty() && (path.last_is_english || span.is_english);
        if let Some(gm) = gram {
            if cn_en_boundary {
                // Chinese .gram has no CN<->EN collocations; apply a neutral inter-word transition cost
                // so mixed sentences (`用 Rust 写`, `提交到 GitHub`, `修复这个 bug`) are not penalized as non-collocations.
                gram_score = -1.2;
            } else if !span.is_english {
                let ctx = if path.text.is_empty() {
                    path.last_text.as_str()
                } else {
                    path.text.as_str()
                };
                if !ctx.is_empty() {
                    let is_rear = span.next_pos == n;
                    gram_score = gm.transition_score(ctx, &span.text, is_rear);
                    gram_non_colloc = gram_score <= gm.non_collocation_score() + 0.01;
                }
            }
        }
        let mut user_bg = 0.0f32;
        if !path.last_text.is_empty() {
            user_bg = active_user.bigram_bonus(&path.last_text, &span.text);
        }
        let join_pen = if gram.is_none()
            && !path.text.is_empty()
            && !path.last_is_english
            && !span.is_english
            && lex_bg <= 0.0
            && user_bg <= 0.0
        {
            // Fallback word-join penalty when no `.gram` model is loaded (mirrors Rime's `kPenalty` principle)
            -2.2
        } else {
            0.0
        };
        let transition = if gram.is_some() && !path.text.is_empty() {
            // Preserve true Octagram collocation strength (up to +0.65 log10) while keeping
            // net step cost (`span.base_score + transition`) strictly negative.
            (lex_bg + gram_score + user_bg).min(0.65)
        } else {
            (lex_bg + gram_score + user_bg + join_pen).min(0.65)
        };
        let is_uncollocated_join = !path.text.is_empty()
            && !path.last_is_english
            && !span.is_english
            && gram_non_colloc
            && lex_bg <= 0.0
            && user_bg <= 0.0;

        let new_score = path.score + span.base_score + transition;
        let mut new_text = path.text.clone();
        if !new_text.is_empty() && auto_space_cn_en && (path.last_is_english != span.is_english) {
            new_text.push(' ');
        }
        new_text.push_str(&span.text);

        let mut pinyin_parts = path.pinyin_parts.clone();
        if !span.pinyin.is_empty() {
            pinyin_parts.push(span.pinyin.clone());
        }
        let mut display_parts = path.display_parts.clone();
        display_parts.push(span.display_seg.clone());

        target_beam.push(BeamPath {
            score: new_score,
            last_word_id: span.word_id,
            last_text: span.text.clone(),
            last_is_english: span.is_english,
            text: new_text,
            pinyin_parts,
            display_parts,
            all_english: path.all_english && span.is_english,
            segment_count: path.segment_count.saturating_add(1),
            has_uncollocated_join: path.has_uncollocated_join || is_uncollocated_join,
        });
    }
}

fn build_word_spans_reusing(
    lattice: &InputLattice,
    lex: &Lexicon,
    user_dict: &UserDict,
    now_ts: u64,
    reuse: Option<(&[Vec<WordSpan>], usize)>,
) -> Vec<Vec<WordSpan>> {
    let n = lattice.len();
    let mut spans_from: Vec<Vec<WordSpan>> = vec![Vec::new(); n + 1];

    // Track reachable positions so we don't waste work on unreachable offsets
    let mut reachable = vec![false; n + 1];
    reachable[0] = true;

    for pos in 0..n {
        if !reachable[pos] {
            continue;
        }

        if let Some((prev_spans, safe_reuse)) = reuse {
            if pos > 0 && pos < safe_reuse {
                let cached = &prev_spans[pos];
                for s in cached {
                    if s.next_pos <= n {
                        reachable[s.next_pos] = true;
                    }
                }
                spans_from[pos] = cached.clone();
                continue;
            }
        }

        // Collect all outgoing English exact edges immediately
        for edge in &lattice.edges_from[pos] {
            if let AtomKind::EnglishExact {
                word_id,
                canonical,
                weight,
            } = &edge.kind
            {
                let raw_slice = &lattice.raw[edge.start..edge.end];
                let overlaps_pinyin = can_be_pure_pinyin(raw_slice)
                    || (raw_slice.len() == 2 && !lex.lookup_first_letters(raw_slice).is_empty());
                // Protect Chinese sentences & 2-letter jianpin (e.g. "nb", "women", "she") from homograph hijacking.
                // Unmistakably English words ("rust", "vscode", "bug", "github") get positive cohesion.
                let en_adjust = if overlaps_pinyin {
                    -3.6
                } else {
                    ((edge.end - edge.start).min(8) as f32) * 0.65
                };
                reachable[edge.next_pos] = true;
                spans_from[pos].push(WordSpan {
                    next_pos: edge.next_pos,
                    text: canonical.clone(),
                    pinyin: String::new(),
                    display_seg: canonical.clone(),
                    word_id: if *word_id == u32::MAX { None } else { Some(*word_id) },
                    base_score: *weight + en_adjust,
                    is_english: true,
                });
            }
        }

        // DFS up to MAX_PHRASE_SYLLABLES consecutive pinyin atoms (full or jianpin)
        let mut atom_stack: Vec<&AtomEdge> = Vec::with_capacity(MAX_PHRASE_SYLLABLES);
        let mut key_buf = String::with_capacity(48);
        dfs_pinyin_spans(
            lattice,
            lex,
            user_dict,
            now_ts,
            pos,
            false,
            &mut atom_stack,
            &mut key_buf,
            &mut spans_from[pos],
            &mut reachable,
        );

        // Deduplicate & cap spans per (start, next_pos, text) keeping best score
        dedup_and_cap_spans(&mut spans_from[pos], pos, n);
    }

    spans_from
}

#[allow(clippy::too_many_arguments)]
fn dfs_pinyin_spans<'a>(
    lattice: &'a InputLattice,
    lex: &Lexicon,
    user_dict: &UserDict,
    now_ts: u64,
    cur_pos: usize,
    has_jianpin: bool,
    stack: &mut Vec<&'a AtomEdge>,
    key_buf: &mut String,
    out: &mut Vec<WordSpan>,
    reachable: &mut [bool],
) {
    let max_depth = if has_jianpin {
        MAX_JIANPIN_SYLLABLES
    } else {
        MAX_PHRASE_SYLLABLES
    };
    if stack.len() >= max_depth || cur_pos >= lattice.len() {
        return;
    }

    for edge in &lattice.edges_from[cur_pos] {
        let (seg_str, edge_is_jp) = match &edge.kind {
            AtomKind::FullSyllable { syllable, .. } => (syllable.as_str(), false),
            AtomKind::JianpinInitial { initial, .. } => (initial.as_str(), true),
            AtomKind::EnglishExact { .. } => continue,
        };
        let next_has_jp = has_jianpin || edge_is_jp;
        if next_has_jp && stack.len() + 1 > MAX_JIANPIN_SYLLABLES {
            continue;
        }

        let prev_len = key_buf.len();
        if prev_len > 0 {
            key_buf.push('\'');
        }
        key_buf.push_str(seg_str);

        stack.push(edge);
        emit_matches_for_stack(
            lattice.len(),
            edge.next_pos,
            next_has_jp,
            stack,
            key_buf.as_str(),
            lex,
            user_dict,
            now_ts,
            out,
            reachable,
        );
        dfs_pinyin_spans(
            lattice,
            lex,
            user_dict,
            now_ts,
            edge.next_pos,
            next_has_jp,
            stack,
            key_buf,
            out,
            reachable,
        );
        stack.pop();
        key_buf.truncate(prev_len);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_matches_for_stack(
    input_len: usize,
    next_pos: usize,
    has_jianpin: bool,
    stack: &[&AtomEdge],
    py_key: &str,
    lex: &Lexicon,
    user_dict: &UserDict,
    now_ts: u64,
    out: &mut Vec<WordSpan>,
    reachable: &mut [bool],
) {
    let syl_count = stack.len();
    let mut total_penalty = 0.0f32;
    let mut has_internal_vowel_split = false;
    for e in stack {
        match &e.kind {
            AtomKind::FullSyllable {
                penalty,
                internal_vowel_split,
                ..
            } => {
                total_penalty += *penalty;
                if *internal_vowel_split {
                    has_internal_vowel_split = true;
                }
            }
            AtomKind::JianpinInitial { penalty, .. } => {
                total_penalty += *penalty;
            }
            AtomKind::EnglishExact { .. } => return,
        }
    }
    // Penalize unseparated internal vowel splits (e.g. `an` carved out of `yuan`):
    // - Strong penalty (-2.6) for isolated single-char splits (`与+按+生`) OR mixed jianpin splits (`与+按是`/`与+暗杀`/`预案时`)
    // - Gentle penalty (-0.5) for genuine full-pinyin multi-syllable words (`预案`, `西安`) so real words
    //   like `去西安旅游` still win by N-gram context while `yuan's` prefers `原生/元素/原始/院士` over `预案是`.
    if has_internal_vowel_split {
        if syl_count == 1 || has_jianpin {
            total_penalty -= 2.6;
        } else {
            total_penalty -= 0.5;
        }
    }
    // Gentle multi-syllable cohesion bonus (strictly negative log-probs already favor real words)
    let cohesion_bonus = if syl_count > 1 {
        (syl_count as f32 - 1.0) * 0.25
    } else {
        0.0
    };

    let is_whole_input = stack[0].start == 0 && next_pos == input_len;

    if !has_jianpin {
        // Pure full-pinyin (possibly fuzzy-expanded)
        let max_take = if is_whole_input {
            100
        } else if syl_count == 1 {
            12
        } else {
            6
        };

        // User dictionary entries: only emit standalone OOV user phrases here (known lexicon words
        // receive bounded `known_word_weight` adjustment right below).
        let lex_ids = lex.lookup_pinyin(py_key);
        let top_sys_w = lex_ids.get(0).map(|id| lex.word(id).weight);
        let user_hits = user_dict.lookup(py_key);
        for u in user_hits.iter().take(4) {
            if user_dict.is_deleted(py_key, &u.text) {
                continue;
            }
            let in_lex = lex_ids
                .iter()
                .take(max_take)
                .any(|id| lex.word(id).text == u.text);
            if in_lex {
                continue;
            }
            reachable[next_pos] = true;
            let oov_w = user_dict.oov_phrase_weight(top_sys_w, u, syl_count, now_ts);
            out.push(WordSpan {
                next_pos,
                text: u.text.clone(),
                pinyin: py_key.to_string(),
                display_seg: py_key.to_string(),
                word_id: None,
                base_score: oov_w + cohesion_bonus + total_penalty,
                is_english: false,
            });
        }

        // System lexicon entries
        for id in lex_ids.iter().take(max_take) {
            let entry = lex.word(id);
            if user_dict.is_deleted(py_key, entry.text) {
                continue;
            }
            reachable[next_pos] = true;
            let adj_weight = user_hits
                .iter()
                .find(|u| u.text == entry.text)
                .map(|u| {
                    user_dict.known_word_weight(
                        entry.weight,
                        top_sys_w.unwrap_or(entry.weight),
                        u,
                        syl_count,
                        now_ts,
                    )
                })
                .unwrap_or(entry.weight);
            out.push(WordSpan {
                next_pos,
                text: entry.text.to_string(),
                pinyin: entry.pinyin.to_string(),
                display_seg: py_key.to_string(),
                word_id: Some(id),
                base_score: adj_weight + cohesion_bonus + total_penalty,
                is_english: false,
            });
        }
    } else if syl_count >= 2 || is_whole_input || stack[0].start > 0 {
        // Mixed full+jianpin OR pure jianpin phrase lookup via first-letter index,
        // plus standalone or mid/trailing single-initial fallback (e.g. "d", "zh", "gei'k", "ca'q")
        // so OOV jianpin/mixed words never dead-end halfway and fall back to raw letters.
        let mut first_letters = String::with_capacity(syl_count);
        for e in stack {
            match &e.kind {
                AtomKind::FullSyllable { syllable, .. } => {
                    if let Some(c) = syllable.chars().next() {
                        first_letters.push(c);
                    }
                }
                AtomKind::JianpinInitial { initial, .. } => {
                    if let Some(c) = initial.chars().next() {
                        first_letters.push(c);
                    }
                }
                AtomKind::EnglishExact { .. } => return,
            }
        }

        let bucket = lex.lookup_first_letters(&first_letters);
        let (max_matches, extra_pen) = if is_whole_input {
            (96usize, 0.0f32)
        } else if syl_count == 1 {
            // Mid-sentence single-initial splits stay strongly penalized (-2.6);
            // trailing single-initial at input end (e.g. `l` in `hunjl` -> "混进来") uses a gentler
            // penalty so `混进+来` competes fairly with `混+经历`.
            let pen = if next_pos == input_len { -0.9f32 } else { -2.6f32 };
            (6usize, pen)
        } else {
            (6usize, 0.0f32)
        };
        let mut matched = 0usize;
        for id in bucket.iter() {
            let entry = lex.word(id);
            if user_dict.is_deleted(entry.pinyin, entry.text) {
                continue;
            }
            if matches_stack(entry.pinyin, stack) {
                reachable[next_pos] = true;
                let adj_weight = user_dict
                    .lookup(entry.pinyin)
                    .iter()
                    .find(|u| u.text == entry.text)
                    .map(|u| {
                        let top_sys_w = lex
                            .lookup_pinyin(entry.pinyin)
                            .get(0)
                            .map(|tid| lex.word(tid).weight)
                            .unwrap_or(entry.weight);
                        user_dict.known_word_weight(
                            entry.weight,
                            top_sys_w,
                            u,
                            syl_count,
                            now_ts,
                        )
                    })
                    .unwrap_or(entry.weight);
                out.push(WordSpan {
                    next_pos,
                    text: entry.text.to_string(),
                    pinyin: entry.pinyin.to_string(),
                    display_seg: py_key.to_string(),
                    word_id: Some(id),
                    base_score: adj_weight + cohesion_bonus + total_penalty + extra_pen,
                    is_english: false,
                });
                matched += 1;
                if matched >= max_matches {
                    break;
                }
            }
        }
    }
}

fn matches_stack(word_pinyin: &str, stack: &[&AtomEdge]) -> bool {
    let mut syls = word_pinyin.split('\'');
    for edge in stack {
        let Some(wsyl) = syls.next() else {
            return false;
        };
        match &edge.kind {
            AtomKind::FullSyllable { syllable, .. } => {
                if wsyl != syllable {
                    return false;
                }
            }
            AtomKind::JianpinInitial { initial, .. } => {
                if !wsyl.starts_with(initial.as_str()) {
                    return false;
                }
            }
            AtomKind::EnglishExact { .. } => return false,
        }
    }
    syls.next().is_none()
}

fn dedup_and_cap_spans(spans: &mut Vec<WordSpan>, start_pos: usize, input_len: usize) {
    let mut best: HashMap<(usize, String), WordSpan> = HashMap::new();
    for s in spans.drain(..) {
        let key = (s.next_pos, s.text.clone());
        match best.get(&key) {
            Some(prev) if prev.base_score >= s.base_score => {}
            _ => {
                best.insert(key, s);
            }
        }
    }
    let mut by_end: HashMap<usize, Vec<WordSpan>> = HashMap::new();
    for (_, s) in best {
        by_end.entry(s.next_pos).or_default().push(s);
    }
    for (end_pos, mut list) in by_end {
        list.sort_by(|a, b| b.base_score.total_cmp(&a.base_score));
        let cap = if start_pos == 0 && end_pos == input_len {
            // Whole-input single word / homophone char / jianpin: allow deep pagination (up to 100 items)
            100
        } else if start_pos == 0 {
            // Prefix candidates for incremental selection
            30
        } else {
            // Internal sentence segments stay tight for fast Viterbi decoding
            10
        };
        list.truncate(cap);
        spans.extend(list);
    }
}

fn prune_beam(paths: &mut Vec<BeamPath>, width: usize) {
    // Rime Poet-style tie-breaking: higher score first, then fewer word segments on ties
    paths.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.segment_count.cmp(&b.segment_count))
    });
    let mut seen_text = HashSet::new();
    let mut per_last_word: HashMap<String, usize> = HashMap::new();
    let mut kept = Vec::with_capacity(width.min(paths.len()));
    for p in paths.drain(..) {
        if !seen_text.insert(p.text.clone()) {
            continue;
        }
        // Maintain Rime Poet-style state diversity: at most 2 paths ending in the exact same
        // last word stay in the beam so repetitive prefix variants cannot crowd out rival parses.
        let cnt = per_last_word.entry(p.last_text.clone()).or_insert(0);
        if *cnt >= 2 {
            continue;
        }
        *cnt += 1;
        kept.push(p);
        if kept.len() >= width {
            break;
        }
    }
    *paths = kept;
}

#[cfg(test)]
mod tests {
    use super::*;
    use azpinyin_lm::seed::build_seed_lexicon;

    #[test]
    fn decodes_full_sentence_and_bigrams() {
        let lex = build_seed_lexicon();
        let user = UserDict::new();
        let cfg = DecoderConfig::default();

        let res = decode("jintiantianqihenhao", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res.candidates[0].text, "今天天气很好");

        let res2 = decode("womenzijikaifayigeshurufa", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res2.candidates[0].text, "我们自己开发一个输入法");
    }

    #[test]
    fn decodes_partial_jianpin_and_mixed_full_jianpin() {
        let lex = build_seed_lexicon();
        let user = UserDict::new();
        let cfg = DecoderConfig::default();

        assert_eq!(decode("nh", &lex, None, &user, &cfg, None, 100).candidates[0].text, "你好");
        assert_eq!(decode("zgrm", &lex, None, &user, &cfg, None, 100).candidates[0].text, "中国人民");
        assert_eq!(decode("wmen", &lex, None, &user, &cfg, None, 100).candidates[0].text, "我们");
        assert_eq!(decode("zhguo", &lex, None, &user, &cfg, None, 100).candidates[0].text, "中国");
    }

    #[test]
    fn decodes_mixed_cn_en_with_smart_spacing() {
        let lex = build_seed_lexicon();
        let user = UserDict::new();
        let cfg = DecoderConfig::default();

        let res = decode("yongrustxieyigeshurufa", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res.candidates[0].text, "用 Rust 写一个输入法");

        let res2 = decode("dakaivscode", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res2.candidates[0].text, "打开 VSCode");
    }

    #[test]
    fn decodes_fuzzy_pinyin_when_enabled() {
        let lex = build_seed_lexicon();
        let user = UserDict::new();
        let cfg = DecoderConfig {
            fuzzy: FuzzyConfig::common(),
            ..Default::default()
        };

        // zongguo -> 中国 (z/zh)
        let res = decode("zongguo", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res.candidates[0].text, "中国");

        // lanbian / nanse -> 蓝色 (l/n)
        let res2 = decode("nanse", &lex, None, &user, &cfg, None, 100);
        assert_eq!(res2.candidates[0].text, "蓝色");
    }

    #[test]
    fn disambiguates_xian_and_apostrophe() {
        let lex = build_seed_lexicon();
        let user = UserDict::new();
        let cfg = DecoderConfig::default();

        assert_eq!(decode("xi'an", &lex, None, &user, &cfg, None, 100).candidates[0].text, "西安");
        assert_eq!(decode("quxian", &lex, None, &user, &cfg, None, 100).candidates[0].text, "去西安");
        assert_eq!(decode("woxianquchifan", &lex, None, &user, &cfg, None, 100).candidates[0].text, "我先去吃饭");
    }

    #[test]
    fn high_freq_user_single_chars_never_shatter_multi_char_words() {
        let mut lex = Lexicon::new();
        lex.add_word("的", "de", Lexicon::freq_to_weight(1e8), false);
        lex.add_word("得", "de", Lexicon::freq_to_weight(5e6), false);
        lex.add_word("德", "de", Lexicon::freq_to_weight(2e6), false);
        lex.add_word("和", "he", Lexicon::freq_to_weight(5e7), false);
        lex.add_word("或", "huo", Lexicon::freq_to_weight(5e6), false);
        lex.add_word("国", "guo", Lexicon::freq_to_weight(2e7), false);
        lex.add_word("过", "guo", Lexicon::freq_to_weight(3e7), false);
        lex.add_word("德国", "de'guo", Lexicon::freq_to_weight(8e5), false);
        lex.add_word("利息", "li'xi", Lexicon::freq_to_weight(5e5), false);
        lex.add_word("德力西", "de'li'xi", Lexicon::freq_to_weight(5e4), false);
        lex.add_word("电气", "dian'qi", Lexicon::freq_to_weight(3e5), false);
        lex.add_word("电器", "dian'qi", Lexicon::freq_to_weight(4e5), false);
        lex.add_word("或者", "huo'zhe", Lexicon::freq_to_weight(2e6), false);
        lex.finalize();

        let mut user = UserDict::new();
        let now = 1_798_646_600;
        for i in 0..300 {
            user.record_commit("的", "de", None, now - i);
        }
        for i in 0..60 {
            user.record_commit("和", "he", None, now - i);
        }
        for i in 0..20 {
            user.record_commit("或", "huo", None, now - i);
        }
        user.record_commit("或者", "huo'zhe", None, now);

        let cfg = DecoderConfig::default();

        // `deguo` must remain `德国` (never `的过` / `的国`)
        let r1 = decode("deguo", &lex, None, &user, &cfg, None, now);
        assert_eq!(r1.candidates[0].text, "德国");
        assert!(r1.candidates[0].score < 0.0);

        // `delixidianqi` must remain `德力西电器`/`德力西电气` (never `的利息电器`)
        let r2 = decode("delixidianqi", &lex, None, &user, &cfg, None, now);
        assert!(
            r2.candidates[0].text == "德力西电器" || r2.candidates[0].text == "德力西电气",
            "unexpected top candidate: {}",
            r2.candidates[0].text
        );

        // `huozhe` must remain `huo'zhe` -> `或者` (never `huo'z'he` -> `或者和`)
        let r3 = decode("huozhe", &lex, None, &user, &cfg, None, now);
        assert_eq!(r3.preedit, "huo'zhe");
        assert_eq!(r3.candidates[0].text, "或者");

        // User-preferred homophone (`电气` over `电器`) still climbs to #1 cleanly
        user.record_commit("电气", "dian'qi", None, now);
        user.record_commit("电气", "dian'qi", None, now + 1);
        let r4 = decode("dianqi", &lex, None, &user, &cfg, None, now + 2);
        assert_eq!(r4.candidates[0].text, "电气");
    }
}
