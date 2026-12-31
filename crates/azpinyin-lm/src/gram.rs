use std::io;
use std::path::Path;

use crate::mmap::MmapFile;

const GRAM_MAGIC_PREFIX: &[u8] = b"Rime::Grammar/";
const VALUE_SCALE: f64 = 10_000.0;
const MAX_ENCODED_UNICODE: usize = 8;

#[derive(Debug)]
enum GramBacking {
    Owned(Vec<u32>),
    Mmap {
        mmap: MmapFile,
        byte_offset: usize,
        unit_count: usize,
    },
}

impl GramBacking {
    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::Mmap { unit_count, .. } => *unit_count,
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    fn get(&self, idx: usize) -> Option<u32> {
        match self {
            Self::Owned(v) => v.get(idx).copied(),
            Self::Mmap {
                mmap,
                byte_offset,
                unit_count,
            } => {
                if idx >= *unit_count {
                    return None;
                }
                let off = byte_offset + idx * 4;
                let bytes = mmap.as_bytes();
                Some(u32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]))
            }
        }
    }
}

/// Native pure-Rust zero-copy mmap reader for Rime Octagram / Wanxiang `.gram` N-gram models
/// (`Rime::Grammar/1.0` + `darts-clone` Double-Array Trie).
#[derive(Debug)]
pub struct GramModel {
    array: GramBacking,
    pub collocation_max_length: usize,
    pub collocation_min_length: usize,
    pub collocation_penalty: f64,
    pub non_collocation_penalty: f64,
    pub weak_collocation_penalty: f64,
    pub rear_penalty: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct GramMatch {
    pub value: i32,
    pub length: usize,
}

fn parse_gram_header(bytes: &[u8]) -> io::Result<(usize, usize)> {
    if bytes.len() < 44 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "gram file too small for metadata header",
        ));
    }
    if !bytes[..32].starts_with(GRAM_MAGIC_PREFIX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Rime::Grammar/ header",
        ));
    }

    let da_size = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
    let rel_offset = i32::from_le_bytes(bytes[40..44].try_into().unwrap());
    if rel_offset <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid double_array OffsetPtr: {rel_offset}"),
        ));
    }
    let array_byte_offset = (40isize + rel_offset as isize) as usize;
    let array_byte_len = da_size
        .checked_mul(4)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "double_array_size overflow"))?;

    if array_byte_offset + array_byte_len > bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "gram file truncated: need {} bytes at offset {}, file has {}",
                array_byte_len,
                array_byte_offset,
                bytes.len()
            ),
        ));
    }
    Ok((array_byte_offset, da_size))
}

impl GramModel {
    /// Zero-copy read-only mmap load (~0 MB private RAM, < 1 ms startup).
    pub fn load(path: &Path) -> io::Result<Self> {
        let mmap = MmapFile::open(path)?;
        let (byte_offset, unit_count) = parse_gram_header(mmap.as_bytes())?;
        Ok(Self {
            array: GramBacking::Mmap {
                mmap,
                byte_offset,
                unit_count,
            },
            // Official Wanxiang LTS / Rime Octagram calibrated grammar parameters
            // (from `wanxiang.schema.yaml`): collocation_penalty=-14 vs non_collocation_penalty=-6
            // filters out weak/coincidental N-gram matches (scale_value <= 8.0) while preserving
            // strong multi-word collocations up to 6 characters.
            collocation_max_length: 6,
            collocation_min_length: 2,
            collocation_penalty: -14.0,
            non_collocation_penalty: -6.0,
            weak_collocation_penalty: -100.0,
            rear_penalty: -18.0,
        })
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let (array_byte_offset, da_size) = parse_gram_header(bytes)?;
        let array_byte_len = da_size * 4;
        let mut array = Vec::with_capacity(da_size);
        for chunk in bytes[array_byte_offset..array_byte_offset + array_byte_len].chunks_exact(4) {
            array.push(u32::from_le_bytes(chunk.try_into().unwrap()));
        }

        Ok(Self {
            array: GramBacking::Owned(array),
            collocation_max_length: 6,
            collocation_min_length: 2,
            collocation_penalty: -14.0,
            non_collocation_penalty: -6.0,
            weak_collocation_penalty: -100.0,
            rear_penalty: -18.0,
        })
    }

