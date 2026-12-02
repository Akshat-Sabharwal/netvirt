use crate::model::{Edge, Link, Snapshot};
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MOTION: Duration = Duration::from_millis(850);
const MAX_TRANSFERS: usize = 2048;

#[derive(Serialize)]
pub(super) struct Transfer {
    pub edge: Edge,
    pub a_ifindex: i64,
    pub b_ifindex: i64,
    pub observed_at_unix_ms: u64,
    pub a_to_b_packets: u64,
    pub b_to_a_packets: u64,
}

#[derive(Default)]
pub(super) struct Traffic {
    edges: HashMap<Edge, [Option<Instant>; 2]>,
    transfers: VecDeque<Transfer>,
}

impl Traffic {
    pub fn update(&mut self, previous: &Snapshot, current: &Snapshot, now: Instant) {
        let old = endpoints(previous);
        let new = endpoints(current);
        let observed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.edges.retain(|edge, directions| {
            current.edges.contains(edge)
                && directions
                    .iter()
                    .flatten()
                    .any(|time| now.duration_since(*time) < MOTION)
        });
        for edge in &current.edges {
            let delta = |scope: &str, name: &str| {
                let before = old.get(&(scope, name))?;
                let after = new.get(&(scope, name))?;
                if before.index < 0 || before.index != after.index {
                    return None;
                }
                Some([
                    packets(after, "tx")?.checked_sub(packets(before, "tx")?)?,
                    packets(after, "rx")?.checked_sub(packets(before, "rx")?)?,
                ])
            };
            let Some([a_tx, a_rx]) = delta(&edge.a_scope, &edge.a) else {
                continue;
            };
            let packets = match edge.kind.as_str() {
                "veth" => {
                    let Some([b_tx, b_rx]) = delta(&edge.b_scope, &edge.b) else {
                        continue;
                    };
                    [a_tx.min(b_rx), b_tx.min(a_rx)]
                }
                // A bridge master does not count all forwarded traffic. Its port does.
                "bridge" | "master" => [a_rx, a_tx],
                // The VLAN device's counters distinguish this attachment on the parent.
                "vlan" => [a_tx, a_rx],
                _ => [0, 0],
            };
            if packets != [0, 0] {
                if self.transfers.len() == MAX_TRANSFERS {
                    self.transfers.pop_front();
                }
                self.transfers.push_back(Transfer {
                    edge: edge.clone(),
                    a_ifindex: new[&(edge.a_scope.as_str(), edge.a.as_str())].index,
                    b_ifindex: new
                        .get(&(edge.b_scope.as_str(), edge.b.as_str()))
                        .map_or(-1, |link| link.index),
                    observed_at_unix_ms,
                    a_to_b_packets: packets[0],
                    b_to_a_packets: packets[1],
                });
                let directions = self.edges.entry(edge.clone()).or_default();
                for (direction, count) in packets.into_iter().enumerate() {
                    if count > 0
                        && directions[direction]
                            .is_none_or(|time| now.duration_since(time) >= MOTION)
                    {
                        directions[direction] = Some(now);
                    }
                }
            }
        }
    }

    pub fn transfers(&self) -> impl DoubleEndedIterator<Item = &Transfer> {
        self.transfers.iter()
    }

    pub fn progress(&self, edge: &Edge, now: Instant) -> [Option<f32>; 2] {
        self.edges
            .get(edge)
            .copied()
            .unwrap_or_default()
            .map(|began| {
                let age = now.saturating_duration_since(began?);
                (age < MOTION).then(|| age.as_secs_f32() / MOTION.as_secs_f32())
            })
    }
}

fn endpoints(snapshot: &Snapshot) -> HashMap<(&str, &str), &Link> {
    snapshot
        .scopes
        .iter()
        .flat_map(|scope| {
            scope
                .links
                .iter()
                .map(|link| ((scope.name.as_str(), link.name.as_str()), link))
        })
        .collect()
}

fn packets(link: &Link, direction: &str) -> Option<u64> {
    link.raw["stats64"][direction]["packets"]
        .as_u64()
        .or_else(|| link.raw["stats"][direction]["packets"].as_u64())
}
