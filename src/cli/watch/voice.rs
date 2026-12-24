use super::paint::clean;
use crate::app::activity::{Activity, Feed, Open};
use crate::app::{Map, Session};

// The latest words of the running steps in one task. They tell what an agent
// is doing now without opening its session.
#[derive(Default)]
pub(super) struct Voices {
    feeds: Map<(String, Feed)>,
}

impl Voices {
    pub(super) fn poll(&mut self, s: &Session, run: &str, live: bool, task: &str, open: Open) {
        // A finished screen has nobody to listen to. Do not walk its history.
        if !live {
            self.feeds.clear();
            return;
        }
        let active: Vec<_> = s
            .current_attempts()
            .filter(|a| a.active && s.plan.job(&a.action.node_id) == task)
            .collect();
        self.feeds
            .retain(|id, _| active.iter().any(|a| a.action.attempt_id == *id));

        for a in active {
            let (_, feed) = self
                .feeds
                .entry(a.action.attempt_id.clone())
                .or_insert_with(|| (a.action.node_id.clone(), Feed::open(run, &a, open)));
            feed.poll(a.output_done(live));
        }
    }

    pub(super) fn latest(&self, node: &str) -> Option<String> {
        let (_, feed) = self.feeds.values().find(|(id, _)| id == node)?;
        feed.entries.iter().rev().find_map(|e| match &e.activity {
            Activity::Message(text) | Activity::Stdout(text) => headline(text),
            _ => None,
        })
    }
}

// The first line of a report carries its point. The session keeps the rest.
pub(super) fn headline(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(clean)
}
