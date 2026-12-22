//! Yandex Music desktop app identity, validated against the Microsoft Store package.
pub const STATION_NAME: &str = "Yandex Music";
pub fn is_session(id: &str) -> bool {
    id.eq_ignore_ascii_case("A025C540.Yandex.Music_vfvw9svesycw6!App")
        || id.eq_ignore_ascii_case("ru.yandex.desktop.music")
}
pub fn is_process(name: &str) -> bool {
    name.eq_ignore_ascii_case("Y.Music.exe")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_only_yandex_music() {
        assert!(is_session("A025C540.Yandex.Music_vfvw9svesycw6!App"));
        assert!(is_session("ru.yandex.desktop.music"));
        assert!(!is_session("YandexBrowser"));
        assert!(!is_session("Spotify.exe"));
        assert!(is_process("Y.Music.exe"));
        assert!(!is_process("browser.exe"));
    }
}
