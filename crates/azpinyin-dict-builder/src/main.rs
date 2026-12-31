use std::env;
use std::path::PathBuf;
use std::process;
use std::time::Instant;

use azpinyin_lm::importer::{
    import_bigrams, import_english_dict, import_rime_dict_scaled, import_sogou_scel,
};
use azpinyin_lm::seed::{add_seed_english, build_seed_lexicon};
use azpinyin_lm::Lexicon;

fn parse_scaled_path(raw: &str) -> (PathBuf, f64) {
    if let Some((path_part, scale_part)) = raw.rsplit_once('@') {
        if let Ok(scale) = scale_part.parse::<f64>() {
            if scale.is_finite() && scale > 0.0 && !path_part.is_empty() {
                return (PathBuf::from(path_part), scale);
            }
        }
    }
    (PathBuf::from(raw), 1.0)
}

fn print_usage() {
    eprintln!(
        "Usage: azpinyin-dict-builder --out <file.azdict> [options]
Options:
  --seed                           Include built-in starter lexicon & bigrams (for tests)
  --seed-en                        Include curated developer English terms only (preserves real CN corpus weights)
  --rime <file.dict.yaml[@scale]>  Import Wanxiang/Rime dict with optional weight scale (repeatable)
  --scel <file.scel>               Import Sogou cell dictionary .scel (repeatable)
  --en <file.tsv>                  Import English wordlist TSV (repeatable)
  --bigram <file.tsv|arpa>         Import Bigram TSV or KenLM ARPA (repeatable)
  --out <file.azdict>              Output compact binary dictionary path"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(1);
    }

    let mut include_seed = false;
    let mut include_seed_en = false;
    let mut rime_files: Vec<(PathBuf, f64)> = Vec::new();
    let mut scel_files: Vec<PathBuf> = Vec::new();
    let mut en_files: Vec<PathBuf> = Vec::new();
    let mut bigram_files: Vec<PathBuf> = Vec::new();
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--seed" => include_seed = true,
            "--seed-en" => include_seed_en = true,
            "--rime" if i + 1 < args.len() => {
                i += 1;
                rime_files.push(parse_scaled_path(&args[i]));
            }
            "--scel" if i + 1 < args.len() => {
                i += 1;
                scel_files.push(PathBuf::from(&args[i]));
            }
            "--en" if i + 1 < args.len() => {
                i += 1;
                en_files.push(PathBuf::from(&args[i]));
            }
            "--bigram" if i + 1 < args.len() => {
                i += 1;
                bigram_files.push(PathBuf::from(&args[i]));
            }
            "--out" if i + 1 < args.len() => {
                i += 1;
                out_path = Some(PathBuf::from(&args[i]));
            }
            "-h" | "--help" => {
                print_usage();
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_usage();
                process::exit(1);
            }
        }
        i += 1;
    }

    let Some(out_path) = out_path else {
        eprintln!("Missing required --out <file.azdict>");
        process::exit(1);
    };

    let t0 = Instant::now();
    let mut lex = if include_seed {
        build_seed_lexicon()
    } else {
        let mut l = Lexicon::new();
        if include_seed_en {
            add_seed_english(&mut l);
        }
        l
    };

    for (path, scale) in &rime_files {
        match import_rime_dict_scaled(&mut lex, path, *scale) {
            Ok(st) => println!(
                "[rime x{scale}] {} -> +{} words (skipped {})",
                path.display(),
                st.words_added,
                st.lines_skipped
            ),
            Err(e) => {
                eprintln!("Failed to import {}: {e}", path.display());
                process::exit(1);
            }
        }
    }

    for path in &scel_files {
        match import_sogou_scel(&mut lex, path) {
            Ok(st) => println!(
                "[scel] {} -> +{} words (skipped {})",
                path.display(),
                st.words_added,
                st.lines_skipped
            ),
            Err(e) => {
                eprintln!("Failed to import {}: {e}", path.display());
                process::exit(1);
            }
        }
    }

    for path in &en_files {
        match import_english_dict(&mut lex, path) {
            Ok(st) => println!(
                "[en]   {} -> +{} words (skipped {})",
                path.display(),
                st.words_added,
                st.lines_skipped
            ),
            Err(e) => {
                eprintln!("Failed to import {}: {e}", path.display());
                process::exit(1);
            }
        }
    }

    if !include_seed {
        lex.calibrate_single_char_weights();
    }
    lex.finalize();

    for path in &bigram_files {
        match import_bigrams(&mut lex, path) {
            Ok(st) => println!(
                "[lm]   {} -> +{} bigrams (skipped {})",
                path.display(),
                st.bigrams_added,
                st.lines_skipped
            ),
            Err(e) => {
                eprintln!("Failed to import {}: {e}", path.display());
                process::exit(1);
            }
        }
    }

    if let Err(e) = lex.save_binary(&out_path) {
        eprintln!("Failed to save {}: {e}", out_path.display());
        process::exit(1);
    }

    let elapsed = t0.elapsed();
    let size_kb = std::fs::metadata(&out_path).map(|m| m.len() / 1024).unwrap_or(0);
    println!(
        "Built {} ({} words, {} bigrams, {} KB) in {:.1} ms",
        out_path.display(),
        lex.word_count(),
        lex.bigram_count(),
        size_kb,
        elapsed.as_secs_f64() * 1000.0
    );
}
