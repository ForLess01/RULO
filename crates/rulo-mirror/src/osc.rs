//! Escape sequences that reach the outer terminal itself: window title, links, clipboard.
//! Everything here can come from a program in a pane, so nothing goes out unchecked.

/// Longest text sent to the clipboard. Terminals ignore or cut larger ones.
const MAX_COPY_BYTES: usize = 72 * 1024;
const MAX_TITLE_CHARS: usize = 80;
/// What a pane may offer as a link. Others could trigger actions in the phone's apps.
const LINK_SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

pub const LINK_CLOSE: &str = "\x1b]8;;\x1b\\";

pub fn title(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    format!("\x1b]2;{clean}\x07")
}

/// Opens a link to `uri`, or `None` when it must be shown as plain text.
pub fn link_open(uri: &str) -> Option<String> {
    let safe = uri.bytes().all(|b| b.is_ascii_graphic())
        && LINK_SCHEMES.iter().any(|scheme| {
            uri.get(..scheme.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
        });
    safe.then(|| format!("\x1b]8;;{uri}\x1b\\"))
}

/// Puts `text` in the clipboard of the device that shows the mirror. `None` when it is empty
/// or too long: part of a text would look like all of it.
pub fn copy(text: &str) -> Option<String> {
    if text.is_empty() || text.len() > MAX_COPY_BYTES {
        return None;
    }
    Some(format!("\x1b]52;c;{}\x07", base64(text.as_bytes())))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let group = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(group >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_text_as_base64() {
        for (text, code) in [
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("ñ▲", "w7HilrI="),
        ] {
            assert_eq!(copy(text).unwrap(), format!("\x1b]52;c;{code}\x07"));
        }
        assert_eq!(copy(""), None);
        assert_eq!(copy(&"x".repeat(MAX_COPY_BYTES + 1)), None);
    }

    #[test]
    fn titles_and_links_cannot_smuggle_sequences() {
        assert_eq!(
            title("api\x1b]52;c;eA==\x07 · Waiting"),
            "\x1b]2;api]52;c;eA== · Waiting\x07"
        );
        assert_eq!(
            link_open("https://rulo.dev/a?b=1").unwrap(),
            "\x1b]8;;https://rulo.dev/a?b=1\x1b\\"
        );
        for uri in [
            "https://a\x1b\\b",
            "https://a b",
            "moshi://tmux",
            "file:///etc/hosts",
            "",
        ] {
            assert_eq!(link_open(uri), None, "{uri:?}");
        }
    }
}
