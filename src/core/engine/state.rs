use super::super::model::*;

#[derive(Debug, PartialEq, Clone)]
pub(super) struct SessionOwner {
    pub provider: String,
    pub id: String,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Context {
    pub session: Option<SessionOwner>,
    pub evidence: Vec<Evidence>,
    pub recover: bool,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) enum Gate {
    #[default]
    Open,
    Obstacle,
    Approval(Box<Work>),
    Reconsider(Box<Work>, Box<Request>),
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Repair {
    pub owner: String,
    pub round: u64,
    pub personal: bool,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Revision {
    pub status: Status,
    pub turn: Option<Turn>,
    pub operation: Option<Box<Work>>,
    pub gate: Gate,
    pub repair: Option<Repair>,
    pub automatic: bool,
    pub batch: u64,
    pub message: String,
    // A checked copy is confirmed by a different action than its producer.
    pub verdict: Option<String>,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Node {
    // First journal entry belonging to the current assignment at this path.
    pub first: usize,
    pub context: Context,
    pub revision: Revision,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Withdrawal {
    Stop,
    Timeout,
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
pub(super) enum Retry {
    #[default]
    None,
    Checking,
    Authorized,
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Returned {
    pub feedback: Vec<Feedback>,
    pub skipped: Map<Status>,
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Attempt {
    pub action: Action,
    pub order: (u64, usize),
    // A completed round belongs to the rejected submission, even without an author turn.
    pub returned: Option<Box<Returned>>,
    pub site: Option<Site>,
    pub withdrawal: Option<Withdrawal>,
    pub receipt: Option<Box<Receipt>>,
    pub retry: Retry,
    pub batch: u64,
    pub automatic: bool,
    pub repair: Option<Repair>,
}

impl Attempt {
    pub fn new(action: Action, order: (u64, usize), revision: &mut Revision, charge: bool) -> Self {
        Self {
            action,
            order,
            returned: None,
            site: None,
            withdrawal: None,
            receipt: None,
            retry: Retry::None,
            batch: revision.batch,
            automatic: std::mem::take(&mut revision.automatic),
            repair: revision.repair.clone().filter(|_| charge),
        }
    }
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Journal {
    pub id: String,
    pub version: u64,
    pub next_request: u64,
    pub decisions: Map<Answer>,
    pub attempts: Map<Vec<Attempt>>,
    // A session first observed on a withdrawn action is still spent.
    pub sessions: Map<Map<String>>,
}

impl Journal {
    pub fn record(
        &mut self,
        id: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
    ) -> Result<&mut Attempt, String> {
        let attempt = self.attempts.get_mut(id).unwrap().last_mut().unwrap();
        attempt.record(outcome, diagnostics)?;

        if let (Some(provider), Some(session)) =
            (attempt.action.assignment.provider(), &diagnostics.session)
        {
            self.sessions
                .entry(provider.into())
                .or_default()
                .entry(session.clone())
                .or_insert_with(|| attempt.action.attempt_id.clone());
        }

        Ok(attempt)
    }
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Receipt {
    pub outcome: Outcome,
    pub diagnostics: Diagnostics,
}

impl Receipt {
    fn uncertain(&self) -> bool {
        matches!(self.outcome, Outcome::Unknown { .. } | Outcome::Cancelled)
    }

    fn agrees(&self, other: &Outcome) -> bool {
        use std::mem::discriminant;

        match (&self.outcome, other) {
            (Outcome::Completed { outputs: a, .. }, Outcome::Completed { outputs: b, .. }) => {
                a == b
            }
            (Outcome::Unstarted { temporary: a, .. }, Outcome::Unstarted { temporary: b, .. }) => {
                a == b
            }
            (Outcome::Fact { fact: a }, Outcome::Fact { fact: b }) => a == b,
            (a, b) => discriminant(a) == discriminant(b),
        }
    }

    pub fn merge(&mut self, outcome: &Outcome, diagnostics: &Diagnostics) -> Result<(), String> {
        let before = &self.diagnostics;
        let irreversible = before.irreversible_effect || diagnostics.irreversible_effect;
        if before.group_stopped == Some(true) && diagnostics.group_stopped == Some(false) {
            return Err("conflicting release evidence".into());
        }

        let mut start = before.program_start;
        if let Some(next) = diagnostics.program_start
            && (start.is_none() || next != ProgramStart::Unknown)
        {
            if start.is_some_and(|prior| prior != ProgramStart::Unknown && prior != next) {
                return Err("conflicting program start evidence".into());
            }
            start = Some(next);
        }

        if matches!(outcome, Outcome::Unstarted { .. }) {
            if start == Some(ProgramStart::Confirmed) {
                return Err("unstarted after confirmed start".into());
            }
            start = Some(ProgramStart::NotStarted);
        }

        let stopped = diagnostics.group_stopped.or(before.group_stopped);
        // The physical result may precede release. Missing evidence on a
        // later inspection cannot undo a result already recorded.
        if self.uncertain() {
            if !self.agrees(outcome) {
                self.outcome.clone_from(outcome);
            }
            self.diagnostics.clone_from(diagnostics);
        } else if !matches!(outcome, Outcome::Unknown { .. } | Outcome::Cancelled)
            && !self.agrees(outcome)
        {
            return Err("conflicting attempt results".into());
        }

        self.diagnostics.irreversible_effect = irreversible;
        self.diagnostics.program_start = start;
        self.diagnostics.group_stopped = stopped;
        Ok(())
    }
}

impl Attempt {
    fn record(&mut self, outcome: &Outcome, diagnostics: &Diagnostics) -> Result<(), String> {
        let receipt = self.receipt.get_or_insert_with(|| {
            Box::new(Receipt {
                outcome: outcome.clone(),
                diagnostics: diagnostics.clone(),
            })
        });
        receipt.merge(outcome, diagnostics)
    }

    pub fn released(&self) -> bool {
        self.action.assignment.git()
            || self
                .receipt
                .as_ref()
                .is_some_and(|r| r.diagnostics.group_stopped == Some(true))
            || matches!(
                self.site.as_ref().map(|s| &s.launch),
                Some(Launch::Unavailable { .. })
            )
    }

    pub fn revoked(&self) -> bool {
        self.withdrawal.is_some() && !self.action.work.as_ref().is_some_and(Work::protected)
    }

    pub fn consumes_repair(&self) -> bool {
        // A provider can start its CLI but refuse a missing conversation
        // before the author receives the repair.
        self.receipt.as_ref().is_none_or(|r| {
            r.diagnostics.program_start != Some(ProgramStart::NotStarted)
                && !matches!(r.outcome, Outcome::Lost { .. })
        })
    }

    pub fn unresolved(&self) -> bool {
        self.receipt.as_ref().is_some_and(|r| {
            r.uncertain()
                || self.revoked()
                    && !matches!(
                        r.outcome,
                        Outcome::Unstarted { .. } | Outcome::Failed { .. }
                    )
        })
    }
}
