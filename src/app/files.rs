//! A torrent's files as folders that open and close, each with a priority.

use crate::{core::Priority, format, libtorrent::TorrentFile};
use gpui_kit::{
    Context, EventEmitter, IntoElement, Render, SharedString, UniformListScrollHandle, Window,
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        h_flex,
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px, rems, uniform_list,
};
use std::{collections::BTreeMap, ops::Range};

/// The user changed the priority of some files, named by their position in the torrent.
pub struct PriorityChanged {
    pub files: Vec<i32>,
    pub priority: Priority,
}

/// Names a priority for the user.
fn name(priority: Priority) -> &'static str {
    match priority {
        Priority::Skip => "Skip",
        Priority::Low => "Low",
        Priority::Normal => "Normal",
        Priority::High => "High",
    }
}

struct File {
    /// Its position in the torrent.
    index: i32,
    size: i64,
    done: i64,
    priority: Priority,
}

/// One line: a folder or a file.
struct Node {
    name: SharedString,
    depth: u8,
    size: i64,
    /// What it holds, as a range of `FileTree::files`. A file holds only itself.
    files: Range<usize>,
    is_folder: bool,
    is_open: bool,
    /// How many of the nodes after this one are inside it.
    inside: usize,
}

pub struct FileTree {
    /// Sorted by path, so that each folder's files are next to each other.
    files: Vec<File>,
    /// For each of `files`, where it was in the list that the tree was made from.
    order: Vec<usize>,
    nodes: Vec<Node>,
    /// The nodes that aren't inside a closed folder.
    shown: Vec<usize>,
    /// Whether the tree says how much of each file is downloaded.
    has_progress: bool,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<PriorityChanged> for FileTree {}

impl FileTree {
    /// Shows `files` with a normal priority. Folders start open.
    pub fn new<'a>(files: impl IntoIterator<Item = &'a TorrentFile>, has_progress: bool) -> Self {
        let files: Vec<_> = files.into_iter().collect();
        let mut order: Vec<_> = (0..files.len()).collect();
        // By parts, because a plain comparison puts "a b/c" between "a" and "a/c".
        order.sort_by(|&one, &other| {
            let parts = |position: usize| files[position].path.split('/');
            parts(one).cmp(parts(other))
        });
        let sorted: Vec<_> = order.iter().map(|&position| files[position]).collect();
        let mut tree = Self {
            files: sorted
                .iter()
                .map(|file| File {
                    index: file.index,
                    size: file.size,
                    done: 0,
                    priority: Priority::Normal,
                })
                .collect(),
            order,
            nodes: nodes(&sorted),
            shown: Vec::new(),
            has_progress,
            scroll: UniformListScrollHandle::new(),
        };
        tree.show();
        tree
    }

    /// Updates what is done and the priority of all files, in the order of the list that the tree
    /// was made from.
    pub fn update(&mut self, states: &[(i64, Priority)], cx: &mut Context<Self>) {
        for (file, &position) in self.files.iter_mut().zip(&self.order) {
            if let Some(&(done, priority)) = states.get(position) {
                file.done = done;
                file.priority = priority;
            }
        }
        cx.notify();
    }

    /// Returns the files that don't have the normal priority.
    pub fn priorities(&self) -> BTreeMap<i32, Priority> {
        self.files
            .iter()
            .filter(|file| file.priority != Priority::Normal)
            .map(|file| (file.index, file.priority))
            .collect()
    }

    /// Returns the size of all files that aren't skipped.
    pub fn wanted(&self) -> i64 {
        self.files
            .iter()
            .filter(|file| file.priority != Priority::Skip)
            .map(|file| file.size)
            .sum()
    }

    /// Works out which nodes aren't inside a closed folder.
    fn show(&mut self) {
        self.shown.clear();
        let mut next = 0;
        while let Some(node) = self.nodes.get(next) {
            self.shown.push(next);
            next += if node.is_open { 1 } else { 1 + node.inside };
        }
    }

    fn toggle_folder(&mut self, node: usize, cx: &mut Context<Self>) {
        self.nodes[node].is_open ^= true;
        self.show();
        cx.notify();
    }

    /// Sets the priority of the files in a node that `applies` to, and tells the owner.
    fn set_priority(
        &mut self,
        node: usize,
        priority: Priority,
        applies: impl Fn(&File) -> bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed = Vec::new();
        for file in &mut self.files[self.nodes[node].files.clone()] {
            if applies(file) && file.priority != priority {
                file.priority = priority;
                changed.push(file.index);
            }
        }
        if changed.is_empty() {
            return;
        }
        cx.emit(PriorityChanged {
            files: changed,
            priority,
        });
        cx.notify();
    }

