/// Zero-dependency recursive-descent arithmetic evaluator + unit/currency converter for Spotlight.
/// Supports `+`, `-`, `*`, `/`, `%`, `^` (right-associative), unary `-`/`+`, parentheses,
/// and conversions like `10 km to mi`, `72 f to c`, `512 mb in gb`, `50 usd to eur`.
pub fn evaluate_math(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(conv) = evaluate_conversion(trimmed) {
        return Some(conv);
    }
    // Require at least one operator or parentheses so bare numbers ("123") don't hijack app/file search.
    let has_op = trimmed
        .bytes()
        .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'^' | b'%' | b'('));
    if !has_op {
        return None;
    }

    let tokens = tokenize(trimmed)?;
    if tokens.is_empty() {
        return None;
    }

    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };
    let val = parser.parse_expr()?;
    if parser.pos != tokens.len() || !val.is_finite() {
        return None;
    }

    Some(format_number(val))
}

/// Evaluates natural unit and currency conversion queries such as:
/// - `10 km to mi` / `10km in miles`
/// - `72 f to c` / `100 c to k`
/// - `512 mb to gb` / `10 kg to lb`
/// - `50 usd to eur` / `1000 jpy to usd`
pub fn evaluate_conversion(input: &str) -> Option<String> {
    let lower = input.trim().to_ascii_lowercase();
    let (lhs, rhs) = lower
        .split_once(" to ")
        .or_else(|| lower.split_once(" in "))
        .or_else(|| lower.split_once(" -> "))?;

    let lhs = lhs.trim();
    let to_unit = rhs.trim();
    if lhs.is_empty() || to_unit.is_empty() {
        return None;
    }

    // Split leading numeric value from source unit (supports both "10 km" and "10km")
    let num_end = lhs
        .bytes()
        .take_while(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b','))
        .count();
    if num_end == 0 {
        return None;
    }
    let num_str: String = lhs[..num_end].chars().filter(|&c| c != ',').collect();
    let val: f64 = num_str.parse().ok()?;
    let from_unit = lhs[num_end..].trim();
    if from_unit.is_empty() {
        return None;
    }

    // 1. Temperature
    if let (Some(tf), Some(tt)) = (parse_temp(from_unit), parse_temp(to_unit)) {
        let celsius = match tf {
            'c' => val,
            'f' => (val - 32.0) * 5.0 / 9.0,
            'k' => val - 273.15,
            _ => return None,
        };
        let res = match tt {
            'c' => celsius,
            'f' => celsius * 9.0 / 5.0 + 32.0,
            'k' => celsius + 273.15,
            _ => return None,
        };
        let suffix = match tt {
            'c' => "°C",
            'f' => "°F",
            'k' => "K",
            _ => "",
        };
        return Some(format!("{}{}", format_number_rounded(res, 2), suffix));
    }

    // 2. Linear-factor unit categories (length, mass, data, speed)
    if let (Some((f_cat, f_scale, _)), Some((t_cat, t_scale, t_lbl))) =
        (linear_unit(from_unit), linear_unit(to_unit))
    {
        if f_cat == t_cat {
            let res = val * f_scale / t_scale;
            return Some(format!("{} {}", format_number_rounded(res, 4), t_lbl));
        }
    }

    // 3. Built-in reference currency rates (relative to USD)
    if let (Some((f_usd, _)), Some((t_usd, t_code))) =
        (currency_per_usd(from_unit), currency_per_usd(to_unit))
    {
        let usd = val / f_usd;
        let res = usd * t_usd;
        return Some(format!("≈ {} {}", format_number_rounded(res, 2), t_code));
    }

    None
}

fn parse_temp(u: &str) -> Option<char> {
    match u {
        "c" | "°c" | "celsius" | "centigrade" => Some('c'),
        "f" | "°f" | "fahrenheit" => Some('f'),
        "k" | "kelvin" => Some('k'),
        _ => None,
    }
}

fn linear_unit(u: &str) -> Option<(&'static str, f64, &'static str)> {
    match u {
        // Length (base: meter)
        "mm" | "millimeter" | "millimeters" => Some(("len", 0.001, "mm")),
        "cm" | "centimeter" | "centimeters" => Some(("len", 0.01, "cm")),
        "m" | "meter" | "meters" => Some(("len", 1.0, "m")),
        "km" | "kilometer" | "kilometers" => Some(("len", 1000.0, "km")),
        "in" | "inch" | "inches" => Some(("len", 0.0254, "in")),
        "ft" | "foot" | "feet" => Some(("len", 0.3048, "ft")),
        "yd" | "yard" | "yards" => Some(("len", 0.9144, "yd")),
        "mi" | "mile" | "miles" => Some(("len", 1609.344, "mi")),
        // Mass (base: gram)
        "mg" | "milligram" | "milligrams" => Some(("mass", 0.001, "mg")),
        "g" | "gram" | "grams" => Some(("mass", 1.0, "g")),
        "kg" | "kilogram" | "kilograms" => Some(("mass", 1000.0, "kg")),
        "oz" | "ounce" | "ounces" => Some(("mass", 28.349523125, "oz")),
        "lb" | "lbs" | "pound" | "pounds" => Some(("mass", 453.59237, "lb")),
        // Data (base: byte, binary IEC)
        "b" | "byte" | "bytes" => Some(("data", 1.0, "B")),
        "kb" | "kib" => Some(("data", 1024.0, "KB")),
        "mb" | "mib" => Some(("data", 1024.0 * 1024.0, "MB")),
        "gb" | "gib" => Some(("data", 1024.0 * 1024.0 * 1024.0, "GB")),
        "tb" | "tib" => Some(("data", 1024.0 * 1024.0 * 1024.0 * 1024.0, "TB")),
        // Speed (base: m/s)
        "mps" | "m/s" => Some(("spd", 1.0, "m/s")),
        "kph" | "kmh" | "km/h" => Some(("spd", 1.0 / 3.6, "km/h")),
        "mph" => Some(("spd", 0.44704, "mph")),
        "kt" | "kts" | "knot" | "knots" => Some(("spd", 0.514444, "kt")),
        _ => None,
    }
}

