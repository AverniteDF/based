//! GTK-free batch baseline scanning, selection tree, and writing for the
//! Folder Sidebar's **Create Baseline** / **Create Baselines…** actions.

use std::cmp::Ordering;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};

use super::MAX_OPEN_BYTES;
use super::baseline_store::BaselineStore;
use super::explorer::IGNORED_RECURSIVE_DIRS;
use super::fsutil;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanCancelled;

pub struct ScanOptions<'a> {
    pub roots: &'a [PathBuf],
    pub excluded_roots: &'a [PathBuf],
    pub limit: usize,
}

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub tree: CandidateTree,
    pub already_baselined: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Checked,
    Unchecked,
    Mixed,
}

#[derive(Debug, Clone)]
pub struct CandidateNode {
    pub name: String,
    pub display_path: PathBuf,
    pub canonical_path: PathBuf,
    pub is_dir: bool,
    pub default_unchecked: bool,
    pub children: Vec<NodeId>,
    checked: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CandidateTree {
    nodes: Vec<CandidateNode>,
    roots: Vec<NodeId>,
}

impl CandidateTree {
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    pub fn node(&self, id: NodeId) -> &CandidateNode {
        &self.nodes[id.0]
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn total_nodes(&self) -> usize {
        self.nodes.len()
    }

    #[cfg(test)]
    pub fn total_files(&self) -> usize {
        self.nodes.iter().filter(|n| !n.is_dir).count()
    }

    pub fn toggle(&mut self, id: NodeId) {
        if self.nodes[id.0].is_dir {
            self.toggle_folder(id);
        } else {
            self.toggle_file(id);
        }
    }

    pub fn toggle_file(&mut self, id: NodeId) {
        let node = &mut self.nodes[id.0];
        if !node.is_dir {
            node.checked = !node.checked;
        }
    }

    pub fn toggle_folder(&mut self, id: NodeId) {
        if !self.nodes[id.0].is_dir {
            return;
        }
        let target = self.state(id) != CheckState::Checked;
        self.set_descendant_files(id, target);
    }

    fn set_descendant_files(&mut self, id: NodeId, checked: bool) {
        let children = self.nodes[id.0].children.clone();
        for child in children {
            if self.nodes[child.0].is_dir {
                self.set_descendant_files(child, checked);
            } else {
                self.nodes[child.0].checked = checked;
            }
        }
    }

    pub fn state(&self, id: NodeId) -> CheckState {
        let node = &self.nodes[id.0];
        if !node.is_dir {
            return if node.checked {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            };
        }
        let (checked, total) = self.counts(id);
        if checked == 0 {
            CheckState::Unchecked
        } else if checked == total {
            CheckState::Checked
        } else {
            CheckState::Mixed
        }
    }

    pub fn counts(&self, id: NodeId) -> (usize, usize) {
        let node = &self.nodes[id.0];
        if !node.is_dir {
            return (usize::from(node.checked), 1);
        }
        let mut checked = 0usize;
        let mut total = 0usize;
        for &child in &node.children {
            let (c, t) = self.counts(child);
            checked += c;
            total += t;
        }
        (checked, total)
    }

    #[cfg(test)]
    pub fn checked_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for &root in &self.roots {
            self.collect_checked_paths(root, &mut out);
        }
        out
    }

    #[cfg(test)]
    fn collect_checked_paths(&self, id: NodeId, out: &mut Vec<PathBuf>) {
        let node = &self.nodes[id.0];
        if node.is_dir {
            for &child in &node.children {
                self.collect_checked_paths(child, out);
            }
        } else if node.checked {
            out.push(node.canonical_path.clone());
        }
    }

    /// Return `(display_path, canonical_path)` for every currently checked file
    /// in tree traversal order.
    pub fn checked_files(&self) -> Vec<(PathBuf, PathBuf)> {
        let mut out = Vec::new();
        for &root in &self.roots {
            self.collect_checked_files(root, &mut out);
        }
        out
    }

