//! What an expanded torrent shows: seven tabs.

use super::{
    files::{FileTree, PriorityChanged},
    labels,
    library::{Library, run},
    peers::Peers,
};
use crate::{
    core::{LabelKind, Priority, SPEED_SECONDS, Speeds, Torrent},
    format,
    libtorrent::{Details, Tracker, TrackerState},
};
use gpui_kit::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt, Window,
    component::{
        ActiveTheme, Sizable,
        chart::AreaChart,
        h_flex,
        scroll::ScrollableElement,
        tab::{Tab as TabButton, TabBar},
        table::{
            DataTable, Table, TableBody, TableCell, TableHead, TableHeader, TableRow, TableState,
        },
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::{fmt::Write as _, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Info,
    Content,
    Settings,
    Trackers,
    Peers,
    Speed,
    Log,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Info,
        Self::Content,
        Self::Settings,
        Self::Trackers,
        Self::Peers,
        Self::Speed,
        Self::Log,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Content => "Content",
            Self::Settings => "Settings",
            Self::Trackers => "Trackers",
            Self::Peers => "Peers",
            Self::Speed => "Speed",
            Self::Log => "Log",
        }
    }
}

/// The details of one torrent, which must be watched.
pub struct Panel {
    library: Entity<Library>,
    id: i64,
    tab: Tab,
    /// `None` until the engine sends them.
    details: Option<Arc<Details>>,
    /// `None` while a magnet link has no file list.
    files: Option<Entity<FileTree>>,
    peers: Entity<TableState<Peers>>,
    subscriptions: Vec<Subscription>,
}

impl Panel {
    pub fn new(
        library: Entity<Library>,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let peers = cx.new(|cx| {
            TableState::new(Peers::default(), window, cx)
                .col_movable(false)
                .col_selectable(false)
                .sortable(false)
        });
        let updates = cx.observe_in(&library, window, |panel, _, window, cx| {
            panel.update(window, cx);
        });
        Self {
            library,
            id,
            tab: Tab::Info,
            details: None,
            files: None,
            peers,
            subscriptions: vec![updates],
        }
    }

    /// Returns the addresses in the Peers table, from top to bottom.
    #[cfg(test)]
    pub(super) fn peer_addresses(&self, cx: &App) -> Vec<String> {
        let (_, rows) = self.peers.read(cx).dump(cx);
        rows.into_iter().map(|mut row| row.remove(0)).collect()
    }