    pub fn unit_count(&self) -> usize {
        self.array.len()
    }

    /// Query Octagram transition log-score for `context` followed by `word`.
    /// Returns a score in roughly `[non_collocation_penalty, +8.0]` (higher = stronger collocation).
    pub fn query_raw(&self, context: &str, word: &str, is_rear: bool) -> f64 {
        if context.is_empty() || word.is_empty() || self.array.is_empty() {
            return self.non_collocation_penalty;
        }

        let mut result = self.non_collocation_penalty;
        let max_n = MAX_ENCODED_UNICODE.min(self.collocation_max_length.saturating_sub(1));

        let ctx_tail = last_n_chars(context, max_n);
        let mut ctx_char_len = ctx_tail.chars().count();
        let ctx_encoded = encode_grammar(ctx_tail);

        let word_head = first_n_chars(word, max_n);
        let word_head_chars = word_head.chars().count();
        let word_encoded = encode_grammar(word_head);

        let mut ctx_slice = ctx_encoded.as_slice();
        let mut matches = [GramMatch { value: 0, length: 0 }; 8];

        while ctx_char_len > 0 && !ctx_slice.is_empty() {
            let count = self.lookup_bytes(ctx_slice, &word_encoded, &mut matches);
            for m in &matches[..count] {
                let match_chars = encoded_unicode_len(&word_encoded[..m.length]);
                let collocation_len = ctx_char_len + match_chars;
                let whole_match = ctx_slice.len() == ctx_encoded.len() && m.length == word_encoded.len();
                let penalty = if collocation_len >= self.collocation_min_length || whole_match {
                    self.collocation_penalty
                } else {
                    self.weak_collocation_penalty
                };
                let val = scale_value(m.value) + penalty;
                if val > result {
                    result = val;
                }
            }
            ctx_char_len -= 1;
            ctx_slice = advance_encoded(ctx_slice);
        }

        if is_rear && word_head_chars == word.chars().count() {
            let rear_count = self.lookup_bytes(&word_encoded, b"$", &mut matches);
            if rear_count > 0 {
                let val = scale_value(matches[0].value) + self.rear_penalty;
                if val > result {
                    result = val;
                }
            }
        }

        result
    }

    /// Minimum transition score emitted for non-collocations in base-10 log space.
    /// Exact conversion of Wanxiang Octagram's `non_collocation_penalty` (`-6.0` nats / `ln(10)` ≈ `-2.61` log10),
    /// matching `Lexicon::freq_to_weight`'s `log10` probability scale.
    #[inline]
    pub fn non_collocation_score(&self) -> f32 {
        (self.non_collocation_penalty / std::f64::consts::LN_10) as f32
    }

    /// True Rime Octagram transition log10-score (`query_raw / ln(10)`) for `azpinyin-core`'s
    /// Beam Viterbi decoder (matching `librime`'s `Grammar::Evaluate` in base-10 log space).
    /// - Non-collocations (and weak coincidences with `scale_value <= 8.0`) pay `-6.0 / ln(10) ≈ -2.61` log10.
    /// - Strong collocations rise smoothly up to `+0.65` log10 (strictly less than
    ///   `|min_single_char_weight| = 1.5`, so splitting a real word into single chars never gains net score).
    pub fn transition_score(&self, context: &str, word: &str, is_rear: bool) -> f32 {
        let floor = self.non_collocation_score();
        let raw = self.query_raw(context, word, is_rear);
        if raw <= self.non_collocation_penalty + 1e-6 {
            floor
        } else {
            ((raw / std::f64::consts::LN_10) as f32).clamp(floor, 0.65)
        }
    }

    pub fn lookup_bytes(
        &self,
        context_enc: &[u8],
        word_enc: &[u8],
        out: &mut [GramMatch; 8],
    ) -> usize {
        let Some(node_pos) = self.traverse(0, context_enc) else {
            return 0;
        };
        self.common_prefix_search(node_pos, word_enc, out)
    }

    fn traverse(&self, mut node_pos: usize, key: &[u8]) -> Option<usize> {
        let mut unit = self.array.get(node_pos)?;
        for &b in key {
            if b == 0 {
                break;
            }
            let next_pos = node_pos ^ da_offset(unit) ^ (b as usize);
            unit = self.array.get(next_pos)?;
            if da_label(unit) != b as u32 {
                return None;
            }
            node_pos = next_pos;
        }
        Some(node_pos)
    }