    /// Selects a node's files, or skips them. Files that were selected keep their priority.
    fn select(&mut self, node: usize, selected: bool, cx: &mut Context<Self>) {
        if selected {
            let is_skipped = |file: &File| file.priority == Priority::Skip;
            self.set_priority(node, Priority::Normal, is_skipped, cx);
        } else {
            self.set_priority(node, Priority::Skip, |_| true, cx);
        }
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let node = &self.nodes[index];
        let files = &self.files[node.files.clone()];
        let first = files[0].priority;
        let priority = files
            .iter()
            .all(|file| file.priority == first)
            .then_some(first);
        let selected = files
            .iter()
            .filter(|file| file.priority != Priority::Skip)
            .count();
        let progress = self.has_progress.then(|| {
            let done = files.iter().map(|file| file.done).sum();
            format!("{}%", percent(done, node.size))
        });
        let muted = cx.theme().muted_foreground;

        h_flex()
            .h(px(30.))
            .w_full()
            .gap_2()
            .pr_4()
            .pl(rems(f32::from(node.depth) * 1.25))
            .text_sm()
            .child(
                div()
                    .w_6()
                    .flex_none()
                    .when(node.is_folder, |space| space.child(arrow(node, index, cx))),
            )
            .child(
                Checkbox::new(("file", index))
                    .accessibility_label(format!("Download {}", node.name))
                    .checked(selected == files.len())
                    .indeterminate(selected > 0 && selected < files.len())
                    .on_change(cx.listener(move |tree, &selected, _, cx| {
                        tree.select(index, selected, cx);
                    })),
            )
            .child(div().flex_1().min_w_0().truncate().child(node.name.clone()))
            .child(div().text_color(muted).child(format::size(node.size)))
            .children(
                progress
                    .map(|progress| div().w_12().text_right().text_color(muted).child(progress)),
            )
            .child(priority_menu(node, index, priority, cx))
    }
}

/// Opens and closes a folder.
fn arrow(node: &Node, index: usize, cx: &mut Context<FileTree>) -> impl IntoElement + use<> {
    let (icon, action) = if node.is_open {
        (IconName::ChevronDown, "Close")
    } else {
        (IconName::ChevronRight, "Open")
    };
    Button::new(("folder", index))
        .xsmall()
        .ghost()
        .icon(icon)
        .accessibility_label(format!("{action} {}", node.name))
        .on_click(cx.listener(move |tree, _, _, cx| tree.toggle_folder(index, cx)))
}

