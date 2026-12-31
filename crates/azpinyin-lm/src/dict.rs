use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::mmap::MmapFile;

const MAGIC: &[u8; 4] = b"AZPD";
const FORMAT_VERSION_V3: u32 = 3;
const HEADER_SIZE: usize = 64;
const WORD_REC_SIZE: usize = 20;
const INDEX_REC_SIZE: usize = 16;
const EN_REC_SIZE: usize = 12;
const BIGRAM_REC_SIZE: usize = 12;

const MAX_JIANPIN_BUCKET: usize = 48;
const MAX_SINGLE_INITIAL_BUCKET: usize = 96;

#[derive(Debug, Clone)]
pub struct WordEntry {
    pub id: u32,
    pub text: String,
    /// Normalized full pinyin syllables separated by '\'' (e.g. "wo'men"), or lowercase ASCII for English.
    pub pinyin: String,
    /// Log10-like unigram score (higher is more frequent, typically in [-10.0, 0.0]).
    pub weight: f32,
    pub is_english: bool,
}

/// Zero-copy borrowed view of a word entry (works identically for Owned and Mmap lexicons).
#[derive(Debug, Clone, Copy)]
pub struct WordRef<'a> {
    pub id: u32,
    pub text: &'a str,
    pub pinyin: &'a str,
    pub weight: f32,
    pub is_english: bool,
}

/// Zero-copy posting list of `u32` word IDs (either `&[u32]` in Owned mode or LE byte slice in Mmap mode).
#[derive(Debug, Clone, Copy)]
pub enum PostingSlice<'a> {
    Owned(&'a [u32]),
    Mmap(&'a [u8]),
}

impl<'a> PostingSlice<'a> {
    #[inline]
    pub fn empty() -> Self {
        Self::Owned(&[])
    }

    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(s) => s.len(),
            Self::Mmap(b) => b.len() / 4,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<u32> {
        match self {
            Self::Owned(s) => s.get(idx).copied(),
            Self::Mmap(b) => {
                let off = idx.checked_mul(4)?;
                let chunk = b.get(off..off + 4)?;
                Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
        }
    }

    #[inline]
    pub fn iter(&self) -> PostingIter<'a> {
        PostingIter {
            slice: *self,
            idx: 0,
            len: self.len(),
        }
    }
}

pub struct PostingIter<'a> {
    slice: PostingSlice<'a>,
    idx: usize,
    len: usize,
}

impl<'a> Iterator for PostingIter<'a> {
    type Item = u32;

    #[inline]
    fn next(&mut self) -> Option<u32> {
        if self.idx >= self.len {
            return None;
        }
        let v = self.slice.get(self.idx);
        self.idx += 1;
        v
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.len.saturating_sub(self.idx);
        (rem, Some(rem))
    }
}

#[derive(Debug, Default, Clone)]
struct OwnedLexicon {
    words: Vec<WordEntry>,
    /// Normalized full pinyin key -> word IDs sorted by weight descending.
    by_pinyin: HashMap<String, Vec<u32>>,
    /// Compact first-letter key (e.g. "wm" for "wo'men") -> top word IDs sorted by weight descending.
    by_initials: HashMap<String, Vec<u32>>,
    /// Lowercase English word -> word ID.
    en_exact: HashMap<String, u32>,
    /// Sorted lowercase English words for prefix lookup.
    en_sorted: Vec<(String, u32)>,
    /// (prev_word_id, next_word_id) -> log transition bonus (> 0.0 means strong collocation).
    bigrams: HashMap<(u32, u32), f32>,
    /// Word text -> primary word ID (highest weight), used only during dict building for bigram linking.
    text_primary_id: HashMap<String, u32>,
}

/// Zero-copy read-only `azdict v3` backed directly by OS `mmap` (near-0 MB private RAM, <1 ms load).
#[derive(Debug)]
struct MmapLexicon {
    mmap: MmapFile,
    word_count: usize,
    py_key_count: usize,
    init_key_count: usize,
    en_count: usize,
    bigram_count: usize,
    words_off: usize,
    py_index_off: usize,
    init_index_off: usize,
    en_index_off: usize,
    bigrams_off: usize,
    postings_off: usize,
    str_blob_off: usize,
    str_blob_len: usize,
}

#[derive(Debug)]
enum LexiconBacking {
    Owned(OwnedLexicon),
    Mmap(MmapLexicon),
}

