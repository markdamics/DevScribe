//! Text encodings: working out what a file is written in, and turning it
//! into the editor's UTF-8 buffer and back.
use std::borrow::Cow;

/// How a file's bytes map to text. Byte order marks are part of it, so a
/// file that had one keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Any single- or multi-byte legacy encoding.
    Legacy(&'static encoding_rs::Encoding),
}

impl Encoding {
    /// What the picker offers.
    pub const ALL: [Encoding; 14] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Legacy(encoding_rs::WINDOWS_1252),
        Encoding::Legacy(encoding_rs::WINDOWS_1250),
        Encoding::Legacy(encoding_rs::ISO_8859_2),
        Encoding::Legacy(encoding_rs::ISO_8859_15),
        Encoding::Legacy(encoding_rs::WINDOWS_1251),
        Encoding::Legacy(encoding_rs::KOI8_R),
        Encoding::Legacy(encoding_rs::SHIFT_JIS),
        Encoding::Legacy(encoding_rs::EUC_JP),
        Encoding::Legacy(encoding_rs::GB18030),
        Encoding::Legacy(encoding_rs::BIG5),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Legacy(encoding) => encoding.name(),
        }
    }

    /// The encoding a file is most likely in: a byte order mark decides,
    /// then valid UTF-8, then a guess from the byte patterns. `None` for
    /// something that doesn't look like text.
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [0xEF, 0xBB, 0xBF, ..] => return Some(Encoding::Utf8Bom),
            [0xFF, 0xFE, ..] => return Some(Encoding::Utf16Le),
            [0xFE, 0xFF, ..] => return Some(Encoding::Utf16Be),
            _ => {}
        }
        if std::str::from_utf8(bytes).is_ok() {
            return Some(Encoding::Utf8);
        }
        // Control characters other than whitespace and escape never show up
        // in legacy text, but nearly always do in images, archives and so on.
        let binary = |&b: &u8| matches!(b, 0..=8 | 14..=26 | 28..=31);
        if bytes.iter().take(64 * 1024).any(binary) {
            return None;
        }
        let mut detector = chardetng::EncodingDetector::new();
        detector.feed(bytes, true);
        let guess = Encoding::Legacy(detector.guess(None, false));
        // Windows-1252 gives every byte a character of its own, so whatever
        // the file really is, saving it unedited won't change it.
        let safe = guess.decode(bytes).is_some_and(|text| guess.encode(&text).is_ok_and(|back| back == bytes));
        Some(if safe { guess } else { Encoding::Legacy(encoding_rs::WINDOWS_1252) })
    }

    /// `bytes` as text. `None` if they aren't valid in this encoding, as
    /// saving the result would then not give the same file back.
    pub fn decode(self, bytes: &[u8]) -> Option<Cow<'_, str>> {
        match self {
            Encoding::Utf8 => std::str::from_utf8(bytes).ok().map(Cow::Borrowed),
            Encoding::Utf8Bom => {
                let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                std::str::from_utf8(body).ok().map(Cow::Borrowed)
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let bom: &[u8] = if self == Encoding::Utf16Le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] };
                let body = bytes.strip_prefix(bom).unwrap_or(bytes);
                if !body.len().is_multiple_of(2) {
                    return None;
                }
                let units = body.chunks_exact(2).map(|pair| {
                    let pair = [pair[0], pair[1]];
                    if self == Encoding::Utf16Le { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
                });
                char::decode_utf16(units).collect::<Result<String, _>>().ok().map(Cow::Owned)
            }
            Encoding::Legacy(encoding) => encoding.decode_without_bom_handling_and_without_replacement(bytes),
        }
    }

    /// `text` as bytes, or the first character this encoding has no code for.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, char> {
        match self {
            Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
            Encoding::Utf8Bom => Ok([b"\xEF\xBB\xBF", text.as_bytes()].concat()),
            Encoding::Utf16Le => Ok([0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()),
            Encoding::Utf16Be => Ok([0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect()),
            Encoding::Legacy(encoding) => {
                let (bytes, _, unmappable) = encoding.encode(text);
                if !unmappable {
                    return Ok(bytes.into_owned());
                }
                let mut buffer = [0; 4];
                Err(text.chars().find(|c| encoding.encode(c.encode_utf8(&mut buffer)).2).unwrap_or('?'))
            }
        }
    }
}

/// A text file's content and encoding. `Err(InvalidData)` for a file that
/// isn't text.
pub fn decode_detected(bytes: Vec<u8>) -> std::io::Result<(String, Encoding)> {
    let not_text = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a text file");
    let encoding = Encoding::detect(&bytes).ok_or_else(not_text)?;
    if encoding == Encoding::Utf8 {
        // Without copying, for the overwhelmingly common case.
        return String::from_utf8(bytes).map(|text| (text, encoding)).map_err(|_| not_text());
    }
    let text = encoding.decode(&bytes).ok_or_else(not_text)?.into_owned();
    Ok((text, encoding))
}

/// [`decode_detected`] for a file.
pub fn read_text(path: &std::path::Path) -> std::io::Result<(String, Encoding)> {
    decode_detected(std::fs::read(path)?)
}

#[cfg(test)]
#[path = "tests/encoding.rs"]
mod tests;
