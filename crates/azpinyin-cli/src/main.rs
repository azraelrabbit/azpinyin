use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use azpinyin_core::{
    DateTimeInfo, Engine, FuzzyConfig, KeyCode, KeyEvent, LanguageMode, Modifiers, PunctuationMode,
};
use azpinyin_lm::seed::build_seed_lexicon;
use azpinyin_lm::{GramModel, Lexicon, UserDict};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut dict_path: Option<PathBuf> = None;
    let mut gram_path: Option<PathBuf> = None;
    let mut user_dict_path: Option<PathBuf> = None;
    let mut run_bench = false;
    let mut run_real_bench = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dict" if i + 1 < args.len() => {
                i += 1;
                dict_path = Some(PathBuf::from(&args[i]));
            }
            "--gram" if i + 1 < args.len() => {
                i += 1;
                gram_path = Some(PathBuf::from(&args[i]));
            }
            "--user-dict" if i + 1 < args.len() => {
                i += 1;
                user_dict_path = Some(PathBuf::from(&args[i]));
            }
            "--bench" => run_bench = true,
            "--real-bench" => run_real_bench = true,
            _ => {}
        }
        i += 1;
    }

    let lex = match dict_path {
        Some(p) => {
            let t0 = Instant::now();
            let loaded = Lexicon::load_binary(&p).expect("failed to load .azdict");
            println!(
                "Loaded {} ({} words, {} bigrams) in {:.2} ms",
                p.display(),
                loaded.word_count(),
                loaded.bigram_count(),
                t0.elapsed().as_secs_f64() * 1000.0
            );
            loaded
        }
        None => build_seed_lexicon(),
    };

    let gram = gram_path.map(|p| {
        let t0 = Instant::now();
        let gm = GramModel::load(&p).expect("failed to load .gram");
        println!(
            "Loaded {} ({} DA units) in {:.2} ms",
            p.display(),
            gm.unit_count(),
            t0.elapsed().as_secs_f64() * 1000.0
        );
        gm
    });

    let user_dict = match user_dict_path {
        Some(p) => {
            let ud = UserDict::load_tsv(&p).expect("failed to load user_dict.tsv");
            println!(
                "Loaded user_dict {} ({} phrases)",
                p.display(),
                ud.list_entries().len()
            );
            ud
        }
        None => UserDict::new(),
    };

    if run_real_bench {
        run_real_world_benchmarks(lex, gram, user_dict);
        return;
    }
    if run_bench {
        run_benchmarks(lex, gram);
        return;
    }

    run_repl(lex, gram, user_dict);
}