    fn common_prefix_search(
        &self,
        start_pos: usize,
        key: &[u8],
        out: &mut [GramMatch; 8],
    ) -> usize {
        let mut num_results = 0usize;
        let mut id = start_pos;
        let Some(first_unit) = self.array.get(id) else {
            return 0;
        };
        let mut unit = first_unit;

        for (i, &b) in key.iter().enumerate() {
            if b == 0 {
                break;
            }
            id ^= da_offset(unit) ^ (b as usize);
            let Some(next_unit) = self.array.get(id) else {
                break;
            };
            unit = next_unit;
            if da_label(unit) != b as u32 {
                break;
            }
            if da_has_leaf(unit) {
                let leaf_idx = id ^ da_offset(unit);
                if let Some(leaf_unit) = self.array.get(leaf_idx) {
                    if num_results < out.len() {
                        out[num_results] = GramMatch {
                            value: da_value(leaf_unit),
                            length: i + 1,
                        };
                        num_results += 1;
                    }
                }
            }
        }
        num_results
    }
}

#[inline]
fn da_has_leaf(unit: u32) -> bool {
    ((unit >> 8) & 1) != 0
}

#[inline]
fn da_value(unit: u32) -> i32 {
    (unit & 0x7FFF_FFFF) as i32
}

#[inline]
fn da_label(unit: u32) -> u32 {
    unit & 0x8000_00FF
}

#[inline]
fn da_offset(unit: u32) -> usize {
    ((unit >> 10) << ((unit & 0x200) >> 6)) as usize
}

#[inline]
fn scale_value(v: i32) -> f64 {
    if v >= 0 {
        (v as f64) / VALUE_SCALE
    } else {
        -1.0
    }
}

/// Exact port of `rime::grammar::encode` from `librime-octagram/src/gram_encoding.cc`.
pub fn encode_grammar(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let mut u = ch as u32;
        if u < 0x80 {
            if u == 0 {
                out.push(0xE0);
            } else {
                out.push(u as u8);
            }
        } else if (0x4000..0xA000).contains(&u) {
            if (u & 0xFF) == 0 {
                out.push(0xE1);
                out.push(((u >> 8) + 0x40) as u8);
            } else {
                out.push(((u >> 8) + 0x40) as u8);
                out.push((u & 0xFF) as u8);
            }
        } else {
            let mut bits = 32;
            while bits > 0 && (u & 0xFE00_0000) == 0 {
                bits -= 7;
                u <<= 7;
            }
            let mut bytes_to_encode = (bits + 6) / 7;
            out.push(0xE0 | (bytes_to_encode as u8));
            while bytes_to_encode > 0 {
                bytes_to_encode -= 1;
                out.push((((u >> 25) & 0x7F) | 0x80) as u8);
                u <<= 7;
            }
        }
    }
    out
}

fn advance_encoded(s: &[u8]) -> &[u8] {
    let Some(&first) = s.first() else {
        return s;
    };
    let step = if (first & 0x80) == 0 {
        1
    } else if (first & 0xF0) == 0xE0 {
        ((first & 0x0F) as usize) + 1
    } else {
        2
    };
    s.get(step..).unwrap_or(&[])
}

fn encoded_unicode_len(mut s: &[u8]) -> usize {
    let mut count = 0;
    while !s.is_empty() {
        s = advance_encoded(s);
        count += 1;
    }
    count
}

fn last_n_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    let total = s.chars().count();
    if total <= n {
        return s;
    }
    let skip = total - n;
    let byte_idx = s
        .char_indices()
        .nth(skip)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len());
    &s[byte_idx..]
}

fn first_n_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match s.char_indices().nth(n) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_cjk_and_ascii_compactly() {
        let enc = encode_grammar("中国");
        // Both chars are in 0x4000..0xA000 -> 2 bytes each
        assert_eq!(enc.len(), 4);
        assert_eq!(encoded_unicode_len(&enc), 2);

        let enc2 = encode_grammar("a$");
        assert_eq!(enc2, b"a$");
        assert_eq!(encoded_unicode_len(&enc2), 2);
    }
}
