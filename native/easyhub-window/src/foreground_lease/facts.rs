//! Structured lease diagnostic facts and minimal JSON encoding.

#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    Int(i64),
    Num(f64),
    Text(String),
    List(Vec<Fact>),
}

impl From<u32> for Fact {
    fn from(value: u32) -> Self {
        Fact::Int(i64::from(value))
    }
}
impl From<i64> for Fact {
    fn from(value: i64) -> Self {
        Fact::Int(value)
    }
}
impl From<f64> for Fact {
    fn from(value: f64) -> Self {
        Fact::Num(value)
    }
}
impl From<&str> for Fact {
    fn from(value: &str) -> Self {
        Fact::Text(value.to_owned())
    }
}
impl From<String> for Fact {
    fn from(value: String) -> Self {
        Fact::Text(value)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Facts(Vec<(&'static str, Fact)>);

/// Tenths of a millisecond, the precision the facts keep.
pub(super) fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

pub(super) fn json_text(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl Fact {
    fn write(&self, out: &mut String) {
        match self {
            Fact::Int(value) => out.push_str(&value.to_string()),
            Fact::Num(value) if value.is_finite() => out.push_str(&value.to_string()),
            Fact::Num(_) => out.push_str("null"),
            Fact::Text(text) => json_text(text, out),
            Fact::List(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
        }
    }
}

impl Facts {
    pub(super) fn set(&mut self, key: &'static str, value: impl Into<Fact>) {
        let value = value.into();
        match self.0.iter_mut().find(|(name, _)| *name == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// A time in milliseconds, rounded; nothing when the clock could not be read.
    pub(super) fn set_time(&mut self, key: &'static str, value: Option<f64>) {
        if let Some(value) = value {
            self.set(key, round(value));
        }
    }

    pub(super) fn push(&mut self, key: &'static str, value: Fact) {
        match self.0.iter_mut().find(|(name, _)| *name == key) {
            Some((_, Fact::List(items))) => items.push(value),
            _ => self.0.push((key, Fact::List(vec![value]))),
        }
    }

    #[cfg(test)]
    pub fn get(&self, key: &str) -> Option<&Fact> {
        self.0.iter().find(|(name, _)| *name == key).map(|(_, value)| value)
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        for (index, (key, value)) in self.0.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            json_text(key, &mut out);
            out.push(':');
            value.write(&mut out);
        }
        out.push('}');
        out
    }
}
