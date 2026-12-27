# Third-Party Notices & Data Licenses

`azpinyin` source code and compiled executables are licensed under the **MIT + NO CLAUDE License (`MITNC-1.0`, `SPDX-License-Identifier: LicenseRef-MITNC-1.0`)** (see `LICENSE`).

**Important Separation of Code and Third-Party Data / Dependencies:**
All third-party conversion tables, dictionaries, language models, and software libraries listed below remain licensed under their **own original upstream licenses**. None of the additional exclusions in `MITNC-1.0` apply to these third-party works.

---

## 1. Bundled in Repository

### OpenCC (Open Chinese Convert) Conversion Tables
- **Upstream**: https://github.com/BYVoid/OpenCC
- **Files**: `crates/azpinyin-core/data/opencc/{st_chars,st_phrases,tw_phrases,tw_variants}.tsv`
- **License**: **Apache License 2.0** (https://www.apache.org/licenses/LICENSE-2.0)
- **Copyright**: Copyright (c) Carbo Kuo (BYVoid) and OpenCC contributors
- **Modifications**: Filtered/compacted from official OpenCC `STCharacters.txt`, `STPhrases.txt`, `TWPhrases*.txt`, and `TWVariants.txt` into compact UTF-8 TSV lookup tables for zero-dependency embedded Simplified-to-Traditional (`s2t` / `s2tw`) conversion.

---

## 2. External / Aggregated Dictionaries & Language Models

The `azpinyin` Git repository excludes `/data/` and does not commit compiled dictionaries or `.gram` models. When a release installer bundles a prebuilt `data/azpinyin.azdict` (as an independent read-only data file via mere aggregation) or when users download optional `.gram` models through the Settings UI, the following upstream licenses apply to the respective data:

### Wanxiang Pinyin Dictionaries & Language Models (`rime-wanxiang-data` / `RIME-LMDG`)
- **Upstream**:
  - https://github.com/amzxyz/rime_wanxiang
  - https://github.com/amzxyz/rime-wanxiang-data
  - https://github.com/amzxyz/RIME-LMDG
- **License**: **Creative Commons Attribution 4.0 International (CC BY 4.0)** (https://creativecommons.org/licenses/by/4.0/)
- **Attribution**: Created and maintained by `amzxyz` and Wanxiang contributors.
- **Usage & Modifications**:
  - Optional `.gram` models (`wanxiang-lts-zh-hans.gram`, `wanxiang-lts-zh-hant.gram`) are downloaded directly from upstream releases by the user without modification.
  - When used to build `azpinyin.azdict`, Wanxiang YAML dictionaries (`jichu.dict.yaml`, `duoyin.dict.yaml`, `en.dict.yaml`) are stripped of tone/auxiliary marks, frequency-scaled, and compiled into the read-only `azdict v3` binary index. The resulting Wanxiang-derived entries remain under **CC BY 4.0** with no additional restrictions.

### rime-ice (雾凇拼音) Core Dictionaries (Optional Build Input)
- **Upstream**: https://github.com/iDvel/rime-ice
- **License**: **GNU General Public License v3.0 (GPL-3.0)** (https://www.gnu.org/licenses/gpl-3.0.html)
- **Attribution**: Created and maintained by `iDvel` and rime-ice contributors.
- **Usage & Compliance Notice**:
  - `rime-ice` dictionaries (`8105.dict.yaml`, `base.dict.yaml`, `ext.dict.yaml`, `41448.dict.yaml`, `en.dict.yaml`, `en_ext.dict.yaml`) are **not** committed to this repository and are **not** linked into `azpinyin` executables.
  - If a distributed installer includes a prebuilt `data/azpinyin.azdict` compiled from `rime-ice`, that separate read-only data file (`azpinyin.azdict`) is distributed as an independent aggregated work under **GPL-3.0** (for all `rime-ice`-derived content) and **CC BY 4.0** (for Wanxiang-derived content), without any additional restrictions from `MITNC-1.0`. The exact open-source build tool (`crates/azpinyin-dict-builder`) and build command are documented in `README.md`.
  - Release workflows also provide a `--wanxiang-only` / `wanxiang-only` build option to package a 100% **CC BY 4.0** dictionary with zero GPL-3.0 data.

### Rime Official Octagram Data (`zh-hans-t-essay-bgw.gram`)
- **Upstream**:
  - https://github.com/lotem/rime-octagram-data
  - https://github.com/rime/rime-essay
- **License**: **GNU Lesser General Public License v3.0 (LGPL-3.0)** (https://www.gnu.org/licenses/lgpl-3.0.html)
- **Usage**: Not bundled in default installers; optionally downloaded directly from upstream GitHub Releases by the user in Settings UI.

---

## 3. Rust Crate Dependencies (Windows Builds)

- **`windows` / `windows-core` / `windows-numerics`** (Microsoft Corporation) — dual-licensed under **MIT OR Apache-2.0** (https://github.com/microsoft/windows-rs)
- **`webview2-com`** (wravery / WebView2 Rust bindings) — licensed under **MIT** (https://github.com/wravery/webview2-rs)
