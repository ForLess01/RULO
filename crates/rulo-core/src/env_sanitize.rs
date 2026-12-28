//! Sanitizes environment variables that describe whoever launched RULO and not its panes:
//! ephemeral sandbox proxies, dangling CA certificates and `NO_COLOR`.
//!
//! When RULO (or its detached `rulo --daemon`) is launched from a short-lived sandboxed
//! subshell (for example an AI agent's tool runner), it can inherit an ephemeral loopback
//! MITM proxy (`HTTP_PROXY=http://127.0.0.1:<port>`) paired with a temporary CA certificate
//! (`proxy_cert_*.pem` in the OS temp directory). Once the launching command exits, that
//! proxy closes and its certificate disappears, leaving every subsequent PTY and agent
//! session unable to reach external APIs.
//!
//! Legitimate user proxies (corporate proxies, local Clash/Proxyman/mitmproxy setups with
//! persistent certificates) are never modified.
//!
//! Agent tool runners also set `NO_COLOR` for the commands they run. A daemon started from one
//! would pass it on to every pane, and the agents in them would draw without any color. Panes
//! always support color, so the inherited value is dropped. Users who want `NO_COLOR` set it in
//! their dotfiles, which the login shell of each pane reads later.

use std::ffi::OsString;
use std::net::IpAddr;
use std::path::Path;

const PROXY_URL_VARS: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

const NO_PROXY_VARS: [&str; 2] = ["NO_PROXY", "no_proxy"];

const CA_CERT_VARS: [&str; 9] = [
    "SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "GIT_SSL_CAINFO",
    "REQUESTS_CA_BUNDLE",
    "PIP_CERT",
    "AWS_CA_BUNDLE",
    "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
    "npm_config_cafile",
];

/// Returns the names of the variables present in the current process environment that should
/// be removed before spawning long-lived daemons or PTY shells.
pub(crate) fn inherited_env_removals_current() -> Vec<&'static str> {
    let temp_dir = std::env::temp_dir();
    let mut removals =
        stale_proxy_env_removals(|var| std::env::var_os(var), &temp_dir, |path| path.exists());
    if std::env::var_os("NO_COLOR").is_some() {
        removals.push("NO_COLOR");
    }
    removals
}

/// Pure, testable decision function for the stale or ephemeral sandbox proxy / CA variables.
pub(crate) fn stale_proxy_env_removals(
    get: impl Fn(&str) -> Option<OsString>,
    temp_dir: &Path,
    path_exists: impl Fn(&Path) -> bool,
) -> Vec<&'static str> {
    let mut removals = Vec::new();
    let mut ephemeral_proxy_detected = false;

    for &var in &CA_CERT_VARS {
        let Some(val) = get(var) else {
            continue;
        };
        if val.is_empty() {
            continue;
        }
        let path = Path::new(&val);
        let is_ephemeral = is_ephemeral_proxy_cert(path, temp_dir);
        let is_missing = !path_exists(path);

        if is_ephemeral || is_missing {
            removals.push(var);
        }
        if is_ephemeral || (is_missing && is_temp_path(path, temp_dir)) {
            ephemeral_proxy_detected = true;
        }
    }

    if ephemeral_proxy_detected {
        let mut removed_any_proxy = false;
        for &var in &PROXY_URL_VARS {
            let Some(val) = get(var) else {
                continue;
            };
            if val.to_str().is_some_and(is_loopback_proxy_url) {
                removals.push(var);
                removed_any_proxy = true;
            }
        }

        if removed_any_proxy {
            for &var in &NO_PROXY_VARS {
                let Some(val) = get(var) else {
                    continue;
                };
                if val.to_str().is_some_and(is_loopback_only_no_proxy) {
                    removals.push(var);
                }
            }
        }
    }

    removals
}

fn is_ephemeral_proxy_cert(path: &Path, temp_dir: &Path) -> bool {
    if !is_temp_path(path, temp_dir) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with("proxy_cert_") && name.ends_with(".pem")
}

fn is_temp_path(path: &Path, temp_dir: &Path) -> bool {
    if path.starts_with(temp_dir) {
        return true;
    }

    // Handle macOS `/private/var/...` vs `/var/...` and `/private/tmp` vs `/tmp` symlink aliasing.
    let norm_path = strip_leading_private_or_root(path);
    let norm_temp = strip_leading_private_or_root(temp_dir);
    if !norm_temp.as_os_str().is_empty() && norm_path.starts_with(norm_temp) {
        return true;
    }

    let s = norm_path.to_string_lossy();
    s.starts_with("tmp/") || (s.starts_with("var/folders/") && s.contains("/T/"))
}

fn strip_leading_private_or_root(p: &Path) -> &Path {
    p.strip_prefix("/private/")
        .or_else(|_| p.strip_prefix("/"))
        .unwrap_or(p)
}

