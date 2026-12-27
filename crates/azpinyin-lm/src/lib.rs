pub mod dict;
pub mod gram;
pub mod importer;
pub mod mmap;
pub mod seed;
pub mod user_dict;

pub use dict::{Lexicon, PostingSlice, WordEntry, WordRef};
pub use gram::GramModel;
pub use user_dict::{UserDict, UserEntry};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seed::build_seed_lexicon;

    #[test]
    fn azdict_binary_roundtrip() {
        let lex = build_seed_lexicon();
        let path = std::env::temp_dir().join("azpinyin_test_roundtrip.azdict");
        lex.save_binary(&path).expect("save binary");
        let loaded = Lexicon::load_binary(&path).expect("load binary");
        let _ = std::fs::remove_file(&path);

        assert_eq!(lex.word_count(), loaded.word_count());
        assert_eq!(lex.bigram_count(), loaded.bigram_count());
        assert!(!loaded.lookup_pinyin("shu'ru'fa").is_empty());
        assert!(!loaded.lookup_first_letters("zgrm").is_empty());
        assert_eq!(
            loaded.lookup_english_exact("rust").map(|e| e.text),
            Some("Rust")
        );
    }

    #[test]
    fn user_dict_tsv_roundtrip() {
        let mut ud = UserDict::new();
        ud.record_commit("阿兹拼音", "a'zi'pin'yin", Some("我们"), 1_700_000_000);
        ud.delete_phrase("ce'shi", "误造词");
        let path = std::env::temp_dir().join("azpinyin_test_userdict.tsv");
        ud.save_tsv(&path).expect("save tsv");
        let loaded = UserDict::load_tsv(&path).expect("load tsv");
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.lookup("a'zi'pin'yin").len(), 1);
        assert_eq!(loaded.lookup("a'zi'pin'yin")[0].text, "阿兹拼音");
        assert!(loaded.bigram_bonus("我们", "阿兹拼音") > 0.0);
        assert!(loaded.is_deleted("ce'shi", "误造词"));
    }

    #[test]
    fn user_dict_rejects_and_sanitizes_corrupted_mixed_en_entries() {
        let mut ud = UserDict::new();
        ud.record_commit("哦 paw", "o", Some("OPasDJ 佛啊 JSdo"), 1_700_000_000);
        ud.record_commit("用 Rust 写", "yong'xie", None, 1_700_000_000);
        ud.record_commit("安装包", "an'zhuang'bao", Some("下载"), 1_700_000_000);
        assert!(ud.lookup("o").is_empty());
        assert!(ud.lookup("yong'xie").is_empty());
        assert_eq!(ud.lookup("an'zhuang'bao").len(), 1);
        assert_eq!(ud.bigram_bonus("OPasDJ 佛啊 JSdo", "哦 paw"), 0.0);
        assert!(ud.bigram_bonus("下载", "安装包") > 0.0);

        let path = std::env::temp_dir().join("azpinyin_test_sanitize_userdict.tsv");
        std::fs::write(
            &path,
            "# azpinyin user dict v1\nP\t哦 paw\to\t3\t1700000000\nP\t安装包\tan'zhuang'bao\t2\t1700000000\nB\tOPasDJ 佛啊 JSdo\t哦 paw\t1\nB\t下载\t安装包\t2\n",
        )
        .expect("write dirty tsv");
        let loaded = UserDict::load_tsv(&path).expect("load sanitized");
        assert!(loaded.lookup("o").is_empty());
        assert_eq!(loaded.lookup("an'zhuang'bao").len(), 1);
        assert_eq!(loaded.bigram_bonus("OPasDJ 佛啊 JSdo", "哦 paw"), 0.0);
        assert!(loaded.bigram_bonus("下载", "安装包") > 0.0);
        let rewritten = std::fs::read_to_string(&path).expect("read rewritten");
        assert!(!rewritten.contains("paw"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sogou_scel_binary_parser_imports_words() {
        // Construct a minimal valid Sogou .scel binary image in memory
        let mut buf = vec![0u8; 0x2628];
        buf[0..4].copy_from_slice(&[0x40, 0x15, 0x00, 0x00]);
        // Pinyin table at 0x1540 + 4: idx 0 = "ce", idx 1 = "shi"
        let mut p = 0x1540 + 4;
        for (idx, syl) in [(0u16, "ce"), (1u16, "shi")] {
            let u16s: Vec<u16> = syl.encode_utf16().collect();
            let byte_len = (u16s.len() * 2) as u16;
            buf[p..p + 2].copy_from_slice(&idx.to_le_bytes());
            buf[p + 2..p + 4].copy_from_slice(&byte_len.to_le_bytes());
            p += 4;
            for u in u16s {
                buf[p..p + 2].copy_from_slice(&u.to_le_bytes());
                p += 2;
            }
        }
        // Word block at 0x2628: same=1, py_indices=[0, 1] -> "测试"
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&4u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        let word_u16: Vec<u16> = "测试".encode_utf16().collect();
        buf.extend_from_slice(&((word_u16.len() * 2) as u16).to_le_bytes());
        for u in word_u16 {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        buf.extend_from_slice(&10u16.to_le_bytes()); // ext_len = 10
        buf.extend_from_slice(&250u16.to_le_bytes()); // freq = 250
        buf.extend_from_slice(&[0u8; 8]);

        let mut lex = Lexicon::new();
        let st = crate::importer::import_sogou_scel_bytes(&mut lex, &buf).expect("parse scel");
        assert_eq!(st.words_added, 1);
        lex.finalize();
        let ids = lex.lookup_pinyin("ce'shi");
        assert_eq!(ids.len(), 1);
        assert_eq!(lex.word(ids.get(0).unwrap()).text, "测试");
    }
}

