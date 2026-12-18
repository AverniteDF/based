//! Virtual folder tree built from the live paths of orphaned baselines.
//!
//! The folders described by those paths usually no longer exist on disk, so
//! the tree is derived purely from the path strings. Each folder counts the
//! orphans inside it, including those in subfolders. Chains of folders that
//! hold no orphans directly and have exactly one subfolder are merged into one
//! node (`/home/user/projects/old` instead of four nested levels), so every
//! node is a useful filter target.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FolderId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNode {
    /// Full folder path.
    pub path: PathBuf,
    /// Display name: the path relative to the parent node, or the full path
    /// for a top-level node.
    pub label: String,
    /// Orphans in this folder and all of its subfolders.
    pub count: usize,
    pub children: Vec<FolderId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderTree {
    nodes: Vec<FolderNode>,
    roots: Vec<FolderId>,
    total: usize,
}

/// Uncompacted trie node used while building.
#[derive(Default)]
struct RawNode {
    direct: usize,
    count: usize,
    children: BTreeMap<std::ffi::OsString, RawNode>,
}

impl FolderTree {
    /// Build the tree from orphan live paths (files). Paths without a parent
    /// folder count toward the total but appear in no folder.
    pub fn build<'a>(live_paths: impl IntoIterator<Item = &'a Path>) -> Self {
        let mut root = RawNode::default();
        let mut total = 0;
        for live in live_paths {
            total += 1;
            let Some(parent) = live.parent().filter(|p| !p.as_os_str().is_empty()) else {
                continue;
            };
            let mut node = &mut root;
            node.count += 1;
            for component in parent.components() {
                node = node
                    .children
                    .entry(component.as_os_str().to_os_string())
                    .or_default();
                node.count += 1;
            }
            node.direct += 1;
        }

        let mut tree = Self {
            nodes: Vec::new(),
            roots: Vec::new(),
            total,
        };
        for (name, child) in &root.children {
            let id = tree.add(PathBuf::from(name), child, None);
            tree.roots.push(id);
        }
        tree
    }

    fn add(&mut self, mut path: PathBuf, mut raw: &RawNode, parent: Option<&Path>) -> FolderId {
        while raw.direct == 0 && raw.children.len() == 1 {
            let (name, child) = raw.children.iter().next().expect("one child");
            path.push(name);
            raw = child;
        }
        let label = parent
            .and_then(|parent| path.strip_prefix(parent).ok())
            .unwrap_or(&path)
            .display()
            .to_string();
        let id = FolderId(self.nodes.len());
        self.nodes.push(FolderNode {
            path: path.clone(),
            label,
            count: raw.count,
            children: Vec::new(),
        });
        let children: Vec<FolderId> = raw
            .children
            .iter()
            .map(|(name, child)| self.add(path.join(name), child, Some(&path)))
            .collect();
        self.nodes[id.0].children = children;
        id
    }

    pub fn roots(&self) -> &[FolderId] {
        &self.roots
    }

    pub fn node(&self, id: FolderId) -> &FolderNode {
        &self.nodes[id.0]
    }

    /// Number of folder nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Number of orphan paths the tree was built from.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Orphans inside `folder`, including subfolders, whether or not
    /// `folder` is itself a node.
    pub fn count_in(&self, folder: &Path) -> usize {
        let mut count = 0;
        let mut level = &self.roots;
        'descend: loop {
            for &id in level {
                let node = self.node(id);
                if node.path.starts_with(folder) {
                    count += node.count;
                } else if folder.starts_with(&node.path) {
                    level = &node.children;
                    continue 'descend;
                }
            }
            return count;
        }
    }

    /// Ids from a top-level node down to the node that best represents
    /// `folder`: the node itself, else the first node inside it, else the
    /// deepest node containing it. Empty when nothing relates to `folder`.
    pub fn path_to(&self, folder: &Path) -> Vec<FolderId> {
        let mut chain = Vec::new();
        let mut level = &self.roots;
        'descend: loop {
            for &id in level {
                let node = self.node(id);
                if node.path.starts_with(folder) {
                    chain.push(id);
                    return chain;
                }
                if folder.starts_with(&node.path) {
                    chain.push(id);
                    level = &node.children;
                    continue 'descend;
                }
            }
            return chain;
        }
    }

    /// The filter to keep after the orphans have changed: `folder` while it
    /// still holds orphans, else the nearest non-root ancestor folder that
    /// still holds orphans, else `None` (all folders).
    pub fn reconcile(&self, folder: &Path) -> Option<PathBuf> {
        for ancestor in folder.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            if self.count_in(ancestor) > 0 {
                if ancestor != folder && ancestor == Path::new("/") {
                    return None;
                }
                return Some(ancestor.to_path_buf());
            }
        }
        None
    }
}

