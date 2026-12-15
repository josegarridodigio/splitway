//! What is printed ends up in screenshots, logs and conversations with agents.

/// Shortens the e-mail addresses in a text, leaving enough to tell them apart.
pub(crate) fn shorten_addresses(text: &str) -> String {
    let word = |word: &str| match word.split_once('@') {
        Some((user, domain)) if domain.contains('.') => {
            let first: String = user.chars().take(1).collect();
            format!("{first}…@{domain}")
        }
        _ => word.to_owned(),
    };
    text.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::shorten_addresses;

    #[test]
    fn only_addresses_are_shortened() {
        for (text, expected) in [
            ("ana@example.com", "a…@example.com"),
            (
                "ana@example.com · tail0000.ts.net",
                "a…@example.com · tail0000.ts.net",
            ),
            (
                "example.com (bot@example.com, aaaa)",
                "example.com (…@example.com, aaaa)",
            ),
            ("WORK", "WORK"),
            ("me@home", "me@home"),
            ("build.example.com → Office", "build.example.com → Office"),
            ("", ""),
        ] {
            assert_eq!(shorten_addresses(text), expected);
        }
    }
}
