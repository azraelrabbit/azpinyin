use std::collections::HashSet;
use std::sync::OnceLock;

/// Complete table of valid Mandarin full-pinyin syllables (using `v` for `ü` where needed).
const VALID_SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hm", "hng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lun", "luo", "lv", "lve", "lvan",
    "m", "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "n", "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

fn syllable_set() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| VALID_SYLLABLES.iter().copied().collect())
}

/// Normalize user-typed syllable aliases (e.g. `nue` -> `nve`, `lue` -> `lve`, `jv` -> `ju`).
pub fn normalize_syllable(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "nue" => "nve".to_string(),
        "lue" => "lve".to_string(),
        "jv" => "ju".to_string(),
        "jve" => "jue".to_string(),
        "jvan" => "juan".to_string(),
        "jvn" => "jun".to_string(),
        "qv" => "qu".to_string(),
        "qve" => "que".to_string(),
        "qvan" => "quan".to_string(),
        "qvn" => "qun".to_string(),
        "xv" => "xu".to_string(),
        "xve" => "xue".to_string(),
        "xvan" => "xuan".to_string(),
        "xvn" => "xun".to_string(),
        "yv" => "yu".to_string(),
        "yve" => "yue".to_string(),
        "yvan" => "yuan".to_string(),
        "yvn" => "yun".to_string(),
        _ => lower,
    }
}

pub fn is_valid_syllable(raw: &str) -> bool {
    let norm = normalize_syllable(raw);
    syllable_set().contains(norm.as_str())
}

/// Rare nasal interjection syllables that should only be treated as full syllables
/// when standalone or explicitly delimited by `'`, never carved out mid-word (e.g. `n` in `yuansheng`).
pub fn is_standalone_only_syllable(raw: &str) -> bool {
    matches!(raw, "m" | "n" | "ng" | "hm" | "hng")
}

/// Returns `true` if `raw` can be completely segmented into valid full Mandarin pinyin syllables
/// (e.g. `"women"` -> `wo + men`, `"she"` -> `she`, `"long"` -> `long`, `"ai"` -> `ai`),
/// and `false` for unmistakably English words (`"rust"`, `"vscode"`, `"bug"`, `"github"`, `"gpui"`).
pub fn can_be_pure_pinyin(raw: &str) -> bool {
    let s = raw.to_ascii_lowercase();
    let n = s.len();
    if n == 0 || !s.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if is_standalone_only_syllable(&s) {
        return false;
    }
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for i in 0..n {
        if !dp[i] {
            continue;
        }
        let max_end = (i + 6).min(n);
        for j in (i + 1)..=max_end {
            let sub = &s[i..j];
            if !is_standalone_only_syllable(sub) && is_valid_syllable(sub) {
                dp[j] = true;
            }
        }
    }
    dp[n]
}

pub fn is_valid_initial(s: &str) -> bool {
    matches!(
        s,
        "b" | "p" | "m" | "f"
            | "d" | "t" | "n" | "l"
            | "g" | "k" | "h"
            | "j" | "q" | "x"
            | "zh" | "ch" | "sh" | "r"
            | "z" | "c" | "s"
            | "y" | "w"
    )
}

/// Split a valid syllable into `(initial, final)`. Zero-initial syllables return `("", syl)`.
pub fn split_initial_final(syl: &str) -> (&str, &str) {
    if syl.starts_with("zh") || syl.starts_with("ch") || syl.starts_with("sh") {
        (&syl[..2], &syl[2..])
    } else if let Some(first) = syl.get(..1) {
        if is_valid_initial(first) && syl.len() > 1 {
            (first, &syl[1..])
        } else {
            ("", syl)
        }
    } else {
        ("", "")
    }
}

/// Input scheme selector. FullPinyin is primary; Shuangpin is cleanly extensible via mapping tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputScheme {
    FullPinyin,
    // Reserved for optional future table-driven schemes (e.g., Xiaohe, Microsoft, Ziranma)
}

