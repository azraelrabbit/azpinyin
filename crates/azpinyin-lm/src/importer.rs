use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::dict::Lexicon;

#[derive(Debug, Default, Clone, Copy)]
pub struct ImportStats {
    pub words_added: usize,
    pub bigrams_added: usize,
    pub lines_skipped: usize,
}

/// Import Rime `.dict.yaml` (e.g. rime-ice `8105.dict.yaml`, `base.dict.yaml`, `ext.dict.yaml`)
/// or plain TSV (`word\tpinyin[\tweight]`).
pub fn import_rime_dict(lex: &mut Lexicon, path: &Path) -> io::Result<ImportStats> {
    import_rime_dict_scaled(lex, path, 1.0)
}

/// Import Rime `.dict.yaml` with an explicit frequency multiplier (`freq_scale`, e.g. `1.0` for core
/// modern dictionaries and `0.01`–`0.25` for secondary/encyclopedic coverage dictionaries).
pub fn import_rime_dict_scaled(
    lex: &mut Lexicon,
    path: &Path,
    freq_scale: f64,
) -> io::Result<ImportStats> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut stats = ImportStats::default();
    let scale = if freq_scale.is_finite() && freq_scale > 0.0 {
        freq_scale
    } else {
        1.0
    };

    let mut lines_iter = reader.lines().peekable();
    let mut in_yaml_header = false;
    let mut checked_header = false;

    for line_res in &mut lines_iter {
        let line = line_res?;
        let trimmed = line.trim();
        if !checked_header {
            checked_header = true;
            if trimmed == "---" || trimmed.starts_with('#') {
                if trimmed == "---" {
                    in_yaml_header = true;
                    continue;
                }
            }
        }
        if in_yaml_header {
            if trimmed == "..." {
                in_yaml_header = false;
            }
            continue;
        }
        if trimmed == "---" {
            in_yaml_header = true;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 {
            stats.lines_skipped += 1;
            continue;
        }
        let text = parts[0].trim();
        let raw_py = parts[1].trim();
        if text.is_empty() || raw_py.is_empty() {
            stats.lines_skipped += 1;
            continue;
        }
        // Support both standard rime-ice (`ni hao`) and Wanxiang (`ni;ab hao;cd` / `ni3 hao3`)
        let cleaned_py = clean_rime_pinyin(raw_py);
        if cleaned_py.is_empty() {
            stats.lines_skipped += 1;
            continue;
        }
        let raw_freq: f64 = parts
            .get(2)
            .and_then(|s| s.trim().trim_end_matches('%').parse::<f64>().ok())
            .unwrap_or(100.0);
        let scaled_freq = if raw_freq <= 0.0 {
            0.0
        } else {
            raw_freq * scale
        };
        let weight = Lexicon::freq_to_weight(scaled_freq);
        lex.add_word(text, &cleaned_py, weight, false);
        stats.words_added += 1;
    }

    Ok(stats)
}

/// Import English wordlist from Rime `.dict.yaml` (e.g. rime-ice `en_dicts/en.dict.yaml`)
/// or plain TSV (`word[\tfreq]`), preserving canonical casing (e.g. `VSCode`, `Rust`).
pub fn import_english_dict(lex: &mut Lexicon, path: &Path) -> io::Result<ImportStats> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut stats = ImportStats::default();
    let mut in_yaml_header = false;
    let mut seen_first = false;

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if !seen_first {
            seen_first = true;
            if trimmed == "---" {
                in_yaml_header = true;
                continue;
            }
        }
        if in_yaml_header {
            if trimmed == "..." {
                in_yaml_header = false;
            }
            continue;
        }
        if trimmed == "---" {
            in_yaml_header = true;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let parts: Vec<&str> = line.split('\t').collect();
        let word = parts[0].trim();
        if word.len() < 2 || word.len() > 24 || !word.is_ascii() {
            stats.lines_skipped += 1;
            continue;
        }
        // Only index alphabetic English words/acronyms (skip punctuation/spaces)
        if !word.bytes().all(|b| b.is_ascii_alphabetic()) {
            stats.lines_skipped += 1;
            continue;
        }
        // Handle both `word\tfreq` and Rime `word\tcode[\tfreq]`
        let freq: f64 = parts
            .get(2)
            .and_then(|s| s.trim().trim_end_matches('%').parse::<f64>().ok())
            .or_else(|| {
                parts
                    .get(1)
                    .and_then(|s| s.trim().trim_end_matches('%').parse::<f64>().ok())
            })
            .unwrap_or(2_000.0);
        let weight = Lexicon::freq_to_weight(freq);
        lex.add_word(word, &word.to_ascii_lowercase(), weight, true);
        stats.words_added += 1;
    }

    Ok(stats)
}

