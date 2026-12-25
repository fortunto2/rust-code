//! Auto-checkpoint: snapshot the working tree before mutating actions.
//!
//! A checkpoint is a commit object under `refs/worktree/rust-code/checkpoints/<id>`, built through
//! a temporary index. Taking one never touches the files, the staging area, the branch or the stash.
//! Untracked files are included, ignored ones are not; of a nested repository or submodule only its
//! commit is recorded. The refs belong to one git worktree, whose sessions share the numbering.
//! Needs git 2.34 or newer.
//!
//! Known gaps, none of which loses a file:
//! - where git converts line endings, a change of nothing but those is not seen, so not restored;
//! - a file renamed only in the case of its letters, not with `git mv`, keeps its old name on macOS;
//! - git settings inherited through the environment, beyond the ones cleared below, still apply;
//! - an index left by a killed process with the same process id costs one checkpoint (logged).

use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const REFS: &str = "refs/worktree/rust-code/checkpoints";
/// Older checkpoints are dropped, otherwise every untracked file ever seen stays in the repository.
const KEEP: usize = 100;

/// Take a checkpoint before a mutating action.
/// Returns its label, or None if HEAD or the newest checkpoint already holds this state, or it could
/// not be taken (logged).
pub fn create_checkpoint(step: usize, action_desc: &str) -> Option<String> {
    let label = format!("rc-step-{}: {}", step, truncate(action_desc, 60));
    match create_in(Path::new("."), &label) {
        Ok(id) => id.map(|_| label),
        Err(e) => {
            tracing::warn!("No checkpoint before {}: {:#}", label, e);
            None
        }
    }
}

pub struct Checkpoint {
    pub id: usize,
    /// Relative, as git prints it: "5 minutes ago".
    pub age: String,
    pub label: String,
}

/// List checkpoints, newest first.
pub fn list_checkpoints() -> Result<Vec<Checkpoint>> {
    Repo::open(Path::new("."))?.list()
}

/// Bring the working tree back to a checkpoint. The state being replaced is checkpointed first;
/// files created since then are removed. The staging area and the branch stay as they are.
pub fn restore_checkpoint(id: usize) -> Result<String> {
    restore_in(Path::new("."), id)
}

fn create_in(dir: &Path, label: &str) -> Result<Option<usize>> {
    // Outside a git repository there is nothing to do, and nothing to warn about.
    let Ok(repo) = Repo::open(dir) else {
        return Ok(None);
    };
    let index = TempIndex::new(&repo)?;
    let mut label = label.to_string();
    // One unreadable file or an empty nested repository must not cost the rest of the snapshot.
    if let Err(e) = index.git(&["add", "-A", "--sparse", "--ignore-errors"], None) {
        tracing::warn!("Checkpoint {} is incomplete: {:#}", label, e);
        label.push_str(" [incomplete]");
    }
    let tree = index.git(&["write-tree"], None)?;
    let mut held = vec!["HEAD^{tree}".to_string()];
    held.extend(repo.newest()?.map(|id| format!("{REFS}/{id}^{{tree}}")));
    if held
        .iter()
        .any(|rev| repo.resolve(rev).as_ref() == Some(&tree))
    {
        return Ok(None);
    }
    let id = repo.save(&tree, &label)?;
    repo.prune();
    Ok(Some(id))
}

