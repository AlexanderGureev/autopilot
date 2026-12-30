use super::super::model::*;
use crate::message::Message;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TreeStage {
    Preparing { opened: bool },
    Active,
    Releasing,
    Released,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct GroupTree {
    pub job_id: String,
    pub group_id: String,
    pub prepare_node: String,
    pub release_node: String,
    pub members: Vec<String>,
    pub attached: bool,
    pub stage: TreeStage,
}

impl GroupTree {
    pub fn opened(&self) -> bool {
        !matches!(self.stage, TreeStage::Preparing { opened: false })
    }

    pub fn unreleased(&self) -> bool {
        self.opened() && self.stage != TreeStage::Released
    }
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Expansion {
    pub members: Vec<String>,
    pub version: u64,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Context {
    // Read the address from its receipt, including later reconciliation.
    pub session_attempt: Option<String>,
    pub evidence: Vec<Evidence>,
    pub recover: bool,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) enum Gate {
    #[default]
    Open,
    Obstacle,
    // Keep the blocked attempt across admission, recovery and technical retries.
    Dialogue(String),
    Reply(String),
    Reask(String),
    Approval(Box<Work>),
    Reconsider(Box<Work>, Box<Request>),
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct Repair {
    pub owner: String,
    pub round: u64,
    pub personal: bool,
}

#[derive(Debug, PartialEq, Clone)]
pub(super) struct PendingRetry {
    pub mode: SessionMode,
    // Restore the original failure if a switch withdraws the continuation.
    pub reason: Message,
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Revision {
    pub status: Status,
    pub turn: Option<Turn>,
    pub operation: Option<Box<Work>>,
    pub gate: Gate,
    pub repair: Option<Repair>,
    pub automatic: Option<Automatic>,
    pub manual: Option<PendingRetry>,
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
    pub retry_cause: Option<RetryCause>,
    pub retry_block: Option<Message>,
    pub repair: Option<Repair>,
}

impl Attempt {
    pub fn new(action: Action, order: (u64, usize), revision: &Revision, charge: bool) -> Self {
        Self {
            action,
            order,
            returned: None,
            site: None,
            withdrawal: None,
            receipt: None,
            retry: Retry::None,
            batch: revision.batch,
            retry_cause: None,
            retry_block: None,
            repair: revision.repair.clone().filter(|_| charge),
        }
    }
}

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Journal {
    pub id: String,
    pub version: u64,
    pub time: u64,
    pub next_request: u64,
    pub decisions: Map<Answer>,
    pub attempts: Map<Vec<Attempt>>,
    // A session first observed on a withdrawn action is still spent.
    pub sessions: Map<Map<String>>,
}

impl Journal {
    pub fn session<'a>(&self, attempt: &'a Attempt) -> Result<Option<&'a str>, Message> {
        let Some(provider) = attempt.started_agent() else {
            return Ok(None);
        };
        let receipt = attempt.receipt.as_ref().unwrap();
        let d = &receipt.diagnostics;
        let Some(id) = d.session.as_deref() else {
            return Ok(None);
        };
        if attempt.revoked() || receipt.conflicting || !d.pipe_errors.is_empty() {
            return Ok(None);
        }
        match receipt.outcome {
            Outcome::Completed { .. } | Outcome::Blocked { .. } => {}
            Outcome::Failed { .. }
                if d.program_start == Some(ProgramStart::Confirmed) && d.exit_code.is_some() => {}
            _ => return Ok(None),
        }
        match &attempt.action.session {
            Some(requested) if requested != id => Err("provider session mismatch".into()),
            None if self.sessions[provider][id] != attempt.action.attempt_id => {
                Err("provider reused a session from another assignment".into())
            }
            _ => Ok(Some(id)),
        }
    }

    pub fn record(
        &mut self,
        id: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
    ) -> Result<&mut Attempt, Message> {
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
    pub conflicting: bool,
}

impl Receipt {
    fn uncertain(&self) -> bool {
        matches!(self.outcome, Outcome::Unknown { .. } | Outcome::Cancelled)
    }

    pub fn new_start(&self, diagnostics: &Diagnostics) -> bool {
        diagnostics.program_start == Some(ProgramStart::Confirmed)
            && self.diagnostics.program_start == Some(ProgramStart::NotStarted)
    }

    pub fn agrees(&self, other: &Outcome) -> bool {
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

    pub fn merge(&mut self, outcome: &Outcome, diagnostics: &Diagnostics) -> Result<(), Message> {
        let uncertain = self.uncertain();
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

        // An uncertain receipt can still learn a fact it lacks. A final one
        // was complete, so even a new fact speaks against it.
        let differs = |known: bool, same: bool| !same && (known || !uncertain);
        let conflicting = diagnostics
            .agent_fact
            .is_some_and(|v| differs(before.agent_fact.is_some(), Some(v) == before.agent_fact))
            || diagnostics
                .exit_code
                .is_some_and(|v| differs(before.exit_code.is_some(), Some(v) == before.exit_code));
        let other_session = diagnostics
            .session
            .as_ref()
            .is_some_and(|v| differs(before.session.is_some(), Some(v) == before.session.as_ref()));
        if uncertain && other_session {
            return Err("conflicting provider sessions".into());
        }
        let stopped = diagnostics.group_stopped.or(before.group_stopped);
        // The physical result may precede release. Missing evidence on a
        // later inspection cannot undo a result already recorded.
        if uncertain {
            if !self.agrees(outcome) {
                self.outcome.clone_from(outcome);
            }
            self.diagnostics = diagnostics.clone().or(&self.diagnostics);
        } else if !matches!(outcome, Outcome::Unknown { .. } | Outcome::Cancelled)
            && !self.agrees(outcome)
        {
            return Err("conflicting attempt results".into());
        }

        // An exit, a session or an answer of any receipt disproves "not started".
        let executed = |d: &Diagnostics| {
            d.exit_code.is_some() || d.session.is_some() || d.agent_fact.is_some()
        };
        self.conflicting |= conflicting
            || other_session
            || matches!(self.outcome, Outcome::Unstarted { .. })
                && (executed(diagnostics) || executed(&self.diagnostics));
        if !diagnostics.pipe_errors.is_empty() && self.diagnostics.pipe_errors.is_empty() {
            self.diagnostics
                .pipe_errors
                .clone_from(&diagnostics.pipe_errors);
        }
        if diagnostics
            .conflict_versions
            .as_ref()
            .is_some_and(Result::is_err)
        {
            self.diagnostics
                .conflict_versions
                .clone_from(&diagnostics.conflict_versions);
        }

        self.diagnostics.irreversible_effect = irreversible;
        if diagnostics.program_start == start && diagnostics.reuse.is_some() {
            self.diagnostics.reuse.clone_from(&diagnostics.reuse);
        }
        self.diagnostics.program_start = start;
        self.diagnostics.group_stopped = stopped;
        Ok(())
    }
}

impl Attempt {
    fn record(&mut self, outcome: &Outcome, diagnostics: &Diagnostics) -> Result<(), Message> {
        let receipt = self.receipt.get_or_insert_with(|| {
            Box::new(Receipt {
                conflicting: false,
                outcome: outcome.clone(),
                diagnostics: diagnostics.clone(),
            })
        });
        receipt.merge(outcome, diagnostics)
    }

    pub fn cause(&self, bad_ports: bool) -> Option<RetryCause> {
        let receipt = self.receipt.as_ref()?;
        if receipt.conflicting {
            return None;
        }
        let d = &receipt.diagnostics;
        match (&receipt.outcome, d.program_start) {
            (
                Outcome::Unstarted {
                    temporary: true, ..
                },
                Some(ProgramStart::NotStarted),
            ) if !self.action.assignment.git() && d.agent_fact.is_none() => {
                Some(RetryCause::Unstarted)
            }
            (outcome, Some(ProgramStart::Confirmed))
                if self.action.assignment.provider().is_some() =>
            {
                match (outcome, d.agent_fact) {
                    (Outcome::Failed { .. }, Some(AgentFact::Transient { .. })) => {
                        Some(RetryCause::Transient)
                    }
                    (Outcome::Failed { .. }, Some(AgentFact::InvalidResponse))
                    | (Outcome::Completed { .. }, Some(AgentFact::Response))
                        if d.exit_code == Some(0)
                            && d.session.is_some()
                            && (bad_ports || matches!(outcome, Outcome::Failed { .. })) =>
                    {
                        Some(RetryCause::InvalidResponse)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub fn closed_reservation(&self) -> bool {
        self.site.is_none()
            && self.withdrawal == Some(Withdrawal::Stop)
            && self.receipt.as_ref().is_some_and(|r| {
                matches!(r.outcome, Outcome::Unstarted { .. })
                    && r.diagnostics.program_start == Some(ProgramStart::NotStarted)
                    && !r.conflicting
                    && !r.diagnostics.irreversible_effect
            })
    }

    pub fn started_agent(&self) -> Option<&str> {
        let receipt = self.receipt.as_ref()?;
        (self.site.is_some()
            && receipt.diagnostics.program_start != Some(ProgramStart::NotStarted)
            && (!matches!(receipt.outcome, Outcome::Unstarted { .. })
                || receipt.diagnostics.program_start == Some(ProgramStart::Confirmed)))
        .then(|| self.action.assignment.provider())
        .flatten()
    }

    pub fn released(&self) -> bool {
        self.action.assignment.git()
            || self.receipt.as_ref().is_some_and(|r| {
                r.diagnostics.group_stopped == Some(true) || r.diagnostics.transferred()
            })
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