fn run_benchmarks(lex: Lexicon, gram: Option<GramModel>) {
    let mut engine = Engine::with_gram(lex, gram, UserDict::new());
    engine.on_focus_change("notepad.exe", 1);
    engine.now_override = Some(DateTimeInfo {
        year: 2026,
        month: 12,
        day: 26,
        hour: 23,
        minute: 5,
        second: 0,
        weekday: 6,
    });

    let cases: &[(&str, &str, &str, bool)] = &[
        ("整句-日常", "jintiantianqihenhao", "今天天气很好", false),
        ("整句-自研", "womenzijikaifayigeshurufa", "我们自己开发一个输入法", false),
        ("整句-痛点", "qiehuanchuangkouzidongqiehuan", "切换窗口自动切换", false),
        ("整句-快捷键", "zidingyikuaijiejian", "自定义快捷键", false),
        ("歧义-撇号", "xi'an", "西安", false),
        ("歧义-语境1", "quxian", "去西安", false),
        ("歧义-语境2", "woxianquchifan", "我先去吃饭", false),
        ("简拼-纯简", "nh", "你好", false),
        ("简拼-四字", "zgrm", "中国人民", false),
        ("简拼-全简混1", "wmen", "我们", false),
        ("简拼-全简混2", "zhguo", "中国", false),
        ("混输-Rust", "yongrustxieyigeshurufa", "用 Rust 写一个输入法", false),
        ("混输-VSCode", "dakaivscode", "打开 VSCode", false),
        ("混输-bug", "xiufubug", "修复 bug", false),
        ("模糊音-z/zh", "zongguo", "中国", true),
        ("模糊音-l/n", "nanse", "蓝色", true),
        ("V模式-数字", "v1234.56", "一千二百三十四点五六", false),
        ("V模式-算式", "v(12+34)*5", "230", false),
        ("V模式-日期", "vrq", "2026年12月26日", false),
    ];

    println!("=== azpinyin Phase 1 准确率与延迟基准评测 ===");
    let mut passed = 0usize;
    let mut total_us = 0u128;

    for &(tag, input, expected, use_fuzzy) in cases {
        engine.clear_composition();
        engine.decoder_cfg.fuzzy = if use_fuzzy {
            FuzzyConfig::common()
        } else {
            FuzzyConfig::none()
        };

        let t0 = Instant::now();
        let snap = engine.type_ascii(input);
        let dt_us = t0.elapsed().as_micros();
        total_us += dt_us;

        let got = snap
            .page_candidates
            .first()
            .map(|c| c.text.as_str())
            .unwrap_or("<empty>");
        let ok = got == expected;
        if ok {
            passed += 1;
        }
        println!(
            "[{}] {:<12} {:<26} -> {:<18} (expect: {:<18}) {:>5} us",
            if ok { "PASS" } else { "FAIL" },
            tag,
            input,
            got,
            expected,
            dt_us
        );
    }

    let avg_us = total_us as f64 / cases.len() as f64;
    println!(
        "------------------------------------------------------------\nTop-1 命中率: {}/{} ({:.1}%) | 平均整串解码耗时: {:.1} us ({:.3} ms)",
        passed,
        cases.len(),
        passed as f64 * 100.0 / cases.len() as f64,
        avg_us,
        avg_us / 1000.0
    );

    if passed != cases.len() {
        std::process::exit(1);
    }
}