    fn collect_checked_files(&self, id: NodeId, out: &mut Vec<(PathBuf, PathBuf)>) {
        let node = &self.nodes[id.0];
        if node.is_dir {
            for &child in &node.children {
                self.collect_checked_files(child, out);
            }
        } else if node.checked {
            out.push((node.display_path.clone(), node.canonical_path.clone()));
        }
    }

    pub fn total_checked(&self) -> usize {
        self.nodes.iter().filter(|n| !n.is_dir && n.checked).count()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WriteReport {
    pub created: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

/// Normalize a list of excluded root paths so both canonical and raw prefixes
/// are matched reliably.
pub fn normalize_excluded_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut normalized = Vec::with_capacity(roots.len());
    for root in roots {
        if let Ok(canon) = fsutil::canonical_target(root)
            && !normalized.contains(&canon)
        {
            normalized.push(canon);
        }
        if !normalized.contains(root) {
            normalized.push(root.clone());
        }
    }
    normalized
}

fn is_excluded(canonical: &Path, excluded: &[PathBuf]) -> bool {
    excluded.iter().any(|root| canonical.starts_with(root))
}

fn display_name_for(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn compare_name_and_kind(a_dir: bool, a_name: &str, b_dir: bool, b_name: &str) -> Ordering {
    b_dir
        .cmp(&a_dir)
        .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
        .then_with(|| a_name.cmp(b_name))
}

struct RawNode {
    name: String,
    display_path: PathBuf,
    canonical_path: PathBuf,
    is_dir: bool,
    default_unchecked: bool,
    checked: bool,
    children: Vec<usize>,
}

struct DirJob {
    dir_path: PathBuf,
    node_idx: usize,
    default_unchecked: bool,
}

fn prune_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let dir_roots: Vec<&Path> = roots
        .iter()
        .filter(|p| fs::symlink_metadata(p).ok().is_some_and(|m| m.is_dir()))
        .map(PathBuf::as_path)
        .collect();
    let mut pruned = Vec::with_capacity(roots.len());
    for root in roots {
        if !seen.insert(root.as_path()) {
            continue;
        }
        let nested = dir_roots
            .iter()
            .any(|dir| *dir != root.as_path() && root.starts_with(dir));
        if !nested {
            pruned.push(root.clone());
        }
    }
    pruned
}

#[cfg(test)]
pub fn scan_candidates(
    store: &BaselineStore,
    opts: &ScanOptions,
    cancel: &AtomicBool,
) -> Result<ScanResult, ScanCancelled> {
    let progress = AtomicUsize::new(0);
    scan_candidates_with_progress(store, opts, cancel, &progress)
}

pub fn scan_candidates_with_progress(
    store: &BaselineStore,
    opts: &ScanOptions,
    cancel: &AtomicBool,
    scanned_files: &AtomicUsize,
) -> Result<ScanResult, ScanCancelled> {
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err(ScanCancelled);
    }

    let excluded = normalize_excluded_roots(opts.excluded_roots);
    let roots = prune_roots(opts.roots);

    let mut raw_nodes: Vec<RawNode> = Vec::new();
    let mut raw_roots: Vec<usize> = Vec::new();
    let mut checked_canonicals: HashSet<PathBuf> = HashSet::new();
    let mut qualifying_count = 0usize;
    let mut already_baselined = 0usize;
    let mut truncated = false;

    let mut normal_queue: VecDeque<DirJob> = VecDeque::new();
    let mut deferred_queue: VecDeque<DirJob> = VecDeque::new();

    // First pass: register directly selected roots, evaluating directly
    // selected files immediately and queuing directly selected folders.
    let mut folder_roots: Vec<(PathBuf, usize)> = Vec::new();
    for root in roots {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err(ScanCancelled);
        }
        let Ok(meta) = fs::metadata(&root) else {
            continue;
        };
        if meta.is_file() {
            scanned_files.fetch_add(1, AtomicOrdering::Relaxed);
            if meta.len() > MAX_OPEN_BYTES {
                continue;
            }
            let Ok(canonical) = fsutil::canonical_target(&root) else {
                continue;
            };
            if is_excluded(&canonical, &excluded) {
                continue;
            }
            if !checked_canonicals.insert(canonical.clone()) {
                continue;
            }
            if store.has_for_canonical(&canonical) {
                already_baselined += 1;
                continue;
            }
            if fsutil::read_utf8_limited(&canonical, MAX_OPEN_BYTES).is_err() {
                continue;
            }
            if qualifying_count >= opts.limit {
                truncated = true;
                break;
            }
            qualifying_count += 1;
            let idx = raw_nodes.len();
            raw_nodes.push(RawNode {
                name: display_name_for(&root),
                display_path: root,
                canonical_path: canonical,
                is_dir: false,
                default_unchecked: false,
                checked: true,
                children: Vec::new(),
            });
            raw_roots.push(idx);
        } else if meta.is_dir() {
            let Ok(canonical) = fsutil::canonical_target(&root) else {
                continue;
            };
            if is_excluded(&canonical, &excluded) {
                continue;
            }
            let idx = raw_nodes.len();
            raw_nodes.push(RawNode {
                name: display_name_for(&root),
                display_path: root.clone(),
                canonical_path: canonical,
                is_dir: true,
                default_unchecked: false,
                checked: false,
                children: Vec::new(),
            });
            raw_roots.push(idx);
            folder_roots.push((root, idx));
        }
    }

