//! Replaces secret values in process output before it reaches a model or a
//! record, including values split across output chunks and common encodings.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

/// Values shorter than this many bytes are too common to replace safely.
pub const MIN_VALUE_LEN: usize = 4;

struct Form {
    pattern: String,
    replacement: String,
}

/// Replaces every occurrence of the secret values it was given with
/// `[secret <id>]`.
pub struct Redactor {
    by_first: HashMap<u8, Vec<Form>>,
    max_len: usize,
}

impl Redactor {
    /// Builds a redactor from `(id, value)` pairs.
    ///
    /// Values shorter than 4 bytes are ignored: they are too common to replace
    /// safely. Each value is also matched as its standard and URL-safe base64
    /// encodings (with and without padding) and its percent-encoding when that
    /// differs from the value.
    pub fn new(secrets: &[(String, String)]) -> Self {
        let mut forms: Vec<Form> = Vec::new();
        for (id, value) in secrets {
            if value.len() < MIN_VALUE_LEN {
                continue;
            }
            let replacement = format!("[secret {id}]");
            let bytes = value.as_bytes();
            let mut patterns = vec![
                value.clone(),
                STANDARD.encode(bytes),
                STANDARD_NO_PAD.encode(bytes),
                URL_SAFE.encode(bytes),
                URL_SAFE_NO_PAD.encode(bytes),
            ];
            // As a URL or a form would carry it, in either hex case.
            for form in [false, true] {
                for lower in [false, true] {
                    let encoded = percent_encode(bytes, form, lower);
                    if encoded != *value && !patterns.contains(&encoded) {
                        patterns.push(encoded);
                    }
                }
            }
            // As a JSON string would carry it: a harness's result event.
            if let Ok(quoted) = serde_json::to_string(value) {
                let escaped = quoted[1..quoted.len() - 1].to_owned();
                if escaped != *value && !patterns.contains(&escaped) {
                    patterns.push(escaped);
                }
            }
            for pattern in patterns {
                forms.push(Form {
                    pattern,
                    replacement: replacement.clone(),
                });
            }
        }
        forms.sort_by_key(|form| std::cmp::Reverse(form.pattern.len()));
        let max_len = forms.first().map_or(0, |form| form.pattern.len());
        let mut by_first: HashMap<u8, Vec<Form>> = HashMap::new();
        for form in forms {
            by_first
                .entry(form.pattern.as_bytes()[0])
                .or_default()
                .push(form);
        }
        Self { by_first, max_len }
    }

    /// Redacts a whole text.
    pub fn redact(&self, text: &str) -> String {
        self.redact_up_to(text, text.len()).0
    }

    /// Starts a streaming redaction over chunks of process output.
    pub fn stream(&self) -> RedactStream<'_> {
        RedactStream {
            redactor: self,
            pending: String::new(),
        }
    }

    /// Returns true when there are no secret forms to replace.
    pub fn is_empty(&self) -> bool {
        self.by_first.is_empty()
    }

    /// Redacts from the start of `text` up to the char boundary `limit`,
    /// returning the output and the byte offset consumed.
    fn redact_up_to(&self, text: &str, limit: usize) -> (String, usize) {
        let mut out = String::new();
        let mut i = 0;
        while i < limit {
            if let Some(form) = self.longest_at(text, i) {
                // A value overlapping this one hides with it: no part of
                // either shows.
                let mut end = i + form.pattern.len();
                let mut j = i + 1;
                while j < end {
                    if text.is_char_boundary(j)
                        && let Some(other) = self.longest_at(text, j)
                    {
                        end = end.max(j + other.pattern.len());
                    }
                    j += 1;
                }
                out.push_str(&form.replacement);
                i = end;
            } else {
                let ch = text[i..].chars().next().expect("char boundary");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        (out, i)
    }

    /// Longest form starting at char boundary `i`, or none.
    fn longest_at(&self, text: &str, i: usize) -> Option<&Form> {
        let candidates = self.by_first.get(&text.as_bytes()[i])?;
        let rest = &text[i..];
        candidates
            .iter()
            .find(|form| rest.starts_with(&form.pattern))
    }
}

/// Streaming redaction that holds back the tail needed to match a value
/// split across chunks.
pub struct RedactStream<'a> {
    redactor: &'a Redactor,
    pending: String,
}