/// Import Bigram TSV (`prev\tnext\tbonus_or_count`) or standard KenLM/SRILM `.arpa` `\2-grams:` section.
pub fn import_bigrams(lex: &mut Lexicon, path: &Path) -> io::Result<ImportStats> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut stats = ImportStats::default();

    let is_arpa = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("arpa"));

    let mut in_2grams = !is_arpa;

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if is_arpa {
            if trimmed == "\\2-grams:" {
                in_2grams = true;
                continue;
            }
            if trimmed.starts_with('\\') {
                in_2grams = false;
                continue;
            }
            if !in_2grams {
                continue;
            }
            // ARPA format: <log10_prob>\t<w1> <w2>[\t<backoff>]
            let cols: Vec<&str> = trimmed.split('\t').collect();
            if cols.len() >= 2 {
                if let Ok(log_p) = cols[0].parse::<f32>() {
                    let tokens: Vec<&str> = cols[1].split_whitespace().collect();
                    if tokens.len() == 2 {
                        // Map ARPA log10_prob (typically -5.0..-0.1) to positive transition bonus [0.2..3.0]
                        let bonus = (log_p + 5.0).clamp(0.1, 4.0) * 0.6;
                        if lex.add_bigram_by_text(tokens[0], tokens[1], bonus) {
                            stats.bigrams_added += 1;
                        }
                        continue;
                    }
                }
            }
            stats.lines_skipped += 1;
        } else {
            let cols: Vec<&str> = trimmed.split('\t').collect();
            if cols.len() >= 3 {
                if let Ok(val) = cols[2].trim().parse::<f32>() {
                    let bonus = if val > 10.0 {
                        (val as f64).log10() as f32 * 0.7
                    } else {
                        val.max(0.05)
                    };
                    if lex.add_bigram_by_text(cols[0].trim(), cols[1].trim(), bonus) {
                        stats.bigrams_added += 1;
                    }
                    continue;
                }
            }
            stats.lines_skipped += 1;
        }
    }

    Ok(stats)
}

/// Zero-dependency parser for Sogou cell dictionary (`.scel`) binary files.
/// Extracts Chinese phrases, pinyin sequences, and relative frequencies into `Lexicon`.
pub fn import_sogou_scel(lex: &mut Lexicon, path: &Path) -> io::Result<ImportStats> {
    let bytes = std::fs::read(path)?;
    import_sogou_scel_bytes(lex, &bytes)
}