fn restore_in(dir: &Path, id: usize) -> Result<String> {
    let repo = Repo::open(dir)?;
    let target = repo
        .resolve(&format!("{REFS}/{id}^{{tree}}"))
        .with_context(|| format!("No checkpoint {id}"))?;

    let index = TempIndex::new(&repo)?;
    index
        .git(&["add", "-A", "--sparse"], None)
        .context("The current state cannot be saved, so nothing was restored")?;
    let saved = index.git(&["ls-files", "-z"], None)?;
    let saved: BTreeSet<&str> = saved.split_terminator('\0').collect();
    let mut ignored = BTreeSet::new();
    let mut repositories = Vec::new();
    let entries = repo.git(&["ls-tree", "-r", "-z", &target], None)?;
    for entry in entries.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').context("read git ls-tree")?;
        if meta.contains(" commit ") {
            repositories.push(path);
        }
        if let Some(file) = repo.file_on_the_way_to(path) {
            // `add` skipped it, so it is ignored by now, and git would overwrite it.
            if !saved.contains(file.as_str()) && !repo.has_other_name(&file, &saved) {
                ignored.insert(file);
            }
            continue;
        }
        // Git would delete the directory with the ignored files or the repository inside it.
        let was_file = !meta.contains(" commit ");
        if was_file && repo.root.join(path).is_dir() && index.misses_some_of(path)? {
            bail!(
                "{path} was a file and is a directory now, with files that cannot be saved: \
                 move it away, then restore again"
            );
        }
    }
    if !ignored.is_empty() {
        // Not saved either: an ignored file may hold a secret, and git objects outlive the file.
        let ignored: Vec<String> = ignored.into_iter().collect();
        bail!(
            "Nothing was restored: it would replace files that git ignores now, and those are not \
             saved. Move them away, then restore again:\n  {}",
            ignored.join("\n  ")
        );
    }
    // Git does not tell an empty submodule from one that is there.
    let absent: Vec<&str> = repositories
        .into_iter()
        .filter(|path| !repo.root.join(path).join(".git").exists())
        .collect();
    let note = if absent.is_empty() {
        String::new()
    } else {
        format!(
            "\nNested repositories are not restored. No checkout here:\n  {}",
            absent.join("\n  ")
        )
    };
    let current = index.git(&["write-tree"], None)?;
    if current == target {
        return Ok(format!("Already at checkpoint {id}{note}"));
    }

    repo.check_reversible(&current, &target)?;

    let undo = repo.save(&current, &format!("before restoring {id}"))?;
    // Git checks every file against the index before it writes the first one. Without the flag it
    // would skip, and not mention, the files outside a sparse checkout.
    let read_tree = ["read-tree", "-m", "-u", "--no-sparse-checkout"];
    index
        .git(
            &[&read_tree[..], &[current.as_str(), target.as_str()]].concat(),
            None,
        )
        .with_context(|| {
            format!("Not restored, or only in part; the state before is checkpoint {undo}")
        })?;
    // Only now: the checkpoint being restored may itself be the oldest one.
    repo.prune();
    // Git reports success even when it could not delete a file.
    let left = index.not_restored(&current, &target).with_context(|| {
        format!("Restored but not checked; the state before is checkpoint {undo}")
    })?;
    if !left.is_empty() {
        let left: Vec<String> = left.into_iter().collect();
        bail!(
            "Checkpoint {id} is restored except for:\n  {}\nThe state before is checkpoint {undo}",
            left.join("\n  ")
        );
    }
    Ok(format!(
        "Restored checkpoint {id}; the state before it is checkpoint {undo}{note}"
    ))
}

struct Repo {
    root: PathBuf,
    git_dir: PathBuf,
}

impl Repo {
    fn open(dir: &Path) -> Result<Self> {
        let root = git(dir, &["rev-parse", "--show-toplevel"], None, None)?;
        let git_dir = git(dir, &["rev-parse", "--absolute-git-dir"], None, None)?;
        Ok(Self {
            root: root.into(),
            git_dir: git_dir.into(),
        })
    }

    fn git(&self, args: &[&str], stdin: Option<&str>) -> Result<String> {
        git(&self.root, args, None, stdin.map(str::as_bytes))
    }

    fn resolve(&self, rev: &str) -> Option<String> {
        self.git(&["rev-parse", "--quiet", "--verify", rev], None)
            .ok()
    }

