//! PHP の値の計算。リテラルどうしの演算の結果を、PHP を動かさずに求める。

use std::cmp::Ordering;

/// リテラルから分かるスカラーの値。
#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arithmetic {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Power,
}

impl Scalar {
    #[must_use]
    pub fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Int(value) => *value != 0,
            Self::Float(value) => *value != 0.0,
            Self::String(value) => !value.is_empty() && value != "0",
        }
    }

    /// 演算に使う数。数として読めない文字列は `None`（PHP では例外になる）。
    #[must_use]
    pub fn to_number(&self) -> Option<Self> {
        match self {
            Self::Null => Some(Self::Int(0)),
            Self::Bool(value) => Some(Self::Int(i64::from(*value))),
            Self::Int(_) | Self::Float(_) => Some(self.clone()),
            Self::String(value) => numeric_string(value),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn as_f64(&self) -> f64 {
        match self {
            Self::Int(value) => *value as f64,
            Self::Float(value) => *value,
            _ => 0.0,
        }
    }

    /// PHP の `==` と `<=>` の比べ方。大小の決まらない組は `None`。
    #[must_use]
    pub fn loose_compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Bool(_) | Self::Null, Self::Bool(_))
            | (Self::Bool(_), _)
            | (_, Self::Bool(_)) => Some(self.truthy().cmp(&other.truthy())),
            (Self::Null, Self::Null) => Some(Ordering::Equal),
            (Self::Null, Self::String(right)) => Some("".cmp(right.as_str())),
            (Self::String(left), Self::Null) => Some(left.as_str().cmp("")),
            (Self::Null, _) | (_, Self::Null) => Some(self.truthy().cmp(&other.truthy())),
            (Self::String(left), Self::String(right)) => {
                match (numeric_string(left), numeric_string(right)) {
                    (Some(left), Some(right)) => compare_numbers(&left, &right),
                    _ => Some(left.cmp(right)),
                }
            }
            (Self::String(left), number) => match numeric_string(left) {
                Some(left) => compare_numbers(&left, number),
                None => Some(left.cmp(&number.to_php_string())),
            },
            (number, Self::String(right)) => match numeric_string(right) {
                Some(right) => compare_numbers(number, &right),
                None => Some(number.to_php_string().cmp(right)),
            },
            _ => compare_numbers(self, other),
        }
    }

    /// PHP で文字列にした値。
    #[must_use]
    pub fn to_php_string(&self) -> String {
        match self {
            Self::Null | Self::Bool(false) => String::new(),
            Self::Bool(true) => "1".into(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => float_to_string(*value),
            Self::String(value) => value.clone(),
        }
    }
}

fn compare_numbers(left: &Scalar, right: &Scalar) -> Option<Ordering> {
    match (left, right) {
        (Scalar::Int(left), Scalar::Int(right)) => Some(left.cmp(right)),
        _ => left.as_f64().partial_cmp(&right.as_f64()),
    }
}

