use super::*;

fn round_trip(bytes: &[u8]) -> (String, Encoding) {
    let (text, encoding) = decode_detected(bytes.to_vec()).unwrap();
    assert_eq!(encoding.encode(&text).unwrap(), bytes, "{encoding:?}");
    (text, encoding)
}

#[test]
fn files_come_back_byte_for_byte() {
    assert_eq!(round_trip("grüße".as_bytes()), ("grüße".into(), Encoding::Utf8));
    assert_eq!(round_trip(b"\xEF\xBB\xBFhi"), ("hi".into(), Encoding::Utf8Bom));
    assert_eq!(round_trip(b"\xFF\xFEh\0i\0"), ("hi".into(), Encoding::Utf16Le));
    assert_eq!(round_trip(b"\xFE\xFF\0h\0i"), ("hi".into(), Encoding::Utf16Be));
    let (text, encoding) = round_trip(b"// Gr\xFC\xDFe aus K\xF6ln, sch\xF6ne Stra\xDFe\n");
    assert_eq!(text, "// Grüße aus Köln, schöne Straße\n");
    assert!(matches!(encoding, Encoding::Legacy(_)));
}

#[test]
fn binary_files_are_not_text() {
    assert!(decode_detected(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec()).is_err());
    assert!(decode_detected(b"\xFF\xFEa".to_vec()).is_err());
}

#[test]
fn encoding_reports_what_does_not_fit() {
    let latin = Encoding::Legacy(encoding_rs::WINDOWS_1252);
    assert_eq!(latin.encode("ü"), Ok(vec![0xFC]));
    assert_eq!(latin.encode("ü → x"), Err('→'));
    assert!(Encoding::ALL.iter().all(|e| e.encode("plain").is_ok()));
}