    fn list(&self) -> Result<Vec<Checkpoint>> {
        let out = self.git(
            &[
                "for-each-ref",
                "--sort=-version:refname",
                "--format=%(refname:lstrip=4)%09%(committerdate:relative)%09%(contents:subject)",
                REFS,
            ],
            None,
        )?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, '\t');
                Some(Checkpoint {
                    id: fields.next()?.parse().ok()?,
                    age: fields.next()?.to_string(),
                    label: fields.next()?.to_string(),
                })
            })
            .collect())
    }

    fn newest(&self) -> Result<Option<usize>> {
        Ok(self.list()?.first().map(|newest| newest.id))
    }

    /// Refuse if a file about to be replaced would not come back byte for byte: Git stores it
    /// converted when the repository has line-ending rules or filters, and not all of them reverse.
    fn check_reversible(&self, current: &str, target: &str) -> Result<()> {
        // Not the added ones: nothing of theirs is on disk.
        let diff = [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            "--diff-filter=a",
        ];
        let changed = self.git(&[&diff[..], &[current, target]].concat(), None)?;
        for path in changed.split_terminator('\0') {
            let file = self.root.join(path);
            if !file.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                continue;
            }
            let args = ["cat-file", "--filters", &format!("{current}:{path}")];
            if git_bytes(&self.root, &args, None, None)? != std::fs::read(&file)? {
                bail!(
                    "{path} cannot be saved exactly, git converts it: move it away, then restore again"
                );
            }
        }
        Ok(())
    }

    /// Commit a tree under the next free id.
    fn save(&self, tree: &str, label: &str) -> Result<usize> {
        let mut args = vec!["commit-tree", tree, "-m", label];
        let head = self.resolve("HEAD^{commit}");
        if let Some(head) = &head {
            args.extend(["-p", head]);
        }
        let commit = self.git(&args, None)?;

        let mut id = self.newest()?.unwrap_or(0) + 1;
        // The empty old value means "create only": another process may have taken this id.
        while let Err(e) = self.git(&["update-ref", &format!("{REFS}/{id}"), &commit, ""], None) {
            if self.resolve(&format!("{REFS}/{id}")).is_none() {
                return Err(e);
            }
            id += 1;
        }
        Ok(id)
    }

    /// Drop the checkpoints beyond `KEEP`. A failure costs disk space, not the work just done.
    fn prune(&self) {
        let drop_old = || -> Result<()> {
            for old in self.list()?.iter().skip(KEEP) {
                self.git(&["update-ref", "-d", &format!("{REFS}/{}", old.id)], None)?;
            }
            Ok(())
        };
        if let Err(e) = drop_old() {
            tracing::warn!("Old checkpoints stay: {:#}", e);
        }
    }

    /// Whether one of `names` is the same file spelled in another case, as macOS allows.
    fn has_other_name(&self, path: &str, names: &BTreeSet<&str>) -> bool {
        let real = |name: &str| self.root.join(name).canonicalize().ok();
        let lower = path.to_lowercase();
        names
            .iter()
            .filter(|name| **name != path && name.to_lowercase() == lower)
            .any(|name| real(name).is_some_and(|file| real(path) == Some(file)))
    }

    /// The file at `path`, or the file standing where one of its directories should be.
    fn file_on_the_way_to(&self, path: &str) -> Option<String> {
        let mut steps: Vec<&Path> = Path::new(path).ancestors().collect();
        steps.pop(); // the last ancestor of a relative path is ""
        steps
            .into_iter()
            .rev()
            .find(|step| {
                self.root
                    .join(step)
                    .symlink_metadata()
                    .is_ok_and(|meta| !meta.is_dir())
            })
            .map(|step| step.to_string_lossy().into_owned())
    }
}

/// A copy of the staging area to work in; the real one is only read.
struct TempIndex<'a> {
    repo: &'a Repo,
    path: PathBuf,
}

impl<'a> TempIndex<'a> {
    fn new(repo: &'a Repo) -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("rust-code-index-{}-{}", std::process::id(), n);
        let path = repo.git_dir.join(name);
        // Never over a file that is there, nor through a link.
        let mut copy = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
            .context("create a temporary git index")?;
        let index = Self { repo, path };
        let real = repo.git_dir.join("index");
        if !real.exists() {
            // Nothing was ever added here. Git takes a missing index for an empty one, not an empty file.
            std::fs::remove_file(&index.path)?;
            return Ok(index);
        }
        let mut real = std::fs::File::open(real).context("open the git index")?;
        std::io::copy(&mut real, &mut copy).context("copy the git index")?;
        // Git trusts a file's recorded state only if the index is newer than the file.
        copy.set_modified(real.metadata()?.modified()?)?;

        // A lowercase tag is "assume unchanged": git would not look at the user's edits there.
        let files = git_bytes(
            &repo.root,
            &["ls-files", "-v", "-z"],
            Some(&index.path),
            None,
        )?;
        let hidden: Vec<&[u8]> = files
            .split(|byte| *byte == 0)
            .filter(|file| file.first().is_some_and(u8::is_ascii_lowercase))
            .filter_map(|file| file.get(2..))
            .collect();
        git_bytes(
            &repo.root,
            &["update-index", "--no-assume-unchanged", "-z", "--stdin"],
            Some(&index.path),
            Some(&hidden.join(&0)),
        )?;
        Ok(index)
    }

    /// Whether the directory holds ignored files or a nested repository.
    fn misses_some_of(&self, directory: &str) -> Result<bool> {
        let others = self.git(&["ls-files", "--others", "-z", "--", directory], None)?;
        let saved = self.git(&["ls-files", "--stage", "-z", "--", directory], None)?;
        // Nothing at all is known of a directory whose name differs in case.
        let unknown = saved.is_empty()
            && std::fs::read_dir(self.repo.root.join(directory))?
                .next()
                .is_some();
        let nested = saved
            .split_terminator('\0')
            .any(|entry| entry.starts_with("160000 "));
        Ok(!others.is_empty() || unknown || nested)
    }

