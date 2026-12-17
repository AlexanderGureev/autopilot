use crate::app::{Map, Names, Plan};

pub(super) struct Graph {
    pub id: String,
    pub title: String,
    pub generation: Option<usize>,
    pub rows: Vec<Row>,
    pub steps: Vec<String>,
    pub width: usize,
}

pub(super) struct Row {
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
        let mut ancestors = plan.predecessors()?;
        let mut tasks = Map::<Vec<&String>>::new();
        let mut depths = Map::new();

        for (id, step) in &plan.nodes {
            if plan.queue.is_some() && plan.job(id) == id {
                continue;
            }

            let mut depth = 0;
            let mut parent = step.parent.as_ref();
            while let Some(p) = parent {
                ancestors.get_mut(id).unwrap().insert(p.clone());
                parent = plan.nodes[p].parent.as_ref();
                depth += 1;
            }

            depths.insert(id.clone(), depth);
            tasks.entry(plan.job(id).into()).or_default().push(id);
        }

        let mut build = |id: &str, title: String| {
            let nodes = tasks.remove(id).unwrap_or_default();
            let order = grouped(nodes, &ancestors, |key| {
                (std::cmp::Reverse(depths[key]), ancestors[key].len())
            });

            Self::build(plan, id, title, order, &ancestors, folded)
        };

        let Some(queue) = &plan.queue else {
            return Ok(vec![build(&plan.job_id, plan.workflow.clone())]);
        };

        let name = |id: &str, workflow: &str| {
            plan.definitions[&plan.nodes[id].uses]
                .description
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or(workflow)
                .to_owned()
        };
        let mut graphs = Vec::new();

        for job in &queue.jobs {
            let title = match &job.spec {
                Some(spec) => format!("{}  {}", spec.id, spec.title().unwrap_or(&job.workflow)),
                None => name(&job.job_id, &job.workflow),
            };
            graphs.push(build(&job.job_id, title));
        }

        for (id, audit) in &queue.audits {
            graphs.push(build(id, name(id, &audit.workflow)));
        }

        Ok(graphs)
    }

    fn build(
        plan: &Plan,
        task: &str,
        title: String,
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
            let mut deps = Vec::new();
            for &prev in order[..index].iter().rev() {
                if ancestors[id].contains(prev)
                    && !deps.iter().any(|d: &String| ancestors[d].contains(prev))
                {
                    deps.push(prev.clone());
                    outgoing.entry(prev.clone()).or_default().push(id.clone());
                }
            }
            deps.reverse();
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
            generation: crate::app::steps::generation(plan, task),
            title,
            width: lanes.len().saturating_mul(2).saturating_sub(1),
            steps,
            rows,
        }
    }
}

// Prefer the deepest ready group so its children follow the group row
// before its siblings. Ties go to the step with fewer predecessors.
fn grouped<'a, K: Ord>(
    mut pending: Vec<&'a String>,
    ancestors: &Map<Names>,
    rank: impl Fn(&String) -> K,
) -> Vec<&'a String> {
    let inside: Names = pending.iter().map(|id| (*id).clone()).collect();
    let mut blocked = Map::<usize>::new();
    let mut dependents = Map::<Vec<&String>>::new();
    for &id in &pending {
        for a in ancestors[id].intersection(&inside) {
            *blocked.entry(id.clone()).or_default() += 1;
            dependents.entry(a.clone()).or_default().push(id);
        }
    }

    let mut order = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let next = pending
            .iter()
            .enumerate()
            .filter(|(_, id)| blocked.get(**id).is_none_or(|n| *n == 0))
            .min_by_key(|(_, id)| rank(id))
            .map_or(0, |(i, _)| i);

        let id = pending.remove(next);
        for d in dependents.get(id).into_iter().flatten() {
            *blocked.get_mut(*d).unwrap() -= 1;
        }
        order.push(id);
    }
    order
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
