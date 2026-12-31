//! Log records: parsing of plain text and JSON Lines input.

use serde_json::{Number, Value};

use crate::failure::SamplerError;

pub(crate) const MAX_LINE_BYTES: usize = 65_536;
pub(crate) const MAX_KEY_BYTES: usize = 1_024;

/// Severity of a log line, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Trace.
    Trace,
    /// Debug.
    Debug,
    /// Info (also the default when no level is found).
    Info,
    /// Warning.
    Warn,
    /// Error.
    Error,
    /// Fatal, critical, panic and similar.
    Fatal,
}

impl Level {
    /// Recognises a level name such as `error`, `WARN` or `critical`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "trace" | "trc" => Some(Self::Trace),
            "debug" | "dbg" => Some(Self::Debug),
            "info" | "notice" => Some(Self::Info),
            "warn" | "warning" => Some(Self::Warn),
            "error" | "err" => Some(Self::Error),
            "fatal" | "critical" | "crit" | "panic" | "emerg" | "alert" => Some(Self::Fatal),
            _ => None,
        }
    }

    /// True for `error` and anything more severe.
    #[must_use]
    pub fn is_error(self) -> bool {
        self >= Self::Error
    }
}

/// How input lines are read: plain text or JSON Lines, and the names of the fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// Read each line as a JSON object.
    pub json: bool,
    /// JSON field holding the message.
    pub message_field: String,
    /// JSON field holding the level.
    pub level_field: String,
    /// Field holding the timestamp (JSON field or `name=value` in text).
    pub timestamp_field: String,
    /// Field holding the sampling key (JSON field or `name=value` in text).
    pub key_field: String,
}

impl Default for Format {
    fn default() -> Self {
        Self {
            json: false,
            message_field: "message".to_owned(),
            level_field: "level".to_owned(),
            timestamp_field: "timestamp".to_owned(),
            key_field: "trace_id".to_owned(),
        }
    }
}

/// One log line with the parts the samplers need.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The line as it was read.
    pub raw: String,
    /// The message used for templates.
    pub message: String,
    /// The severity.
    pub level: Level,
    /// The timestamp text, when present.
    pub timestamp: Option<String>,
    /// The sampling key, for example a trace id.
    pub key: Option<String>,
    /// How many input lines this record stands for.
    pub sample_weight: f64,
    json: bool,
}

impl Record {
    /// Builds a record in memory from a message and a level.
    #[must_use]
    pub fn new(message: &str, level: Level) -> Self {
        Self {
            raw: message.to_owned(),
            message: message.to_owned(),
            level,
            timestamp: None,
            key: None,
            sample_weight: 1.0,
            json: false,
        }
    }

    /// Sets the sampling key.
    #[must_use]
    pub fn with_key(mut self, key: &str) -> Self {
        self.key = Some(key.to_owned());
        self
    }

    /// Sets the timestamp text.
    #[must_use]
    pub fn with_timestamp(mut self, timestamp: &str) -> Self {
        self.timestamp = Some(timestamp.to_owned());
        self
    }

    /// Parses one input line.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InputTooLarge`] when the line (65536 bytes) or the key (1024 bytes) is too
    /// long, [`SamplerError::InvalidInput`] when JSON input is not a JSON object.
    pub fn parse(line: &str, format: &Format) -> Result<Self, SamplerError> {
        if line.len() > MAX_LINE_BYTES {
            return Err(SamplerError::InputTooLarge {
                limit: MAX_LINE_BYTES,
            });
        }
        let record = if format.json {
            Self::parse_json(line, format)?
        } else {
            Self::parse_text(line, format)
        };
        if record
            .key
            .as_ref()
            .is_some_and(|key| key.len() > MAX_KEY_BYTES)
        {
            return Err(SamplerError::InputTooLarge {
                limit: MAX_KEY_BYTES,
            });
        }
        Ok(record)
    }