#[derive(Debug)]
pub struct Lexicon {
    backing: LexiconBacking,
}

impl Default for Lexicon {
    fn default() -> Self {
        Self {
            backing: LexiconBacking::Owned(OwnedLexicon::default()),
        }
    }
}

impl Lexicon {
    pub fn new() -> Self {
        Self::default()
    }

    fn owned_mut(&mut self) -> &mut OwnedLexicon {
        match &mut self.backing {
            LexiconBacking::Owned(o) => o,
            LexiconBacking::Mmap(_) => {
                panic!("cannot mutate a read-only mmap Lexicon; build via Lexicon::new()")
            }
        }
    }

    /// Normalize pinyin spacing/separators into lowercase `'`-joined syllables.
    pub fn normalize_pinyin_key(raw: &str) -> String {
        let mut parts = Vec::new();
        for seg in raw.split(|c: char| c.is_whitespace() || c == '\'' || c == '-' || c == '_') {
            let trimmed = seg.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_ascii_lowercase());
            }
        }
        parts.join("'")
    }

    pub fn extract_first_letters(pinyin_key: &str) -> String {
        let mut out = String::new();
        for syl in pinyin_key.split('\'') {
            if let Some(ch) = syl.chars().next() {
                out.push(ch);
            }
        }
        out
    }

    pub fn extract_strict_initials(pinyin_key: &str) -> String {
        let mut parts = Vec::new();
        for syl in pinyin_key.split('\'') {
            if syl.starts_with("zh") || syl.starts_with("ch") || syl.starts_with("sh") {
                parts.push(&syl[..2]);
            } else if let Some(first) = syl.get(..1) {
                parts.push(first);
            }
        }
        parts.join("'")
    }

    /// Convert raw frequency count (>= 1.0) into a strictly negative log10 probability score.
    /// Anchored to a 10B-token reference corpus (`1e10`) so every word/char has `log P(w) < 0`,
    /// naturally favoring fewer, longer real words over superfluous single-character splits.
    pub fn freq_to_weight(freq: f64) -> f32 {
        if freq <= 0.0 {
            return -10.8;
        }
        let clamped = freq.max(0.1);
        ((clamped.log10() - 10.0) as f32).min(-0.5)
    }

    pub fn add_word(
        &mut self,
        text: impl Into<String>,
        pinyin: &str,
        weight: f32,
        is_english: bool,
    ) -> u32 {
        let owned = self.owned_mut();
        let text = text.into();
        let norm_py = if is_english {
            pinyin.trim().to_ascii_lowercase()
        } else {
            Self::normalize_pinyin_key(pinyin)
        };
        let id = owned.words.len() as u32;
        owned.words.push(WordEntry {
            id,
            text: text.clone(),
            pinyin: norm_py.clone(),
            weight,
            is_english,
        });

        let replace_primary = match owned.text_primary_id.get(&text) {
            Some(&old_id) => weight > owned.words[old_id as usize].weight,
            None => true,
        };
        if replace_primary {
            owned.text_primary_id.insert(text, id);
        }

        if is_english {
            let replace_en = match owned.en_exact.get(&norm_py) {
                Some(&old_id) => weight > owned.words[old_id as usize].weight,
                None => true,
            };
            if replace_en {
                owned.en_exact.insert(norm_py, id);
            }
        } else if !norm_py.is_empty() {
            owned.by_pinyin.entry(norm_py.clone()).or_default().push(id);
            let firsts = Self::extract_first_letters(&norm_py);
            if !firsts.is_empty() && firsts.len() <= 6 {
                owned.by_initials.entry(firsts).or_default().push(id);
            }
        }

        id
    }

    pub fn add_bigram_by_id(&mut self, prev_id: u32, next_id: u32, bonus: f32) {
        let owned = self.owned_mut();
        let entry = owned
            .bigrams
            .entry((prev_id, next_id))
            .or_insert(f32::NEG_INFINITY);
        if bonus > *entry {
            *entry = bonus;
        }
    }

    pub fn add_bigram_by_text(&mut self, prev: &str, next: &str, bonus: f32) -> bool {
        let owned = self.owned_mut();
        if let (Some(&p), Some(&n)) = (
            owned.text_primary_id.get(prev),
            owned.text_primary_id.get(next),
        ) {
            self.add_bigram_by_id(p, n, bonus);
            true
        } else {
            false
        }
    }

    /// Calibrate single-character Chinese weights by geometrically blending standalone character
    /// frequency (`zi.dict.yaml`) with character-in-word corpus frequency aggregated across all
    /// multi-character words (`jichu.dict.yaml`).
    /// Fixes standalone-token skew in Wanxiang `zi.dict.yaml` (e.g. `壹`/`拾`/`玖`/`舅` outranking
    /// `意`/`实`/`世`/`久`/`酒`/`旧`/`货`) while keeping single-char weights strictly controlled
    /// so multi-character words are never shattered during Viterbi decoding.
    pub fn calibrate_single_char_weights(&mut self) {
        let owned = self.owned_mut();
        // 1. Aggregate total corpus frequency for each `(char, syllable)` across multi-char Chinese words
        let mut in_word_freq: HashMap<(char, String), f64> = HashMap::with_capacity(16_384);
        for w in &owned.words {
            if w.is_english || w.pinyin.is_empty() {
                continue;
            }
            let chars: Vec<char> = w.text.chars().collect();
            if chars.len() < 2 {
                continue;
            }
            let syls: Vec<&str> = w.pinyin.split('\'').collect();
            if chars.len() != syls.len() {
                continue;
            }
            let freq = 10.0f64.powf((w.weight as f64) + 10.0);
            for (ch, syl) in chars.into_iter().zip(syls.into_iter()) {
                *in_word_freq
                    .entry((ch, syl.to_string()))
                    .or_insert(0.0) += freq;
            }
        }
        if in_word_freq.is_empty() {
            return;
        }

        // 2. First find the maximum standalone `zi_freq` per `(char, syllable)` (since multi-tone
        //    entries like `啊 a 759839` and `啊 ā 11024` normalize to the same toneless key before finalize)
        let mut max_zi_freq: HashMap<(char, String), f64> = HashMap::with_capacity(16_384);
        for w in &owned.words {
            if w.is_english || w.pinyin.is_empty() || w.text.chars().count() != 1 || w.pinyin.contains('\'') {
                continue;
            }
            let ch = w.text.chars().next().unwrap();
            let freq = 10.0f64.powf((w.weight as f64) + 10.0);
            let slot = max_zi_freq.entry((ch, w.pinyin.clone())).or_insert(0.0);
            if freq > *slot {
                *slot = freq;
            }
        }

        // 3. Re-weight single-character Chinese entries via geometric blend:
        //    calibrated = zi_freq^0.38 * (in_word_freq + 10)^0.62 * 0.35
        //    - Common daily chars (`一`/`意`/`实`/`世`/`久`/`酒`/`旧`/`货`) rise cleanly to the top
        //    - Rare/financial standalone outliers (`壹`/`拾`/`玖`/`舅`) drop naturally behind them
        //    - Scale factor 0.35 + cap `<= -2.2` preserves multi-char word cohesion in Viterbi
        for w in &mut owned.words {
            if w.is_english || w.pinyin.is_empty() || w.text.chars().count() != 1 || w.pinyin.contains('\'') {
                continue;
            }
            let ch = w.text.chars().next().unwrap();
            let key = (ch, w.pinyin.clone());
            let zi_f = max_zi_freq.get(&key).copied().unwrap_or(1.0).max(1.0);
            let word_f = in_word_freq.get(&key).copied().unwrap_or(0.0);
            let blended = zi_f.powf(0.38) * (word_f + 10.0).powf(0.62) * 0.35;
            w.weight = Self::freq_to_weight(blended).min(-2.2);
        }
    }

    /// Deduplicate, sort words by descending weight, and rebuild compact sorted indices.
    pub fn finalize(&mut self) {
        let owned = self.owned_mut();

        let mut best_map: HashMap<(bool, String, String), WordEntry> =
            HashMap::with_capacity(owned.words.len());
        let old_words = std::mem::take(&mut owned.words);
        let mut old_id_to_key: Vec<(bool, String, String)> = Vec::with_capacity(old_words.len());

        for w in old_words {
            let key = (w.is_english, w.pinyin.clone(), w.text.clone());
            old_id_to_key.push(key.clone());
            match best_map.get_mut(&key) {
                Some(prev) if prev.weight >= w.weight => {}
                Some(prev) => *prev = w,
                None => {
                    best_map.insert(key, w);
                }
            }
        }

        let mut deduped: Vec<WordEntry> = best_map.into_values().collect();
        deduped.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.text.cmp(&b.text))
        });

        let mut key_to_new_id: HashMap<(bool, String, String), u32> =
            HashMap::with_capacity(deduped.len());
        for (idx, w) in deduped.iter_mut().enumerate() {
            w.id = idx as u32;
            key_to_new_id.insert((w.is_english, w.pinyin.clone(), w.text.clone()), w.id);
        }

        let old_bigrams = std::mem::take(&mut owned.bigrams);
        for ((op, on), bonus) in old_bigrams {
            if let (Some(kp), Some(kn)) = (
                old_id_to_key.get(op as usize),
                old_id_to_key.get(on as usize),
            ) {
                if let (Some(&np), Some(&nn)) = (key_to_new_id.get(kp), key_to_new_id.get(kn)) {
                    let entry = owned
                        .bigrams
                        .entry((np, nn))
                        .or_insert(f32::NEG_INFINITY);
                    if bonus > *entry {
                        *entry = bonus;
                    }
                }
            }
        }

        owned.words = deduped;
        owned.by_pinyin.clear();
        owned.by_initials.clear();
        owned.en_exact.clear();
        owned.text_primary_id.clear();

        for w in &owned.words {
            owned.text_primary_id.entry(w.text.clone()).or_insert(w.id);
            if w.is_english {
                owned.en_exact.entry(w.pinyin.clone()).or_insert(w.id);
            } else if !w.pinyin.is_empty() {
                owned.by_pinyin.entry(w.pinyin.clone()).or_default().push(w.id);
                let firsts = Self::extract_first_letters(&w.pinyin);
                if !firsts.is_empty() && firsts.len() <= 6 {
                    let cap = if firsts.len() == 1 {
                        MAX_SINGLE_INITIAL_BUCKET
                    } else {
                        MAX_JIANPIN_BUCKET
                    };
                    let bucket = owned.by_initials.entry(firsts).or_default();
                    if bucket.len() < cap
                        && !bucket
                            .iter()
                            .any(|&eid| owned.words[eid as usize].text == w.text)
                    {
                        bucket.push(w.id);
                    }
                }
            }
        }

        owned.en_sorted = owned
            .en_exact
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        owned.en_sorted.sort_by(|a, b| a.0.cmp(&b.0));
    }

    pub fn lookup_pinyin(&self, normalized_key: &str) -> PostingSlice<'_> {
        match &self.backing {
            LexiconBacking::Owned(o) => o
                .by_pinyin
                .get(normalized_key)
                .map(|v| PostingSlice::Owned(v.as_slice()))
                .unwrap_or_else(PostingSlice::empty),
            LexiconBacking::Mmap(m) => {
                m.lookup_index(m.py_index_off, m.py_key_count, normalized_key)
            }
        }
    }

    pub fn lookup_first_letters(&self, initials: &str) -> PostingSlice<'_> {
        match &self.backing {
            LexiconBacking::Owned(o) => o
                .by_initials
                .get(initials)
                .map(|v| PostingSlice::Owned(v.as_slice()))
                .unwrap_or_else(PostingSlice::empty),
            LexiconBacking::Mmap(m) => {
                m.lookup_index(m.init_index_off, m.init_key_count, initials)
            }
        }
    }

    pub fn lookup_english_exact(&self, lower_word: &str) -> Option<WordRef<'_>> {
        match &self.backing {
            LexiconBacking::Owned(o) => o
                .en_exact
                .get(lower_word)
                .map(|&id| entry_to_ref(&o.words[id as usize])),
            LexiconBacking::Mmap(m) => m.lookup_english_exact(lower_word),
        }
    }

    /// Return up to `limit` English words starting with `lower_prefix`, ordered by weight descending.
    pub fn lookup_english_prefix(&self, lower_prefix: &str, limit: usize) -> Vec<WordRef<'_>> {
        if lower_prefix.len() < 2 {
            return Vec::new();
        }
        match &self.backing {
            LexiconBacking::Owned(o) => {
                let start = o
                    .en_sorted
                    .partition_point(|(k, _)| k.as_str() < lower_prefix);
                let mut matches = Vec::new();
                for (k, id) in &o.en_sorted[start..] {
                    if !k.starts_with(lower_prefix) {
                        break;
                    }
                    matches.push(entry_to_ref(&o.words[*id as usize]));
                    if matches.len() >= 256 {
                        break;
                    }
                }
                matches.sort_by(|a, b| b.weight.total_cmp(&a.weight));
                matches.truncate(limit);
                matches
            }
            LexiconBacking::Mmap(m) => m.lookup_english_prefix(lower_prefix, limit),
        }
    }

    pub fn bigram_bonus(&self, prev_id: u32, next_id: u32) -> f32 {
        match &self.backing {
            LexiconBacking::Owned(o) => o.bigrams.get(&(prev_id, next_id)).copied().unwrap_or(0.0),
            LexiconBacking::Mmap(m) => m.bigram_bonus(prev_id, next_id),
        }
    }

    pub fn word(&self, id: u32) -> WordRef<'_> {
        match &self.backing {
            LexiconBacking::Owned(o) => entry_to_ref(&o.words[id as usize]),
            LexiconBacking::Mmap(m) => m.word(id),
        }
    }

    pub fn word_count(&self) -> usize {
        match &self.backing {
            LexiconBacking::Owned(o) => o.words.len(),
            LexiconBacking::Mmap(m) => m.word_count,
        }
    }

    pub fn bigram_count(&self) -> usize {
        match &self.backing {
            LexiconBacking::Owned(o) => o.bigrams.len(),
            LexiconBacking::Mmap(m) => m.bigram_count,
        }
    }

    /// Serialize into compact, flat, zero-copy `azdict v3` binary format suitable for direct `mmap`.
    pub fn save_binary(&self, path: &Path) -> io::Result<()> {
        let owned = match &self.backing {
            LexiconBacking::Owned(o) => o,
            LexiconBacking::Mmap(m) => {
                // Direct byte copy if already mmap-backed
                return std::fs::write(path, m.mmap.as_bytes());
            }
        };

        // 1. Build deduplicated UTF-8 string blob
        let mut str_blob: Vec<u8> = Vec::with_capacity(owned.words.len() * 16);
        let mut str_intern: HashMap<&str, (u32, u16)> =
            HashMap::with_capacity(owned.words.len() + owned.by_pinyin.len());

        // 2. Pack words
        let mut word_records: Vec<[u8; WORD_REC_SIZE]> = Vec::with_capacity(owned.words.len());
        for w in &owned.words {
            let (t_off, t_len) = intern_str(&w.text, &mut str_blob, &mut str_intern)?;
            let (p_off, p_len) = intern_str(&w.pinyin, &mut str_blob, &mut str_intern)?;
            let flags: u16 = if w.is_english { 1 } else { 0 };
            let mut rec = [0u8; WORD_REC_SIZE];
            rec[0..4].copy_from_slice(&t_off.to_le_bytes());
            rec[4..6].copy_from_slice(&t_len.to_le_bytes());
            rec[6..8].copy_from_slice(&flags.to_le_bytes());
            rec[8..12].copy_from_slice(&p_off.to_le_bytes());
            rec[12..14].copy_from_slice(&p_len.to_le_bytes());
            rec[16..20].copy_from_slice(&w.weight.to_bits().to_le_bytes());
            word_records.push(rec);
        }

        // 3. Pack sorted pinyin index + postings
        let mut postings: Vec<u32> = Vec::with_capacity(owned.words.len() * 2);

        let mut py_keys: Vec<(&str, &[u32])> = owned
            .by_pinyin
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        py_keys.sort_unstable_by(|a, b| a.0.cmp(b.0));

        let mut py_index: Vec<[u8; INDEX_REC_SIZE]> = Vec::with_capacity(py_keys.len());
        for (k, ids) in py_keys {
            let (k_off, k_len) = intern_str(k, &mut str_blob, &mut str_intern)?;
            let post_off = postings.len() as u32;
            let post_len = ids.len() as u32;
            postings.extend_from_slice(ids);
            let mut rec = [0u8; INDEX_REC_SIZE];
            rec[0..4].copy_from_slice(&k_off.to_le_bytes());
            rec[4..6].copy_from_slice(&k_len.to_le_bytes());
            rec[8..12].copy_from_slice(&post_off.to_le_bytes());
            rec[12..16].copy_from_slice(&post_len.to_le_bytes());
            py_index.push(rec);
        }

        // 4. Pack sorted first-letter jianpin index + postings
        let mut init_keys: Vec<(&str, &[u32])> = owned
            .by_initials
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        init_keys.sort_unstable_by(|a, b| a.0.cmp(b.0));

        let mut init_index: Vec<[u8; INDEX_REC_SIZE]> = Vec::with_capacity(init_keys.len());
        for (k, ids) in init_keys {
            let (k_off, k_len) = intern_str(k, &mut str_blob, &mut str_intern)?;
            let post_off = postings.len() as u32;
            let post_len = ids.len() as u32;
            postings.extend_from_slice(ids);
            let mut rec = [0u8; INDEX_REC_SIZE];
            rec[0..4].copy_from_slice(&k_off.to_le_bytes());
            rec[4..6].copy_from_slice(&k_len.to_le_bytes());
            rec[8..12].copy_from_slice(&post_off.to_le_bytes());
            rec[12..16].copy_from_slice(&post_len.to_le_bytes());
            init_index.push(rec);
        }

        // 5. Pack sorted English index
        let mut en_keys: Vec<(&str, u32)> = owned
            .en_exact
            .iter()
            .map(|(k, &v)| (k.as_str(), v))
            .collect();
        en_keys.sort_unstable_by(|a, b| a.0.cmp(b.0));

        let mut en_index: Vec<[u8; EN_REC_SIZE]> = Vec::with_capacity(en_keys.len());
        for (k, wid) in en_keys {
            let (k_off, k_len) = intern_str(k, &mut str_blob, &mut str_intern)?;
            let mut rec = [0u8; EN_REC_SIZE];
            rec[0..4].copy_from_slice(&k_off.to_le_bytes());
            rec[4..6].copy_from_slice(&k_len.to_le_bytes());
            rec[8..12].copy_from_slice(&wid.to_le_bytes());
            en_index.push(rec);
        }

        // 6. Pack sorted bigrams
        let mut sorted_bigrams: Vec<((u32, u32), f32)> =
            owned.bigrams.iter().map(|(&k, &v)| (k, v)).collect();
        sorted_bigrams.sort_unstable_by_key(|(k, _)| *k);

        // Compute section offsets (all 4-byte aligned)
        let words_off = HEADER_SIZE;
        let py_index_off = words_off + word_records.len() * WORD_REC_SIZE;
        let init_index_off = py_index_off + py_index.len() * INDEX_REC_SIZE;
        let en_index_off = init_index_off + init_index.len() * INDEX_REC_SIZE;
        let bigrams_off = en_index_off + en_index.len() * EN_REC_SIZE;
        let postings_off = bigrams_off + sorted_bigrams.len() * BIGRAM_REC_SIZE;
        let str_blob_off = postings_off + postings.len() * 4;
        let str_blob_len = str_blob.len();

        let mut header = [0u8; HEADER_SIZE];
        header[0..4].copy_from_slice(MAGIC);
        header[4..8].copy_from_slice(&FORMAT_VERSION_V3.to_le_bytes());
        header[8..12].copy_from_slice(&(word_records.len() as u32).to_le_bytes());
        header[12..16].copy_from_slice(&(py_index.len() as u32).to_le_bytes());
        header[16..20].copy_from_slice(&(init_index.len() as u32).to_le_bytes());
        header[20..24].copy_from_slice(&(en_index.len() as u32).to_le_bytes());
        header[24..28].copy_from_slice(&(sorted_bigrams.len() as u32).to_le_bytes());
        header[32..36].copy_from_slice(&(words_off as u32).to_le_bytes());
        header[36..40].copy_from_slice(&(py_index_off as u32).to_le_bytes());
        header[40..44].copy_from_slice(&(init_index_off as u32).to_le_bytes());
        header[44..48].copy_from_slice(&(en_index_off as u32).to_le_bytes());
        header[48..52].copy_from_slice(&(bigrams_off as u32).to_le_bytes());
        header[52..56].copy_from_slice(&(postings_off as u32).to_le_bytes());
        header[56..60].copy_from_slice(&(str_blob_off as u32).to_le_bytes());
        header[60..64].copy_from_slice(&(str_blob_len as u32).to_le_bytes());

        let file = File::create(path)?;
        let mut w = BufWriter::new(file);
        w.write_all(&header)?;
        for rec in &word_records {
            w.write_all(rec)?;
        }
        for rec in &py_index {
            w.write_all(rec)?;
        }
        for rec in &init_index {
            w.write_all(rec)?;
        }
        for rec in &en_index {
            w.write_all(rec)?;
        }
        for ((prev_id, next_id), bonus) in sorted_bigrams {
            w.write_all(&prev_id.to_le_bytes())?;
            w.write_all(&next_id.to_le_bytes())?;
            w.write_all(&bonus.to_bits().to_le_bytes())?;
        }
        for id in &postings {
            w.write_all(&id.to_le_bytes())?;
        }
        w.write_all(&str_blob)?;
        w.flush()
    }

    /// Zero-copy read-only `mmap` load of `azdict v3` (< 1 ms startup, near-0 MB private RAM).
    pub fn load_binary(path: &Path) -> io::Result<Self> {
        let mmap = MmapFile::open(path)?;
        let b = mmap.as_bytes();
        if b.len() < HEADER_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "azdict file too small for header",
            ));
        }
        if &b[0..4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid azdict magic header",
            ));
        }
        let version = read_u32_le(b, 4);
        if version != FORMAT_VERSION_V3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported azdict version {version} (expected v{FORMAT_VERSION_V3}; rebuild with azpinyin-dict-builder)"
                ),
            ));
        }

        let word_count = read_u32_le(b, 8) as usize;
        let py_key_count = read_u32_le(b, 12) as usize;
        let init_key_count = read_u32_le(b, 16) as usize;
        let en_count = read_u32_le(b, 20) as usize;
        let bigram_count = read_u32_le(b, 24) as usize;

        let words_off = read_u32_le(b, 32) as usize;
        let py_index_off = read_u32_le(b, 36) as usize;
        let init_index_off = read_u32_le(b, 40) as usize;
        let en_index_off = read_u32_le(b, 44) as usize;
        let bigrams_off = read_u32_le(b, 48) as usize;
        let postings_off = read_u32_le(b, 52) as usize;
        let str_blob_off = read_u32_le(b, 56) as usize;
        let str_blob_len = read_u32_le(b, 60) as usize;

        // Validate section bounds once at load time
        let check_end = |off: usize, bytes_len: usize| -> io::Result<()> {
            off.checked_add(bytes_len)
                .filter(|&end| end <= b.len())
                .map(|_| ())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "azdict v3 section out of bounds")
                })
        };
        check_end(words_off, word_count * WORD_REC_SIZE)?;
        check_end(py_index_off, py_key_count * INDEX_REC_SIZE)?;
        check_end(init_index_off, init_key_count * INDEX_REC_SIZE)?;
        check_end(en_index_off, en_count * EN_REC_SIZE)?;
        check_end(bigrams_off, bigram_count * BIGRAM_REC_SIZE)?;
        check_end(str_blob_off, str_blob_len)?;
        if postings_off > str_blob_off {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "azdict v3 invalid postings offset",
            ));
        }

        Ok(Self {
            backing: LexiconBacking::Mmap(MmapLexicon {
                mmap,
                word_count,
                py_key_count,
                init_key_count,
                en_count,
                bigram_count,
                words_off,
                py_index_off,
                init_index_off,
                en_index_off,
                bigrams_off,
                postings_off,
                str_blob_off,
                str_blob_len,
            }),
        })
    }
}

