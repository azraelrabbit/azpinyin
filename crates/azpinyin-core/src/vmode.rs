use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::decoder::Candidate;

/// Calendar date/time snapshot used by V-mode (injectable for deterministic tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTimeInfo {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Sunday, 1 = Monday, ..., 6 = Saturday
    pub weekday: u32,
}

impl DateTimeInfo {
    /// Compute current date/time at a given UTC offset in minutes (default +480 for UTC+8 Beijing time).
    pub fn now_with_offset_minutes(offset_minutes: i64) -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            + offset_minutes * 60;
        Self::from_local_unix_secs(secs)
    }

    pub fn from_local_unix_secs(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let sod = secs.rem_euclid(86_400) as u32;
        let hour = sod / 3600;
        let minute = (sod % 3600) / 60;
        let second = sod % 60;
        // 1970-01-01 was Thursday (weekday = 4)
        let weekday = ((days + 4).rem_euclid(7)) as u32;
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            weekday,
        }
    }
}

/// Howard Hinnant's civil-from-days algorithm (zero external deps, exact for all Gregorian dates).
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

#[derive(Debug, Clone)]
pub struct VMode {
    pub custom_snippets: HashMap<String, Vec<String>>,
    pub utc_offset_minutes: i64,
}

impl Default for VMode {
    fn default() -> Self {
        Self {
            custom_snippets: HashMap::new(),
            utc_offset_minutes: 8 * 60, // UTC+8 default
        }
    }
}

impl VMode {
    pub fn add_snippet(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.custom_snippets
            .entry(key.into().to_ascii_lowercase())
            .or_default()
            .push(value.into());
    }

    pub fn is_trigger(raw: &str) -> bool {
        raw.starts_with('v') && raw.len() >= 2
    }

    pub fn evaluate(&self, raw: &str, now_override: Option<DateTimeInfo>) -> Vec<Candidate> {
        if !Self::is_trigger(raw) {
            return Vec::new();
        }
        let body = &raw[1..];
        let lower = body.to_ascii_lowercase();
        let now = now_override.unwrap_or_else(|| DateTimeInfo::now_with_offset_minutes(self.utc_offset_minutes));
        let mut out = Vec::new();

        // 1. Custom user snippets
        if let Some(vals) = self.custom_snippets.get(&lower) {
            for v in vals {
                push_v_cand(&mut out, v.clone(), raw.len(), "自定义短语");
            }
        }

        // 2. Date / Time / Weekday shortcuts (Microsoft Pinyin style)
        match lower.as_str() {
            "rq" | "date" => {
                push_v_cand(&mut out, format!("{}年{}月{}日", now.year, now.month, now.day), raw.len(), "日期");
                push_v_cand(&mut out, format!("{:04}-{:02}-{:02}", now.year, now.month, now.day), raw.len(), "ISO日期");
                push_v_cand(&mut out, format!("{:04}/{:02}/{:02}", now.year, now.month, now.day), raw.len(), "斜杠日期");
                push_v_cand(&mut out, format_cn_date(now.year, now.month, now.day), raw.len(), "中文日期");
            }
            "sj" | "time" => {
                push_v_cand(&mut out, format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second), raw.len(), "时间");
                push_v_cand(&mut out, format!("{:02}:{:02}", now.hour, now.minute), raw.len(), "时分");
                push_v_cand(&mut out, format!("{}时{}分", now.hour, now.minute), raw.len(), "中文时间");
                push_v_cand(
                    &mut out,
                    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", now.year, now.month, now.day, now.hour, now.minute, now.second),
                    raw.len(),
                    "完整时间戳",
                );
            }
            "xq" | "week" => {
                let wk = ["日", "一", "二", "三", "四", "五", "六"][now.weekday as usize % 7];
                push_v_cand(&mut out, format!("星期{wk}"), raw.len(), "星期");
                push_v_cand(&mut out, format!("周{wk}"), raw.len(), "周");
            }
            "fh" => {
                for sym in ["·", "—", "…", "§", "№", "℃", "℉", "‰", "©", "®", "™", "✓", "✗", "★", "☆"] {
                    push_v_cand(&mut out, sym.to_string(), raw.len(), "符号");
                }
            }
            "xl" => {
                for sym in ["α", "β", "γ", "δ", "ε", "θ", "λ", "μ", "π", "σ", "φ", "ω", "Δ", "Σ", "Ω"] {
                    push_v_cand(&mut out, sym.to_string(), raw.len(), "希腊字母");
                }
            }
            "jt" => {
                for sym in ["→", "←", "↑", "↓", "↔", "⇒", "⇐", "⇔", "↗", "↘"] {
                    push_v_cand(&mut out, sym.to_string(), raw.len(), "箭头");
                }
            }
            "dw" => {
                for sym in ["㎡", "㎥", "㎏", "㎞", "㎜", "㎝", "℃", "Ω", "¥", "$", "€", "£"] {
                    push_v_cand(&mut out, sym.to_string(), raw.len(), "单位");
                }
            }
            _ => {}
        }

