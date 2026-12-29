//! Names from channels, share input and imports are untrusted.

const MAX_BYTES: usize = 240;

/// Make a single path component that is safe on Windows, macOS, Linux and Android.
pub fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        // Drop controls and bidirectional overrides ("gpj.exe" tricks).
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        })
        .map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    s = s.trim().trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() || s == "." || s == ".." {
        return "unnamed".into();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if reserved {
        s.insert(0, '_');
    }
    truncate(&s)
}

/// Shorten to a byte limit, keeping the extension.
fn truncate(s: &str) -> String {
    if s.len() <= MAX_BYTES {
        return s.to_string();
    }
    let (stem, ext) = split_ext(s);
    let ext = if ext.len() > 20 { "" } else { ext };
    let mut end = MAX_BYTES - ext.len();
    while !stem.is_char_boundary(end.min(stem.len())) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end.min(stem.len())])
}

pub fn split_ext(s: &str) -> (&str, &str) {
    match s.rfind('.') {
        Some(i) if i > 0 => s.split_at(i),
        _ => (s, ""),
    }
}

/// "photo.jpg" -> "photo (2).jpg", until `taken` returns false.
pub fn unique(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    (2..)
        .map(|n| truncate(&format!("{stem} ({n}){ext}")))
        .find(|c| !taken(c))
        .expect("an unused suffix always exists")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_neutralised() {
        for bad in ["..", ".", "", "   ", "...."] {
            assert_eq!(sanitize(bad), "unnamed");
        }
        assert_eq!(sanitize("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(sanitize("a\u{202E}gpj.exe"), "agpj.exe");
        assert_eq!(sanitize("CON.txt"), "_CON.txt");
        let long = format!("{}.tar.gz", "é".repeat(400));
        let out = sanitize(&long);
        assert!(out.len() <= MAX_BYTES && out.ends_with(".gz"));
    }

    #[test]
    fn unique_suffixes() {
        assert_eq!(
            unique("a.txt", |n| n == "a.txt" || n == "a (2).txt"),
            "a (3).txt"
        );
    }
}