    for (dir_path, node_idx) in folder_roots {
        normal_queue.push_back(DirJob {
            dir_path,
            node_idx,
            default_unchecked: false,
        });
    }

    while !truncated
        && let Some(job) = normal_queue
            .pop_front()
            .or_else(|| deferred_queue.pop_front())
    {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err(ScanCancelled);
        }
        let Ok(read_dir) = fs::read_dir(&job.dir_path) else {
            continue;
        };

        let mut entries: Vec<(String, PathBuf, bool, bool, fs::Metadata)> = Vec::new();
        for item in read_dir {
            if cancel.load(AtomicOrdering::Relaxed) {
                return Err(ScanCancelled);
            }
            let Ok(entry) = item else {
                continue;
            };
            let path = entry.path();
            let sym_meta = fs::symlink_metadata(&path).ok();
            let is_symlink = sym_meta
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink());
            let target_meta = if is_symlink {
                fs::metadata(&path).ok()
            } else {
                sym_meta
            };
            let Some(meta) = target_meta else {
                continue;
            };
            let is_dir = meta.is_dir();
            if !is_dir && !meta.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            entries.push((name, path, is_dir, is_symlink, meta));
        }

        entries.sort_by(|a, b| compare_name_and_kind(a.2, &a.0, b.2, &b.0));

