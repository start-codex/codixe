//! The language an app starts in. On-screen words stay in each app.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    English,
    Spanish,
}

/// `apple_languages` is the macOS `AppleLanguages` list. `lang` is `LC_ALL` or `LANG`.
pub fn locale_from_preferences(apple_languages: Option<&str>, lang: &str) -> Locale {
    if apple_languages
        .is_some_and(|languages| languages.to_ascii_lowercase().contains("\"es"))
    {
        return Locale::Spanish;
    }
    if lang.to_ascii_lowercase().starts_with("es") {
        Locale::Spanish
    } else {
        Locale::English
    }
}

pub fn initial_locale() -> Locale {
    let apple_languages = read_apple_languages();
    let lang = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default();
    locale_from_preferences(apple_languages.as_deref(), &lang)
}

fn read_apple_languages() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            .ok()?;
        if output.status.success() {
            return Some(String::from_utf8_lossy(&output.stdout).into_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_macos_list_wins() {
        assert_eq!(
            locale_from_preferences(Some("(\n    \"es-CO\",\n    \"en-US\"\n)"), "en_US.UTF-8"),
            Locale::Spanish
        );
    }

    #[test]
    fn language_variable_is_the_fallback() {
        assert_eq!(locale_from_preferences(None, "es_CO.UTF-8"), Locale::Spanish);
        assert_eq!(
            locale_from_preferences(Some("(\n    \"en-US\"\n)"), "C"),
            Locale::English
        );
    }
}
