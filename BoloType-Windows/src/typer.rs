//! What to change in the text field so that it shows the dictation's text: how many characters to erase from the end
//! of what was typed, and what to type after that.

/// Characters typed so far by this dictation, and the text they should become. Returns (erase, insert).
pub fn diff(typed: &str, want: &str) -> (usize, String) {
    let mut common = 0; // bytes
    for ((i, a), b) in typed.char_indices().zip(want.chars()) {
        if a != b {
            break;
        }
        common = i + a.len_utf8();
    }
    let erase = typed[common..].chars().count();
    (erase, want[common..].to_string())
}

/// The text to type for a dictation that starts after `before` (the last character typed in this field, if known).
pub fn lead_space(before: Option<char>, text: &str) -> bool {
    let Some(b) = before else { return false };
    let Some(first) = text.chars().next() else { return false };
    !(b.is_whitespace() || "([{\"'".contains(b) || ".,!?;:)]}%।॥'\"".contains(first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs() {
        assert_eq!(diff("", "नमस्ते"), (0, "नमस्ते".into()));
        assert_eq!(diff("नमस्ते दुनि", "नमस्ते दुनिया"), (0, "या".into()));
        assert_eq!(diff("hello wrld", "hello world"), (3, "orld".into()));
        assert_eq!(diff("abc", "ab"), (1, "".into()));
    }

    #[test]
    fn spaces() {
        assert!(lead_space(Some('ै'), "अब"));
        assert!(!lead_space(Some(' '), "अब"));
        assert!(!lead_space(Some('a'), "."));
        assert!(!lead_space(None, "a"));
    }
}
