use crate::decoder::Candidate;

/// Zero-overhead pluggable second-stage reranker interface (designed for future optional
/// local neural rerankers such as INT8 ONNX / Candle models like Zhiyi / Hanzhang).
///
/// The first stage (`Lexicon` mmap + `.gram` N-gram) always runs synchronously in <1 ms.
/// A `Reranker` receives the surrounding text before the caret, the raw pinyin input,
/// and the top-K recalled candidates to adjust their order without coupling core decoding to any ML runtime.
pub trait Reranker: Send + Sync {
    /// Human-readable identifier (e.g. `"noop"`, `"onnx-int8"`).
    fn name(&self) -> &str;

    /// Rerank `candidates` in place given the UTF-8 text immediately preceding the caret.
    /// Implementations should only modify the leading top-K slice and return quickly.
    fn rerank(&self, prev_context: &str, raw_input: &str, candidates: &mut [Candidate]);
}

/// Default zero-cost pass-through reranker (0 MB RAM, 0 CPU overhead).
#[derive(Debug, Default)]
pub struct NoopReranker;

impl Reranker for NoopReranker {
    fn name(&self) -> &str {
        "noop"
    }

    #[inline]
    fn rerank(&self, _prev_context: &str, _raw_input: &str, _candidates: &mut [Candidate]) {}
}