fn currency_per_usd(u: &str) -> Option<(f64, &'static str)> {
    match u {
        "usd" | "$" | "dollar" | "dollars" => Some((1.0, "USD")),
        "eur" | "€" | "euro" | "euros" => Some((0.92, "EUR")),
        "gbp" | "£" | "pound" => Some((0.79, "GBP")),
        "jpy" | "¥" | "yen" => Some((152.0, "JPY")),
        "cad" => Some((1.38, "CAD")),
        "aud" => Some((1.53, "AUD")),
        "chf" => Some((0.88, "CHF")),
        "cny" | "rmb" => Some((7.24, "CNY")),
        "inr" | "₹" => Some((84.5, "INR")),
        "idr" | "rp" => Some((15850.0, "IDR")),
        "sgd" => Some((1.34, "SGD")),
        "krw" | "₩" => Some((1390.0, "KRW")),
        _ => None,
    }
}

fn format_number_rounded(val: f64, decimals: usize) -> String {
    let s = format!("{val:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Num(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

fn tokenize(s: &str) -> Option<Vec<Token>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' => i += 1,
            b'+' => {
                out.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Token::Minus);
                i += 1;
            }
            b'*' | b'x' | b'X' => {
                // Only treat 'x' as multiply if preceded by a digit or ')'.
                if matches!(b, b'x' | b'X')
                    && !matches!(out.last(), Some(Token::Num(_) | Token::RParen))
                {
                    return None;
                }
                out.push(Token::Star);
                i += 1;
            }
            b'/' => {
                out.push(Token::Slash);
                i += 1;
            }
            b'%' => {
                out.push(Token::Percent);
                i += 1;
            }
            b'^' => {
                out.push(Token::Caret);
                i += 1;
            }
            b'(' => {
                out.push(Token::LParen);
                i += 1;
            }
            b')' => {
                out.push(Token::RParen);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut seen_dot = b == b'.';
                i += 1;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c.is_ascii_digit() {
                        i += 1;
                    } else if c == b'.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else if c == b',' || c == b'_' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let clean: String = s[start..i]
                    .chars()
                    .filter(|&c| c != ',' && c != '_')
                    .collect();
                let n: f64 = clean.parse().ok()?;
                out.push(Token::Num(n));
            }
            _ => return None,
        }
    }
    Some(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut left = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.pos += 1;
                    left += self.parse_term()?;
                }
                Token::Minus => {
                    self.pos += 1;
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut left = self.parse_power()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.pos += 1;
                    left *= self.parse_power()?;
                }
                Token::Slash => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left /= rhs;
                }
                Token::Percent => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left %= rhs;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            let exp = self.parse_power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            Token::Plus => {
                self.pos += 1;
                self.parse_unary()
            }
            Token::Minus => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            Token::Num(n) => {
                self.pos += 1;
                Some(n)
            }
            Token::LParen => {
                self.pos += 1;
                let inner = self.parse_expr()?;
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return None;
                }
                self.pos += 1;
                Some(inner)
            }
            _ => None,
        }
    }
}

fn format_number(v: f64) -> String {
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
    fn evaluates_arithmetic_and_precedence() {
        assert_eq!(evaluate_math("2 + 3 * 4"), Some("14".into()));
        assert_eq!(evaluate_math("(1280 * 1.5) + 42"), Some("1962".into()));
        assert_eq!(evaluate_math("2 ^ 10"), Some("1024".into()));
        assert_eq!(evaluate_math("10 / 4"), Some("2.5".into()));
        assert_eq!(evaluate_math("10 / 0"), None);
        assert_eq!(evaluate_math("chrome"), None);
        assert_eq!(evaluate_math("42"), None);
    }

    #[test]
    fn evaluates_unit_and_currency_conversions() {
        assert_eq!(evaluate_math("100 c to f"), Some("212°F".into()));
        assert_eq!(evaluate_math("32 f to c"), Some("0°C".into()));
        assert_eq!(evaluate_math("1024 mb to gb"), Some("1 GB".into()));
        assert_eq!(evaluate_math("1 km to m"), Some("1000 m".into()));
        let usd = evaluate_math("100 usd to eur").expect("currency conversion");
        assert!(usd.starts_with("≈ ") && usd.ends_with(" EUR"));
    }
}
