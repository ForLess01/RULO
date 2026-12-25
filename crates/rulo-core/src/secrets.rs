//! Files that hold secrets, by their name. RULO keeps no copy of them and passes none of them on.

use regex::Regex;
use std::sync::OnceLock;

const KEYS: [&str; 9] = [
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "mobileprovision",
];
const NAMES: [&str; 14] = [
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    ".npmrc",
    ".netrc",
    "_netrc",
    ".pypirc",
    ".pgpass",
    ".htpasswd",
    ".git-credentials",
    "credentials",
    "credentials.json",
    "credentials.toml",
];
const FOLDERS: [&str; 4] = [".ssh", ".aws", ".gnupg", ".secrets"];
const DATA: [&str; 9] = [
    "json",
    "yaml",
    "yml",
    "toml",
    "env",
    "txt",
    "ini",
    "xml",
    "properties",
];

/// Text as it may leave this computer: what looks like a password or a key is hidden. Returns how
/// many there were. It looks for known shapes, so it is a help and not a guarantee.
pub fn redact(text: &str) -> (String, usize) {
    static SHAPES: OnceLock<Vec<Regex>> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| {
        [
            // The first group is kept, the rest is hidden.
            r"()-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
            r"()\b(?:sk-[\w-]{16,}|gh[opusr]_\w{20,}|github_pat_\w{20,}|glpat-[\w-]{16,}|xox[a-z]-[\w-]{10,})",
            r"()\b(?:(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[\w-]{30,}|ya29\.[\w-]{20,}|npm_\w{30,}|pypi-[\w-]{30,}|hf_\w{20,})",
            r"()\b(?:[spr]k_(?:live|test)_\w{10,}|SG\.[\w-]{16,}\.[\w-]{16,}|eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]{4,})",
            r"(?i)(\b(?:bearer|basic)\s+)[\w.~+/=-]{12,}",
            r"([a-z][a-z0-9+.-]*://[^\s:/@]*:)[^\s@/]+(?:@)",
            r#"(?i)((?:password|passwd|passphrase|contraseña|secret|api[_-]?key|access[_-]?key|private[_-]?key|token)[\w-]*["']?\s*(?:=|:|\bes\b|\bis\b)\s*["']?)[^\s"',;\[]{6,}"#,
        ]
        .into_iter()
        .filter_map(|shape| Regex::new(shape).ok())
        .collect()
    });
    let mut hidden = 0;
    let mut text = text.to_owned();
    for shape in shapes {
        let found = shape.find_iter(&text).count();
        if found > 0 {
            hidden += found;
            text = shape.replace_all(&text, "${1}[hidden]").into_owned();
        }
    }
    (text, hidden)
}

/// `text` with `names` replaced, and without secrets and mail addresses.
pub fn anonymous(text: &str, names: &[(String, &str)]) -> String {
    static MAIL: OnceLock<Option<Regex>> = OnceLock::new();
    let mail = MAIL.get_or_init(|| Regex::new(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+").ok());
    let (mut text, _) = redact(text);
    if let Some(mail) = mail {
        text = mail.replace_all(&text, "name@example.com").into_owned();
    }
    for (name, instead) in names.iter().filter(|(name, _)| !name.is_empty()) {
        text = text.replace(name.as_str(), instead);
    }
    text
}

/// Whether the file at `path` is one where people keep secrets.
pub fn is_secret_file(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let mut parts: Vec<&str> = path.split(['/', '\\']).collect();
    let Some(name) = parts.pop() else {
        return false;
    };
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    // An example is there to be read.
    let example = ["example", "sample", "template", "dist"].contains(&extension);
    let env = name == ".env" || name.starts_with(".env.") || extension == "env";
    if (env && !example) || KEYS.contains(&extension) || NAMES.contains(&name) {
        return true;
    }
    let data = extension.is_empty() || DATA.contains(&extension);
    let about = ["secret", "secrets", "service-account", "serviceaccount"];
    (data && about.contains(&stem))
        || parts
            .iter()
            .any(|p| FOLDERS.contains(p) || (data && *p == "secrets"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_text_are_hidden() {
        for (text, secret) in [
            (
                concat!("the key is sk-", "ant-abc123DEF456ghi789 ok"),
                "abc123DEF456",
            ),
            (
                "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "ghp_",
            ),
            (
                "Authorization: Bearer abcdef0123456789xyz",
                "abcdef0123456789xyz",
            ),
            ("postgres://admin:hunter2@db.local/app", "hunter2"),
            ("DB_PASSWORD='correct horse'", "'correct"),
            ("\"api_key\": \"0123456789abcdef\"", "0123456789abcdef"),
            ("la contraseña es Rosario2026!", "Rosario2026"),
            ("aws AKIAIOSFODNN7EXAMPLE done", "AKIA"),
            ("-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc", "MIIEow"),
        ] {
            let (shown, hidden) = redact(text);
            assert!(!shown.contains(secret), "{shown}");
            assert!(hidden >= 1 && shown.contains("[hidden]"), "{shown}");
        }
        for open in [
            "Rotate the refresh token when it expires",
            "https://example.com:8080/path",
            "Do not add dependencies; keep the public API",
            "git commit -m 'feat(auth): add tokens'",
        ] {
            assert_eq!(redact(open), (open.to_owned(), 0));
        }
    }

    #[test]
    fn secrets_are_told_from_code_about_secrets() {
        for secret in [
            ".env",
            "web/.env.local",
            "prod.env",
            "certs/server.PEM",
            "deploy/id_ed25519",
            ".npmrc",
            "config/secrets.yml",
            "secrets/db.json",
            "secrets/token",
            ".aws/config",
        ] {
            assert!(is_secret_file(secret), "{secret}");
        }
        for open in [
            ".env.example",
            "src/secrets.rs",
            "src/secrets/mod.rs",
            "src/environment.ts",
            "key.rs",
            "docs/keys.md",
            "package.json",
        ] {
            assert!(!is_secret_file(open), "{open}");
        }
    }
}
