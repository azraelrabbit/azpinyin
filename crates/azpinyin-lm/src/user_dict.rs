use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use crate::dict::Lexicon;

#[derive(Debug, Clone)]
pub struct UserEntry {
    pub text: String,
    pub pinyin: String,
    pub count: u32,
    pub last_used_ts: u64,
}

#[derive(Debug, Default, Clone)]
pub struct UserDict {
    /// Normalized pinyin key -> user entries.
    phrases: HashMap<String, Vec<UserEntry>>,
    /// (prev_text, next_text) -> co-occurrence count.
    bigrams: HashMap<(String, String), u32>,
    /// Deleted (pinyin_key, text) tombstones so bad words stay hidden.
    deleted: HashSet<(String, String)>,
}

fn is_cjk_ideograph(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0x2CEB0..=0x2EBEF
            | 0x30000..=0x3134F
    )
}

/// Only pure CJK phrases whose character count strictly matches the syllable count in `norm_py`
/// (and `<= 7` chars, matching Wanxiang `max_word_length: 7`) may enter or load into the self-learning dictionary.
/// Prevents mixed CN+EN, gibberish strings, and giant whole-sentence dumps from polluting pinyin keys.
pub fn is_valid_learned_phrase(text: &str, norm_py: &str) -> bool {
    if text.is_empty() || norm_py.is_empty() {
        return false;
    }
    let char_count = text.chars().count();
    if char_count == 0 || char_count > 7 {
        return false;
    }
    if !text.chars().all(is_cjk_ideograph) {
        return false;
    }
    let syl_count = norm_py.split('\'').filter(|s| !s.is_empty()).count();
    char_count == syl_count
}

fn is_valid_bigram_token(text: &str) -> bool {
    let char_count = text.chars().count();
    char_count > 0 && char_count <= 6 && text.chars().all(is_cjk_ideograph)
}

impl UserDict {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_commit(
        &mut self,
        text: &str,
        pinyin: &str,
        prev_text: Option<&str>,
        now_ts: u64,
    ) {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        if is_valid_learned_phrase(text, &norm_py) {
            self.deleted.remove(&(norm_py.clone(), text.to_string()));
            let bucket = self.phrases.entry(norm_py.clone()).or_default();
            if let Some(existing) = bucket.iter_mut().find(|e| e.text == text) {
                existing.count = existing.count.saturating_add(1);
                existing.last_used_ts = now_ts;
            } else {
                bucket.push(UserEntry {
                    text: text.to_string(),
                    pinyin: norm_py,
                    count: 1,
                    last_used_ts: now_ts,
                });
            }
            bucket.sort_by(|a, b| {
                b.count
                    .cmp(&a.count)
                    .then_with(|| b.last_used_ts.cmp(&a.last_used_ts))
            });
        }

        if let Some(prev) = prev_text {
            if is_valid_bigram_token(prev) && is_valid_bigram_token(text) {
                let entry = self
                    .bigrams
                    .entry((prev.to_string(), text.to_string()))
                    .or_insert(0);
                *entry = entry.saturating_add(1);
            }
        }
    }

    pub fn undo_commit(&mut self, text: &str, pinyin: &str, prev_text: Option<&str>) {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        if !text.is_empty() && !norm_py.is_empty() {
            if let Some(bucket) = self.phrases.get_mut(&norm_py) {
                if let Some(pos) = bucket.iter().position(|e| e.text == text) {
                    if bucket[pos].count <= 1 {
                        bucket.remove(pos);
                    } else {
                        bucket[pos].count -= 1;
                    }
                }
                if bucket.is_empty() {
                    self.phrases.remove(&norm_py);
                }
            }
        }
        if let Some(prev) = prev_text {
            if !prev.is_empty() && !text.is_empty() {
                let key = (prev.to_string(), text.to_string());
                if let Some(c) = self.bigrams.get_mut(&key) {
                    if *c <= 1 {
                        self.bigrams.remove(&key);
                    } else {
                        *c -= 1;
                    }
                }
            }
        }
    }

    pub fn delete_phrase(&mut self, pinyin: &str, text: &str) {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        if let Some(bucket) = self.phrases.get_mut(&norm_py) {
            bucket.retain(|e| e.text != text);
            if bucket.is_empty() {
                self.phrases.remove(&norm_py);
            }
        }
        self.deleted.insert((norm_py, text.to_string()));
    }

    pub fn remove_learned_only(&mut self, pinyin: &str, text: &str) {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        if let Some(bucket) = self.phrases.get_mut(&norm_py) {
            bucket.retain(|e| e.text != text);
            if bucket.is_empty() {
                self.phrases.remove(&norm_py);
            }
        }
    }

    pub fn restore_deleted(&mut self, pinyin: &str, text: &str) {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        self.deleted.remove(&(norm_py, text.to_string()));
    }