fn run_real_world_benchmarks(lex: Lexicon, gram: Option<GramModel>, user_dict: UserDict) {
    let mut engine = Engine::with_gram(lex, gram, user_dict);
    engine.on_focus_change("notepad.exe", 1);
    engine.now_override = Some(DateTimeInfo {
        year: 2026,
        month: 12,
        day: 26,
        hour: 23,
        minute: 5,
        second: 0,
        weekday: 6,
    });

    // 40 real-world Chinese, mixed CN/EN, disambiguation, jianpin, fuzzy, and V-mode test sentences
    let cases: &[(&str, &str, &str, bool)] = &[
        ("长句-日常", "jintianwanshangwomenyiqiquchihuoguoba", "今天晚上我们一起去吃火锅吧", false),
        ("长句-工作", "zhegexuqiuyijingkaifawanchengle", "这个需求已经开发完成了", false),
        ("长句-评价", "zhegeshurufazhendefeichanghaoyong", "这个输入法真的非常好用", false),
        ("长句-天气", "mingtiandetianqikenenghuixiayu", "明天的天气可能会下雨", false),
        ("长句-科技", "rengongzhinengzhengzaigaibianshijie", "人工智能正在改变世界", false),
        ("长句-架构", "womenxuyaoyigewendingdejiagou", "我们需要一个稳定的架构", false),
        ("长句-口语1", "nizhegeshuofayoudiandaoli", "你这个说法有点道理", false),
        ("长句-口语2", "woyijingxianghaole", "我已经想好了", false),
        ("长句-口语3", "nimenzaizhelidengwoyihui", "你们在这里等我一会", false),
        ("长句-口语4", "buxuyaozhemezuo", "不需要这么做", false),
        ("长句-口语5", "zhejianshiqingzhenshilingrenwuyu", "这件事情真是令人无语", false),
        ("长句-工作2", "qingbangwokanxiahetong", "请帮我看下合同", false),
        ("长句-工作3", "womenyidingyaobawozhegejihui", "我们一定要把握这个机会", false),
        ("长句-工作4", "dajiadouhenxihuanzhegechanpin", "大家都很喜欢这个产品", false),
        ("长句-编程", "zhegedaimaweishayunxingqilaizhememan", "这个代码为啥运行起来这么慢", false),
        ("长句-切换", "qiehuanchuangkouhoubuyaozidongqiehuizhongwen", "切换窗口后不要自动切回中文", false),
        ("长句-标点", "zhongwenzhuangtaixiamorenyingwenbiaodian", "中文状态下默认英文标点", false),
        ("同形-防误触1", "womenxianzaikaishi", "我们现在开始", false),
        ("同形-防误触2", "shehuizhuyi", "社会主义", false),
        ("同形-防误触3", "zhegefanganhenbucuo", "这个方案很不错", false),
        ("歧义-撇号", "xi'an", "西安", false),
        ("歧义-语境1", "quxianlvyou", "去西安旅游", false),
        ("歧义-语境2", "woxianquchifan", "我先去吃饭", false),
        ("歧义-词界", "pin'yin", "拼音", false),
        ("成语-日常", "yijuliangde", "一举两得", false),
        ("成语-常用", "shibangongbei", "事半功倍", false),
        ("简拼-纯简1", "nh", "你好", false),
        ("简拼-纯简2", "zgrm", "中国人民", false),
        ("简拼-纯简3", "srf", "输入法", false),
        ("简拼-全简1", "wmen", "我们", false),
        ("简拼-全简2", "zhguo", "中国", false),
        ("混输-Rust", "yongrustxieyigeshurufa", "用 Rust 写一个输入法", false),
        ("混输-VSCode", "dakaivscode", "打开 VSCode", false),
        ("混输-GitHub", "tijiaodaogithub", "提交到 GitHub", false),
        ("混输-bug", "xiufuzhegebug", "修复这个 bug", false),
        ("模糊音-z/zh", "zongguoren", "中国人", true),
        ("模糊音-l/n", "nanse", "蓝色", true),
        ("V模式-金额", "v1234.56", "一千二百三十四点五六", false),
        ("V模式-算式", "v(12+34)*5", "230", false),
        ("V模式-日期", "vrq", "2026年12月26日", false),
    ];

    println!("=== azpinyin 真实大词库 + N-gram 实战评测 ({} 条) ===", cases.len());
    let mut top1 = 0usize;
    let mut top3 = 0usize;
    let mut total_us = 0u128;
    let mut total_keys = 0usize;

    for &(tag, input, expected, use_fuzzy) in cases {
        engine.clear_composition();
        engine.decoder_cfg.fuzzy = if use_fuzzy {
            FuzzyConfig::common()
        } else {
            FuzzyConfig::none()
        };

        let t0 = Instant::now();
        let snap = engine.type_ascii(input);
        let dt_us = t0.elapsed().as_micros();
        total_us += dt_us;
        total_keys += input.len();

        let got1 = snap
            .page_candidates
            .first()
            .map(|c| c.text.as_str())
            .unwrap_or("<empty>");
        let in_top1 = got1 == expected;
        let in_top3 = snap
            .page_candidates
            .iter()
            .take(3)
            .any(|c| c.text == expected);
        if in_top1 {
            top1 += 1;
        }
        if in_top3 {
            top3 += 1;
        }
        let mark = if in_top1 {
            "TOP1"
        } else if in_top3 {
            "TOP3"
        } else {
            "MISS"
        };
        println!(
            "[{mark}] {:<12} {:<38} -> {:<18} (expect: {:<18}) {:>6} us",
            tag, input, got1, expected, dt_us
        );
    }

    let avg_key_us = total_us as f64 / total_keys.max(1) as f64;
    println!(
        "--------------------------------------------------------------------------------\nTop-1: {}/{} ({:.1}%) | Top-3: {}/{} ({:.1}%) | 平均单键延迟: {:.1} us ({:.3} ms)",
        top1,
        cases.len(),
        top1 as f64 * 100.0 / cases.len() as f64,
        top3,
        cases.len(),
        top3 as f64 * 100.0 / cases.len() as f64,
        avg_key_us,
        avg_key_us / 1000.0
    );
}