    fn parse_json(line: &str, format: &Format) -> Result<Self, SamplerError> {
        let value: Value = serde_json::from_str(line)
            .map_err(|_| SamplerError::input("line is not valid JSON"))?;
        let Value::Object(object) = value else {
            return Err(SamplerError::input("JSON line is not an object"));
        };
        let text = |name: &str| -> Option<String> {
            object
                .get(name)
                .filter(|value| !value.is_null())
                .map(value_text)
        };
        let message = text(&format.message_field).unwrap_or_else(|| line.to_owned());
        let level = object
            .get(&format.level_field)
            .and_then(Value::as_str)
            .and_then(Level::parse)
            .unwrap_or(Level::Info);
        Ok(Self {
            raw: line.to_owned(),
            message,
            level,
            timestamp: text(&format.timestamp_field),
            key: text(&format.key_field),
            sample_weight: 1.0,
            json: true,
        })
    }

    fn parse_text(line: &str, format: &Format) -> Self {
        let trimmed = line.trim_start();
        let first = trimmed.split_whitespace().next().unwrap_or("");
        let leading = first.len() >= 10 && parse_timestamp_ms(first).is_some();
        let message = if leading {
            trimmed[first.len()..].trim_start()
        } else {
            line
        };
        let level = message
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|token| !token.is_empty())
            .take(8)
            .find_map(Level::parse)
            .unwrap_or(Level::Info);
        let timestamp = field_value(line, &format.timestamp_field)
            .or_else(|| leading.then(|| first.to_owned()));
        Self {
            raw: line.to_owned(),
            message: message.to_owned(),
            level,
            timestamp,
            key: field_value(line, &format.key_field),
            sample_weight: 1.0,
            json: false,
        }
    }

    /// The timestamp in milliseconds since the Unix epoch, when it can be read.
    #[must_use]
    pub fn timestamp_ms(&self) -> Option<u64> {
        self.timestamp.as_deref().and_then(parse_timestamp_ms)
    }

    /// The line to print. With `include_weight`, `sample_weight` is added to JSON objects or
    /// appended as `sample_weight=<n>` to plain text.
    #[must_use]
    pub fn to_line(&self, include_weight: bool) -> String {
        if !include_weight {
            return self.raw.clone();
        }
        let parsed = if self.json {
            serde_json::from_str::<Value>(&self.raw).ok()
        } else {
            None
        };
        if let Some(Value::Object(mut object)) = parsed {
            if let Some(number) = Number::from_f64(self.sample_weight) {
                object.insert("sample_weight".to_owned(), Value::Number(number));
            }
            return Value::Object(object).to_string();
        }
        format!("{} sample_weight={}", self.raw, self.sample_weight)
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn field_value(line: &str, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    line.split_whitespace()
        .find_map(|token| token.strip_prefix(prefix.as_str()))
        .map(|value| value.trim_matches('"'))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn digits(part: &str) -> Option<i64> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Reads a timestamp as milliseconds since the Unix epoch.
///
/// Accepts epoch seconds (up to 11 digits), epoch milliseconds (12 digits or more) and
/// `RFC 3339` text such as `2024-01-01T00:00:00.5Z` or `2024-01-01T01:00:00+01:00`.
/// Returns `None` for anything else.
#[must_use]
pub fn parse_timestamp_ms(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.is_ascii() {
        return None;
    }
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        let number: u64 = text.parse().ok()?;
        return if text.len() >= 12 {
            Some(number)
        } else {
            number.checked_mul(1000)
        };
    }
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let separators_ok = bytes[4] == b'-'
        && bytes[7] == b'-'
        && matches!(bytes[10], b'T' | b't' | b' ')
        && bytes[13] == b':'
        && bytes[16] == b':';
    if !separators_ok {
        return None;
    }
    let part = |from: usize, to: usize| digits(text.get(from..to)?);
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut index = 19;
    let mut millis = 0_i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == start {
            return None;
        }
        let mut padded: String = text[start..index].chars().take(3).collect();
        while padded.len() < 3 {
            padded.push('0');
        }
        millis = padded.parse().ok()?;
    }
    let offset = match &text[index..] {
        "" | "Z" | "z" => 0,
        zone => {
            let zone_bytes = zone.as_bytes();
            if zone_bytes.len() != 6 || zone_bytes[3] != b':' {
                return None;
            }
            let sign = match zone_bytes[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            sign * (digits(&zone[1..3])? * 3600 + digits(&zone[4..6])? * 60)
        }
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    let seconds = u64::try_from(seconds).ok()?;
    seconds
        .checked_mul(1000)?
        .checked_add(u64::try_from(millis).ok()?)
}