pub fn import_sogou_scel_bytes(lex: &mut Lexicon, bytes: &[u8]) -> io::Result<ImportStats> {
    const PY_TABLE_OFFSET: usize = 0x1540;
    const WORD_TABLE_OFFSET: usize = 0x2628;

    if bytes.len() < WORD_TABLE_OFFSET || &bytes[0..4] != &[0x40, 0x15, 0x00, 0x00] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a valid Sogou .scel cell dictionary",
        ));
    }

    // 1. Parse pinyin lookup table (0x1540 + 4 .. 0x2628)
    let mut py_table: std::collections::HashMap<u16, String> = std::collections::HashMap::new();
    let mut pos = PY_TABLE_OFFSET + 4;
    while pos + 4 <= WORD_TABLE_OFFSET {
        let idx = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
        let len = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        pos += 4;
        if len == 0 || pos + len > WORD_TABLE_OFFSET || len % 2 != 0 {
            break;
        }
        let s = decode_utf16le(&bytes[pos..pos + len]);
        pos += len;
        if !s.is_empty() {
            py_table.insert(idx, s.to_ascii_lowercase());
        }
    }

    // 2. Parse word blocks starting at 0x2628
    let mut stats = ImportStats::default();
    pos = WORD_TABLE_OFFSET;
    while pos + 4 <= bytes.len() {
        let same = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        let py_byte_len = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        pos += 4;
        if same == 0 || py_byte_len == 0 || py_byte_len % 2 != 0 || pos + py_byte_len > bytes.len()
        {
            break;
        }

        let mut syls = Vec::with_capacity(py_byte_len / 2);
        let mut valid_py = true;
        for chunk in bytes[pos..pos + py_byte_len].chunks_exact(2) {
            let py_idx = u16::from_le_bytes([chunk[0], chunk[1]]);
            if let Some(s) = py_table.get(&py_idx) {
                syls.push(s.as_str());
            } else {
                valid_py = false;
                break;
            }
        }
        pos += py_byte_len;
        let py_key = syls.join("'");

        for _ in 0..same {
            if pos + 2 > bytes.len() {
                break;
            }
            let word_len = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            if pos + word_len + 2 > bytes.len() {
                pos = bytes.len();
                break;
            }
            let text = decode_utf16le(&bytes[pos..pos + word_len]);
            pos += word_len;
            let ext_len = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            if pos + ext_len > bytes.len() {
                pos = bytes.len();
                break;
            }
            let freq = if ext_len >= 2 {
                u16::from_le_bytes([bytes[pos], bytes[pos + 1]]).max(1) as f64 * 10.0
            } else {
                500.0
            };
            pos += ext_len;

            if valid_py && !text.is_empty() && !py_key.is_empty() {
                lex.add_word(text, &py_key, Lexicon::freq_to_weight(freq), false);
                stats.words_added += 1;
            } else {
                stats.lines_skipped += 1;
            }
        }
    }

    Ok(stats)
}

fn clean_rime_pinyin(raw: &str) -> String {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| c.is_whitespace() || c == '\'') {
        // Strip Wanxiang auxiliary code after ';' or '/' (e.g. "ni;rw" -> "ni")
        let base = tok.split(';').next().unwrap_or(tok);
        let base = base.split('/').next().unwrap_or(base);
        let mut syl = String::with_capacity(base.len());
        for ch in base.chars() {
            let mapped = match ch {
                'ā' | 'á' | 'ǎ' | 'à' | 'Ā' | 'Á' | 'Ǎ' | 'À' => Some('a'),
                'ē' | 'é' | 'ě' | 'è' | 'ê' | 'Ē' | 'É' | 'Ě' | 'È' | 'Ê' => Some('e'),
                'ī' | 'í' | 'ǐ' | 'ì' | 'Ī' | 'Í' | 'Ǐ' | 'Ì' => Some('i'),
                'ō' | 'ó' | 'ǒ' | 'ò' | 'Ō' | 'Ó' | 'Ǒ' | 'Ò' => Some('o'),
                'ū' | 'ú' | 'ǔ' | 'ù' | 'Ū' | 'Ú' | 'Ǔ' | 'Ù' => Some('u'),
                'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ü' | 'Ǖ' | 'Ǘ' | 'Ǚ' | 'Ǜ' | 'Ü' => Some('v'),
                'ń' | 'ň' | 'ǹ' | 'Ń' | 'Ň' | 'Ǹ' => Some('n'),
                'ḿ' | 'Ḿ' => Some('m'),
                c if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
                _ => None,
            };
            if let Some(c) = mapped {
                syl.push(c);
            }
        }
        if !syl.is_empty() {
            // Normalize j/q/x/y + v -> u (e.g. "jǜ" -> "jv" -> "ju", "nǚ" -> "nv", "lǜ" -> "lv")
            if matches!(syl.as_bytes().first(), Some(b'j' | b'q' | b'x' | b'y')) && syl.contains('v')
            {
                syl = syl.replace('v', "u");
            }
            out.push(syl);
        }
    }
    out.join("'")
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_string()
}