fn run_repl(lex: Lexicon, gram: Option<GramModel>, user_dict: UserDict) {
    let mut engine = Engine::with_gram(lex, gram, user_dict);
    engine.on_focus_change("notepad.exe", 1);

    println!("azpinyin Phase 1 交互测试台");
    println!("输入拼音/简拼/中英混输/v模式直接查看候选；支持命令：");
    println!("  /fuzzy on|off     开关常用模糊音");
    println!("  /space on|off     开关中英混输自动空格");
    println!("  /punct            模拟 Ctrl+. 切换中/英标点");
    println!("  /lang             模拟轻按 Shift 切换中/英文");
    println!("  /focus <app> <id> 模拟切换窗口（验证状态记忆）");
    println!("  /quit             退出");

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    loop {
        let st = engine.state_mgr.current();
        let lang_str = match st.language {
            LanguageMode::Chinese => "中",
            LanguageMode::English => "英",
        };
        let punct_str = match st.punctuation {
            PunctuationMode::English => "En标点",
            PunctuationMode::Chinese => "中标点",
        };
        print!(
            "\n[{}:{} | {} | {}] > ",
            engine.state_mgr.active_app(),
            engine.state_mgr.active_window(),
            lang_str,
            punct_str
        );
        let _ = stdout.flush();

        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "/quit" || line == "/exit" {
            break;
        }
        if let Some(arg) = line.strip_prefix("/fuzzy ") {
            engine.decoder_cfg.fuzzy = if arg.trim() == "on" {
                FuzzyConfig::common()
            } else {
                FuzzyConfig::none()
            };
            println!("模糊音: {}", if engine.decoder_cfg.fuzzy.is_any_enabled() { "开启" } else { "关闭" });
            continue;
        }
        if let Some(arg) = line.strip_prefix("/space ") {
            engine.decoder_cfg.auto_space_cn_en = arg.trim() == "on";
            println!("中英自动空格: {}", engine.decoder_cfg.auto_space_cn_en);
            continue;
        }
        if line == "/punct" {
            engine.process_key(KeyEvent {
                code: KeyCode::Period,
                modifiers: Modifiers::CTRL,
                pressed: true,
            });
            continue;
        }
        if line == "/lang" {
            engine.process_key(KeyEvent {
                code: KeyCode::LeftShift,
                modifiers: Modifiers::SHIFT,
                pressed: true,
            });
            engine.process_key(KeyEvent {
                code: KeyCode::LeftShift,
                modifiers: Modifiers::NONE,
                pressed: false,
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix("/focus ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() == 2 {
                if let Ok(win_id) = parts[1].parse::<u64>() {
                    engine.on_focus_change(parts[0], win_id);
                    println!("已切换到窗口 {}:{}", parts[0], win_id);
                }
            }
            continue;
        }

        engine.clear_composition();
        let t0 = Instant::now();
        let snap = engine.type_ascii(line);
        let dt_us = t0.elapsed().as_micros();

        if !snap.is_composing {
            println!("(英文直出或未拦截: {line})");
            continue;
        }

        println!("Preedit: {}  ({} us)", snap.preedit, dt_us);
        for (idx, c) in snap.page_candidates.iter().enumerate() {
            let tag = c
                .comment
                .as_deref()
                .map(|t| format!(" [{t}]"))
                .unwrap_or_default();
            println!("  {}. {}{} (score={:.2}, bytes={})", idx + 1, c.text, tag, c.score, c.consumed_bytes);
        }
    }
}