impl Default for InputScheme {
    fn default() -> Self {
        Self::FullPinyin
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FuzzyConfig {
    pub z_zh: bool,
    pub c_ch: bool,
    pub s_sh: bool,
    pub l_n: bool,
    pub f_h: bool,
    pub r_l: bool,
    pub an_ang: bool,
    pub en_eng: bool,
    pub in_ing: bool,
    pub ian_iang: bool,
    pub uan_uang: bool,
    /// Log-score penalty per fuzzy transformation (negative, e.g. -0.85).
    pub penalty_per_hop: f32,
}

impl Default for FuzzyConfig {
    fn default() -> Self {
        Self::none()
    }
}

impl FuzzyConfig {
    pub fn none() -> Self {
        Self {
            z_zh: false,
            c_ch: false,
            s_sh: false,
            l_n: false,
            f_h: false,
            r_l: false,
            an_ang: false,
            en_eng: false,
            in_ing: false,
            ian_iang: false,
            uan_uang: false,
            penalty_per_hop: -0.85,
        }
    }

    /// Common Chinese fuzzy pinyin preset (flat/retroflex + front/back nasals + l/n).
    pub fn common() -> Self {
        Self {
            z_zh: true,
            c_ch: true,
            s_sh: true,
            l_n: true,
            f_h: false,
            r_l: false,
            an_ang: true,
            en_eng: true,
            in_ing: true,
            ian_iang: true,
            uan_uang: true,
            penalty_per_hop: -0.85,
        }
    }

    pub fn is_any_enabled(&self) -> bool {
        self.z_zh
            || self.c_ch
            || self.s_sh
            || self.l_n
            || self.f_h
            || self.r_l
            || self.an_ang
            || self.en_eng
            || self.in_ing
            || self.ian_iang
            || self.uan_uang
    }

    /// Expand a valid normalized syllable into `(candidate_syllable, penalty)` pairs.
    /// The exact syllable is always first with penalty `0.0`.
    pub fn expand_syllable(&self, norm_syl: &str) -> Vec<(String, f32)> {
        let mut results = vec![(norm_syl.to_string(), 0.0)];
        if !self.is_any_enabled() {
            return results;
        }

        let (init, fin) = split_initial_final(norm_syl);
        let mut init_opts: Vec<(&str, u8)> = vec![(init, 0)];
        if self.z_zh {
            match init {
                "z" => init_opts.push(("zh", 1)),
                "zh" => init_opts.push(("z", 1)),
                _ => {}
            }
        }
        if self.c_ch {
            match init {
                "c" => init_opts.push(("ch", 1)),
                "ch" => init_opts.push(("c", 1)),
                _ => {}
            }
        }
        if self.s_sh {
            match init {
                "s" => init_opts.push(("sh", 1)),
                "sh" => init_opts.push(("s", 1)),
                _ => {}
            }
        }
        if self.l_n {
            match init {
                "l" => init_opts.push(("n", 1)),
                "n" => init_opts.push(("l", 1)),
                _ => {}
            }
        }
        if self.f_h {
            match init {
                "f" => init_opts.push(("h", 1)),
                "h" => init_opts.push(("f", 1)),
                _ => {}
            }
        }
        if self.r_l {
            match init {
                "r" => init_opts.push(("l", 1)),
                "l" => init_opts.push(("r", 1)),
                _ => {}
            }
        }

        let mut fin_opts: Vec<(&str, u8)> = vec![(fin, 0)];
        if self.an_ang {
            match fin {
                "an" => fin_opts.push(("ang", 1)),
                "ang" => fin_opts.push(("an", 1)),
                _ => {}
            }
        }
        if self.en_eng {
            match fin {
                "en" => fin_opts.push(("eng", 1)),
                "eng" => fin_opts.push(("en", 1)),
                _ => {}
            }
        }
        if self.in_ing {
            match fin {
                "in" => fin_opts.push(("ing", 1)),
                "ing" => fin_opts.push(("in", 1)),
                _ => {}
            }
        }
        if self.ian_iang {
            match fin {
                "ian" => fin_opts.push(("iang", 1)),
                "iang" => fin_opts.push(("ian", 1)),
                _ => {}
            }
        }
        if self.uan_uang {
            match fin {
                "uan" => fin_opts.push(("uang", 1)),
                "uang" => fin_opts.push(("uan", 1)),
                _ => {}
            }
        }

        let valid = syllable_set();
        for &(i_str, i_hops) in &init_opts {
            for &(f_str, f_hops) in &fin_opts {
                let hops = i_hops + f_hops;
                if hops == 0 {
                    continue;
                }
                let candidate = format!("{i_str}{f_str}");
                if valid.contains(candidate.as_str())
                    && !results.iter().any(|(s, _)| s == &candidate)
                {
                    results.push((candidate, self.penalty_per_hop * (hops as f32)));
                }
            }
        }

        results
    }

    /// Expand a jianpin initial (e.g. "z" -> ["z", "zh"] if z_zh enabled).
    pub fn expand_initial(&self, initial: &str) -> Vec<(&'static str, f32)> {
        let mut out = Vec::new();
        let static_init = match initial {
            "b" => "b",
            "p" => "p",
            "m" => "m",
            "f" => "f",
            "d" => "d",
            "t" => "t",
            "n" => "n",
            "l" => "l",
            "g" => "g",
            "k" => "k",
            "h" => "h",
            "j" => "j",
            "q" => "q",
            "x" => "x",
            "zh" => "zh",
            "ch" => "ch",
            "sh" => "sh",
            "r" => "r",
            "z" => "z",
            "c" => "c",
            "s" => "s",
            "y" => "y",
            "w" => "w",
            _ => return out,
        };
        out.push((static_init, 0.0));
        if self.z_zh {
            if static_init == "z" {
                out.push(("zh", self.penalty_per_hop));
            } else if static_init == "zh" {
                out.push(("z", self.penalty_per_hop));
            }
        }
        if self.c_ch {
            if static_init == "c" {
                out.push(("ch", self.penalty_per_hop));
            } else if static_init == "ch" {
                out.push(("c", self.penalty_per_hop));
            }
        }
        if self.s_sh {
            if static_init == "s" {
                out.push(("sh", self.penalty_per_hop));
            } else if static_init == "sh" {
                out.push(("s", self.penalty_per_hop));
            }
        }
        if self.l_n {
            if static_init == "l" {
                out.push(("n", self.penalty_per_hop));
            } else if static_init == "n" {
                out.push(("l", self.penalty_per_hop));
            }
        }
        if self.f_h {
            if static_init == "f" {
                out.push(("h", self.penalty_per_hop));
            } else if static_init == "h" {
                out.push(("f", self.penalty_per_hop));
            }
        }
        if self.r_l {
            if static_init == "r" {
                out.push(("l", self.penalty_per_hop));
            } else if static_init == "l" {
                out.push(("r", self.penalty_per_hop));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_standard_and_v_aliases() {
        assert!(is_valid_syllable("zhong"));
        assert!(is_valid_syllable("xian"));
        assert!(is_valid_syllable("lv"));
        assert!(is_valid_syllable("lve"));
        assert!(is_valid_syllable("nue"));
        assert_eq!(normalize_syllable("nue"), "nve");
        assert_eq!(normalize_syllable("jv"), "ju");
        assert!(!is_valid_syllable("zz"));
        assert!(!is_valid_syllable("rust"));
    }

    #[test]
    fn expands_fuzzy_syllables() {
        let cfg = FuzzyConfig::common();
        let ex = cfg.expand_syllable("zong");
        assert!(ex.iter().any(|(s, p)| s == "zong" && *p == 0.0));
        assert!(ex.iter().any(|(s, p)| s == "zhong" && *p < 0.0));

        let ex2 = cfg.expand_syllable("nan");
        assert!(ex2.iter().any(|(s, _)| s == "lan"));
        assert!(ex2.iter().any(|(s, _)| s == "nang"));
        assert!(ex2.iter().any(|(s, _)| s == "lang"));
    }
}