    /// Reads the torrent again. Only the open tab is updated.
    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.details = self.library.read(cx).downloads().details(self.id);
        let Some(details) = self.details.clone() else {
            return;
        };
        match self.tab {
            Tab::Content => self.update_files(&details, window, cx),
            Tab::Peers => self.peers.update(cx, |peers, cx| {
                peers.delegate_mut().set(details);
                cx.notify();
            }),
            _ => {}
        }
    }

    fn update_files(&mut self, details: &Details, window: &mut Window, cx: &mut Context<Self>) {
        if details.files.is_empty() {
            return;
        }
        let tree = match &self.files {
            Some(tree) => tree.clone(),
            None => self.show_files(details, window, cx),
        };
        let states: Vec<_> = details
            .files
            .iter()
            .map(|file| (file.done, Priority::from_level(file.priority)))
            .collect();
        tree.update(cx, |tree, cx| tree.update(&states, cx));
    }

    /// Creates the file tree. A torrent's file list never changes once it is known.
    fn show_files(
        &mut self,
        details: &Details,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileTree> {
        let files = details.files.iter().map(|file| &file.info);
        let tree = cx.new(|_| FileTree::new(files, true));
        let changes = cx.subscribe_in(&tree, window, |panel, _, change, window, cx| {
            let &PriorityChanged {
                ref files,
                priority,
            } = change;
            let (id, files) = (panel.id, files.clone());
            run(&panel.library, window, cx, move |downloads| {
                downloads.set_file_priority(id, files, priority)
            });
        });
        self.subscriptions.push(changes);
        self.files = Some(tree.clone());
        tree
    }

    fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.update(window, cx);
    }

    fn info(&self, torrent: &Torrent, details: &Details, cx: &App) -> AnyElement {
        let status = &torrent.status;
        let labels = &self.library.read(cx).labels;
        let category = torrent
            .category
            .and_then(|id| labels.name(LabelKind::Category, id))
            .unwrap_or("None");
        let tags: Vec<_> = torrent
            .tags
            .iter()
            .filter_map(|&id| labels.name(LabelKind::Tag, id))
            .collect();
        let size = match details.size {
            0 => "Unknown until a peer sends the details".to_owned(),
            size => format::size(size),
        };
        let progress = format!(
            "{}%, {} of {} selected",
            format::percent(status.done, status.wanted),
            format::size(status.done),
            format::size(status.wanted)
        );
        let ratio = format!(
            "{} (uploaded {}, downloaded {})",
            format::ratio(details.uploaded, details.downloaded, status.done),
            format::size(details.uploaded),
            format::size(details.downloaded)
        );
        let hashes = [&details.info_hash_v1, &details.info_hash_v2]
            .into_iter()
            .filter(|hash| !hash.is_empty())
            .map(|hash| hex(hash))
            .collect::<Vec<_>>()
            .join("\n");
        let fields = [
            ("Name", format::name(status).to_owned()),
            ("Size", size),
            ("Progress", progress),
            ("Ratio", ratio),
            ("Save folder", details.folder.clone()),
            ("Hash", hashes),
            ("Category", category.to_owned()),
            (
                "Tags",
                if tags.is_empty() {
                    "None".to_owned()
                } else {
                    tags.join(", ")
                },
            ),
        ];
        v_flex()
            .gap_2()
            .children(fields.map(|(name, value)| field(name, value, cx)))
            .into_any_element()
    }

    fn settings(&self, torrent: &Torrent, cx: &App) -> AnyElement {
        let library = &self.library;
        let labels = &library.read(cx).labels;
        let id = self.id;
        let (for_category, for_tags) = (library.clone(), library.clone());
        v_flex()
            .gap_4()
            .child(field(
                "Category",
                labels::category_picker(
                    library,
                    labels,
                    torrent.category,
                    move |category, window, cx| {
                        run(&for_category, window, cx, move |downloads| {
                            downloads.set_category(id, category)
                        });
                    },
                ),
                cx,
            ))
            .child(field(
                "Tags",
                labels::tag_picker(
                    library,
                    labels,
                    &torrent.tags,
                    move |tag, on, window, cx| {
                        run(&for_tags, window, cx, move |downloads| {
                            downloads.set_tag(id, tag, on)
                        });
                    },
                ),
                cx,
            ))
            .into_any_element()
    }

    fn content(&self, cx: &App) -> AnyElement {
        match &self.files {
            Some(files) => files.clone().into_any_element(),
            None => hint(
                "You'll see the files here once a peer sends the torrent's details.",
                cx,
            ),
        }
    }

    fn speed(&self, cx: &App) -> AnyElement {
        let speeds = self.library.read(cx).downloads().speeds(self.id);
        let now = speeds.last().copied().unwrap_or_default();
        let theme = cx.theme();
        let (down, up) = (theme.chart_1, theme.chart_2);
        // Without a minimum, an idle torrent would have no scale at all.
        let highest = speeds
            .iter()
            .map(|speeds| speeds.download.max(speeds.upload))
            .fold(10_000, i32::max);
        let points = speeds
            .into_iter()
            .zip((0..=SPEED_SECONDS).rev())
            .map(|(speeds, seconds_ago)| (seconds_ago, speeds));
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_4()
                    .text_sm()
                    .child(legend("Download", now.download, down))
                    .child(legend("Upload", now.upload, up)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    AreaChart::new(points)
                        .id("speed-chart")
                        .accessibility_label("Download and upload speed over the last 5 minutes")
                        .x(|&(seconds_ago, _): &(u16, Speeds)| ago(seconds_ago))
                        .y(|(_, speeds)| f64::from(speeds.download))
                        .name("Download")
                        .stroke(down)
                        .fill(down.opacity(0.15))
                        .linear()
                        .y(|(_, speeds)| f64::from(speeds.upload))
                        .name("Upload")
                        .stroke(up)
                        .fill(up.opacity(0.15))
                        .linear()
                        .y_domain(0., f64::from(highest))
                        .y_axis(true)
                        .y_tick_count(4)
                        .y_tick_format(speed_label)
                        .x_tick_count(6)
                        .tooltip_value(|_, _, speed| speed_label(speed).into())
                        // It would play again every time the tab opens.
                        .appear(false),
                ),
            )
            .into_any_element()
    }

    fn log(&self, cx: &App) -> AnyElement {
        let entries = self.library.read(cx).downloads().log(self.id);
        if entries.is_empty() {
            return hint("Nothing happened since you opened rBittorrent.", cx);
        }
        let muted = cx.theme().muted_foreground;
        v_flex()
            .id("events")
            .role(Role::List)
            .aria_label("Events")
            .test_support()
            .gap_1()
            .text_sm()
            // Newest first, so that it is visible without scrolling.
            .children(entries.iter().rev().map(|entry| {
                let time = entry.time.strftime("%H:%M:%S").to_string();
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().flex_none().text_color(muted).child(time))
                    .child(div().flex_1().min_w_0().child(entry.text.clone()))
            }))
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = Tab::ALL.iter().position(|&tab| tab == self.tab);
        let torrent = self.library.read(cx).torrent(self.id);
        let content = match (self.tab, torrent, &self.details) {
            (_, None, _) => div().into_any_element(),
            (Tab::Settings, Some(torrent), _) => self.settings(torrent, cx),
            (Tab::Speed, ..) => self.speed(cx),
            (Tab::Log, ..) => self.log(cx),
            (_, _, None) => hint("Getting the torrent's details\u{2026}", cx),
            (Tab::Info, Some(torrent), Some(details)) => self.info(torrent, details, cx),
            (Tab::Content, ..) => self.content(cx),
            (Tab::Trackers, _, Some(details)) => trackers(&details.trackers, cx),
            (Tab::Peers, ..) => DataTable::new(&self.peers)
                .small()
                .accessibility_label("Connected peers")
                .into_any_element(),
        };
        // These scroll by themselves, and need to know how much room there is.
        let scrolls = matches!(self.tab, Tab::Content | Tab::Peers | Tab::Speed);
        let body = div().id("tab").flex_1().min_h_0().w_full();
        v_flex()
            .h(px(320.))
            .gap_3()
            .px_4()
            .pb_4()
            .child(
                TabBar::new("tabs")
                    .underline()
                    .selected_index(selected.unwrap_or(0))
                    .children(Tab::ALL.map(|tab| TabButton::new().label(tab.name())))
                    .on_click(cx.listener(|panel, &index: &usize, window, cx| {
                        panel.open_tab(Tab::ALL[index], window, cx);
                    })),
            )
            .child(if scrolls {
                body.child(content).into_any_element()
            } else {
                body.child(content)
                    .overflow_y_scrollbar()
                    .into_any_element()
            })
    }
}