/// Shows and changes a node's priority, which is `None` if its files differ.
fn priority_menu(
    node: &Node,
    index: usize,
    priority: Option<Priority>,
    cx: &mut Context<FileTree>,
) -> impl IntoElement + use<> {
    let tree = cx.entity();
    let label = priority.map_or("Mixed", name);
    Button::new(("priority", index))
        .xsmall()
        .ghost()
        .w(px(84.))
        .dropdown_caret(true)
        .label(label)
        .accessibility_label(format!("Priority of {}: {label}", node.name))
        .dropdown_menu(move |menu, _, _| {
            Priority::ALL.into_iter().fold(menu, |menu, choice| {
                let tree = tree.clone();
                menu.item(
                    PopupMenuItem::new(name(choice))
                        .checked(priority == Some(choice))
                        .on_click(move |_, _, cx| {
                            tree.update(cx, |tree, cx| {
                                tree.set_priority(index, choice, |_| true, cx);
                            });
                        }),
                )
            })
        })
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("file-tree")
            .relative()
            .size_full()
            .child(
                uniform_list(
                    "files",
                    self.shown.len(),
                    cx.processor(|tree, lines: Range<usize>, _, cx| {
                        lines
                            .map(|line| tree.row(tree.shown[line], cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

/// Lists the folders and files of a sorted file list, each folder before what it holds.
fn nodes(files: &[&TorrentFile]) -> Vec<Node> {
    let mut nodes: Vec<Node> = Vec::new();
    // The folders around the current file, outermost first.
    let mut around: Vec<usize> = Vec::new();
    for (position, file) in files.iter().enumerate() {
        let parts: Vec<_> = file.path.split('/').collect();
        let (file_name, folders) = parts.split_last().unwrap_or((&"", &[]));
        let shared = around
            .iter()
            .zip(folders)
            .take_while(|&(&node, folder)| nodes[node].name == **folder)
            .count();
        around.drain(shared..);
        for folder in &folders[shared..] {
            let depth = depth(around.len());
            around.push(nodes.len());
            nodes.push(Node {
                name: (*folder).to_owned().into(),
                depth,
                size: 0,
                files: position..position,
                is_folder: true,
                is_open: true,
                inside: 0,
            });
        }
        let last = nodes.len();
        nodes.push(Node {
            name: (*file_name).to_owned().into(),
            depth: depth(around.len()),
            size: file.size,
            files: position..position + 1,
            is_folder: false,
            is_open: false,
            inside: 0,
        });
        for &folder in &around {
            let folder_node = &mut nodes[folder];
            folder_node.size += file.size;
            folder_node.files.end = position + 1;
            folder_node.inside = last - folder;
        }
    }
    nodes
}

/// Returns how much of a file or folder is done. An empty one has nothing left to download.
fn percent(done: i64, size: i64) -> u8 {
    match size {
        0 => 100,
        size => format::percent(done, size),
    }
}

/// Returns how far to indent. Very deep folders aren't indented further, to leave room for names.
fn depth(folders: usize) -> u8 {
    const MAX: u8 = 20;
    u8::try_from(folders).map_or(MAX, |depth| depth.min(MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn files(paths: &[&str]) -> Vec<TorrentFile> {
        (0..)
            .zip(paths)
            .map(|(index, path)| TorrentFile {
                index,
                path: (*path).into(),
                size: 10,
            })
            .collect()
    }

    fn lines(tree: &FileTree) -> Vec<String> {
        tree.shown
            .iter()
            .map(|&node| {
                let node = &tree.nodes[node];
                let indent = "-".repeat(node.depth.into());
                format!("{indent}{} {}", node.name, node.size)
            })
            .collect()
    }

    #[test]
    fn groups_files_by_folder() {
        let tree = FileTree::new(&files(&["a/b/2", "a b/c", "a/1", "a/b/1", "z"]), false);

        let expected = [
            "a 30", "-1 10", "-b 20", "--1 10", "--2 10", "a b 10", "-c 10", "z 10",
        ];
        assert_eq!(lines(&tree), expected);
    }

    #[test]
    fn an_empty_file_is_complete() {
        assert_eq!(percent(0, 0), 100);
        assert_eq!(percent(0, 10), 0);
        assert_eq!(percent(5, 10), 50);
    }

    #[gpui_kit::test]
    fn hides_what_is_in_a_closed_folder(cx: &mut TestAppContext) {
        let tree = cx.new(|_| FileTree::new(&files(&["a/b/1", "a/c", "z"]), false));
        tree.update(cx, |tree, cx| {
            tree.toggle_folder(1, cx);
            assert_eq!(lines(tree), ["a 20", "-b 10", "-c 10", "z 10"]);
            tree.toggle_folder(0, cx);
            assert_eq!(lines(tree), ["a 20", "z 10"]);
            tree.toggle_folder(0, cx);
            assert_eq!(lines(tree), ["a 20", "-b 10", "-c 10", "z 10"]);
        });
    }

    #[gpui_kit::test]
    fn selecting_a_folder_keeps_priorities(cx: &mut TestAppContext) {
        // The lines are a, 1, 2 and z.
        let tree = cx.new(|_| FileTree::new(&files(&["z", "a/1", "a/2"]), false));
        tree.update(cx, |tree, cx| {
            tree.set_priority(1, Priority::High, |_| true, cx);
            tree.select(2, false, cx);
            assert_eq!(tree.wanted(), 20);

            tree.select(0, true, cx);
            assert_eq!(tree.priorities(), BTreeMap::from([(1, Priority::High)]));

            tree.select(0, false, cx);
            let skipped = BTreeMap::from([(1, Priority::Skip), (2, Priority::Skip)]);
            assert_eq!(tree.priorities(), skipped);
        });
    }

    #[gpui_kit::test]
    fn updates_files_in_the_order_they_came(cx: &mut TestAppContext) {
        let tree = cx.new(|_| FileTree::new(&files(&["z", "a"]), true));
        tree.update(cx, |tree, cx| {
            tree.update(&[(7, Priority::Low), (3, Priority::Skip)], cx);
            let files: Vec<_> = tree
                .files
                .iter()
                .map(|file| (file.index, file.done))
                .collect();
            assert_eq!(files, [(1, 3), (0, 7)]);
        });
    }
}