fn is_loopback_proxy_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let after_scheme = match trimmed.split_once("://") {
        Some((_, rest)) => rest,
        None => trimmed,
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        match rest.split_once(']') {
            Some((h, _)) => h,
            None => return false,
        }
    } else {
        match host_port.split_once(':') {
            Some((h, _)) => h,
            None => host_port,
        }
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

fn is_loopback_only_no_proxy(raw: &str) -> bool {
    let mut saw_any = false;
    for entry in raw.split(',') {
        let token = entry.trim().trim_start_matches('[').trim_end_matches(']');
        if token.is_empty() {
            continue;
        }
        saw_any = true;
        let is_loopback = token.eq_ignore_ascii_case("localhost")
            || token
                .parse::<IpAddr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false);
        if !is_loopback {
            return false;
        }
    }
    saw_any
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| {
            vars.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn strips_live_ephemeral_sandbox_proxy_bundle() {
        let temp_dir = PathBuf::from("/var/folders/z3/abc/T/");
        let cert = "/var/folders/z3/abc/T/proxy_cert_3028342321.pem";
        let env = env_of(&[
            ("HTTP_PROXY", "http://127.0.0.1:59067"),
            ("HTTPS_PROXY", "http://127.0.0.1:59067"),
            ("http_proxy", "http://127.0.0.1:59067"),
            ("https_proxy", "http://127.0.0.1:59067"),
            ("NO_PROXY", "127.0.0.1,localhost,::1"),
            ("no_proxy", "127.0.0.1,localhost,::1"),
            ("SSL_CERT_FILE", cert),
            ("CURL_CA_BUNDLE", cert),
            ("NODE_EXTRA_CA_CERTS", cert),
            ("GIT_SSL_CAINFO", cert),
            ("REQUESTS_CA_BUNDLE", cert),
            ("PIP_CERT", cert),
            ("AWS_CA_BUNDLE", cert),
            ("GRPC_DEFAULT_SSL_ROOTS_FILE_PATH", cert),
            ("npm_config_cafile", cert),
        ]);

        // Even while the cert file STILL exists (at daemon spawn time), strip the ephemeral bundle.
        let removed = stale_proxy_env_removals(env, &temp_dir, |_| true);
        for expected in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
            "CURL_CA_BUNDLE",
            "NODE_EXTRA_CA_CERTS",
            "GIT_SSL_CAINFO",
            "REQUESTS_CA_BUNDLE",
            "PIP_CERT",
            "AWS_CA_BUNDLE",
            "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
            "npm_config_cafile",
        ] {
            assert!(
                removed.contains(&expected),
                "expected {expected} to be removed, got {removed:?}"
            );
        }
    }

    #[test]
    fn strips_dead_ephemeral_sandbox_proxy_bundle() {
        let temp_dir = PathBuf::from("/private/var/folders/z3/abc/T/");
        let cert = "/var/folders/z3/abc/T/proxy_cert_3028342321.pem";
        let env = env_of(&[
            ("HTTP_PROXY", "http://127.0.0.1:59067"),
            ("HTTPS_PROXY", "http://[::1]:59067"),
            ("SSL_CERT_FILE", cert),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| false);
        assert_eq!(removed, vec!["SSL_CERT_FILE", "HTTP_PROXY", "HTTPS_PROXY"]);
    }

    #[test]
    fn strips_missing_generic_temp_cert_and_loopback_proxy() {
        let temp_dir = PathBuf::from("/tmp");
        let env = env_of(&[
            ("HTTPS_PROXY", "http://localhost:8888"),
            ("SSL_CERT_FILE", "/tmp/sandbox-mitm.crt"),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| false);
        assert_eq!(removed, vec!["SSL_CERT_FILE", "HTTPS_PROXY"]);
    }

    #[test]
    fn preserves_legitimate_local_proxy_without_temp_cert() {
        let temp_dir = PathBuf::from("/var/folders/z3/abc/T/");
        let env = env_of(&[
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("HTTPS_PROXY", "http://127.0.0.1:7890"),
            ("SSL_CERT_FILE", "/Users/alice/.mitmproxy/mitmproxy-ca.pem"),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| true);
        assert!(removed.is_empty());
    }

    #[test]
    fn preserves_legitimate_corporate_proxy() {
        let temp_dir = PathBuf::from("/var/folders/z3/abc/T/");
        let env = env_of(&[
            ("HTTP_PROXY", "http://proxy.corp.internal:8080"),
            ("HTTPS_PROXY", "http://proxy.corp.internal:8080"),
            ("NO_PROXY", "localhost,127.0.0.1,.corp.internal"),
            ("SSL_CERT_FILE", "/etc/ssl/certs/corp-ca.pem"),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| true);
        assert!(removed.is_empty());
    }

    #[test]
    fn missing_non_temp_cert_does_not_strip_local_proxy() {
        let temp_dir = PathBuf::from("/var/folders/z3/abc/T/");
        let env = env_of(&[
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("SSL_CERT_FILE", "/etc/ssl/certs/missing.pem"),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| false);
        assert_eq!(removed, vec!["SSL_CERT_FILE"]);
    }

    #[test]
    fn preserves_non_loopback_proxy_and_custom_no_proxy() {
        let temp_dir = PathBuf::from("/var/folders/z3/abc/T/");
        let env = env_of(&[
            ("HTTP_PROXY", "http://proxy.corp.internal:8080"),
            ("HTTPS_PROXY", "http://127.0.0.1:59067"),
            ("NO_PROXY", "127.0.0.1,localhost,.corp.internal"),
            ("SSL_CERT_FILE", "/var/folders/z3/abc/T/proxy_cert_1.pem"),
        ]);

        let removed = stale_proxy_env_removals(env, &temp_dir, |_| true);
        assert_eq!(removed, vec!["SSL_CERT_FILE", "HTTPS_PROXY"]);
    }

    #[test]
    fn loopback_url_parsing_rejects_spoofed_hosts() {
        assert!(is_loopback_proxy_url("http://127.0.0.1:59067"));
        assert!(is_loopback_proxy_url("http://user:pass@127.0.0.1:59067/"));
        assert!(is_loopback_proxy_url("socks5://[::1]:1080"));
        assert!(is_loopback_proxy_url("https://localhost:8443"));
        assert!(is_loopback_proxy_url("127.0.0.1:59067"));
        assert!(!is_loopback_proxy_url("http://127.0.0.1.evil.com:59067"));
        assert!(!is_loopback_proxy_url("http://proxy.corp.internal:8080"));
        assert!(!is_loopback_proxy_url(""));
    }
}