        for (name, path, is_dir, is_symlink, meta) in entries {
            if cancel.load(AtomicOrdering::Relaxed) {
                return Err(ScanCancelled);
            }
            if is_dir {
                // Never recurse into symlinked folders (loops / escaping tree).
                if is_symlink {
                    continue;
                }
                let Ok(canonical) = fsutil::canonical_target(&path) else {
                    continue;
                };
                if is_excluded(&canonical, &excluded) {
                    continue;
                }
                let child_default_unchecked =
                    job.default_unchecked || IGNORED_RECURSIVE_DIRS.contains(&name.as_str());
                let idx = raw_nodes.len();
                raw_nodes.push(RawNode {
                    name,
                    display_path: path.clone(),
                    canonical_path: canonical,
                    is_dir: true,
                    default_unchecked: child_default_unchecked,
                    checked: false,
                    children: Vec::new(),
                });
                raw_nodes[job.node_idx].children.push(idx);
                let next_job = DirJob {
                    dir_path: path,
                    node_idx: idx,
                    default_unchecked: child_default_unchecked,
                };
                if child_default_unchecked {
                    deferred_queue.push_back(next_job);
                } else {
                    normal_queue.push_back(next_job);
                }
            } else {
                scanned_files.fetch_add(1, AtomicOrdering::Relaxed);
                if meta.len() > MAX_OPEN_BYTES {
                    continue;
                }
                let Ok(canonical) = fsutil::canonical_target(&path) else {
                    continue;
                };
                if is_excluded(&canonical, &excluded) {
                    continue;
                }
                if !checked_canonicals.insert(canonical.clone()) {
                    continue;
                }
                if store.has_for_canonical(&canonical) {
                    already_baselined += 1;
                    continue;
                }
                if fsutil::read_utf8_limited(&canonical, MAX_OPEN_BYTES).is_err() {
                    continue;
                }
                if qualifying_count >= opts.limit {
                    truncated = true;
                    break;
                }
                qualifying_count += 1;
                let idx = raw_nodes.len();
                raw_nodes.push(RawNode {
                    name,
                    display_path: path,
                    canonical_path: canonical,
                    is_dir: false,
                    default_unchecked: job.default_unchecked,
                    checked: !job.default_unchecked,
                    children: Vec::new(),
                });
                raw_nodes[job.node_idx].children.push(idx);
            }
        }
    }

    let tree = compact_tree(&raw_nodes, &raw_roots);
    Ok(ScanResult {
        tree,
        already_baselined,
        truncated,
    })
}

fn compact_tree(raw_nodes: &[RawNode], raw_roots: &[usize]) -> CandidateTree {
    fn has_files(raw_nodes: &[RawNode], idx: usize, memo: &mut [Option<bool>]) -> bool {
        if let Some(cached) = memo[idx] {
            return cached;
        }
        let node = &raw_nodes[idx];
        let result = if !node.is_dir {
            true
        } else {
            let mut any = false;
            for &child in &node.children {
                if has_files(raw_nodes, child, memo) {
                    any = true;
                }
            }
            any
        };
        memo[idx] = Some(result);
        result
    }

    fn copy_node(
        raw_nodes: &[RawNode],
        memo: &[Option<bool>],
        raw_idx: usize,
        out: &mut Vec<CandidateNode>,
    ) -> NodeId {
        let raw = &raw_nodes[raw_idx];
        let id = NodeId(out.len());
        out.push(CandidateNode {
            name: raw.name.clone(),
            display_path: raw.display_path.clone(),
            canonical_path: raw.canonical_path.clone(),
            is_dir: raw.is_dir,
            default_unchecked: raw.default_unchecked,
            children: Vec::new(),
            checked: raw.checked,
        });

        let mut kept_children: Vec<usize> = raw
            .children
            .iter()
            .copied()
            .filter(|&c| memo[c] == Some(true))
            .collect();
        kept_children.sort_by(|&a, &b| {
            compare_name_and_kind(
                raw_nodes[a].is_dir,
                &raw_nodes[a].name,
                raw_nodes[b].is_dir,
                &raw_nodes[b].name,
            )
        });

        let mut child_ids = Vec::with_capacity(kept_children.len());
        for child_raw in kept_children {
            child_ids.push(copy_node(raw_nodes, memo, child_raw, out));
        }
        out[id.0].children = child_ids;
        id
    }

    let mut memo = vec![None; raw_nodes.len()];
    let mut kept_roots: Vec<usize> = raw_roots
        .iter()
        .copied()
        .filter(|&r| has_files(raw_nodes, r, &mut memo))
        .collect();
    kept_roots.sort_by(|&a, &b| {
        compare_name_and_kind(
            raw_nodes[a].is_dir,
            &raw_nodes[a].name,
            raw_nodes[b].is_dir,
            &raw_nodes[b].name,
        )
    });

    let mut nodes = Vec::new();
    let mut roots = Vec::with_capacity(kept_roots.len());
    for root_raw in kept_roots {
        roots.push(copy_node(raw_nodes, &memo, root_raw, &mut nodes));
    }

    CandidateTree { nodes, roots }
}

