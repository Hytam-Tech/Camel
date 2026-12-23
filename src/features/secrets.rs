//! Guesses whether copied text is a password, key, token or card number, so lists and toasts can hide it.

/// Tokens that say what they are. What follows the prefix must still look random (16 characters or more, a digit).
const PREFIXES: [&str; 27] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "whsec_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "npm_",
    "hf_",
    "pypi-",
    "dop_v1_",
    "SG.",
    "ya29.",
    "shpat_",
];

/// What the text seems to be, or None for ordinary text. It is a guess: short or plain-word passwords look like any
/// other word and are not found.
pub fn kind(text: &str) -> Option<&'static str> {
    let text = text.trim();
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY") {
        Some("Private key")
    } else if known_token(text) {
        Some("Token")
    } else if card(text) {
        Some("Card number")
    } else if text.chars().any(char::is_whitespace) {
        None
    } else if random(text) {
        Some("Key")
    } else if password(text) {
        Some("Password")
    } else {
        None
    }
}

fn known_token(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))).any(|w| {
        let jwt = w.starts_with("eyJ") && w.len() > 40 && w.matches('.').count() == 2;
        jwt || PREFIXES.iter().any(|p| w.strip_prefix(p).is_some_and(|rest| rest.len() >= 16 && rest.bytes().any(|b| b.is_ascii_digit())))
    })
}

/// A payment card number, in one piece or in the groups printed on the card, with a valid check digit.
fn card(text: &str) -> bool {
    let mut groups: Vec<&str> = Vec::new();
    for w in text.split(|c: char| !(c.is_alphanumeric() || c == '.')).map(|w| w.trim_matches('.')).filter(|w| !w.is_empty()) {
        if !w.bytes().all(|b| b.is_ascii_digit()) {
            groups.clear();
            continue;
        }
        groups.push(w);
        for n in 1..=groups.len().min(5) {
            let last = &groups[groups.len() - n..];
            let printed = matches!(last.iter().map(|g| g.len()).collect::<Vec<_>>()[..], [_] | [4, 4, 4, 4] | [4, 4, 4, 4, 3] | [4, 6, 5]);
            let digits = last.concat();
            let brand = matches!((digits.as_bytes()[0], digits.len()), (b'4', 13 | 16 | 19) | (b'2' | b'5' | b'6', 16) | (b'3', 15));
            if printed && brand && luhn(&digits) {
                return true;
            }
        }
    }
    false
}

fn luhn(digits: &str) -> bool {
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0') * if i % 2 == 1 { 2 } else { 1 };
            if d > 9 { d - 9 } else { d }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// A long token that jumps between digits, capitals and small letters far more often than names and words do. Commit
/// hashes and UUIDs are left alone: people copy them all day and they open nothing.
fn random(s: &str) -> bool {
    let b = s.as_bytes();
    let hex = |b: &[u8]| b.iter().all(u8::is_ascii_hexdigit);
    let uuid = b.len() == 36 && [8, 13, 18, 23].iter().all(|i| b[*i] == b'-');
    if !(20..=512).contains(&b.len()) || uuid || (b.len() == 40 && hex(b)) {
        return false;
    }
    if !b.iter().all(|c| c.is_ascii_alphanumeric() || b"-_+/=~".contains(c)) || !b.iter().any(u8::is_ascii_digit) || !b.iter().any(u8::is_ascii_alphabetic) {
        return false;
    }
    let class = |c: u8| (c.is_ascii_digit(), c.is_ascii_uppercase());
    let pairs = b.windows(2).filter(|w| w[0].is_ascii_alphanumeric() && w[1].is_ascii_alphanumeric());
    let (mut all, mut jumps) = (0, 0);
    for w in pairs {
        all += 1;
        // a capital before a small letter is how any word starts
        let word_start = w[0].is_ascii_uppercase() && w[1].is_ascii_lowercase();
        jumps += usize::from(class(w[0]) != class(w[1]) && !word_start);
    }
    jumps * 3 > all
}

/// One word with small letters, capitals, digits and a symbol, and none of the characters of links, paths and code.
fn password(s: &str) -> bool {
    (10..=64).contains(&s.len())
        && s.bytes().all(|c| c.is_ascii_graphic() && !b"()[]{}<>\"'`;=/\\|,:".contains(&c))
        && s.bytes().any(|c| c.is_ascii_lowercase())
        && s.bytes().any(|c| c.is_ascii_uppercase())
        && s.bytes().any(|c| c.is_ascii_digit())
        && s.bytes().any(|c| b"!@#$%^&*?~+".contains(&c))
        // an e-mail address
        && !s.split_once('@').is_some_and(|(_, host)| host.contains('.'))
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn secrets_are_found() {
        // put together here, so no scanner takes the test data for a leaked key
        let token = |prefix: &str| format!("{prefix}{}", "aB3dE5fG7hJ9kL1mN3pQ");
        for (text, want) in [
            (token("ghp_"), "Token"),
            (token("sk-proj-"), "Token"),
            (format!("OPENAI_API_KEY={}", token("sk-")), "Token"),
            (format!("curl -H 'Authorization: Bearer {}' https://api.example.com", token("glpat-")), "Token"),
            (["AKIA", "IOSFODNN7EXAMPLE"].concat(), "Token"),
            (["eyJhbGciOiJIUzI1NiJ9", "eyJzdWIiOiIxMjM0NTY3ODkwIn0", "dozjgNryP4J3jVmNHl0w5N"].join("."), "Token"),
            (["-----BEGIN OPENSSH ", "PRIVATE KEY-----\nb3BlbnNz\n-----END"].concat(), "Private key"),
            ("4111 1111 1111 1111".to_owned(), "Card number"),
            ("card 5555-5555-5555-4444, exp 12/28".to_owned(), "Card number"),
            ("378282246310005".to_owned(), "Card number"),
            ("wJalrXUtnFEMIK7MDENGbPxRfiCY3x9Zq2LkT8vB".to_owned(), "Key"),
            ("9f86d081884c7d659a2feaa0c55ad015".to_owned(), "Key"),
            ("  kX9$mP2vQ!7z\n".to_owned(), "Password"),
        ] {
            assert_eq!(kind(&text), Some(want), "{text}");
        }
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "",
            "hello",
            "Meet me at 10:30, room 4B. Bring the invoice!",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL1234567890abcDEF",
            "https://github.com/Hytam-Tech/Camel/releases/tag/v0.5.2",
            r"C:\Users\awe\Documents\Project2\Report Final v3.docx",
            r"D:\Project\Camel\target\release\camel.exe",
            "src/app/pages/Clipboard2/view_model.rs",
            "MyProject-v2.3.1-Windows-x64.zip",
            "2026-12-23-meeting-notes-v2",
            "getUserById2FromDatabase",
            "sk-learn-pipeline-example",
            "first.last42@Example.com",
            "+62 812 3456 7890",
            "4111 1111 1111 1112",
            "1766450000000",
            "0.4111111111111111",
            "550e8400-e29b-41d4-a716-446655440000",
            "1d93673a5b0c4e2f8d7a6b5c4d3e2f1a0b9c8d7e",
            "let total = items.iter().map(|i| i.price * 2).sum::<u32>();",
            "assert!(X1==y)",
            "夜空の星 2026",
        ] {
            assert_eq!(kind(text), None, "{text}");
        }
    }
}