/// 全体が数として読める文字列の値。前後の空白は許す。
fn numeric_string(text: &str) -> Option<Scalar> {
    let text = text.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        || !digits.contains(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    if digits.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(value) = text.parse()
    {
        return Some(Scalar::Int(value));
    }
    text.parse().ok().map(Scalar::Float)
}

/// 数どうしの演算。0 で割ったときは、Phpactor に合わせて 0 とする（PHP では例外になる）。
#[must_use]
pub fn arithmetic(operator: Arithmetic, left: &Scalar, right: &Scalar) -> Scalar {
    if let (Scalar::Int(a), Scalar::Int(b)) = (left, right) {
        let exact = match operator {
            Arithmetic::Add => a.checked_add(*b),
            Arithmetic::Subtract => a.checked_sub(*b),
            Arithmetic::Multiply => a.checked_mul(*b),
            Arithmetic::Divide | Arithmetic::Modulo if *b == 0 => Some(0),
            Arithmetic::Divide if a.wrapping_rem(*b) == 0 => a.checked_div(*b),
            Arithmetic::Divide => None,
            Arithmetic::Modulo => Some(a.wrapping_rem(*b)),
            Arithmetic::Power => u32::try_from(*b).ok().and_then(|b| a.checked_pow(b)),
        };
        if let Some(value) = exact {
            return Scalar::Int(value);
        }
    }
    let (a, b) = (left.as_f64(), right.as_f64());
    match operator {
        Arithmetic::Add => Scalar::Float(a + b),
        Arithmetic::Subtract => Scalar::Float(a - b),
        Arithmetic::Multiply => Scalar::Float(a * b),
        Arithmetic::Divide if b == 0.0 => Scalar::Int(0),
        Arithmetic::Divide => Scalar::Float(a / b),
        #[allow(clippy::cast_possible_truncation)]
        Arithmetic::Modulo => match b as i64 {
            0 => Scalar::Int(0),
            b => Scalar::Int((a as i64).wrapping_rem(b)),
        },
        Arithmetic::Power => Scalar::Float(a.powf(b)),
    }
}

/// `(string)$float` と同じ書き方（有効数字 14 桁）。
#[must_use]
pub fn float_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NAN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "INF" } else { "-INF" }.into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let scientific = format!("{value:.13e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(mantissa) => ("-", mantissa),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    if !(-4..14).contains(&exponent) {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        return format!("{sign}{first}.{rest}E{exponent:+}");
    }
    if exponent < 0 {
        let zeros = "0".repeat(exponent.unsigned_abs() as usize - 1);
        return format!("{sign}0.{zeros}{digits}");
    }
    let whole = exponent.unsigned_abs() as usize + 1;
    if digits.len() <= whole {
        return format!("{sign}{digits}{}", "0".repeat(whole - digits.len()));
    }
    let (whole, fraction) = digits.split_at(whole);
    format!("{sign}{whole}.{fraction}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_are_written_like_php() {
        for (value, expected) in [
            (1.0, "1"),
            (1.1, "1.1"),
            (-1.25, "-1.25"),
            (0.1 + 0.2, "0.3"),
            (0.0001, "0.0001"),
            (0.00001, "1.0E-5"),
            (100_000.0, "100000"),
            (1e14, "1.0E+14"),
            (1.5e25, "1.5E+25"),
            (-0.0, "-0"),
            (f64::INFINITY, "INF"),
        ] {
            assert_eq!(float_to_string(value), expected);
        }
    }

    #[test]
    fn arithmetic_keeps_integers_only_when_exact() {
        let int = Scalar::Int;
        assert_eq!(arithmetic(Arithmetic::Divide, &int(4), &int(2)), int(2));
        assert_eq!(
            arithmetic(Arithmetic::Divide, &int(1), &int(2)),
            Scalar::Float(0.5)
        );
        assert_eq!(arithmetic(Arithmetic::Modulo, &int(5), &int(-3)), int(2));
        assert_eq!(
            arithmetic(Arithmetic::Add, &int(1), &Scalar::Float(1.5)),
            Scalar::Float(2.5)
        );
        assert!(matches!(
            arithmetic(Arithmetic::Add, &int(i64::MAX), &int(1)),
            Scalar::Float(_)
        ));
        assert!(matches!(
            arithmetic(Arithmetic::Divide, &int(i64::MIN), &int(-1)),
            Scalar::Float(_)
        ));
    }

    #[test]
    fn strings_compare_as_numbers_only_when_both_are_numeric() {
        let string = |text: &str| Scalar::String(text.into());
        assert_eq!(
            string("1").loose_compare(&string("01")),
            Some(Ordering::Equal)
        );
        assert_ne!(
            string("abc").loose_compare(&Scalar::Int(0)),
            Some(Ordering::Equal)
        );
        assert_eq!(
            string("").loose_compare(&Scalar::Null),
            Some(Ordering::Equal)
        );
        assert_eq!(
            Scalar::Null.loose_compare(&Scalar::Bool(false)),
            Some(Ordering::Equal)
        );
    }
}