/// Whether the orphan at `live_path` lies inside `folder` (at any depth).
pub fn contains(folder: &Path, live_path: &Path) -> bool {
    live_path
        .parent()
        .is_some_and(|parent| parent.starts_with(folder))
}

/// Whether the orphan at `live_path` satisfies a folder scope and an optional
/// case-insensitive path substring. `needle_lower` and `live_path_lower` must
/// already be lower-cased (callers cache the latter per orphan); an empty
/// needle matches every path.
pub fn matches_filter(
    folder: Option<&Path>,
    needle_lower: &str,
    live_path: &Path,
    live_path_lower: &str,
) -> bool {
    folder.is_none_or(|folder| contains(folder, live_path))
        && (needle_lower.is_empty() || live_path_lower.contains(needle_lower))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(paths: &[&str]) -> FolderTree {
        FolderTree::build(paths.iter().map(Path::new))
    }

    fn describe(tree: &FolderTree, id: FolderId, depth: usize, out: &mut Vec<String>) {
        let node = tree.node(id);
        out.push(format!(
            "{}{} ({})",
            "  ".repeat(depth),
            node.label,
            node.count
        ));
        for &child in &node.children {
            describe(tree, child, depth + 1, out);
        }
    }

    fn outline(tree: &FolderTree) -> Vec<String> {
        let mut out = Vec::new();
        for &root in tree.roots() {
            describe(tree, root, 0, &mut out);
        }
        out
    }

    #[test]
    fn empty_tree() {
        let tree = tree(&[]);
        assert!(tree.is_empty());
        assert_eq!(tree.total(), 0);
        assert!(tree.roots().is_empty());
    }

    #[test]
    fn single_chain_compacts_to_one_node() {
        let tree = tree(&["/home/me/old/a.md", "/home/me/old/b.md"]);
        assert_eq!(outline(&tree), ["/home/me/old (2)"]);
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn branches_split_and_count_recursively() {
        let tree = tree(&[
            "/home/me/site/content/posts/a.md",
            "/home/me/site/content/posts/b.md",
            "/home/me/site/drafts/c.md",
            "/home/me/site/index.md",
            "/mnt/notes/x/y/z.md",
        ]);
        assert_eq!(
            outline(&tree),
            [
                "/ (5)",
                "  home/me/site (4)",
                "    content/posts (2)",
                "    drafts (1)",
                "  mnt/notes/x/y (1)",
            ]
        );
        assert_eq!(tree.total(), 5);
    }

    #[test]
    fn folder_with_direct_orphans_is_not_merged() {
        let tree = tree(&["/a/b/one.md", "/a/b/c/two.md"]);
        assert_eq!(outline(&tree), ["/a/b (2)", "  c (1)"]);
    }

    #[test]
    fn contains_is_component_wise() {
        assert!(contains(Path::new("/a/b"), Path::new("/a/b/c.md")));
        assert!(contains(Path::new("/a/b"), Path::new("/a/b/d/c.md")));
        assert!(!contains(Path::new("/a/b"), Path::new("/a/bc/c.md")));
        assert!(!contains(Path::new("/a/b"), Path::new("/a/c.md")));
    }

    #[test]
    fn matches_filter_combines_folder_and_lowercased_text() {
        let posts_a = Path::new("/virtual-site/posts/a1.md");
        let posts_a_lower = "/virtual-site/posts/a1.md";
        let posts_b = Path::new("/virtual-site/posts/a2.md");
        let posts_b_lower = "/virtual-site/posts/a2.md";
        let drafts = Path::new("/virtual-site/drafts/b1.md");
        let drafts_lower = "/virtual-site/drafts/b1.md";

        // Text alone matches any substring of the lower-cased full path,
        // including file names.
        assert!(matches_filter(None, "", posts_a, posts_a_lower));
        assert!(matches_filter(None, "a1.md", posts_a, posts_a_lower));
        assert!(matches_filter(None, "/posts/", posts_a, posts_a_lower));
        assert!(!matches_filter(None, "a1", posts_b, posts_b_lower));
        assert!(matches_filter(None, "drafts", drafts, drafts_lower));

        // Folder scope and text must both match.
        let posts = Some(Path::new("/virtual-site/posts"));
        assert!(matches_filter(posts, "a1", posts_a, posts_a_lower));
        assert!(!matches_filter(posts, "a2", posts_a, posts_a_lower));
        assert!(!matches_filter(posts, "drafts", drafts, drafts_lower));
        assert!(!matches_filter(posts, "a1", posts_b, posts_b_lower));

        // Callers lower-case both the needle and the cached path.
        let upper = Path::new("/Virtual-Site/Posts/A1.md");
        let upper_lower = upper.to_string_lossy().to_lowercase();
        assert!(matches_filter(None, "a1", upper, &upper_lower));
    }

    #[test]
    fn count_in_handles_merged_and_partial_folders() {
        let tree = tree(&["/h/site/posts/a.md", "/h/site/posts/b.md", "/h/site/d/c.md"]);
        assert_eq!(tree.count_in(Path::new("/h/site/posts")), 2);
        // `/h` is merged into the `/h/site` node but still a valid filter.
        assert_eq!(tree.count_in(Path::new("/h")), 3);
        assert_eq!(tree.count_in(Path::new("/h/site/d")), 1);
        assert_eq!(tree.count_in(Path::new("/h/sit")), 0);
        assert_eq!(tree.count_in(Path::new("/elsewhere")), 0);
    }

    #[test]
    fn path_to_finds_exact_descendant_or_ancestor() {
        let tree = tree(&["/h/site/posts/a.md", "/h/site/d/c.md"]);
        let labels = |chain: Vec<FolderId>| -> Vec<String> {
            chain
                .into_iter()
                .map(|id| tree.node(id).label.clone())
                .collect()
        };
        assert_eq!(
            labels(tree.path_to(Path::new("/h/site/posts"))),
            ["/h/site", "posts"]
        );
        assert_eq!(labels(tree.path_to(Path::new("/h"))), ["/h/site"]);
        assert_eq!(
            labels(tree.path_to(Path::new("/h/site/posts/gone"))),
            ["/h/site", "posts"]
        );
        assert!(tree.path_to(Path::new("/other")).is_empty());
    }

    #[test]
    fn reconcile_keeps_falls_back_or_clears() {
        let tree = tree(&["/h/site/posts/a.md", "/h/site/d/c.md"]);
        assert_eq!(
            tree.reconcile(Path::new("/h/site/posts")),
            Some(PathBuf::from("/h/site/posts"))
        );
        assert_eq!(
            tree.reconcile(Path::new("/h/site/gone")),
            Some(PathBuf::from("/h/site"))
        );
        assert_eq!(tree.reconcile(Path::new("/other")), None);
        assert_eq!(FolderTree::default().reconcile(Path::new("/h")), None);

        // Even when the remaining sibling chain compacts past `/h/site`,
        // reconciling `/h/site/posts` still steps up to `/h/site`.
        let compacted = self::tree(&["/h/site/d/c.md", "/elsewhere/z.md"]);
        assert_eq!(
            compacted.reconcile(Path::new("/h/site/posts")),
            Some(PathBuf::from("/h/site"))
        );
    }
}