impl<'a> RedactStream<'a> {
    /// Consumes a chunk and returns the part safe to emit now.
    ///
    /// Keeps back at most the longest form length minus one byte (rounded down
    /// to a UTF-8 character boundary), so a value split across chunks is still
    /// replaced without ever splitting a character.
    pub fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        // Room for a value and one overlapping it.
        let hold = (2 * self.redactor.max_len).saturating_sub(1);
        let mut limit = self.pending.len().saturating_sub(hold);
        while limit > 0 && !self.pending.is_char_boundary(limit) {
            limit -= 1;
        }
        let (out, consumed) = self.redactor.redact_up_to(&self.pending, limit);
        self.pending.drain(..consumed);
        out
    }

    /// Flushes the remaining buffered text, redacted.
    pub fn finish(self) -> String {
        self.redactor.redact(&self.pending)
    }
}

impl std::fmt::Debug for Redactor {
    /// Never the values or their forms.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let forms: usize = self.by_first.values().map(Vec::len).sum();
        formatter
            .debug_struct("Redactor")
            .field("forms", &forms)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for RedactStream<'_> {
    /// Never the text held back, which may hold a value.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RedactStream")
            .field("held", &self.pending.len())
            .finish_non_exhaustive()
    }
}

/// Takes the text at the start of `pending` that is whole UTF-8, an invalid
/// byte shown as U+FFFD, and leaves an incomplete character at the end for
/// the next read.
pub fn take_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(text) => {
                out.push_str(text);
                pending.clear();
                return out;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..valid]).unwrap_or_default());
                match error.error_len() {
                    Some(bad) => {
                        out.push('\u{FFFD}');
                        pending.drain(..valid + bad);
                    }
                    None => {
                        pending.drain(..valid);
                        return out;
                    }
                }
            }
        }
    }
}

