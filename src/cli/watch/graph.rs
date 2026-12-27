use crate::app::{Map, Names, Plan};

pub(in crate::cli) struct Graph {
    pub id: String,
    pub key: String,
    pub title: String,
    pub generation: Option<usize>,
    pub rows: Vec<Row>,
    pub steps: Vec<String>,
    pub width: usize,
}

pub(in crate::cli) struct Row {
    pub id: String,
    pub lane: usize,
    pub rails: String,
    pub before: Option<String>,
    pub after: String,
    pub incoming: Vec<String>,
    pub outgoing: Vec<String>,
}

impl Graph {
    // A queue shares one checked plan. Only local edges belong on the
    // individual graphs. The full plan retains all cross-task dependencies.
    pub fn layout(plan: &Plan, folded: &Names) -> Result<Vec<Self>, String> {
        let (order, ancestors) = plan.display_order()?;
        let mut tasks = Map::<Vec<&String>>::new();
        for id in order {
            if plan.queue.is_none() || plan.job(id) != id {
                tasks.entry(plan.job(id).into()).or_default().push(id);
            }
        }

        let mut build = |id: &str| {
            let nodes = tasks.remove(id).unwrap_or_default();
            Self::build(plan, id, nodes, &ancestors, folded)
        };

        let Some(queue) = &plan.queue else {
            return Ok(vec![build(&plan.job_id)]);
        };
        // Every later series job has the audit call as a checkout barrier.
        // The others form the whole prefix, even when priorities cross groups.
        let mut rows: Vec<_> = queue
            .jobs
            .iter()
            .enumerate()
            .map(|(i, j)| (i, 0, &j.job_id))
            .collect();
        if !queue.audits.is_empty() {
            let series: Vec<_> = queue
                .jobs
                .iter()
                .enumerate()
                .filter_map(|(i, j)| {
                    let chain = queue.chains.get(&j.job_id)?;
                    chain.candidate.as_ref()?;
                    Some((i, &plan.nodes[&format!("{}/@base", j.job_id)].needs))
                })
                .collect();
            for id in queue.audits.keys() {
                let mut prefix = series.iter().filter(|(_, needs)| !needs.contains(id));
                let count = prefix.clone().count();
                let (position, _) = prefix.next_back().expect("complete audit group");
                rows.push((*position, count, id));
            }
            rows.sort_unstable();
        }
        Ok(rows.into_iter().map(|(_, _, id)| build(id)).collect())
    }

    pub(super) fn job<'a>(
        &self,
        status: &'a crate::app::view::Summary,
    ) -> &'a crate::app::view::Job {
        status
            .tasks()
            .find(|row| row.job_id == self.id)
            .expect("task in the current plan")
    }

    pub(in crate::cli) fn build(
        plan: &Plan,
        task: &str,
        mut order: Vec<&String>,
        ancestors: &Map<Names>,
        folded: &Names,
    ) -> Self {
        // Progress includes steps inside folded groups.
        let steps = order
            .iter()
            .filter(|id| !plan.is_call(id))
            .map(|id| (*id).clone())
            .collect();
        order.retain(|id| {
            let parent = plan.nodes[*id].parent.as_ref();
            !std::iter::successors(parent, |p| plan.nodes[*p].parent.as_ref())
                .any(|p| folded.contains(p))
        });

        // Draw only the nearest visible predecessors. Keep every declared
        // dependency available in the step details and the full plan.
        let mut incoming = Map::new();
        let mut outgoing = Map::<Vec<String>>::new();
        for (index, &id) in order.iter().enumerate() {
            let deps = crate::cli::plan::nearest(id, &order[..index], ancestors);
            for prev in &deps {
                outgoing.entry(prev.clone()).or_default().push(id.clone());
            }
            incoming.insert(id.clone(), deps);
        }

        let mut rows = Vec::new();
        let mut lanes = Vec::new();
        for id in order {
            let mut ends: Vec<_> = lanes
                .iter()
                .enumerate()
                .filter_map(|(i, to)| (*to == id.as_str()).then_some(i))
                .collect();
            let before = (ends.len() > 1).then(|| connector(&lanes, &ends, false));
            for &i in &ends {
                lanes[i] = "";
            }

            let lane = ends.first().copied().unwrap_or_else(|| vacant(&mut lanes));
            let rails = connector(&lanes, &[], false);
            let targets = outgoing.get(id).map_or(&[][..], Vec::as_slice);

            ends.clear();
            for (i, to) in targets.iter().enumerate() {
                let slot = if i == 0 { lane } else { vacant(&mut lanes) };
                lanes[slot] = to;
                ends.push(slot);
            }
            let after = connector(&lanes, &ends, true);
            rows.push(Row {
                id: id.clone(),
                lane,
                rails,
                before,
                after,
                incoming: incoming.remove(id).unwrap(),
                outgoing: targets.to_vec(),
            });
        }

        Self {
            id: task.into(),
            key: plan.task_key(task).into(),
            generation: crate::app::steps::generation(plan, task),
            title: plan.task_title(task).into(),
            width: lanes.len().saturating_mul(2).saturating_sub(1),
            steps,
            rows,
        }
    }
}

fn vacant(lanes: &mut Vec<&str>) -> usize {
    if let Some(i) = lanes.iter().position(|s| s.is_empty()) {
        return i;
    }
    lanes.push("");
    lanes.len() - 1
}

fn connector(lanes: &[&str], ends: &[usize], fork: bool) -> String {
    let mut line = vec![' '; (lanes.len() * 2).saturating_sub(1)];
    for (i, lane) in lanes.iter().enumerate() {
        if !lane.is_empty() {
            line[2 * i] = '│';
        }
    }

    if ends.len() > 1 {
        let left = 2 * ends.iter().min().unwrap();
        let right = 2 * ends.iter().max().unwrap();
        for c in &mut line[left..=right] {
            *c = if *c == '│' { '┼' } else { '─' };
        }
        for &slot in ends {
            let i = 2 * slot;
            line[i] = match (i == 2 * ends[0], i == left, i == right, fork) {
                (true, true, _, _) => '├',
                (true, _, true, _) => '┤',
                (true, _, _, _) => '┼',
                (_, true, _, true) => '╭',
                (_, true, _, false) => '╰',
                (_, _, true, true) => '╮',
                (_, _, true, false) => '╯',
                (_, _, _, true) => '┬',
                (_, _, _, false) => '┴',
            };
        }
    }
    line.into_iter().collect()
}
