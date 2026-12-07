//! Player names: the rules, and the "skeleton" that makes them unique.
//!
//! Both the server and the client use this, so the game can say what is wrong with a name as it is typed and the
//! server still decides. Two names that only differ by case, spacing, underscores or look-alike characters
//! (`Neel`, `NEEL`, `Ne_el`, `NeeI`, `N33l`) have the same skeleton, and the server keeps a UNIQUE index on the
//! skeleton, so one claim wins even when two players race for it.

pub const MIN_LEN: usize = 3;
pub const MAX_LEN: usize = 16;
/// The same character may repeat at most this many times in a row.
const MAX_REPEAT: usize = 3;
/// A name must keep at least this many characters once look-alikes and repeats are folded.
const MIN_SKELETON: usize = 3;

const BLOCKLIST: &str = include_str!("names_blocklist.txt");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    TooShort,
    TooLong,
    BadCharacter(char),
    MustStartWithLetter,
    BadSeparator,
    TooRepetitive,
    TooPlain,
    Reserved,
    NotAllowed,
}

impl NameError {
    /// A sentence the player can read.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::TooShort => format!("Use at least {MIN_LEN} characters."),
            Self::TooLong => format!("Use at most {MAX_LEN} characters."),
            Self::BadCharacter(c) => {
                format!("'{c}' is not allowed. Use letters, numbers, spaces and _.")
            }
            Self::MustStartWithLetter => "Start with a letter.".to_owned(),
            Self::BadSeparator => {
                "No spaces or underscores at the end, and no two in a row.".to_owned()
            }
            Self::TooRepetitive => "Too many repeated characters.".to_owned(),
            Self::TooPlain => "That name is too plain. Add some letters.".to_owned(),
            Self::Reserved => "That name is reserved.".to_owned(),
            Self::NotAllowed => "That name is not allowed.".to_owned(),
        }
    }
}

/// The skeleton of a name: lower case, look-alikes folded, separators removed, repeats collapsed.
#[must_use]
pub fn skeleton(name: &str) -> String {
    let mut folded = String::with_capacity(name.len());
    for c in name.chars().flat_map(char::to_lowercase) {
        match c {
            ' ' | '_' | '-' | '.' => {}
            '0' => folded.push('o'),
            '1' | 'i' | '|' | '!' => folded.push('l'),
            '3' => folded.push('e'),
            '4' | '@' => folded.push('a'),
            '5' | '$' => folded.push('s'),
            '7' => folded.push('t'),
            '8' => folded.push('b'),
            other => folded.push(other),
        }
    }
    let folded = folded.replace("rn", "m").replace("vv", "w");
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

fn is_blocked(skeleton: &str) -> bool {
    BLOCKLIST
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .any(|word| {
            let word = self::skeleton(word);
            // a short word only blocks a name that is nothing but that word (so "kkk" does not catch every K)
            if word.chars().count() < 4 {
                skeleton == word
            } else {
                skeleton.contains(&word)
            }
        })
}

/// Does free text (a bio) contain a blocked word, with look-alikes and spacing folded away?
#[must_use]
pub fn is_text_blocked(text: &str) -> bool {
    is_blocked(&skeleton(text))
}

/// Check a name against the rules. Returns the trimmed name when it is acceptable.
///
/// # Errors
/// The first rule the name breaks.
pub fn validate(raw: &str) -> Result<String, NameError> {
    let name = raw.trim();
    let len = name.chars().count();
    if len < MIN_LEN {
        return Err(NameError::TooShort);
    }
    if len > MAX_LEN {
        return Err(NameError::TooLong);
    }
    if let Some(c) = name
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == ' '))
    {
        return Err(NameError::BadCharacter(c));
    }
    let chars: Vec<char> = name.chars().collect();
    if !chars[0].is_ascii_alphabetic() {
        return Err(NameError::MustStartWithLetter);
    }
    let separator = |c: char| c == '_' || c == ' ';
    if separator(chars[chars.len() - 1])
        || chars.windows(2).any(|w| separator(w[0]) && separator(w[1]))
    {
        return Err(NameError::BadSeparator);
    }
    if chars
        .windows(MAX_REPEAT + 1)
        .any(|w| w.iter().all(|c| *c == w[0]))
    {
        return Err(NameError::TooRepetitive);
    }
    let key = skeleton(name);
    if key.chars().count() < MIN_SKELETON {
        return Err(NameError::TooPlain);
    }
    if key.starts_with("guest") {
        return Err(NameError::Reserved);
    }
    if is_blocked(&key) {
        return Err(NameError::NotAllowed);
    }
    Ok(name.to_owned())
}

/// Other names worth trying when `name` is taken: the same name with a short number or a different ending.
/// They are not checked against the rules or the database; the caller does that.
#[must_use]
pub fn suggestions(name: &str, seed: u64) -> Vec<String> {
    let base: String = name
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(MAX_LEN - 3)
        .collect();
    let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut out = Vec::new();
    for ending in ["", "_", "x"] {
        let n = next() % 900 + 100;
        out.push(format!("{base}{ending}{n}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_alikes_share_a_skeleton() {
        let k = skeleton("Neel");
        for other in ["NEEL", "ne_el", "Ne el", "NeeI", "N33l", "n3e1", "Neeel"] {
            assert_eq!(skeleton(other), k, "{other}");
        }
        assert_ne!(skeleton("Neelan"), k);
        assert_eq!(skeleton("rnarcus"), skeleton("marcus"));
    }

    #[test]
    fn good_names_pass() {
        for name in ["Neel", "Ravi_K", "Iron Duke", "Aria7", "  Padded  "] {
            assert!(validate(name).is_ok(), "{name}");
        }
        assert_eq!(validate("  Padded  ").unwrap(), "Padded");
    }

    #[test]
    fn bad_names_say_why() {
        assert_eq!(validate("ab"), Err(NameError::TooShort));
        assert_eq!(validate("abcdefghijklmnopq"), Err(NameError::TooLong));
        assert_eq!(validate("Neel!"), Err(NameError::BadCharacter('!')));
        assert_eq!(validate("1Neel"), Err(NameError::MustStartWithLetter));
        assert_eq!(validate("_Neel"), Err(NameError::MustStartWithLetter));
        assert_eq!(validate("Ne__el"), Err(NameError::BadSeparator));
        assert_eq!(validate("Neel_"), Err(NameError::BadSeparator));
        assert_eq!(validate("Neeeeel"), Err(NameError::TooRepetitive));
        assert_eq!(validate("Illl"), Err(NameError::TooPlain));
        assert_eq!(validate("Nooooel"), Err(NameError::TooRepetitive));
        assert_eq!(validate("Il1"), Err(NameError::TooPlain));
        assert_eq!(validate("guest_12"), Err(NameError::Reserved));
        assert_eq!(validate("Admin"), Err(NameError::NotAllowed));
        assert_eq!(validate("xX_4dm1n_Xx"), Err(NameError::NotAllowed));
        assert_eq!(validate("Sh1tlord"), Err(NameError::NotAllowed));
    }

    #[test]
    fn suggestions_are_valid_shapes() {
        for s in suggestions("Neel", 7) {
            assert!(validate(&s).is_ok(), "{s}");
        }
        assert_eq!(suggestions("Neel", 7).len(), 3);
    }
}