/// Percent-encodes everything outside the RFC 3986 unreserved set; `form`
/// writes a space as `+`, `lower` uses lowercase hex.
fn percent_encode(bytes: &[u8], form: bool, lower: bool) -> String {
    let hex: &[u8; 16] = if lower {
        b"0123456789abcdef"
    } else {
        b"0123456789ABCDEF"
    };
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else if form && byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(hex[(byte >> 4) as usize] as char);
            out.push(hex[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(id: &str, value: &str) -> (String, String) {
        (id.to_owned(), value.to_owned())
    }

    #[test]
    fn replaces_a_value_in_the_middle_of_text() {
        let redactor = Redactor::new(&[pair("api", "sk-live-9876")]);
        assert!(!redactor.is_empty());
        assert_eq!(
            redactor.redact("token=sk-live-9876&ok=yes"),
            "token=[secret api]&ok=yes"
        );
    }

    #[test]
    fn longest_match_wins_when_values_overlap() {
        let secrets = [pair("short", "secret"), pair("long", "secret-token-42")];
        for order in [[0, 1], [1, 0]] {
            let ordered: Vec<_> = order.iter().map(|&i| secrets[i].clone()).collect();
            let redactor = Redactor::new(&ordered);
            assert_eq!(
                redactor.redact("prefix secret-token-42 suffix"),
                "prefix [secret long] suffix"
            );
        }
    }

    #[test]
    fn replaces_base64_and_url_safe_base64_with_and_without_padding() {
        // "sk?>>secret42": standard base64 has `/` and `==`, URL-safe has `_`.
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        for form in [
            "sk?>>secret42",
            "c2s/Pj5zZWNyZXQ0Mg==",
            "c2s/Pj5zZWNyZXQ0Mg",
            "c2s_Pj5zZWNyZXQ0Mg==",
            "c2s_Pj5zZWNyZXQ0Mg",
        ] {
            assert_eq!(
                redactor.redact(&format!("payload={form};ok")),
                "payload=[secret k1];ok"
            );
        }
    }

    #[test]
    fn replaces_percent_encoded_value() {
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        assert_eq!(
            redactor.redact("q=sk%3F%3E%3Esecret42&x=1"),
            "q=[secret k1]&x=1"
        );
    }

    #[test]
    fn short_values_are_ignored() {
        let redactor = Redactor::new(&[pair("tiny", "abc")]);
        assert!(redactor.is_empty());
        assert_eq!(redactor.redact("abc YWJj same"), "abc YWJj same");
    }

    #[test]
    fn streaming_at_every_split_equals_whole_text_redaction() {
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        let text = "before sk?>>secret42 middle c2s_Pj5zZWNyZXQ0Mg== after";
        let expected = redactor.redact(text);
        for split in 0..=text.len() {
            if !text.is_char_boundary(split) {
                continue;
            }
            let mut stream = redactor.stream();
            let mut out = stream.push(&text[..split]);
            out.push_str(&stream.push(&text[split..]));
            out.push_str(&stream.finish());
            assert_eq!(out, expected, "split at {split}");
        }
    }

    #[test]
    fn streaming_one_character_at_a_time_equals_whole_text_redaction() {
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        let text = "one c2s/Pj5zZWNyZXQ0Mg two sk%3F%3E%3Esecret42 three";
        let expected = redactor.redact(text);
        let mut stream = redactor.stream();
        let mut out = String::new();
        for ch in text.chars() {
            let mut buf = [0u8; 4];
            out.push_str(&stream.push(ch.encode_utf8(&mut buf)));
        }
        out.push_str(&stream.finish());
        assert_eq!(out, expected);
    }

    #[test]
    fn streaming_with_multibyte_characters_around_the_boundary() {
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        let text = "héllo 🎉 sk?>>secret42 café 🚀 c2s_Pj5zZWNyZXQ0Mg== fin";
        let expected = redactor.redact(text);
        let boundaries: Vec<usize> = text
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect();
        for &split in &boundaries {
            let mut stream = redactor.stream();
            let mut out = stream.push(&text[..split]);
            out.push_str(&stream.push(&text[split..]));
            out.push_str(&stream.finish());
            assert_eq!(out, expected, "split at {split}");
        }
    }

    #[test]
    fn streaming_holds_back_at_most_the_longest_form() {
        let redactor = Redactor::new(&[pair("k1", "sk?>>secret42")]);
        let mut stream = redactor.stream();
        assert_eq!(stream.push("short"), "");
        assert_eq!(stream.finish(), "short");
    }

    #[test]
    fn overlapping_values_leave_no_part_of_either() {
        let redactor = Redactor::new(&[
            pair("a", "old-secret"),
            pair("b", "secret-long-token-value-1234"),
        ]);
        let text = "x old-secret-long-token-value-1234 y";
        let whole = redactor.redact(text);
        assert!(!whole.contains("long-token"), "{whole}");
        assert!(
            whole.starts_with("x [secret ") && whole.ends_with("] y"),
            "{whole}"
        );
        for split in 0..=text.len() {
            let mut stream = redactor.stream();
            let mut out = stream.push(&text[..split]);
            out.push_str(&stream.push(&text[split..]));
            out.push_str(&stream.finish());
            assert_eq!(out, whole, "split at {split}");
        }
    }

    #[test]
    fn json_escaped_values_are_replaced() {
        let value = "line1\nline2\"q\\z";
        let redactor = Redactor::new(&[pair("k", value)]);
        let escaped = serde_json::to_string(value).expect("json");
        let line = format!("{{\"type\":\"result\",\"result\":{escaped}}}");
        let redacted = redactor.redact(&line);
        assert!(redacted.contains("[secret k]"), "{redacted}");
        assert!(!redacted.contains("line2"), "{redacted}");
    }

    #[test]
    fn lowercase_and_form_percent_encodings_are_replaced() {
        let redactor = Redactor::new(&[pair("k", "sk?>> secret42")]);
        for form in [
            "sk%3f%3e%3e%20secret42",
            "sk%3F%3E%3E+secret42",
            "sk%3f%3e%3e+secret42",
        ] {
            assert_eq!(
                redactor.redact(&format!("q={form}")),
                "q=[secret k]",
                "{form}"
            );
        }
    }

    #[test]
    fn utf8_is_taken_whole_even_after_an_invalid_byte() {
        let mut pending = b"a\xFFcaf\xC3".to_vec();
        assert_eq!(take_utf8(&mut pending), "a\u{FFFD}caf");
        assert_eq!(pending, b"\xC3");
        pending.extend_from_slice(b"\xA9!");
        assert_eq!(
            take_utf8(&mut pending),
            "caf\u{e9}!".trim_start_matches("caf")
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn a_debug_print_shows_no_value() {
        let redactor = Redactor::new(&[pair("k", "sk-debug-v4lue")]);
        let printed = format!("{redactor:?} {:?}", redactor.stream());
        assert!(!printed.contains("sk-debug-v4lue"), "{printed}");
    }

    #[test]
    fn empty_redactor_returns_text_unchanged() {
        let redactor = Redactor::new(&[]);
        assert!(redactor.is_empty());
        assert_eq!(redactor.redact("no secrets here"), "no secrets here");

        let mut stream = redactor.stream();
        assert_eq!(stream.push("no "), "no ");
        assert_eq!(stream.push("secrets "), "secrets ");
        assert_eq!(stream.push("here"), "here");
        assert_eq!(stream.finish(), "");
    }
}