    /// The paths that were not put back or removed when `target` was restored over `current`.
    fn not_restored(&self, current: &str, target: &str) -> Result<BTreeSet<String>> {
        // Not `-A`: where the checkpoint has no .gitignore that would store the files ignored so far.
        self.git(&["add", "-u", "--sparse"], None)?;
        let after = self.git(&["write-tree"], None)?;
        let diff = ["diff-tree", "-r", "-z", "--no-renames"];
        let missing = ["--name-only", target, after.as_str()];
        let missing = self.git(&[&diff[..], &missing].concat(), None)?;
        let mut left: BTreeSet<String> = missing.split_terminator('\0').map(String::from).collect();

        let changed = self.git(&[&diff[..], &[current, target]].concat(), None)?;
        let fields: Vec<&str> = changed.split_terminator('\0').collect();
        let changed = || fields.chunks_exact(2).map(|entry| (entry[0], entry[1]));
        let added: BTreeSet<&str> = changed()
            .filter(|(meta, _)| meta.ends_with('A'))
            .map(|(_, path)| path)
            .collect();
        for (meta, path) in changed() {
            let was_repository = meta.starts_with(":160000");
            let is_there = if was_repository {
                self.repo.root.join(path).join(".git").exists()
            } else {
                self.repo.file_on_the_way_to(path).as_deref() == Some(path)
            };
            let stayed = meta.ends_with('D') && is_there && !self.repo.has_other_name(path, &added);
            // Of a nested repository that is gone git makes an empty directory.
            let empty_repository = !was_repository && meta[7..].starts_with(" 160000");
            if stayed || empty_repository {
                left.insert(path.to_string());
            }
        }
        Ok(left)
    }

    fn git(&self, args: &[&str], stdin: Option<&str>) -> Result<String> {
        let stdin = stdin.map(str::as_bytes);
        git(&self.repo.root, args, Some(&self.path), stdin)
    }
}

impl Drop for TempIndex<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Run git in `dir` and return its output as text without the final newline. Output that is not
/// UTF-8 is an error: a path with a replaced character would name another file.
fn git(dir: &Path, args: &[&str], index: Option<&Path>, stdin: Option<&[u8]>) -> Result<String> {
    let stdout = git_bytes(dir, args, index, stdin)?;
    let text = String::from_utf8(stdout).with_context(|| format!("git {}", args[0]))?;
    Ok(text.trim_end_matches('\n').to_string())
}

fn git_bytes(
    dir: &Path,
    args: &[&str],
    index: Option<&Path>,
    stdin: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.arg("--literal-pathspecs")
        .arg("-C")
        .arg(dir)
        // No hooks, and no refusal over line endings: a snapshot is not a commit of the user's.
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.safecrlf=false",
        ])
        .args(args)
        // Inside a git hook these point at another repository or index than `dir` has.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_PREFIX")
        // Works without a configured identity.
        .env("GIT_AUTHOR_NAME", "rust-code")
        .env("GIT_AUTHOR_EMAIL", "checkpoint@localhost")
        .env("GIT_COMMITTER_NAME", "rust-code")
        .env("GIT_COMMITTER_EMAIL", "checkpoint@localhost")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    let mut child = cmd.spawn().context("run git")?;
    if let Some(mut pipe) = child.stdin.take() {
        // If git quit early its own error says why, not the broken pipe.
        let _ = pipe.write_all(stdin.unwrap_or_default());
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {}: {}", args[0], stderr.trim());
    }
    Ok(output.stdout)
}

