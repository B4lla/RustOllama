#![allow(clippy::unwrap_used)]
use ai_persistence::{Language, PortablePreferences, Theme};
#[test]
fn roundtrip_only_typed_preferences() {
    for theme in [Theme::System, Theme::Light, Theme::Dark] {
        for language in [Language::English, Language::Spanish] {
            let p = PortablePreferences { theme, language };
            assert_eq!(PortablePreferences::parse_preview(&p.export()).unwrap(), p);
        }
    }
}
#[test]
fn reject_secret_unknown_duplicate_and_version() {
    for s in [
        "preferences-v1\ntheme=dark\nlanguage=en\napi_key=fixture\n",
        "preferences-v1\ntheme=dark\ntheme=light\nlanguage=en\n",
        "preferences-v2\ntheme=dark\nlanguage=en\n",
        "preferences-v1\ntheme=fixture\nlanguage=en\n",
        "preferences-v1\ntheme=dark\nlanguage=en",
        "preferences-v1\ntheme=dark\nlanguage=en\nowner=other\n",
    ] {
        assert!(PortablePreferences::parse_preview(s).is_err());
    }
}