fn trackers(trackers: &[Tracker], cx: &App) -> AnyElement {
    if trackers.is_empty() {
        return hint(
            "This torrent has no trackers. Peers are found in other ways.",
            cx,
        );
    }
    let count = |people: i32| match people {
        ..0 => "Unknown".to_owned(),
        people => people.to_string(),
    };
    Table::new()
        .small()
        .accessibility_label("Tracker list")
        .child(
            TableHeader::new().child(
                TableRow::new()
                    .child(TableHead::new().child("Tracker"))
                    .child(TableHead::new().child("Status"))
                    .child(TableHead::new().w(px(100.)).text_right().child("Seeds"))
                    .child(
                        TableHead::new()
                            .w(px(120.))
                            .text_right()
                            .child("Downloaders"),
                    ),
            ),
        )
        .child(TableBody::new().children(trackers.iter().map(|tracker| {
            TableRow::new()
                .child(TableCell::new().child(tracker.url.clone()))
                .child(TableCell::new().child(tracker_status(tracker)))
                .child(
                    TableCell::new()
                        .w(px(100.))
                        .text_right()
                        .child(count(tracker.seeds)),
                )
                .child(
                    TableCell::new()
                        .w(px(120.))
                        .text_right()
                        .child(count(tracker.downloaders)),
                )
        })))
        .into_any_element()
}

fn tracker_status(tracker: &Tracker) -> String {
    let status = match tracker.state {
        TrackerState::NotContacted => "Not contacted yet",
        TrackerState::Updating => "Contacting",
        TrackerState::Working => "Working",
        _ => "Not working",
    };
    match tracker.message.as_str() {
        "" => status.to_owned(),
        message => format!("{status}: {message}"),
    }
}

/// A name with its value or control next to it.
fn field(name: &'static str, value: impl IntoElement, cx: &App) -> AnyElement {
    h_flex()
        .id(name)
        .role(Role::Group)
        .aria_label(name)
        .test_support()
        .items_start()
        .gap_3()
        .text_sm()
        .child(
            div()
                .w(px(110.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value))
        .into_any_element()
}

/// Explains why a tab is empty.
fn hint(text: &'static str, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// Says which colour a line has, and its newest value.
fn legend(name: &'static str, speed: i32, color: Hsla) -> impl IntoElement {
    let text = format!("{name} {}", format::speed(speed));
    h_flex()
        .id(name)
        .role(Role::Label)
        .aria_label(text.clone())
        .test_support()
        .gap_2()
        .child(div().size_3().rounded_sm().bg(color))
        .child(text)
}

/// Labels a moment in the chart.
fn ago(seconds: u16) -> SharedString {
    match seconds {
        0 => "Now".into(),
        seconds => format!("{}:{:02} ago", seconds / 60, seconds % 60).into(),
    }
}

/// Labels a height in the chart.
#[allow(clippy::cast_possible_truncation)] // The chart's values come from an i32.
fn speed_label(speed: f64) -> String {
    format::speed(speed as i32)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing to a string can't fail.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_moments_in_the_chart() {
        assert_eq!(ago(0), "Now");
        assert_eq!(ago(65), "1:05 ago");
        assert_eq!(ago(300), "5:00 ago");
    }

    #[test]
    fn says_why_a_tracker_fails() {
        let mut tracker = Tracker {
            url: String::new(),
            state: TrackerState::Failed,
            message: "timed out".into(),
            seeds: -1,
            downloaders: -1,
        };
        assert_eq!(tracker_status(&tracker), "Not working: timed out");
        tracker.state = TrackerState::Working;
        tracker.message.clear();
        assert_eq!(tracker_status(&tracker), "Working");
    }
}
