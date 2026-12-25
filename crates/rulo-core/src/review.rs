//! The uncommitted changes of a repository, for the user to read before trusting an agent.

use crate::git::{git_cmd, read_git_branch_fast, resolve_git_repo_root};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

const MAX_DIFF_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINES: usize = 20_000;
const MAX_LINE_CHARS: usize = 1_000;
const MAX_NEW_FILES: usize = 200;
const MAX_NEW_FILE_BYTES: u64 = 256 * 1024;
/// Git's name for a tree without files: what a repository without commits is compared with.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Review {
    pub root: PathBuf,
    pub branch: Option<String>,
    pub files: Vec<FileChange>,
    /// Some changes were left out because there are too many.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// The name it had, when it was renamed.
    pub was: Option<String>,
    pub kind: ChangeKind,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<DiffLine>,
    /// Why there are no lines to show.
    pub note: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Start of a group of changes; the text says where it is.
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

impl Review {
    pub fn totals(&self) -> (u32, u32) {
        self.files
            .iter()
            .fold((0, 0), |(a, r), f| (a + f.added, r + f.removed))
    }

    /// Reads the changes of the repository `cwd` is in, against its last commit. Nothing is
    /// written, no lock is taken and no program set up by the repository runs.
    pub fn load(cwd: &Path) -> Result<Self, String> {
        let (root, _) = resolve_git_repo_root(cwd).ok_or("This folder is not a Git repository")?;
        let (diff, cut) = git(&root, &diff_args("HEAD"))
            .or_else(|_| git(&root, &diff_args(EMPTY_TREE)))
            .map_err(|err| format!("Git could not compare the changes: {err}"))?;
        let mut files = parse_diff(&String::from_utf8_lossy(&diff));
        let mut truncated = cut;
        if cut {
            // The last file stopped halfway, so its lines would mislead.
            if let Some(last) = files.last_mut() {
                last.lines.clear();
                last.note = Some("Too many changes to show");
            }
        }
        let (names, _) =
            git(&root, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
        let names = String::from_utf8_lossy(&names).into_owned();
        let mut new_files = names.split('\0').filter(|n| !n.is_empty());
        files.extend(
            new_files
                .by_ref()
                .take(MAX_NEW_FILES)
                .map(|name| new_file(&root, name)),
        );
        truncated |= new_files.next().is_some();

        let mut room = MAX_LINES;
        for file in &mut files {
            if file.lines.len() > room {
                file.lines.clear();
                file.note = Some("Too many changes to show");
                truncated = true;
            }
            room -= file.lines.len();
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self {
            branch: read_git_branch_fast(&root),
            root,
            files,
            truncated,
        })
    }
}

impl Review {
    /// Changes that were compared somewhere else, as git writes them.
    pub fn from_diff(root: PathBuf, diff: &str) -> Self {
        let mut files = parse_diff(diff);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self {
            branch: None,
            root,
            files,
            truncated: false,
        }
    }
}

fn diff_args(against: &str) -> [&str; 9] {
    [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        against,
        "--",
    ]
}

/// Runs git and returns its output, and whether it was cut short.
fn git(root: &Path, args: &[&str]) -> Result<(Vec<u8>, bool), String> {
    let mut child = git_cmd()
        .arg("--no-optional-locks")
        .args(["-c", "core.quotepath=off", "-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|stdout| stdout.take(MAX_DIFF_BYTES + 1).read_to_end(&mut out));
    let cut = out.len() as u64 > MAX_DIFF_BYTES;
    if cut {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if let Some(Err(err)) = read {
        return Err(err.to_string());
    }
    if !cut && !status.success() {
        return Err(status.to_string());
    }
    out.truncate(MAX_DIFF_BYTES as usize);
    Ok((out, cut))
}

/// A file git does not track yet, shown as if every line were new.
fn new_file(root: &Path, name: &str) -> FileChange {
    let mut file = FileChange {
        path: shown(name),
        was: None,
        kind: ChangeKind::Added,
        added: 0,
        removed: 0,
        lines: Vec::new(),
        note: None,
    };
    let path = root.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() => file.note = Some("Not a regular file"),
        Ok(meta) if meta.len() > MAX_NEW_FILE_BYTES => file.note = Some("Too large to show"),
        Ok(_) => match std::fs::read(&path) {
            Ok(bytes) if bytes.contains(&0) => file.note = Some("Binary file"),
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                file.lines = (1..)
                    .zip(text.lines())
                    .map(|(n, line)| DiffLine {
                        kind: LineKind::Added,
                        old: None,
                        new: Some(n),
                        text: shown(line),
                    })
                    .collect();
                file.added = file.lines.len() as u32;
                file.note = file.lines.is_empty().then_some("Empty file");
            }
            Err(_) => file.note = Some("Could not be read"),
        },
        Err(_) => file.note = Some("Could not be read"),
    }
    file
}

/// Text as it is, except for what would not show or would show something else: a review must not
/// be fooled by characters that reorder or hide code.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.trim_end_matches('\r').chars().take(MAX_LINE_CHARS) {
        match c {
            '\t' => out.push_str("    "),
            '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => {
                out.push_str(&format!("<U+{:04X}>", c as u32));
            }
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn parse_diff(diff: &str) -> Vec<FileChange> {
    let mut files: Vec<FileChange> = Vec::new();
    // Lines left in the current hunk, old and new, and the next number of each.
    let (mut old_left, mut new_left) = (0u32, 0u32);
    let (mut old_no, mut new_no) = (0u32, 0u32);
    for line in diff.split('\n') {
        if old_left == 0 && new_left == 0 {
            if let Some(names) = line.strip_prefix("diff --git ") {
                files.push(FileChange {
                    path: name_from_header(names),
                    was: None,
                    kind: ChangeKind::Modified,
                    added: 0,
                    removed: 0,
                    lines: Vec::new(),
                    note: Some("Only its permissions changed"),
                });
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if let Some(hunk) = line.strip_prefix("@@ ").and_then(parse_hunk) {
                ((old_no, old_left), (new_no, new_left)) = (hunk.old, hunk.new);
                file.note = None;
                file.lines.push(DiffLine {
                    kind: LineKind::Hunk,
                    old: None,
                    new: Some(new_no),
                    text: shown(hunk.context),
                });
            } else if line.starts_with("new file") {
                file.kind = ChangeKind::Added;
                file.note = Some("Empty file");
            } else if line.starts_with("deleted file") {
                file.kind = ChangeKind::Deleted;
                file.note = Some("It was empty");
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.kind = ChangeKind::Renamed;
                file.was = Some(unquoted(from));
                file.note = Some("Only its name changed");
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.path = unquoted(to);
            } else if let Some(to) = line.strip_prefix("+++ ")
                && let Some(path) = unquoted(to).strip_prefix("b/")
            {
                file.path = path.to_owned();
            } else if line.starts_with("Binary files ") {
                file.note = Some("Binary file");
            }
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        let mut push = |kind, old, new| {
            file.lines.push(DiffLine {
                kind,
                old,
                new,
                text: shown(line.get(1..).unwrap_or_default()),
            });
        };
        match line.as_bytes().first() {
            Some(b'+') => {
                push(LineKind::Added, None, Some(new_no));
                file.added += 1;
                new_no += 1;
                new_left = new_left.saturating_sub(1);
            }
            Some(b'-') => {
                push(LineKind::Removed, Some(old_no), None);
                file.removed += 1;
                old_no += 1;
                old_left = old_left.saturating_sub(1);
            }
            // "\ No newline at end of file"
            Some(b'\\') => {}
            _ => {
                push(LineKind::Context, Some(old_no), Some(new_no));
                old_no += 1;
                new_no += 1;
                old_left = old_left.saturating_sub(1);
                new_left = new_left.saturating_sub(1);
            }
        }
    }
    files
}

struct Hunk<'a> {
    /// First line and number of lines.
    old: (u32, u32),
    new: (u32, u32),
    context: &'a str,
}

/// Parses `-12,7 +12,9 @@ fn main() {`.
fn parse_hunk(header: &str) -> Option<Hunk<'_>> {
    let (ranges, context) = header.split_once(" @@")?;
    let (old, new) = ranges.split_once(' ')?;
    let range = |text: &str, sign| {
        let text = text.strip_prefix(sign)?;
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some(Hunk {
        old: range(old, '-')?,
        new: range(new, '+')?,
        context: context.trim_start(),
    })
}

/// The path in `a/<path> b/<path>`, for changes that name it nowhere else.
fn name_from_header(names: &str) -> String {
    let half = names.len() / 2;
    let second = names
        .get(half + 1..)
        .filter(|_| names.as_bytes().get(half) == Some(&b' '))
        .unwrap_or(names);
    let name = unquoted(second);
    name.strip_prefix("b/").unwrap_or(&name).to_owned()
}

/// Git quotes names that hold quotes, tabs or line breaks; a tab also ends a name with spaces.
fn unquoted(name: &str) -> String {
    let name = name.trim_end_matches(['\t', '\r']);
    let Some(inner) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else {
        return shown(name);
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c => out.push(c),
        }
    }
    shown(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn kinds(file: &FileChange) -> String {
        file.lines
            .iter()
            .map(|l| match l.kind {
                LineKind::Hunk => '@',
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            })
            .collect()
    }

    #[test]
    fn lines_keep_their_numbers_and_code_that_looks_like_a_header_is_code() {
        let diff = "diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n@@ -10,3 +10,4 @@ fn main() {\n one\n--- two\n+++ two\n+diff --git x\n three\n\\ No newline at end of file\n";
        let files = parse_diff(diff);
        assert_eq!(files.len(), 1);
        let file = &files[0];
        assert_eq!(file.path, "src/a b.rs");
        assert_eq!((file.added, file.removed), (2, 1));
        assert_eq!(kinds(file), "@ -++ ");
        assert_eq!(file.lines[0].text, "fn main() {");
        assert_eq!(file.lines[2].text, "-- two");
        assert_eq!(file.lines[4].new, Some(12));
        let last = file.lines.last().unwrap();
        assert_eq!((last.old, last.new), (Some(12), Some(13)));
    }

    #[test]
    fn renames_binaries_and_mode_changes_say_what_happened() {
        let files = parse_diff(
            "diff --git a/old.rs b/new.rs\nsimilarity index 100%\nrename from old.rs\nrename to new.rs\n\
             diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n\
             diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n\
             diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n",
        );
        let summary: Vec<_> = files.iter().map(|f| (&*f.path, f.kind, f.note)).collect();
        assert_eq!(
            summary,
            [
                ("new.rs", ChangeKind::Renamed, Some("Only its name changed")),
                ("x.png", ChangeKind::Modified, Some("Binary file")),
                (
                    "run.sh",
                    ChangeKind::Modified,
                    Some("Only its permissions changed")
                ),
                ("gone", ChangeKind::Deleted, None),
            ]
        );
        assert_eq!(files[0].was.as_deref(), Some("old.rs"));
    }

    #[test]
    fn characters_that_reorder_or_hide_code_are_spelled_out() {
        assert_eq!(shown("a\u{202e}b\u{200b}\tc\x1b[2J\r"), {
            "a<U+202E>b<U+200B>    c\u{fffd}[2J"
        });
        assert_eq!(unquoted("\"b/a\\\"b\\tc\""), "b/a\"b    c");
    }

    struct Repo(PathBuf);
    impl Repo {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rulo-review-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let repo = Self(dir);
            repo.git(&["init", "-q"]);
            repo
        }
        fn git(&self, args: &[&str]) {
            let done = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .arg("-C")
                .arg(&self.0)
                .args(args)
                .status()
                .unwrap();
            assert!(done.success(), "git {args:?}");
        }
        fn write(&self, name: &str, body: &str) {
            std::fs::write(self.0.join(name), body).unwrap();
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn staged_unstaged_and_new_files_are_all_there() {
        let repo = Repo::new("all");
        repo.write("a.txt", "one\ntwo\n");
        repo.write("b.txt", "one\n");
        repo.write(".gitignore", "ignored\n");
        // Before the first commit everything is new.
        assert_eq!(Review::load(&repo.0).unwrap().files.len(), 3);
        repo.git(&["add", "."]);
        assert_eq!(Review::load(&repo.0).unwrap().files.len(), 3);
        repo.git(&["commit", "-qm", "start"]);
        assert!(Review::load(&repo.0).unwrap().files.is_empty());

        repo.write("a.txt", "one\n2\n");
        repo.git(&["add", "a.txt"]);
        repo.write("b.txt", "one\nmore\n");
        repo.write("ignored", "x");
        repo.write("new.txt", "hi\nthere\n");
        repo.write("data.bin", "a\0b");
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", repo.0.join("link")).unwrap();

        let review = Review::load(&repo.0).unwrap();
        let find = |name: &str| review.files.iter().find(|f| f.path == name);
        assert_eq!(kinds(find("a.txt").unwrap()), "@ -+");
        assert_eq!(kinds(find("b.txt").unwrap()), "@ +");
        assert_eq!(kinds(find("new.txt").unwrap()), "++");
        assert_eq!(find("data.bin").unwrap().note, Some("Binary file"));
        #[cfg(unix)]
        assert_eq!(find("link").unwrap().note, Some("Not a regular file"));
        assert!(find("ignored").is_none());
        assert_eq!(review.totals(), (4, 1));
        assert!(!review.truncated);
    }

    #[test]
    fn programs_set_up_by_the_repository_do_not_run() {
        let repo = Repo::new("external");
        repo.write("a.txt", "one\n");
        repo.write(".gitattributes", "*.txt diff=evil\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "start"]);
        let mark = repo.0.join(".git/ran");
        let run = format!("touch '{}'; cat", mark.display());
        for key in ["diff.external", "diff.evil.textconv", "diff.evil.command"] {
            repo.git(&["config", key, &run]);
        }
        repo.git(&["config", "core.fsmonitor", &run]);
        repo.write("a.txt", "two\n");
        let _ = std::fs::remove_file(&mark);
        assert_eq!(Review::load(&repo.0).unwrap().totals(), (1, 1));
        assert!(!mark.exists());
    }

    #[test]
    fn a_folder_without_a_repository_says_so() {
        assert!(Review::load(Path::new("/")).is_err());
    }
}
