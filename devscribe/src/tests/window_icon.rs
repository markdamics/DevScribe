use super::*;

#[test]
fn each_mode_has_a_valid_window_icon() {
    // `window_icon` panics on a wrong-sized buffer; catch that here instead
    // of at startup.
    for rgba in [ICON_RGBA, NOTES_ICON_RGBA] {
        assert_eq!(rgba.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
    }
    window_icon(AppMode::Code);
    window_icon(AppMode::Markdown);
}

#[test]
fn notes_icon_differs_from_the_code_icon() {
    assert_ne!(ICON_RGBA, NOTES_ICON_RGBA);
}