impl MmapLexicon {
    #[inline]
    fn get_str(&self, off: u32, len: u16) -> &str {
        let start = self.str_blob_off + off as usize;
        let end = start + len as usize;
        if end > self.str_blob_off + self.str_blob_len {
            return "";
        }
        std::str::from_utf8(&self.mmap.as_bytes()[start..end]).unwrap_or("")
    }

    #[inline]
    fn word(&self, id: u32) -> WordRef<'_> {
        let b = self.mmap.as_bytes();
        let off = self.words_off + (id as usize) * WORD_REC_SIZE;
        let text_off = read_u32_le(b, off);
        let text_len = read_u16_le(b, off + 4);
        let flags = read_u16_le(b, off + 6);
        let py_off = read_u32_le(b, off + 8);
        let py_len = read_u16_le(b, off + 12);
        let weight = f32::from_bits(read_u32_le(b, off + 16));
        WordRef {
            id,
            text: self.get_str(text_off, text_len),
            pinyin: self.get_str(py_off, py_len),
            weight,
            is_english: (flags & 1) != 0,
        }
    }

    fn lookup_index(&self, base_off: usize, count: usize, key: &str) -> PostingSlice<'_> {
        let b = self.mmap.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec_off = base_off + mid * INDEX_REC_SIZE;
            let k_off = read_u32_le(b, rec_off);
            let k_len = read_u16_le(b, rec_off + 4);
            let k_str = self.get_str(k_off, k_len);
            match k_str.cmp(key) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let post_idx = read_u32_le(b, rec_off + 8) as usize;
                    let post_len = read_u32_le(b, rec_off + 12) as usize;
                    let start = self.postings_off + post_idx * 4;
                    let end = start + post_len * 4;
                    if end <= self.str_blob_off {
                        return PostingSlice::Mmap(&b[start..end]);
                    }
                    return PostingSlice::empty();
                }
            }
        }
        PostingSlice::empty()
    }

    fn lookup_english_exact(&self, lower_word: &str) -> Option<WordRef<'_>> {
        let b = self.mmap.as_bytes();
        let mut lo = 0usize;
        let mut hi = self.en_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec_off = self.en_index_off + mid * EN_REC_SIZE;
            let k_off = read_u32_le(b, rec_off);
            let k_len = read_u16_le(b, rec_off + 4);
            let k_str = self.get_str(k_off, k_len);
            match k_str.cmp(lower_word) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let wid = read_u32_le(b, rec_off + 8);
                    return Some(self.word(wid));
                }
            }
        }
        None
    }

    fn lookup_english_prefix(&self, lower_prefix: &str, limit: usize) -> Vec<WordRef<'_>> {
        let b = self.mmap.as_bytes();
        // Binary search lower_bound for `lower_prefix`
        let mut lo = 0usize;
        let mut hi = self.en_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec_off = self.en_index_off + mid * EN_REC_SIZE;
            let k_off = read_u32_le(b, rec_off);
            let k_len = read_u16_le(b, rec_off + 4);
            if self.get_str(k_off, k_len) < lower_prefix {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }

        let mut matches = Vec::new();
        for idx in lo..self.en_count {
            let rec_off = self.en_index_off + idx * EN_REC_SIZE;
            let k_off = read_u32_le(b, rec_off);
            let k_len = read_u16_le(b, rec_off + 4);
            let k_str = self.get_str(k_off, k_len);
            if !k_str.starts_with(lower_prefix) {
                break;
            }
            let wid = read_u32_le(b, rec_off + 8);
            matches.push(self.word(wid));
            if matches.len() >= 256 {
                break;
            }
        }
        matches.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        matches.truncate(limit);
        matches
    }

    fn bigram_bonus(&self, prev_id: u32, next_id: u32) -> f32 {
        let b = self.mmap.as_bytes();
        let target = (prev_id, next_id);
        let mut lo = 0usize;
        let mut hi = self.bigram_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec_off = self.bigrams_off + mid * BIGRAM_REC_SIZE;
            let p = read_u32_le(b, rec_off);
            let n = read_u32_le(b, rec_off + 4);
            match (p, n).cmp(&target) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return f32::from_bits(read_u32_le(b, rec_off + 8)),
            }
        }
        0.0
    }
}

fn intern_str<'a>(
    s: &'a str,
    str_blob: &mut Vec<u8>,
    str_intern: &mut HashMap<&'a str, (u32, u16)>,
) -> io::Result<(u32, u16)> {
    if let Some(&pos) = str_intern.get(s) {
        return Ok(pos);
    }
    let bytes = s.as_bytes();
    let len = u16::try_from(bytes.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "string exceeds u16 length")
    })?;
    let off = u32::try_from(str_blob.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "string blob exceeds u32 size")
    })?;
    str_blob.extend_from_slice(bytes);
    str_intern.insert(s, (off, len));
    Ok((off, len))
}

#[inline]
fn entry_to_ref(e: &WordEntry) -> WordRef<'_> {
    WordRef {
        id: e.id,
        text: e.text.as_str(),
        pinyin: e.pinyin.as_str(),
        weight: e.weight,
        is_english: e.is_english,
    }
}

#[inline]
fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
