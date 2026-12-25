use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::paint::*;
use crate::app::RequestKind;
use crate::cli::observation;
use crate::locale::{Locale, tr};

// Text pages are lists of items, so labels, values and sections share one
// rhythm and wrap with a hanging indent.
pub(super) enum Item {
    Head(String),
    Field(String, &'static str, String),
    Moment(String, &'static str, String),
    Key(&'static str, String),
    Text(&'static str, String),
    Gap,
}

pub(super) fn field(label: String, value: impl Into<String>) -> Item {
    Item::Field(label, PLAIN, value.into())
}

pub(super) fn paint(items: &[Item], c: Canvas) -> Vec<String> {
    let width = c.width.saturating_sub(2).max(8);
    let mut rows: Vec<String> = Vec::new();
    let push = |rows: &mut Vec<String>, parts: &[(&str, &str)]| {
        let mut line = c.line();
        line.spaces(2);
        for (style, text) in parts {
            line.put(style, text);
        }
        rows.push(line.finish());
    };

    for item in items {
        match item {
            Item::Head(title) => {
                if rows.last().is_some_and(|r| !r.is_empty()) {
                    rows.push(String::new());
                }
                push(&mut rows, &[(BOLD, title)]);
            }
            Item::Field(label, style, value) => {
                let mut head = label.as_str();
                if head.width() + 2 > width / 2 {
                    push(&mut rows, &[(MUTED, head)]);
                    head = "";
                }
                let indent = 16.min(width / 3).max(head.width() + 2);
                for (i, text) in wrap(value, width - indent).iter().enumerate() {
                    let head = if i == 0 { head } else { "" };
                    let pad = " ".repeat(indent.saturating_sub(head.width()));
                    push(&mut rows, &[(MUTED, head), (PLAIN, &pad), (style, text)]);
                }
            }
            Item::Moment(time, style, value) => {
                let indent = 9.min(width / 3);
                for (i, text) in wrap(value, width - indent).iter().enumerate() {
                    let time = if i == 0 { time } else { "" };
                    let pad = " ".repeat(indent.saturating_sub(time.width()));
                    push(&mut rows, &[(FAINT, time), (PLAIN, &pad), (style, text)]);
                }
            }
            Item::Key(key, text) => {
                let indent = 26.min(width / 2).max(key.width() + 1).min(width - 1);
                for (i, line) in wrap(text, width - indent).iter().enumerate() {
                    let key = if i == 0 { *key } else { "" };
                    let pad = " ".repeat(indent.saturating_sub(key.width()));
                    push(&mut rows, &[(BOLD, key), (PLAIN, &pad), (PLAIN, line)]);
                }
            }
            Item::Text(style, value) => {
                for text in wrap(value, width) {
                    push(&mut rows, &[(style, &text)]);
                }
            }
            Item::Gap => rows.push(String::new()),
        }
    }
    rows
}

pub(super) fn help(locale: &Locale, driver: bool, queue: bool, writable: bool) -> Vec<Item> {
    use crate::cli::keys::*;
    let mut items = vec![Item::Head(tr!(locale, "View"))];
    let keys = |list: &[Key]| {
        list.iter()
            .map(|k| Item::Key(k.0, k.purpose(locale)))
            .collect::<Vec<_>>()
    };
    items.extend(keys(VIEW));
    items.extend(keys(if driver { DRIVER } else { WATCH }));
    if writable {
        items.push(Item::Head(tr!(locale, "Control")));
        items.extend(keys(CONTROL));
        if queue {
            items.push(Item::Head(tr!(locale, "Commands")));
            items.extend(keys(QUEUE));
        }
    }
    items
}

fn material_text(material: &crate::app::Material) -> String {
    material
        .value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| material.value.to_string())
}

pub(super) fn resume(
    frame: &Frame,
    q: &crate::app::Request,
    reselect: bool,
    deciding: bool,
) -> Vec<Item> {
    let locale = frame.locale;
    let (
        RequestKind::Approval {
            subject, revision, ..
        },
        Some(attempt),
    ) = (&q.kind, &q.attempt_id)
    else {
        unreachable!()
    };
    let mut items = Vec::new();
    items.push(Item::Text(BOLD, subject.clone()));
    items.push(Item::Text(
        PLAIN,
        tr!(
            locale,
            "Attempt {attempt} · Version {revision}",
            attempt,
            revision
        ),
    ));
    items.push(Item::Text(
        GOLD,
        tr!(
            locale,
            "Check what happened. The external action may repeat. Other permitted work may start."
        ),
    ));
    if deciding {
        return items;
    }
    if frame.canvas.height >= 20 {
        items.push(Item::Gap);
    }
    if reselect {
        items.push(Item::Text(
            GOLD,
            tr!(locale, "The action changed. Choose again with a or r."),
        ));
        items.push(Item::Text(
            BOLD,
            tr!(locale, "a then Enter  Allow one retry and resume the run"),
        ));
    } else {
        items.push(Item::Text(
            BOLD,
            tr!(locale, "Enter  Allow one retry and resume the run"),
        ));
    }
    items.push(Item::Text(
        PLAIN,
        tr!(locale, "r then Enter  Reject and stay stopped"),
    ));
    items.push(Item::Text(
        PLAIN,
        tr!(locale, "Esc  Leave without answering or resuming"),
    ));
    items
}

// The question, the exact version it is about and the material to judge it.
// Addresses, sessions and logs stay in ap show.
pub(super) fn question<'a>(frame: &'a Frame, key: &str) -> (Option<&'a str>, Vec<Item>) {
    let locale = frame.locale;
    let Some(q) = frame.s.show(key) else {
        let Some((node, old)) = frame.s.question(key) else {
            return (
                None,
                vec![Item::Text(MUTED, tr!(locale, "The request is closed"))],
            );
        };
        return (Some(node), closed(frame, key, node, old));
    };

    let mut items = vec![Item::Text(BOLD, locale.text(&q.request.message))];
    if let Some(v) = &q.delivery {
        items.push(Item::Gap);
        items.extend(
            observation::candidate(
                locale,
                v,
                frame.canvas.height.saturating_sub(12).max(1),
                true,
            )
            .lines()
            .map(|l| Item::Text(PLAIN, l.into())),
        );
    }
    let q = &q.request;
    if let RequestKind::Approval {
        subject,
        revision,
        retry,
    } = &q.kind
    {
        if *retry {
            items.push(Item::Gap);
            items.push(Item::Text(
                GOLD,
                tr!(locale, "Approval allows the action to be retried."),
            ));
        }
        items.push(Item::Gap);
        items.push(Item::Text(
            MUTED,
            tr!(
                locale,
                "Version {revision}  ·  {subject}",
                revision,
                subject
            ),
        ));
    }

    inputs(q, &mut items);
    let node = frame.s.plan.nodes.get_key_value(&q.node_id);
    (node.map(|(id, _)| id.as_str()), items)
}

pub(super) fn inputs(q: &crate::app::Request, items: &mut Vec<Item>) {
    let (short, long): (Vec<_>, Vec<_>) = q
        .inputs
        .iter()
        .map(|(port, material)| (port, material, material_text(material)))
        .filter(|(port, _, text)| *port != "question" || *text != q.message.english())
        .partition(|(_, _, text)| text.width() <= 60 && !text.contains('\n'));
    if !short.is_empty() {
        items.push(Item::Gap);
    }
    for (port, _, text) in short {
        items.push(Item::Field(port.clone(), PLAIN, text));
    }
    for (port, material, text) in long {
        items.push(Item::Head(format!("{port}  ·  {}", material.source)));
        items.push(Item::Text(PLAIN, text));
    }
}

fn closed(frame: &Frame, key: &str, node: &str, old: &crate::app::Question) -> Vec<Item> {
    let locale = frame.locale;
    let mut items = vec![Item::Text(
        GOLD,
        format!("{key} · {}", locale.text(&old.outcome(frame.s))),
    )];
    if let Some((_, reason)) = &old.invalidated {
        items.push(Item::Text(PLAIN, locale.text(reason)));
    }
    if let Some(next) = frame.s.replacement_question(key) {
        let version = match &next.kind {
            RequestKind::Approval { revision, .. } => format!(" · {revision}"),
            RequestKind::Question => String::new(),
        };
        items.push(Item::Text(
            BOLD,
            tr!(
                locale,
                "{request} is available. Press ? to go to it.",
                request = format!("{} · {node}{version}", next.request_id)
            ),
        ));
    } else if old.invalidated.is_some() {
        let why = frame
            .status
            .waits
            .get(node)
            .and_then(|v| v.first())
            .map(|w| frame.wait_text(w, frame.s.plan.job(node)))
            .or_else(|| reason(locale, frame.s, node));
        let mut text = tr!(locale, "No answer is needed now.");
        if let Some(why) = why {
            text.push_str(&format!(" {why}"));
        }
        items.push(Item::Text(MUTED, text));
    }
    items.push(Item::Gap);
    items.push(Item::Text(BOLD, locale.text(&old.message)));
    if let Some((subject, revision)) = &old.approval {
        items.push(field(tr!(locale, "Subject version"), revision));
        items.push(field(tr!(locale, "Subject"), subject));
    }
    if let Some(edition) = old.edition
        && let Some(material) = frame
            .s
            .editions(node)
            .into_iter()
            .find(|m| m.version == edition)
    {
        items.push(Item::Head(format!("subject  ·  {}", material.source)));
        items.push(Item::Text(PLAIN, material_text(material)));
    }
    items
}