        // 3. Explicit date input like `v2026n12y26r` or `v2026.12.26`
        if let Some((y, m, d)) = parse_explicit_date(&lower) {
            push_v_cand(&mut out, format!("{y}年{m}月{d}日"), raw.len(), "日期");
            push_v_cand(&mut out, format_cn_date(y, m, d), raw.len(), "中文日期");
            push_v_cand(&mut out, format!("{y:04}-{m:02}-{d:02}"), raw.len(), "ISO日期");
        }

        // 4. Pure number -> Chinese lowercase, RMB financial uppercase, digit-by-digit
        if is_plain_number(body) {
            if let Some(lower_cn) = number_to_chinese(body, false) {
                push_v_cand(&mut out, lower_cn, raw.len(), "中文小写");
            }
            if let Some(rmb) = number_to_rmb_upper(body) {
                push_v_cand(&mut out, rmb, raw.len(), "大写金额");
            }
            if let Some(upper_cn) = number_to_chinese(body, true) {
                push_v_cand(&mut out, upper_cn, raw.len(), "中文大写");
            }
            push_v_cand(&mut out, digits_by_digit(body), raw.len(), "逐位数字");
        }

        // 5. Math expression evaluation (when containing an operator like + - * / ^ or parentheses)
        if looks_like_math(body) {
            if let Some(val) = eval_math(body) {
                let formatted = format_float(val);
                push_v_cand(&mut out, formatted.clone(), raw.len(), "计算结果");
                push_v_cand(&mut out, format!("{body}={formatted}"), raw.len(), "算式与结果");
            }
        }

        out
    }
}

fn push_v_cand(out: &mut Vec<Candidate>, text: String, consumed: usize, tag: &str) {
    if out.iter().any(|c| c.text == text) {
        return;
    }
    let idx = out.len() as f32;
    out.push(Candidate {
        text,
        pinyin: String::new(),
        consumed_bytes: consumed,
        score: 100.0 - idx,
        is_full_match: true,
        is_english: false,
        comment: Some(tag.to_string()),
    });
}

fn is_plain_number(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut dot_count = 0;
    let mut digit_count = 0;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            digit_count += 1;
        } else if b == b'.' {
            dot_count += 1;
        } else {
            return false;
        }
    }
    digit_count > 0 && dot_count <= 1 && !s.starts_with('.') && !s.ends_with('.')
}

fn looks_like_math(s: &str) -> bool {
    s.bytes()
        .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'^' | b'(' | b')'))
        && s.bytes().any(|b| b.is_ascii_digit())
}

fn parse_explicit_date(s: &str) -> Option<(i32, u32, u32)> {
    // Support `2026n12y26r`
    if let (Some(ni), Some(yi), Some(ri)) = (s.find('n'), s.find('y'), s.find('r')) {
        if ni < yi && yi < ri && ri == s.len() - 1 {
            let y: i32 = s[..ni].parse().ok()?;
            let m: u32 = s[ni + 1..yi].parse().ok()?;
            let d: u32 = s[yi + 1..ri].parse().ok()?;
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                return Some((y, m, d));
            }
        }
    }
    // Support `2026.12.26`
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() == 3 {
        let y: i32 = parts[0].parse().ok()?;
        let m: u32 = parts[1].parse().ok()?;
        let d: u32 = parts[2].parse().ok()?;
        if (1000..=9999).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some((y, m, d));
        }
    }
    None
}

fn format_cn_date(year: i32, month: u32, day: u32) -> String {
    let year_digits = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let y_str: String = year
        .to_string()
        .bytes()
        .map(|b| year_digits[(b - b'0') as usize])
        .collect();
    let m_str = int_to_chinese(month as u64, false);
    let d_str = int_to_chinese(day as u64, false);
    format!("{y_str}年{m_str}月{d_str}日")
}

fn digits_by_digit(s: &str) -> String {
    let map = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let mut out = String::new();
    for ch in s.chars() {
        if ch == '.' {
            out.push('点');
        } else if let Some(d) = ch.to_digit(10) {
            out.push_str(map[d as usize]);
        }
    }
    out
}

fn number_to_chinese(s: &str, upper: bool) -> Option<String> {
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let val: u64 = int_part.parse().ok()?;
    if val > 9_999_999_999_999 {
        return None;
    }
    let mut out = int_to_chinese(val, upper);
    if let Some(frac) = frac_part {
        let digits = if upper {
            ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"]
        } else {
            ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
        };
        out.push('点');
        for ch in frac.chars() {
            if let Some(d) = ch.to_digit(10) {
                out.push_str(digits[d as usize]);
            }
        }
    }
    Some(out)
}

