//! Message templates: the variable parts of a log line replaced by placeholders.

use std::fmt;

use crate::failure::SamplerError;
use crate::records::MAX_LINE_BYTES;

/// The shape of a message, with numbers, UUIDs, addresses, hexadecimal values and quoted
/// strings replaced by `<num>`, `<uuid>`, `<ip>`, `<hex>` and `<str>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Template(String);

impl Template {
    /// Builds the template of a message.
    ///
    /// `user 42 took 13ms` becomes `user <num> took <num>ms`. Placeholders are only recognised at
    /// the start of a word, so `user42` and `abc123` stay as they are.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InputTooLarge`] when the text is longer than 65536 bytes.
    pub fn of(text: &str) -> Result<Self, SamplerError> {
        if text.len() > MAX_LINE_BYTES {
            return Err(SamplerError::InputTooLarge {
                limit: MAX_LINE_BYTES,
            });
        }
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut index = 0;
        while index < chars.len() {
            let current = chars[index];
            let after_word = index > 0 && chars[index - 1].is_alphanumeric();
            let starts_quote = current == '"' || (current == '\'' && !after_word);
            let quote_end = if starts_quote {
                quoted_end(&chars, index)
            } else {
                None
            };
            if let Some(end) = quote_end {
                out.push_str("<str>");
                index = end;
                continue;
            }
            let special = if !after_word && current.is_ascii_alphanumeric() {
                special_token(&chars, index)
            } else {
                None
            };
            if let Some((token, end)) = special {
                out.push_str(token);
                index = end;
                continue;
            }
            out.push(current);
            index += 1;
        }
        Ok(Self(out))
    }

    /// The template text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn quoted_end(chars: &[char], start: usize) -> Option<usize> {
    let quote = chars[start];
    let mut pos = start + 1;
    while pos < chars.len() {
        let current = chars[pos];
        if current == '\\' {
            pos += 2;
            continue;
        }
        let embedded = quote == '\''
            && chars
                .get(pos + 1)
                .is_some_and(|next| next.is_alphanumeric());
        if current == quote && !embedded {
            return Some(pos + 1);
        }
        pos += 1;
    }
    None
}

fn digit_run(chars: &[char], from: usize) -> usize {
    chars[from..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count()
}

fn number_end(chars: &[char], start: usize) -> usize {
    let mut end = start + digit_run(chars, start);
    if chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(char::is_ascii_digit) {
        end += 1 + digit_run(chars, end + 1);
    }
    end
}

fn uuid_end(chars: &[char], start: usize) -> Option<usize> {
    let end = start + 36;
    let slice = chars.get(start..end)?;
    let shaped = slice.iter().enumerate().all(|(position, c)| {
        if matches!(position, 8 | 13 | 18 | 23) {
            *c == '-'
        } else {
            c.is_ascii_hexdigit()
        }
    });
    let boundary = chars.get(end).is_none_or(|c| !c.is_alphanumeric());
    (shaped && boundary).then_some(end)
}

fn ip_end(chars: &[char], start: usize) -> Option<usize> {
    let mut pos = start;
    for group in 0..4 {
        let count = digit_run(chars, pos);
        if count == 0 || count > 3 {
            return None;
        }
        let value = chars[pos..pos + count]
            .iter()
            .fold(0_u32, |acc, c| acc * 10 + c.to_digit(10).unwrap_or(0));
        if value > 255 {
            return None;
        }
        pos += count;
        if group < 3 {
            if chars.get(pos) != Some(&'.') {
                return None;
            }
            pos += 1;
        }
    }
    let next = chars.get(pos);
    let dotted = next == Some(&'.') && chars.get(pos + 1).is_some_and(char::is_ascii_digit);
    let blocked = next.is_some_and(|c| c.is_alphanumeric()) || dotted;
    (!blocked).then_some(pos)
}

fn special_token(chars: &[char], start: usize) -> Option<(&'static str, usize)> {
    if let Some(end) = uuid_end(chars, start) {
        return Some(("<uuid>", end));
    }
    if let Some(end) = ip_end(chars, start) {
        return Some(("<ip>", end));
    }
    let run = chars[start..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let word = &chars[start..start + run];
    let prefixed = word.len() >= 3
        && word[0] == '0'
        && matches!(word[1], 'x' | 'X')
        && word[2..].iter().all(char::is_ascii_hexdigit);
    let long_hex = word.len() >= 8
        && word.iter().all(char::is_ascii_hexdigit)
        && word.iter().any(char::is_ascii_digit)
        && word.iter().any(char::is_ascii_alphabetic);
    if prefixed || long_hex {
        return Some(("<hex>", start + run));
    }
    chars[start]
        .is_ascii_digit()
        .then(|| ("<num>", number_end(chars, start)))
}