pub fn write_baselines(
    store: &BaselineStore,
    files: &[(PathBuf, PathBuf)],
    cancel: &AtomicBool,
) -> WriteReport {
    let mut report = WriteReport::default();
    for (display, canonical) in files {
        if cancel.load(AtomicOrdering::Relaxed) {
            break;
        }
        if store.has_for_canonical(canonical) {
            continue;
        }
        match fsutil::read_utf8_limited(canonical, MAX_OPEN_BYTES) {
            Ok(text) => match store.write_for_canonical_if_absent(canonical, &text) {
                Ok(()) => report.created.push(canonical.clone()),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => report.failed.push((display.clone(), err.to_string())),
            },
            Err(err) => report.failed.push((display.clone(), err.open_message())),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicU64;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "based-baseline-batch-test-{}-{}-{seq}",
                std::process::id(),
                label
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tempdir() -> Result<TestDir, std::io::Error> {
        Ok(TestDir::new("case"))
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn find_node_by_name(tree: &CandidateTree, name: &str) -> Option<NodeId> {
        (0..tree.total_nodes())
            .map(NodeId)
            .find(|&id| tree.node(id).name == name)
    }

    #[test]
    fn scan_recursively_includes_hidden_and_skips_symlink_dirs() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());

        let root = dir.path().join("project");
        write_file(&root.join("a.txt"), b"hello");
        write_file(&root.join(".hidden"), b"secret");
        write_file(&root.join("sub/b.md"), b"world");
        // Symlinked folder forming a loop
        symlink(&root, root.join("loop_dir")).unwrap();
        // Symlinked file pointing to a.txt (should deduplicate)
        symlink(root.join("a.txt"), root.join("a_link.txt")).unwrap();
        // Symlinked file pointing outside to a distinct file (should be included)
        let outside = dir.path().join("outside.txt");
        write_file(&outside, b"outside");
        symlink(&outside, root.join("ext_link.txt")).unwrap();

        let cancel = AtomicBool::new(false);
        let result = scan_candidates(
            &store,
            &ScanOptions {
                roots: std::slice::from_ref(&root),
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        )
        .unwrap();

        assert!(!result.truncated);
        let checked = result.tree.checked_paths();
        assert_eq!(checked.len(), 4);
        assert!(checked.contains(&fs::canonicalize(root.join("a.txt")).unwrap()));
        assert!(checked.contains(&fs::canonicalize(root.join(".hidden")).unwrap()));
        assert!(checked.contains(&fs::canonicalize(root.join("sub/b.md")).unwrap()));
        assert!(checked.contains(&fs::canonicalize(&outside).unwrap()));
        assert!(find_node_by_name(&result.tree, "loop_dir").is_none());
    }

    #[test]
    fn scan_deduplicates_overlapping_roots() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());

        let root = dir.path().join("project");
        let file = root.join("sub/note.txt");
        write_file(&file, b"content");

        let cancel = AtomicBool::new(false);
        let result = scan_candidates(
            &store,
            &ScanOptions {
                roots: &[root.clone(), file.clone(), root.clone()],
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        )
        .unwrap();

        assert_eq!(result.tree.roots().len(), 1);
        assert_eq!(result.tree.total_files(), 1);
    }

    #[test]
    fn scan_excludes_existing_baselines_binary_oversized_and_excluded_roots() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());

        let root = dir.path().join("ws");
        let good = root.join("good.txt");
        let has_base = root.join("has_base.txt");
        let binary = root.join("bin.dat");
        let nul_file = root.join("nul.txt");
        let huge = root.join("huge.txt");
        let scratch = root.join("scratch/pad.txt");
        let trash = root.join("trash/deleted.txt");

        write_file(&good, b"ok");
        write_file(&has_base, b"existing");
        store
            .write_for_canonical(&fs::canonicalize(&has_base).unwrap(), "existing")
            .unwrap();
        write_file(&binary, &[0xff, 0xfe, 0x00, 0x01]);
        write_file(&nul_file, b"abc\0def");
        // Create sparse file > MAX_OPEN_BYTES
        {
            let f = fs::File::create(&huge).unwrap();
            f.set_len(MAX_OPEN_BYTES + 1).unwrap();
        }
        write_file(&scratch, b"scratch");
        write_file(&trash, b"trash");

        let excluded = vec![
            root.join("scratch"),
            root.join("trash"),
            store.root().to_path_buf(),
        ];

        let cancel = AtomicBool::new(false);
        let result = scan_candidates(
            &store,
            &ScanOptions {
                roots: std::slice::from_ref(&root),
                excluded_roots: &excluded,
                limit: 100,
            },
            &cancel,
        )
        .unwrap();

        assert_eq!(result.already_baselined, 1);
        assert_eq!(
            result.tree.checked_paths(),
            vec![fs::canonicalize(&good).unwrap()]
        );
    }

    #[test]
    fn default_unchecked_folders_and_truncation_deferral() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());

        let root = dir.path().join("repo");
        write_file(&root.join("src/main.rs"), b"fn main() {}");
        write_file(&root.join("src/lib.rs"), b"pub fn f() {}");
        write_file(&root.join(".git/config"), b"[core]");
        write_file(&root.join("build/out.txt"), b"generated");
        write_file(&root.join("build/other.txt"), b"generated2");

        let cancel = AtomicBool::new(false);
        // Full scan: .git and build appear unchecked; src appears checked.
        let full = scan_candidates(
            &store,
            &ScanOptions {
                roots: std::slice::from_ref(&root),
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        )
        .unwrap();
        assert!(!full.truncated);
        assert_eq!(full.tree.total_files(), 5);
        assert_eq!(full.tree.total_checked(), 2);

        let git_id = find_node_by_name(&full.tree, ".git").unwrap();
        assert!(full.tree.node(git_id).default_unchecked);
        assert_eq!(full.tree.state(git_id), CheckState::Unchecked);

        let build_id = find_node_by_name(&full.tree, "build").unwrap();
        assert!(full.tree.node(build_id).default_unchecked);
        assert_eq!(full.tree.state(build_id), CheckState::Unchecked);

        let repo_id = find_node_by_name(&full.tree, "repo").unwrap();
        assert_eq!(full.tree.state(repo_id), CheckState::Mixed);
        assert_eq!(full.tree.counts(repo_id), (2, 5));

        // Directly selecting `build/` makes it a root that starts checked.
        let direct_build = scan_candidates(
            &store,
            &ScanOptions {
                roots: &[root.join("build")],
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        )
        .unwrap();
        let direct_root = direct_build.tree.roots()[0];
        assert!(!direct_build.tree.node(direct_root).default_unchecked);
        assert_eq!(direct_build.tree.state(direct_root), CheckState::Checked);
        assert_eq!(direct_build.tree.total_checked(), 2);

        // Limit of 2: normal files (src/main.rs, src/lib.rs) are kept,
        // deferred .git/build files are truncated first.
        let limited = scan_candidates(
            &store,
            &ScanOptions {
                roots: std::slice::from_ref(&root),
                excluded_roots: &[],
                limit: 2,
            },
            &cancel,
        )
        .unwrap();
        assert!(limited.truncated);
        assert_eq!(limited.tree.total_files(), 2);
        assert_eq!(limited.tree.total_checked(), 2);
        assert!(find_node_by_name(&limited.tree, ".git").is_none());
        assert!(find_node_by_name(&limited.tree, "build").is_none());
    }

    #[test]
    fn scan_respects_cancellation() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());
        let root = dir.path().join("p");
        write_file(&root.join("a.txt"), b"a");

        let cancel = AtomicBool::new(true);
        let res = scan_candidates(
            &store,
            &ScanOptions {
                roots: &[root],
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        );
        assert_eq!(res.unwrap_err(), ScanCancelled);
    }

    #[test]
    fn selection_model_toggles_and_derived_states() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());

        let root = dir.path().join("root");
        write_file(&root.join("sub/a.txt"), b"a");
        write_file(&root.join("sub/b.txt"), b"b");
        write_file(&root.join("c.txt"), b"c");

        let cancel = AtomicBool::new(false);
        let mut tree = scan_candidates(
            &store,
            &ScanOptions {
                roots: &[root],
                excluded_roots: &[],
                limit: 100,
            },
            &cancel,
        )
        .unwrap()
        .tree;

        let root_id = find_node_by_name(&tree, "root").unwrap();
        let sub_id = find_node_by_name(&tree, "sub").unwrap();
        let a_id = find_node_by_name(&tree, "a.txt").unwrap();

        assert_eq!(tree.state(root_id), CheckState::Checked);
        assert_eq!(tree.counts(root_id), (3, 3));

        // Uncheck one file -> parent and root become Mixed.
        tree.toggle_file(a_id);
        assert_eq!(tree.state(a_id), CheckState::Unchecked);
        assert_eq!(tree.state(sub_id), CheckState::Mixed);
        assert_eq!(tree.state(root_id), CheckState::Mixed);
        assert_eq!(tree.counts(sub_id), (1, 2));
        assert_eq!(tree.total_checked(), 2);

        // Toggling a Mixed folder selects all its descendants.
        tree.toggle_folder(sub_id);
        assert_eq!(tree.state(sub_id), CheckState::Checked);
        assert_eq!(tree.state(root_id), CheckState::Checked);
        assert_eq!(tree.total_checked(), 3);

        // Toggling a Checked folder unchecks all its descendants.
        tree.toggle_folder(root_id);
        assert_eq!(tree.state(root_id), CheckState::Unchecked);
        assert_eq!(tree.state(sub_id), CheckState::Unchecked);
        assert_eq!(tree.total_checked(), 0);
        assert!(tree.checked_paths().is_empty());
    }

    #[test]
    fn write_baselines_skips_existing_reports_deleted_and_writes_current() {
        let dir = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let store = BaselineStore::at(store_dir.path().to_path_buf());
        let cancel = AtomicBool::new(false);

        // Empty input is a no-op.
        let empty = write_baselines(&store, &[], &cancel);
        assert!(empty.created.is_empty());
        assert!(empty.failed.is_empty());

        let f_ok = dir.path().join("ok.txt");
        let f_race = dir.path().join("race.txt");
        let f_gone = dir.path().join("gone.txt");
        write_file(&f_ok, b"v1");
        write_file(&f_race, b"live");
        write_file(&f_gone, b"temp");

        let c_ok = fs::canonicalize(&f_ok).unwrap();
        let c_race = fs::canonicalize(&f_race).unwrap();
        let c_gone = fs::canonicalize(&f_gone).unwrap();

        // Simulate changes between scan and write:
        // 1. f_ok updated on disk -> baseline must get v2.
        fs::write(&f_ok, b"v2").unwrap();
        // 2. f_race gets a baseline before write -> must not be overwritten.
        store.write_for_canonical(&c_race, "original").unwrap();
        // 3. f_gone deleted -> must be reported as failure.
        fs::remove_file(&f_gone).unwrap();

        let report = write_baselines(
            &store,
            &[
                (f_ok.clone(), c_ok.clone()),
                (f_race.clone(), c_race.clone()),
                (f_gone.clone(), c_gone.clone()),
            ],
            &cancel,
        );

        assert_eq!(report.created, vec![c_ok.clone()]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, f_gone);
        assert_eq!(
            store.read_for_canonical(&c_ok).unwrap().as_deref(),
            Some("v2")
        );
        assert_eq!(
            store.read_for_canonical(&c_race).unwrap().as_deref(),
            Some("original")
        );
    }
}