    /// Return all learned phrases sorted by count desc, then recency desc (for Settings UI table).
    pub fn list_entries(&self) -> Vec<UserEntry> {
        let mut out: Vec<UserEntry> = self
            .phrases
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        out.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_used_ts.cmp(&a.last_used_ts))
                .then_with(|| a.text.cmp(&b.text))
        });
        out
    }

    /// Return all blocked/deleted `(pinyin, text)` tombstones sorted alphabetically.
    pub fn list_deleted(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.deleted.iter().cloned().collect();
        out.sort();
        out
    }

    pub fn is_deleted(&self, pinyin: &str, text: &str) -> bool {
        let norm_py = Lexicon::normalize_pinyin_key(pinyin);
        self.deleted.contains(&(norm_py, text.to_string()))
    }

    pub fn lookup(&self, pinyin_key: &str) -> &[UserEntry] {
        self.phrases
            .get(pinyin_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Compute bounded user preference boost (frequency + recency).
    /// Strictly saturated so high-frequency function words (`的`/`了`/`是`/`和`/`我`) committed
    /// hundreds of times can never explode or break the negative log-probability Viterbi invariant.
    pub fn phrase_bonus(&self, entry: &UserEntry, now_ts: u64) -> f32 {
        let age_hours = now_ts.saturating_sub(entry.last_used_ts) as f32 / 3600.0;
        let recency = 1.0 / (1.0 + age_hours / 72.0);
        let freq_term = (entry.count as f32).ln_1p() * 0.45;
        (0.30 + freq_term + 0.35 * recency).min(2.20)
    }

    /// Adjust a known system dictionary word's strictly negative log10 weight using user history.
    /// - Strictly negative (`<= -1.5` for single chars, `<= -0.8` for multi-char words) so splitting
    ///   a real phrase into single characters can never gain a positive Viterbi reward.
    /// - Capped near `top_sys_weight` of the same pinyin key so already-#1 function chars (`的`/`是`/`和`)
    ///   do not inflate above multi-char words (`德力西`/`城市`/`合同`), while user-preferred homophones
    ///   (`她` vs `他`, `电气` vs `电器`) still rise cleanly to #1.
    pub fn known_word_weight(
        &self,
        sys_weight: f32,
        top_sys_weight: f32,
        entry: &UserEntry,
        syl_count: usize,
        now_ts: u64,
    ) -> f32 {
        let bonus = self.phrase_bonus(entry, now_ts);
        if syl_count <= 1 {
            let single_boost = (bonus * 0.45).min(0.95);
            let cap = (top_sys_weight + 0.15).min(-1.5);
            (sys_weight + single_boost).min(cap).max(sys_weight)
        } else {
            let cap = (top_sys_weight + 0.45).min(-0.8);
            (sys_weight + bonus).min(cap).max(sys_weight)
        }
    }

    /// Score an out-of-vocabulary user-learned phrase (not present in system lexicon).
    /// Keeps 1-off accidental 2-char typos below common system words while letting newly learned
    /// multi-char proper nouns (e.g. `德力西电气`, `阿兹拼音`) win cleanly and remain strictly negative.
    pub fn oov_phrase_weight(
        &self,
        top_sys_weight: Option<f32>,
        entry: &UserEntry,
        syl_count: usize,
        now_ts: u64,
    ) -> f32 {
        let bonus = self.phrase_bonus(entry, now_ts);
        let base = match syl_count {
            0 | 1 => -6.4,
            2 if entry.count <= 1 => -5.8,
            2 => -4.6,
            _ => -5.0,
        };
        let raw = base + bonus;
        let ceiling = match top_sys_weight {
            Some(top_w) if entry.count <= 1 => (top_w - 0.35).min(-1.8),
            Some(top_w) => (top_w + 0.35).min(-1.2),
            None => -1.2,
        };
        raw.min(ceiling)
    }

    pub fn bigram_bonus(&self, prev: &str, next: &str) -> f32 {
        match self.bigrams.get(&(prev.to_string(), next.to_string())) {
            Some(&c) if c > 0 => (0.40 + (c as f32).ln() * 0.25).min(1.05),
            _ => 0.0,
        }
    }

    pub fn save_tsv(&self, path: &Path) -> io::Result<()> {
        let tmp_path = path.with_extension("userdict.tmp");
        {
            let file = File::create(&tmp_path)?;
            let mut w = BufWriter::new(file);
            writeln!(w, "# azpinyin user dict v1")?;
            for bucket in self.phrases.values() {
                for entry in bucket {
                    writeln!(
                        w,
                        "P\t{}\t{}\t{}\t{}",
                        entry.text, entry.pinyin, entry.count, entry.last_used_ts
                    )?;
                }
            }
            for ((prev, next), count) in &self.bigrams {
                writeln!(w, "B\t{}\t{}\t{}", prev, next, count)?;
            }
            for (py, text) in &self.deleted {
                writeln!(w, "D\t{}\t{}", py, text)?;
            }
            w.flush()?;
            w.get_ref().sync_all()?;
        }
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp_path, path)
    }

    pub fn load_tsv(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut dict = Self::new();
        let mut sanitized_any = false;
        for line in reader.lines() {
            let line = line?;
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.as_slice() {
                ["P", text, py, count, ts] => {
                    let count = count.parse::<u32>().unwrap_or(1);
                    let ts = ts.parse::<u64>().unwrap_or(0);
                    let norm_py = Lexicon::normalize_pinyin_key(py);
                    if is_valid_learned_phrase(text, &norm_py) {
                        dict.phrases.entry(norm_py.clone()).or_default().push(UserEntry {
                            text: (*text).to_string(),
                            pinyin: norm_py,
                            count,
                            last_used_ts: ts,
                        });
                    } else {
                        sanitized_any = true;
                    }
                }
                ["B", prev, next, count] => {
                    let count = count.parse::<u32>().unwrap_or(1);
                    if is_valid_bigram_token(prev) && is_valid_bigram_token(next) {
                        dict.bigrams
                            .insert(((*prev).to_string(), (*next).to_string()), count);
                    } else {
                        sanitized_any = true;
                    }
                }
                ["D", py, text] => {
                    let norm_py = Lexicon::normalize_pinyin_key(py);
                    dict.deleted.insert((norm_py, (*text).to_string()));
                }
                _ => {}
            }
        }
        for bucket in dict.phrases.values_mut() {
            bucket.sort_by(|a, b| {
                b.count
                    .cmp(&a.count)
                    .then_with(|| b.last_used_ts.cmp(&a.last_used_ts))
            });
        }
        if sanitized_any {
            let _ = dict.save_tsv(path);
        }
        Ok(dict)
    }
}