fn number_to_rmb_upper(s: &str) -> Option<String> {
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let val: u64 = int_part.parse().ok()?;
    if val > 9_999_999_999_999 {
        return None;
    }
    let mut out = int_to_chinese(val, true);
    out.push('元');

    let digits = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
    if let Some(frac) = frac_part {
        let bytes = frac.as_bytes();
        let jiao = bytes.first().map(|b| (b - b'0') as usize).unwrap_or(0);
        let fen = bytes.get(1).map(|b| (b - b'0') as usize).unwrap_or(0);
        if jiao == 0 && fen == 0 {
            out.push('整');
        } else {
            if jiao > 0 {
                out.push_str(digits[jiao]);
                out.push('角');
            } else if val > 0 {
                out.push('零');
            }
            if fen > 0 {
                out.push_str(digits[fen]);
                out.push('分');
            }
        }
    } else {
        out.push('整');
    }
    Some(out)
}

fn int_to_chinese(mut num: u64, upper: bool) -> String {
    let digits = if upper {
        ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"]
    } else {
        ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
    };
    let small_units = if upper {
        ["", "拾", "佰", "仟"]
    } else {
        ["", "十", "百", "千"]
    };
    let big_units = ["", "万", "亿", "兆"];

    if num == 0 {
        return digits[0].to_string();
    }

    let mut sections = Vec::new();
    while num > 0 {
        sections.push((num % 10_000) as usize);
        num /= 10_000;
    }

    let mut out = String::new();
    let mut need_zero = false;
    for (idx, &sec) in sections.iter().enumerate().rev() {
        if sec == 0 {
            if !out.is_empty() {
                need_zero = true;
            }
            continue;
        }
        if need_zero || (!out.is_empty() && sec < 1000) {
            out.push_str(digits[0]);
        }
        need_zero = false;

        let is_highest = idx == sections.len() - 1;
        let sec_str = section_to_chinese(sec, &digits, &small_units, !upper && is_highest);
        out.push_str(&sec_str);
        out.push_str(big_units[idx]);
    }
    out
}

fn section_to_chinese(sec: usize, digits: &[&str; 10], units: &[&str; 4], omit_leading_one_ten: bool) -> String {
    let mut out = String::new();
    let mut zero_pending = false;
    let d = [
        (sec / 1000) % 10,
        (sec / 100) % 10,
        (sec / 10) % 10,
        sec % 10,
    ];
    for (i, &digit) in d.iter().enumerate() {
        let unit_idx = 3 - i;
        if digit == 0 {
            if !out.is_empty() {
                zero_pending = true;
            }
        } else {
            if zero_pending {
                out.push_str(digits[0]);
                zero_pending = false;
            }
            if !(omit_leading_one_ten && digit == 1 && unit_idx == 1 && out.is_empty()) {
                out.push_str(digits[digit]);
            }
            out.push_str(units[unit_idx]);
        }
    }
    out
}

// --- Safe recursive-descent arithmetic evaluator ---

struct ExprParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ExprParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                b'+' => {
                    self.pos += 1;
                    lhs += self.parse_term()?;
                }
                b'-' => {
                    self.pos += 1;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(op) = self.peek() {
            match op {
                b'*' => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                b'/' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            let res = base.powf(exp);
            if res.is_finite() {
                Some(res)
            } else {
                None
            }
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'+' => {
                self.pos += 1;
                self.parse_unary()
            }
            b'-' => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                self.pos += 1;
                let val = self.parse_expr()?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                Some(val)
            }
            b if b.is_ascii_digit() || b == b'.' => {
                let start = self.pos;
                let mut seen_dot = false;
                while self.pos < self.bytes.len() {
                    let c = self.bytes[self.pos];
                    if c.is_ascii_digit() {
                        self.pos += 1;
                    } else if c == b'.' && !seen_dot {
                        seen_dot = true;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                slice.parse::<f64>().ok()
            }
            _ => None,
        }
    }
}

fn eval_math(expr: &str) -> Option<f64> {
    let mut p = ExprParser::new(expr);
    let val = p.parse_expr()?;
    p.skip_ws();
    if p.pos == p.bytes.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

fn format_float(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vmode_numbers_and_rmb() {
        let vm = VMode::default();
        let cands = vm.evaluate("v1234.56", None);
        assert_eq!(cands[0].text, "一千二百三十四点五六");
        assert_eq!(cands[1].text, "壹仟贰佰叁拾肆元伍角陆分");
        assert_eq!(cands[2].text, "壹仟贰佰叁拾肆点伍陆");
    }

    #[test]
    fn vmode_math_and_dates() {
        let vm = VMode::default();
        let math = vm.evaluate("v(12+34)*5", None);
        assert_eq!(math[0].text, "230");
        assert_eq!(math[1].text, "(12+34)*5=230");

        let dt = DateTimeInfo {
            year: 2026,
            month: 12,
            day: 26,
            hour: 23,
            minute: 5,
            second: 9,
            weekday: 6,
        };
        let date_cands = vm.evaluate("vrq", Some(dt));
        assert_eq!(date_cands[0].text, "2026年12月26日");
        assert_eq!(date_cands[1].text, "2026-12-26");
        assert_eq!(date_cands[3].text, "二〇二六年十二月二十六日");

        let explicit = vm.evaluate("v2026n12y26r", Some(dt));
        assert_eq!(explicit[0].text, "2026年12月26日");
    }
}