/// Check if mutating action needs a checkpoint.
pub fn is_mutating_action(action_sig: &str) -> bool {
    action_sig.starts_with("write:")
        || action_sig.starts_with("edit:")
        || action_sig.starts_with("apply_patch:")
        || action_sig.starts_with("bash:")
        || action_sig.starts_with("bg:")
        || action_sig.starts_with("commit:")
        || action_sig.starts_with("add:")
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        s
    } else {
        &s[..s.floor_char_boundary(max)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A repository with one commit: `tracked` and `other`.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn empty() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("rc-checkpoint-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let sandbox = Self(dir);
            sandbox.git(&["init", "-q"]);
            sandbox
        }

        fn new() -> Self {
            let sandbox = Self::empty();
            sandbox.write("tracked", "committed");
            sandbox.write("other", "other");
            sandbox.git(&["add", "-A"]);
            sandbox.git(&["commit", "-q", "--no-gpg-sign", "-m", "first"]);
            sandbox
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.0, args, None, None).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.0.join(path)).ok()
        }

        fn checkpoint(&self, label: &str) -> usize {
            create_in(&self.0, label).unwrap().unwrap()
        }

        fn list(&self) -> Vec<Checkpoint> {
            Repo::open(&self.0).unwrap().list().unwrap()
        }

        fn at(&self, id: usize, path: &str) -> String {
            self.git(&["show", &format!("{REFS}/{id}:{path}")])
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn mutating_detection() {
        assert!(is_mutating_action("write:foo.rs"));
        assert!(is_mutating_action("edit:bar.rs"));
        assert!(is_mutating_action("apply_patch:1f"));
        assert!(is_mutating_action("bash:rm -rf /tmp/test"));
        assert!(!is_mutating_action("read:foo.rs"));
        assert!(!is_mutating_action("search:query"));
        assert!(!is_mutating_action("git_status"));
    }

    #[test]
    fn taking_a_checkpoint_changes_nothing_the_user_sees() {
        let s = Sandbox::new();
        // The user's own stash entry must neither move nor be popped.
        s.write("tracked", "stashed by the user");
        s.git(&["stash", "push", "-q", "-m", "mine"]);
        // Staged and unstaged versions of one file differ, and one file is untracked.
        s.write("tracked", "staged");
        s.git(&["add", "tracked"]);
        s.write("tracked", "unstaged");
        s.write("dir/new", "untracked");
        let seen = |s: &Sandbox| {
            (
                s.git(&["status", "--porcelain", "-uall"]),
                s.git(&["show", ":tracked"]),
                s.git(&["stash", "list", "--format=%H %gs"]),
                s.git(&["rev-parse", "HEAD"]),
                s.read("tracked"),
                s.read("dir/new"),
            )
        };
        let before = seen(&s);

        let id = s.checkpoint("rc-step-1: write:a");

        assert_eq!(seen(&s), before);
        assert_eq!(s.at(id, "tracked"), "unstaged");
        assert_eq!(s.at(id, "dir/new"), "untracked");
        let left: Vec<_> = fs::read_dir(s.0.join(".git"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("rust-code-index"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn checkpoints_stay_listed_newest_first() {
        let s = Sandbox::new();
        for n in 1..=11 {
            s.write("tracked", &n.to_string());
            s.checkpoint(&format!("rc-step-{n}: bash:two\nlines"));
        }
        let list = s.list();
        assert_eq!(list.len(), 11);
        assert_eq!(list[0].id, 11);
        assert_eq!(list[0].label, "rc-step-11: bash:two lines");
        assert!(list[0].age.contains("ago"), "{}", list[0].age);
        assert_eq!(list[10].id, 1);
    }

    #[test]
    fn old_checkpoints_are_dropped() {
        let s = Sandbox::new();
        s.write("tracked", "x");
        let repo = Repo::open(&s.0).unwrap();
        let commit = s.git(&["rev-parse", "HEAD"]);
        let refs: String = (1..=KEEP)
            .map(|id| format!("create {REFS}/{id} {commit}\n"))
            .collect();
        repo.git(&["update-ref", "--stdin"], Some(&refs)).unwrap();

        s.checkpoint("one more");

        let list = s.list();
        assert_eq!(list.len(), KEEP);
        assert_eq!((list[0].id, list[KEEP - 1].id), (KEEP + 1, 2));
    }

    #[test]
    fn clean_tree_and_no_repository_need_no_checkpoint() {
        let s = Sandbox::new();
        assert_eq!(create_in(&s.0, "x").unwrap(), None);
        fs::remove_dir_all(s.0.join(".git")).unwrap();
        assert_eq!(create_in(&s.0, "x").unwrap(), None);
    }

    #[test]
    fn works_before_the_first_commit() {
        let s = Sandbox::empty();
        s.write("new", "text");
        let id = s.checkpoint("x");
        fs::remove_file(s.0.join("new")).unwrap();
        restore_in(&s.0, id).unwrap();
        assert_eq!(s.read("new").as_deref(), Some("text"));
    }

    #[test]
    fn restore_brings_every_file_back_and_can_be_undone() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        s.write("dir/new", "untracked");
        let id = s.checkpoint("x");

        s.write("tracked", "broken by the agent");
        fs::remove_file(s.0.join("other")).unwrap();
        fs::remove_dir_all(s.0.join("dir")).unwrap();
        s.write("later", "created since");
        s.git(&["add", "tracked"]);

        // From a subdirectory too: paths are the repository's, not the caller's.
        fs::create_dir(s.0.join("sub")).unwrap();
        restore_in(&s.0.join("sub"), id).unwrap();

        assert_eq!(s.read("tracked").as_deref(), Some("work"));
        assert_eq!(s.read("other").as_deref(), Some("other"));
        assert_eq!(s.read("dir/new").as_deref(), Some("untracked"));
        assert_eq!(s.read("later"), None);
        assert_eq!(s.git(&["show", ":tracked"]), "broken by the agent");

        let undo = s.list()[0].id;
        restore_in(&s.0, undo).unwrap();
        assert_eq!(s.read("tracked").as_deref(), Some("broken by the agent"));
        assert_eq!(s.read("later").as_deref(), Some("created since"));
        assert_eq!(s.read("dir/new"), None);
    }

    /// Makes `path` a repository of its own; with a commit if `committed`.
    fn nest_repository(s: &Sandbox, path: &str, committed: bool) {
        s.write(&format!("{path}/inside"), "committed");
        let dir = s.0.join(path);
        git(&dir, &["init", "-q"], None, None).unwrap();
        if committed {
            git(&dir, &["add", "-A"], None, None).unwrap();
            let commit = ["commit", "-q", "--no-gpg-sign", "-m", "inner"];
            git(&dir, &commit, None, None).unwrap();
        }
    }

    /// Whether the text got into the object store.
    fn is_stored(s: &Sandbox, text: &str) -> bool {
        let id = git(
            &s.0,
            &["hash-object", "--stdin"],
            None,
            Some(text.as_bytes()),
        )
        .unwrap();
        git(&s.0, &["cat-file", "-e", &id], None, None).is_ok()
    }

    #[test]
    fn restore_refuses_to_replace_a_file_that_is_ignored_now() {
        let s = Sandbox::new();
        s.write(".env", "placeholder");
        s.write("deep/file", "old");
        s.write("tracked", "work");
        let id = s.checkpoint("x");
        s.write(".gitignore", ".env\ndeep\n");
        s.write(".env", "secret 1");
        // A file now stands where the checkpoint has a directory.
        fs::remove_dir_all(s.0.join("deep")).unwrap();
        s.write("deep", "secret 2");
        s.write("tracked", "later");

        let error = restore_in(&s.0, id).unwrap_err().to_string();

        assert!(error.ends_with("again:\n  .env\n  deep"), "{error}");
        assert_eq!(s.read(".env").as_deref(), Some("secret 1"));
        assert_eq!(s.read("deep").as_deref(), Some("secret 2"));
        assert_eq!(s.read("tracked").as_deref(), Some("later"));
        assert!(!is_stored(&s, "secret 1") && !is_stored(&s, "secret 2"));
        assert_eq!(s.list().len(), 1);
    }

    #[test]
    fn restore_does_not_store_what_was_ignored_until_then() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        let id = s.checkpoint("x");
        s.write(".gitignore", ".env\n");
        s.write(".env", "secret");
        restore_in(&s.0, id).unwrap();
        assert_eq!(s.read(".gitignore"), None);
        assert_eq!(s.read(".env").as_deref(), Some("secret"));
        assert!(!is_stored(&s, "secret"));
    }

    #[test]
    fn a_directory_that_became_a_file_comes_back_and_can_be_undone() {
        let s = Sandbox::new();
        s.write("deep/file", "old");
        let id = s.checkpoint("x");
        fs::remove_dir_all(s.0.join("deep")).unwrap();
        s.write("deep", "new");

        restore_in(&s.0, id).unwrap();
        assert_eq!(s.read("deep/file").as_deref(), Some("old"));

        restore_in(&s.0, s.list()[0].id).unwrap();
        assert_eq!(s.read("deep").as_deref(), Some("new"));
    }

    #[test]
    fn a_nested_repository_without_a_checkout_is_mentioned() {
        let s = Sandbox::new();
        nest_repository(&s, "inner", true);
        let id = s.checkpoint("x");
        assert!(!restore_in(&s.0, id).unwrap().contains("inner"));
        // What `git submodule deinit` leaves behind: an empty directory git sees no change in.
        s.git(&["add", "inner"]);
        fs::remove_dir_all(s.0.join("inner")).unwrap();
        fs::create_dir(s.0.join("inner")).unwrap();
        let message = restore_in(&s.0, id).unwrap();
        assert!(message.contains("No checkout here:\n  inner"), "{message}");
    }

    #[test]
    fn restore_refuses_to_replace_a_directory_with_a_file() {
        for ignored_file in [true, false] {
            let s = Sandbox::new();
            s.write("tracked", "work");
            let id = s.checkpoint("x");
            fs::remove_file(s.0.join("other")).unwrap();
            if ignored_file {
                s.write(".gitignore", "*.key\n");
                s.write("other/inside", "committed");
                s.write("other/a.key", "secret");
            } else {
                nest_repository(&s, "other", true);
            }
            s.write("tracked", "later");

            let error = restore_in(&s.0, id).unwrap_err().to_string();

            assert!(error.contains("other was a file"), "{error}");
            assert_eq!(s.read("other/inside").as_deref(), Some("committed"));
            assert_eq!(s.read("other/a.key").is_some(), ignored_file);
            assert_eq!(s.read("tracked").as_deref(), Some("later"));
        }
    }

    #[test]
    fn nested_repositories_keep_their_own_work() {
        let s = Sandbox::new();
        nest_repository(&s, "kept", true);
        nest_repository(&s, "gone", true);
        s.write("tracked", "work");
        let id = s.checkpoint("x");
        fs::remove_dir_all(s.0.join("gone")).unwrap();
        nest_repository(&s, "since", true);
        s.write("kept/inside", "uncommitted");
        s.write("since/inside", "uncommitted");
        s.write("tracked", "later");

        // They are left alone, and the ones that differ from the checkpoint are named.
        let error = restore_in(&s.0, id).unwrap_err().to_string();

        assert!(error.contains("except for:\n  gone\n  since\n"), "{error}");
        assert_eq!(s.read("tracked").as_deref(), Some("work"));
        assert_eq!(s.read("kept/inside").as_deref(), Some("uncommitted"));
        assert_eq!(s.read("since/inside").as_deref(), Some("uncommitted"));
        assert!(s.0.join("since/.git").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_removed_is_named() {
        use std::os::unix::fs::PermissionsExt;
        for ignored_by_the_checkpoint in [false, true] {
            let s = Sandbox::new();
            if ignored_by_the_checkpoint {
                s.write(".gitignore", "locked\n");
            }
            s.write("tracked", "work");
            let id = s.checkpoint("x");
            s.write(".gitignore", "");
            s.write("tracked", "later");
            s.write("locked/new", "new");
            let locked = s.0.join("locked");
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
            // Root may write anywhere, so there is nothing to see.
            let root = fs::write(locked.join("probe"), "").is_ok();

            let result = restore_in(&s.0, id);

            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
            if root {
                return;
            }
            let error = result.unwrap_err().to_string();
            assert!(error.contains("except for:\n  locked/new\n"), "{error}");
            assert!(error.contains("checkpoint 2"), "{error}");
            assert_eq!(s.read("tracked").as_deref(), Some("work"));
        }
    }

    #[test]
    fn a_name_that_differs_only_in_case_loses_no_file() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        s.write("sub/file", "work");
        s.git(&["add", "sub"]);
        let id = s.checkpoint("x");
        s.git(&["mv", "tracked", "Tracked"]);
        s.git(&["mv", "sub/file", "sub/File"]);

        restore_in(&s.0, id).unwrap();

        assert_eq!(s.read("tracked").as_deref(), Some("work"));
        assert_eq!(s.read("sub/file").as_deref(), Some("work"));
    }

    #[test]
    fn an_empty_nested_repository_does_not_cost_the_snapshot() {
        let s = Sandbox::new();
        nest_repository(&s, "inner", false);
        s.write("tracked", "work");
        let id = s.checkpoint("x");
        assert_eq!(s.at(id, "tracked"), "work");
        assert_eq!(s.list()[0].label, "x [incomplete]");

        // Restoring would have to save `inner` first and cannot, so it changes nothing.
        s.write("tracked", "later");
        assert!(restore_in(&s.0, id).is_err());
        assert_eq!(s.read("tracked").as_deref(), Some("later"));
    }

    #[test]
    fn an_unchanged_state_is_saved_once() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        s.checkpoint("x");
        assert_eq!(create_in(&s.0, "y").unwrap(), None);
        s.write("tracked", "more work");
        assert_eq!(create_in(&s.0, "z").unwrap(), Some(2));
    }

    #[test]
    fn edits_git_is_told_to_overlook_are_saved() {
        let s = Sandbox::new();
        s.write("in/file", "in");
        s.write("out/file", "out");
        s.git(&["add", "-A"]);
        s.git(&["commit", "-q", "--no-gpg-sign", "-m", "second"]);
        s.git(&["update-index", "--assume-unchanged", "tracked"]);
        s.write("tracked", "work");
        s.git(&["sparse-checkout", "set", "in"]);
        s.write("out/draft", "work");

        let id = s.checkpoint("x");

        assert_eq!(s.at(id, "tracked"), "work");
        assert_eq!(s.at(id, "out/draft"), "work");
        // Not on disk because of the sparse checkout, which is no deletion.
        assert_eq!(s.at(id, "out/file"), "out");
        assert_eq!(s.list()[0].label, "x");

        fs::remove_dir_all(s.0.join("out")).unwrap();
        restore_in(&s.0, id).unwrap();
        assert_eq!(s.read("out/draft").as_deref(), Some("work"));
        assert_eq!(s.read("out/file"), None);
    }

    #[cfg(unix)]
    #[test]
    fn what_a_symlink_points_to_is_not_in_the_way() {
        let s = Sandbox::new();
        s.write("deep/file", "work");
        let id = s.checkpoint("x");
        fs::remove_dir_all(s.0.join("deep")).unwrap();
        s.write("elsewhere/file/kept", "kept");
        std::os::unix::fs::symlink("elsewhere", s.0.join("deep")).unwrap();
        s.write(".gitignore", "elsewhere\n");

        restore_in(&s.0, id).unwrap();

        assert_eq!(s.read("deep/file").as_deref(), Some("work"));
        assert_eq!(s.read("elsewhere/file/kept").as_deref(), Some("kept"));
    }

    #[test]
    fn a_checkpoint_that_cannot_be_dropped_does_not_fail_the_restore() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        s.checkpoint("x");
        let commit = s.git(&["rev-parse", "HEAD"]);
        let refs: String = (2..=KEEP)
            .map(|id| format!("create {REFS}/{id} {commit}\n"))
            .collect();
        let repo = Repo::open(&s.0).unwrap();
        repo.git(&["update-ref", "--stdin"], Some(&refs)).unwrap();
        s.write(&format!(".git/{REFS}/1.lock"), "");
        s.write("tracked", "later");

        let message = restore_in(&s.0, 1).unwrap();

        assert!(
            message.contains(&format!("checkpoint {}", KEEP + 1)),
            "{message}"
        );
        assert_eq!(s.read("tracked").as_deref(), Some("work"));
    }

    #[test]
    fn a_path_is_never_guessed() {
        let s = Sandbox::new();
        let text = |bytes: &[u8]| git(&s.0, &["hash-object", "-w", "--stdin"], None, Some(bytes));
        let blob = text(b"draft-\xff").unwrap();
        assert!(git(&s.0, &["cat-file", "blob", &blob], None, None).is_err());
    }

    #[test]
    fn restore_refuses_a_file_git_cannot_keep_exactly() {
        let s = Sandbox::new();
        s.git(&["config", "core.autocrlf", "input"]);
        s.write("tracked", "work\n");
        let id = s.checkpoint("x");
        let mixed = "one\r\ntwo\n";
        s.write("tracked", mixed);
        let error = restore_in(&s.0, id).unwrap_err().to_string();
        assert!(error.contains("tracked cannot be saved exactly"), "{error}");
        assert_eq!(s.read("tracked").as_deref(), Some(mixed));
    }

    #[test]
    fn a_failed_restore_keeps_the_checkpoint_and_names_the_undo() {
        let s = Sandbox::new();
        s.write("lost", "work");
        assert_eq!(s.checkpoint("x"), 1);
        let commit = s.git(&["rev-parse", "HEAD"]);
        let refs: String = (2..=KEEP)
            .map(|id| format!("create {REFS}/{id} {commit}\n"))
            .collect();
        let repo = Repo::open(&s.0).unwrap();
        repo.git(&["update-ref", "--stdin"], Some(&refs)).unwrap();
        fs::remove_file(s.0.join("lost")).unwrap();
        s.git(&["config", "filter.broken.smudge", "false"]);
        s.git(&["config", "filter.broken.required", "true"]);
        s.write(".git/info/attributes", "lost filter=broken\n");

        let error = restore_in(&s.0, 1).unwrap_err().to_string();

        assert!(
            error.contains(&format!("checkpoint {}", KEEP + 1)),
            "{error}"
        );
        assert_eq!(s.at(1, "lost"), "work");
    }

    #[test]
    fn worktrees_do_not_see_each_other() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        s.checkpoint("x");
        s.git(&["worktree", "add", "-q", "side"]);
        let side = Repo::open(&s.0.join("side")).unwrap();
        assert!(side.list().unwrap().is_empty());
        fs::write(s.0.join("side/tracked"), "side work").unwrap();
        assert_eq!(create_in(&s.0.join("side"), "y").unwrap(), Some(1));
        assert_eq!(s.list().len(), 1);
        assert_eq!(s.list()[0].label, "x");
    }

    #[test]
    fn sessions_working_at_once_lose_no_checkpoint() {
        let s = Sandbox::new();
        let repo = Repo::open(&s.0).unwrap();
        let tree = s.git(&["rev-parse", "HEAD^{tree}"]);
        let save = || repo.save(&tree, "x").unwrap();
        let mut ids: Vec<usize> = std::thread::scope(|scope| {
            let sessions: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| (0..5).map(|_| save()).collect::<Vec<_>>()))
                .collect();
            sessions
                .into_iter()
                .flat_map(|t| t.join().unwrap())
                .collect()
        });
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 20);
        assert_eq!(s.list().len(), 20);
    }

    #[test]
    fn restoring_an_unknown_checkpoint_fails() {
        let s = Sandbox::new();
        s.write("tracked", "work");
        assert!(restore_in(&s.0, 7).is_err());
        assert_eq!(s.read("tracked").as_deref(), Some("work"));
    }
}
