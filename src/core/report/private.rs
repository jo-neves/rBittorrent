//! Takes private details out of text that the user may share, such as the app's log.
//!
//! This is the second line of defence. Code that logs leaves names and addresses out to begin with,
//! but errors from the system and from libtorrent can still have them.

use regex::{Captures, Regex};
use std::{borrow::Cow, net::Ipv6Addr, sync::LazyLock};

/// What to look for, and what to write instead. The order matters: a link contains addresses and
/// hashes, so it has to go first.
static PATTERNS: LazyLock<[(Regex, &str); 5]> = LazyLock::new(|| {
    [
        // To the end, because the names in a magnet link can have spaces.
        (r"(?i)magnet:.*", "<link>"),
        (r"(?i)\b[a-z][a-z0-9+.-]*://\S*", "<address>"),
        // Also to the end, because nothing marks where a path with spaces stops. The error number
        // says enough about what went wrong.
        (
            r#"(?P<before>^|[\s"'`(=:])(?:~?/|[A-Za-z]:[\\/]|\\\\)\S.*?(?P<number> \(os error \d+\))?$"#,
            "$before<path>$number",
        ),
        (r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b", "<address>"),
        // Names of computers and files.
        (r"\b[\w-]+(?:\.[\w-]+)*\.\p{L}[\p{L}\p{N}]+\b(?::\d+)?", "<name>"),
    ]
    .map(|(pattern, replacement)| (regex(pattern), replacement))
});
/// Anything that could be an IPv6 address, with its network interface and port.
static IPV6: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\[?(?P<ip>[0-9A-Fa-f]*:[0-9A-Fa-f:.]*:[0-9A-Fa-f.]*)(?:%\w+)?(?:\]:\d+|\])?")
});
/// Anything that could be a hash or a passkey.
static KEY: LazyLock<Regex> = LazyLock::new(|| regex(r"\b[A-Za-z0-9]{16,}\b"));
/// To the last quote, because the quoted text can have quotes too.
static QUOTED: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?s)[`"].*[`"]"#));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the patterns in this file are valid")
}

/// Returns one line of text without links, addresses, paths, file names, hashes and passkeys.
pub fn scrub(text: &str) -> String {
    let mut text = text.replace(char::is_control, " ");
    for (pattern, replacement) in PATTERNS.iter() {
        if let Cow::Owned(scrubbed) = pattern.replace_all(&text, *replacement) {
            text = scrubbed;
        }
    }
    let text = KEY.replace_all(&text, |found: &Captures| {
        let word = &found[0];
        // Few words are this long, and none have digits.
        let is_key = word.len() >= 28
            || word.contains(|it: char| it.is_ascii_digit())
                && word.contains(|it: char| it.is_ascii_alphabetic());
        if is_key { "<id>" } else { word }.to_owned()
    });
    IPV6.replace_all(&text, |found: &Captures| {
        // The time of day looks similar.
        let is_address = found["ip"].parse::<Ipv6Addr>().is_ok();
        if is_address { "<address>" } else { &found[0] }.to_owned()
    })
    .into_owned()
}

/// Like `scrub`, but also leaves out quoted text. Rust quotes the text that caused a panic.
pub fn scrub_panic(message: &str) -> String {
    scrub(&QUOTED.replace(message, "<text>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_private_details() {
        for (text, expected) in [
            (
                "Bad link magnet:?xt=urn:btih:abc&dn=My film",
                "Bad link <link>",
            ),
            (
                "Tracker https://t.example.org:443/a1b2/announce?x=1 timed out",
                "Tracker <address> timed out",
            ),
            (
                "No route to 192.168.1.20:6881 today",
                "No route to <address> today",
            ),
            ("No route to [2001:db8::1]:6881", "No route to <address>"),
            ("No route to fe80::1%eth0", "No route to <address>"),
            (
                "Host tracker.example.org:6969 is down",
                "Host <name> is down",
            ),
            ("Can't write My.Film.2026.mkv", "Can't write <name>"),
            ("Can't write Фильм.2026.mkv", "Can't write <name>"),
            ("Host пример.рф:6969 is down", "Host <name> is down"),
            (
                "Torrent 3b2a1c9d8e7f60514233445566778899aabbccdd failed",
                "Torrent <id> failed",
            ),
            ("Key MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43U", "Key <id>"),
            ("Passkey abcdefghijklmnopq1", "Passkey <id>"),
            ("Passkey 1f2e3d4c5b6a7988 unknown", "Passkey <id> unknown"),
        ] {
            assert_eq!(scrub(text), expected);
        }
    }

    #[test]
    fn hides_whole_paths_but_keeps_the_error_number() {
        for (text, expected) in [
            (
                "We couldn't open /home/ana/My: film 1.mkv: Permission denied (os error 13)",
                "We couldn't open <path> (os error 13)",
            ),
            (
                r"We couldn't open C:\Users\Ana\My film: in use",
                "We couldn't open <path>",
            ),
            (r"Open \\server\share\film", "Open <path>"),
            ("Open \"~/My film\"", "Open \"<path>"),
            ("Open /home/ana/first\nsecond", "Open <path>"),
        ] {
            assert_eq!(scrub(text), expected);
        }
    }

    #[test]
    fn keeps_ordinary_text() {
        for text in [
            "Torrent 3 paused",
            "Started rBittorrent 0.1.0",
            "Changed the theme to dark",
            "Torrent 12 stopped: No space left on device",
            "We couldn't save your progress: database or disk is full: Error code 13",
            "12 / 30 and/or 16:20:01",
        ] {
            assert_eq!(scrub(text), text);
        }
    }

    #[test]
    fn leaves_quoted_text_out_of_panics() {
        assert_eq!(
            scrub_panic(
                "byte index 5 is not a char boundary; it is inside 'é' of `My \"é\" `film`"
            ),
            "byte index 5 is not a char boundary; it is inside 'é' of <text>"
        );
        assert_eq!(
            scrub_panic("no entry for \"My film\" here"),
            "no entry for <text> here"
        );
        assert_eq!(
            scrub_panic("index out of bounds: the len is 3 but the index is 5"),
            "index out of bounds: the len is 3 but the index is 5"
        );
    }
}
