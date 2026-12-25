//! Files that hold secrets, by their name. RULO keeps no copy of them and passes none of them on.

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
