//! The table of connected peers.

use crate::{
    format,
    libtorrent::{Connection, Details, Peer},
};
use gpui_kit::{
    App, Context, IntoElement, SharedString, Window,
    component::{
        ActiveTheme, h_flex,
        table::{Column, TableDelegate, TableState},
    },
    div,
    prelude::*,
    px,
};
use std::sync::Arc;

const COLUMNS: [(&str, f32); 7] = [
    ("Address", 160.),
    ("Client", 150.),
    ("Connection", 95.),
    ("Flags", 170.),
    ("Progress", 80.),
    ("Download", 90.),
    ("Upload", 90.),
];
/// From here on, columns hold numbers.
const FIRST_NUMBER: usize = 4;

/// The peers of one torrent, sorted by address so that they keep their place.
#[derive(Default)]
pub struct Peers {
    details: Option<Arc<Details>>,
    order: Vec<usize>,
}

impl Peers {
    /// Shows the peers in `details`.
    pub fn set(&mut self, details: Arc<Details>) {
        self.order = (0..details.peers.len()).collect();
        self.order.sort_by(|&one, &other| {
            details.peers[one]
                .address
                .cmp(&details.peers[other].address)
        });
        self.details = Some(details);
    }

    fn peer(&self, row: usize) -> Option<&Peer> {
        self.details.as_ref()?.peers.get(*self.order.get(row)?)
    }
}

impl TableDelegate for Peers {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.order.len()
    }

    fn column(&self, column: usize, _: &App) -> Column {
        let (name, width) = COLUMNS[column];
        let layout = Column::new(name, name).width(px(width)).movable(false);
        if column < FIRST_NUMBER {
            layout
        } else {
            layout.text_right()
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().truncate().child(self.cell_text(row, column, cx))
    }

    fn cell_label(&self, row: usize, column: usize, cx: &App) -> Option<SharedString> {
        Some(self.cell_text(row, column, cx).into())
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        self.peer(row)
            .map_or_else(String::new, |peer| text(peer, column))
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child("No peers connected")
    }
}

fn text(peer: &Peer, column: usize) -> String {
    match column {
        0 => peer.address.clone(),
        1 => peer.client.clone(),
        2 => match peer.connection {
            Connection::Tcp => "TCP",
            Connection::Utp => "uTP",
            Connection::I2p => "I2P",
            _ => "Web seed",
        }
        .to_owned(),
        3 => flags(peer),
        4 => format!("{:.0}%", (peer.progress * 100.).floor()),
        5 => format::speed(peer.download_rate),
        _ => format::speed(peer.upload_rate),
    }
}

fn flags(peer: &Peer) -> String {
    [
        (peer.incoming, "Incoming"),
        (peer.encrypted, "Encrypted"),
        (peer.sends, "Sends to you"),
        (peer.receives, "Gets from you"),
    ]
    .into_iter()
    .filter_map(|(is_set, name)| is_set.then_some(name))
    .collect::<Vec<_>>()
    .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_a_peer() {
        let peer = Peer {
            address: "192.0.2.1:6881".into(),
            client: "Example 1.0".into(),
            connection: Connection::Utp,
            incoming: true,
            encrypted: true,
            sends: false,
            receives: true,
            progress: 0.999,
            download_rate: 0,
            upload_rate: 2_000_000,
        };

        let cells: Vec<_> = (0..COLUMNS.len())
            .map(|column| text(&peer, column))
            .collect();

        let expected = [
            "192.0.2.1:6881",
            "Example 1.0",
            "uTP",
            "Incoming, Encrypted, Gets from you",
            "99%",
            "0.0 kB/s",
            "2.0 MB/s",
        ];
        assert_eq!(cells, expected);
    }
}
