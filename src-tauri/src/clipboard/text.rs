//! Repairs text that was decoded with the wrong character set on the way into
//! the clipboard.
//!
//! Some remote-desktop / HTML-clipboard producers write raw UTF-8 bytes into a
//! `CF_UNICODETEXT` slot. `clipboard-rs` reads that format as UTF-16LE, so every
//! pair of UTF-8 bytes turns into one CJK-looking char (`Ve` -> U+6556, `rs` ->
//! U+7372, ...). The result is a valid Rust string full of rare ideographs, so
//! no amount of UTF-8 validation at the call site can catch it.
//!
//! The reverse transform is unambiguous: encode back to UTF-16LE bytes and try
//! a *strict* UTF-8 decode. The guard rails below only accept the repair when
//! the recovered text is dramatically more "normal" than what we received,
//! which keeps genuine CJK text (whose UTF-16LE bytes are not valid UTF-8) and
//! plain ASCII (which would produce embedded NULs) from being rewritten.

/// Characters expected in ordinary clipboard text: ASCII, common whitespace,
/// CJK Unified Ideographs, CJK punctuation/symbols and full-width forms.
fn is_common(ch: char) -> bool {
    let code = ch as u32;
    ch.is_ascii_graphic()
        || matches!(ch, ' ' | '\r' | '\n' | '\t')
        || (0x4E00..=0x9FFF).contains(&code)
        || (0x3000..=0x303F).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
}

fn common_ratio(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let common = text.chars().filter(|ch| is_common(*ch)).count();
    common as f64 / text.chars().count() as f64
}

/// Returns the repaired text when `text` is almost certainly a UTF-8 payload
/// that was read as UTF-16LE. `None` means "leave the original untouched".
///
/// Conditions, all of which must hold:
/// 1. the original text does not already look like ordinary text;
/// 2. re-encoding to UTF-16LE yields a byte string that is strictly valid UTF-8.
///    An odd-length payload pairs its last byte with the NUL terminator, so the
///    re-encoded bytes end with one extra NUL; that variant is tried as well;
/// 3. the decoded text contains no NUL / control characters beyond whitespace.
///
/// Strict UTF-8 validation is the real guard: genuine CJK or ASCII text re-encoded
/// from UTF-16LE almost never forms valid UTF-8. The recovered text is not ratio
/// filtered, because real documents contain emoji, curly quotes and other
/// punctuation outside the common ranges and must not block the repair.
pub fn repair_mojibake(text: &str) -> Option<String> {
    if text.chars().count() < 8 || common_ratio(text) >= 0.95 {
        return None;
    }

    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }

    let mut candidates: Vec<&[u8]> = vec![bytes.as_slice()];
    if bytes.last() == Some(&0) {
        candidates.push(&bytes[..bytes.len() - 1]);
    }
    candidates
        .into_iter()
        .find_map(|candidate| accept_repaired(candidate.to_vec()))
}

fn accept_repaired(bytes: Vec<u8>) -> Option<String> {
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded.chars().count() < 4 {
        return None;
    }
    if decoded
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
    {
        return None;
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds the mojibake a remote clipboard bridge produces when it writes a UTF-8
    /// payload into a CF_UNICODETEXT slot: pairs of bytes become UTF-16LE units.
    fn garbled_from_utf8(text: &str) -> String {
        let mut bytes = text.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16(&units).expect("paired bytes are valid UTF-16")
    }

    #[test]
    fn repairs_utf8_read_as_utf16le() {
        // The actual prefix of the weibo CF_HTML fragment saved in history.
        let garbled = "敖獲潩㩮⸰ഹ匊慴瑲呈䱍〺〰〰〰㔱";
        let repaired = repair_mojibake(garbled).expect("garbled text should be repaired");
        assert!(repaired.starts_with("Version:0.9\r\nStartHTML:"));
    }

    #[test]
    fn leaves_ascii_alone() {
        // ASCII re-encoded as UTF-16LE decodes cleanly but is full of NULs.
        assert!(repair_mojibake("SELECT * FROM clipboard_history WHERE id = 42").is_none());
    }

    #[test]
    fn leaves_chinese_alone() {
        assert!(repair_mojibake("标准计划保险方案介绍：责任项目名称、保险责任简要描述").is_none());
    }

    #[test]
    fn leaves_short_text_alone() {
        assert!(repair_mojibake("敖獲潩㩮").is_none());
    }

    #[test]
    fn repaired_text_is_mostly_common() {
        let garbled = "敖獲潩㩮⸰ഹ匊慴瑲呈䱍〺〰〰〰㔱";
        let repaired = repair_mojibake(garbled).unwrap();
        assert!(common_ratio(&repaired) >= 0.99);
    }

    #[test]
    fn repairs_odd_length_payloads() {
        // 11 CJK characters -> 33 UTF-8 bytes, so the last byte pairs with the
        // terminator and re-encoding leaves an extra trailing NUL.
        let original = "测试奇数长度的中文内容";
        assert_eq!(original.len() % 2, 1);
        let garbled = garbled_from_utf8(original);
        assert_eq!(repair_mojibake(&garbled), Some(original.to_string()));
    }

    #[test]
    fn repairs_payloads_with_punctuation_and_emoji() {
        let original = "“测试”文档……😀 内容包括标点符号和表情";
        let garbled = garbled_from_utf8(original);
        assert_eq!(repair_mojibake(&garbled), Some(original.to_string()));
    }
}
