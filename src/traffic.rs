use crate::model::{Edge, Link, Snapshot};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const MOTION: Duration = Duration::from_millis(850);

#[derive(Default)]
pub(super) struct Traffic {
    edges: HashMap<Edge, [Option<Instant>; 2]>,
}

impl Traffic {
    pub fn update(&mut self, previous: &Snapshot, current: &Snapshot, now: Instant) {
        let old = endpoints(previous);
        let new = endpoints(current);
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
            let active = match edge.kind.as_str() {
                "veth" => {
                    let Some([b_tx, b_rx]) = delta(&edge.b_scope, &edge.b) else {
                        continue;
                    };
                    [a_tx > 0 && b_rx > 0, b_tx > 0 && a_rx > 0]
                }
                // A bridge master does not count all forwarded traffic. Its port does.
                "bridge" | "master" => [a_rx > 0, a_tx > 0],
                // The VLAN device's counters distinguish this attachment on the parent.
                "vlan" => [a_tx > 0, a_rx > 0],
                _ => [false, false],
            };
            if active.iter().any(|on| *on) {
                let directions = self.edges.entry(edge.clone()).or_default();
                for (direction, on) in active.into_iter().enumerate() {
                    if on
                        && directions[direction]
                            .is_none_or(|time| now.duration_since(time) >= MOTION)
                    {
                        directions[direction] = Some(now);
                    }
                }
            }
        }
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
