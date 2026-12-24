// `ap run` in the browser. The screen repeats the terminal UI in src/cli/watch
// for the queue from the conversation above: five specs, a graph with two
// parallel checks, three executors and one question from an agent. Nothing is
// executed and time runs faster. Keys and clicks open the same pages as in a
// terminal.
function runScreen(root) {
  const {
    PLAIN, BOLD, MUTED, FAINT, ORANGE, STRONG, GOLD, GREEN, RED, BLUE, GAP, SLOT, MARKS,
    width, clamp, elapsed, spinner
  } = termui
  const quiet = matchMedia('(prefers-reduced-motion: reduce)')
  const find = (selector, base = root) => base.querySelector(selector)
  const findAll = (selector, base = root) => [...base.querySelectorAll(selector)]

  const tty = find('.tty')
  const input = find('.tty-input')
  const windowTitle = find('.window-title')
  const windowSize = find('.window-size')
  const restartButton = find('.window-again')
  const tour = new Map(findAll('.tour [data-step]').map(item => [item.dataset.step, item]))
  const toast = find('.toast')
  const toastTitle = find('.toast b')
  const toastBody = find('.toast p')
  const sound = kind => typeof sfx === 'function' && sfx(kind)

  // ---------------------------------------------------------------- the run

  const PROJECT = 'shop'
  const BRANCH = 'main'
  const SPEED = 20
  const SLOTS = 3
  const FRAME = 80
  const INTRO = 13
  const ANSWER = tr('CSV only. Excel will be a separate task.')
  const CHANGES = { files: 20, added: 486, removed: 112 }

  const TASKS = [
    { key: '010', title: tr('CSV export'), file: 'export-csv', code: ['src/orders/export-csv.ts', 'src/orders/table.tsx'], hash: '4f2a9c1e',
      plan: tr('Adding a "Download CSV" button to the order table.'), result: tr('The export works on an empty table too. Tests are added.') },
    { key: '011', title: tr('Date filter'), file: 'date-filter', code: ['src/orders/date-filter.tsx', 'src/orders/query.ts'], hash: 'b71e03d8',
      plan: tr('Adding a date range and passing it to the query.'), result: tr('The date filter is ready, the tests pass.') },
    { key: '012', title: tr('Customer import'), file: 'import-clients', code: ['src/clients/import.ts', 'src/clients/csv.ts'], hash: '9c5d2e80',
      plan: tr('Looking at how the customer list works now.'), result: tr('The CSV import is ready. Excel is left for a separate task.') },
    { key: '013', title: tr('Dark theme'), file: 'dark-theme', code: ['src/theme/dark.css', 'src/theme/switch.tsx'], hash: 'e03a7f4b',
      plan: tr('Moving the colours to variables, then adding a switch.'), result: tr('The theme switches and is remembered.') },
    { key: '014', title: tr('Order search'), file: 'order-search', code: ['src/orders/search.ts', 'src/orders/table.tsx'], hash: '16b8d5a2',
      plan: tr('Adding a search by order number and customer name.'), result: tr('The search finds orders by number and name.') }
  ]

  // Real seconds of work. 011 goes back once with remarks, 012 asks a question.
  const WORK = [
    { impl: 6.2, architecture: 3.6, review: 4.4 },
    { impl: 7.4, architecture: 3.2, review: 3.8, repair: 3.4 },
    { impl: 3.4, answer: 4.4, architecture: 3.4, review: 4.2 },
    { impl: 5.4, architecture: 3, review: 3.7 },
    { impl: 4.8, architecture: 2.8, review: 3.4 }
  ]
  const LENGTH = { prepare: .4, snapshot: .3, verify: 2.2, candidate: .7, deliver: .6, cleanup: .4 }
  // Git steps take a moment in a real run; the screen shows their own time.
  const COST = { prepare: .6, candidate: 2.4, deliver: 1.3, cleanup: .4 }

  const STEPS = [
    { id: 'prepare', label: tr('Prepare'), who: 'Git', after: '│' },
    { id: 'impl', who: 'codex', after: '│', about: tr('Do the task in a separate worktree') },
    { id: 'snapshot', who: 'Git', after: '├─╮', about: tr('Take a snapshot of the worktree') },
    { id: 'architecture', who: 'codex', rails: '  │', after: '│ │', about: tr('Review the architecture of the change') },
    { id: 'review', who: 'claude', lane: 1, rails: '│  ', after: '│ │', about: tr('Review the code and the tests') },
    { id: 'verify', who: 'Git', command: 'npm test', before: '├─╯', after: '│', about: tr('Commit the snapshot and verify a clean copy of the author commit') },
    { id: 'candidate', who: 'Git', after: '│', about: tr('Integrate with the last accepted result and verify the commit again if it is new') },
    { id: 'deliver', who: 'Git', after: '│', about: tr('Accept into the run journal. The user branch stays as it was.') },
    { id: 'cleanup', label: tr('Clean up'), who: 'Git', about: tr('Release the worktrees after acceptance') }
  ]
  const STEP = Object.fromEntries(STEPS.map(step => [step.id, step]))
  const NEEDS = {
    prepare: [], impl: ['prepare'], snapshot: ['impl'], architecture: ['snapshot'], review: ['snapshot'],
    verify: ['architecture', 'review'], candidate: ['verify'], deliver: ['candidate'], cleanup: ['deliver']
  }

  const QUESTION = {
    task: 2,
    message: tr('Import customers from CSV only, or from Excel too?')
  }

  let sim

  function fresh() {
    return {
      t: 0,
      paused: false,
      question: null,
      answered: null,
      closed: false,
      tasks: TASKS.map((task, index) => ({
        ...task,
        index,
        started: null,
        ended: null,
        rejected: false,
        steps: Object.fromEntries(STEPS.map(step => [step.id, {
          status: 'waiting',
          attempt: 0,
          spent: 0,
          since: 0,
          until: 0,
          cost: 0,
          turn: '',
          log: [],
          accepted: null,
          message: ''
        }]))
      }))
    }
  }

  const running = () => sim.tasks.reduce((sum, task) => sum + STEPS.filter(step => task.steps[step.id].status === 'running').length, 0)
  const doneSteps = task => STEPS.filter(step => task.steps[step.id].status === 'done').length

  // One task is integrated at a time, from its candidate to the acceptance.
  const integrating = task => task.steps.candidate.status !== 'waiting' && task.steps.deliver.status !== 'done'

  // What a waiting step waits for: a step of its task, the integration of
  // another task, or nothing but a free executor.
  function blockedBy(task, id) {
    if (task.steps[id].status !== 'waiting') return 'state'

    const missing = NEEDS[id].find(need => task.steps[need].status !== 'done')
    if (missing) return label(missing)

    const holder = id === 'candidate' && sim.tasks.find(other => other !== task && integrating(other))
    return holder ? tr('the integration of {name}', { name: holder.key }) : null
  }

  function kindOf(task) {
    const states = STEPS.map(step => task.steps[step.id].status)
    if (states.every(state => state === 'done')) return 'completed'
    if (states.includes('asking')) return 'needsAttention'
    if (states.includes('running')) return 'running'
    if (sim.paused) return 'paused'
    return 'waiting'
  }

  // What the agent shows in its session while it works, at shares of the attempt.
  function script(task, id, turn) {
    const [main, other] = task.code

    if (id === 'impl' && turn === 'repair') return [
      [0, 'message', tr('The issue is right. Switching the comparison to dates.')],
      [.3, 'tool', 'update', main],
      [.6, 'tool', '$', 'npm test'],
      [1, 'message', tr('Dates are compared as dates. Added a test for the end of a month.')]
    ]
    if (id === 'impl' && turn === 'answer') return [
      [0, 'message', tr('Got it, CSV only.')],
      [.25, 'tool', 'add', main],
      [.5, 'tool', 'add', other],
      [.75, 'tool', '$', 'npm test'],
      [1, 'message', task.result]
    ]
    if (id === 'impl' && task.index === QUESTION.task) return [
      [0, 'message', task.plan],
      [.4, 'tool', '$', 'rg -n "import" src/clients'],
      [1, 'message', QUESTION.message]
    ]
    if (id === 'impl') return [
      [0, 'message', tr('Reading the spec and the code around it.')],
      [.12, 'tool', 'Read', main],
      [.3, 'message', task.plan],
      [.42, 'tool', 'add', main],
      [.58, 'tool', 'update', other],
      [.76, 'tool', '$', 'npm test'],
      [1, 'message', task.result]
    ]
    if (id === 'architecture') return [
      [0, 'message', tr('Checking the module boundaries.')],
      [.4, 'tool', '$', 'git diff --stat'],
      [1, 'message', tr('No issues.')]
    ]
    if (id === 'review') return [
      [0, 'message', tr('Reviewing the code and the tests.')],
      [.3, 'tool', 'Read', main],
      [1, 'message', task.index === 1 && !task.rejected ? tr('Dates are compared as strings. Use dates and add a test for the end of a month.') : tr('No issues.')]
    ]
    if (id === 'verify') return [
      [0, 'stdout', '> shop@1.0.0 test'],
      [.8, 'stdout', 'Tests: 52 passed, 52 total']
    ]
    return []
  }

  function start(task, id) {
    const st = task.steps[id]
    const work = WORK[task.index]
    let length = LENGTH[id] ?? work[id]

    st.turn = st.turn || 'initial'
    if (id === 'impl' && st.turn === 'repair') length = work.repair
    if (id === 'impl' && st.turn === 'answer') length = work.answer

    task.started ??= sim.t
    st.status = 'running'
    st.accepted = null
    st.attempt++
    st.since = sim.t
    st.until = sim.t + length * SPEED
    st.cost = COST[id] ?? length * SPEED
    st.log = script(task, id, st.turn)
  }

  function finish(task, id) {
    const st = task.steps[id]
    st.spent += st.cost
    st.message = st.log.findLast?.(([, kind]) => kind === 'message')?.[2] ?? ''

    // The first attempt of 012 ends with a question; its dependants are held.
    if (id === 'impl' && task.index === QUESTION.task && st.attempt === 1) {
      st.status = 'asking'
      st.message = QUESTION.message
      for (const held of ['architecture', 'review', 'verify']) task.steps[held].status = 'held'
      sim.question = QUESTION
      cue()
      return
    }

    st.status = 'done'
    if (STEP[id].check) st.accepted = !(id === 'review' && task.index === 1 && !task.rejected)
    if (id === 'review' && !st.accepted) task.rejected = true

    // Remarks of both checks go back to the author together, then both repeat.
    const checks = ['architecture', 'review'].map(check => task.steps[check])
    if (STEP[id].check && checks.every(check => check.status === 'done') && checks.some(check => check.accepted === false)) {
      task.steps.snapshot.status = 'waiting'
      task.steps.impl.status = 'waiting'
      task.steps.impl.turn = 'repair'
      for (const check of checks) {
        check.status = 'waiting'
        check.turn = 'initial'
      }
    }

    if (doneSteps(task) === STEPS.length) task.ended = sim.t
    if (id === 'deliver') sound('tick')
  }

  function settle() {
    for (const task of sim.tasks) {
      for (const step of STEPS) {
        const st = task.steps[step.id]
        if (st.status === 'running' && sim.t >= st.until) finish(task, step.id)
      }
    }

    if (sim.paused) return
    for (const task of sim.tasks) {
      for (const step of STEPS) {
        if (running() >= SLOTS) return
        if (!blockedBy(task, step.id)) start(task, step.id)
      }
    }
  }

  function answer(text) {
    const task = sim.tasks[QUESTION.task]
    sim.answered = { text, at: sim.t }
    sim.question = null
    task.steps.impl.status = 'waiting'
    task.steps.impl.turn = 'answer'
    for (const held of ['architecture', 'review', 'verify']) task.steps[held].status = 'waiting'
    settle()
  }

  // ----------------------------------------------------------------- states

  const PROGRESS = {
    running: [ORANGE, '●', tr('In progress')],
    paused: [GOLD, 'Ⅱ', tr('Pause')],
    needsAttention: [GOLD, '?', tr('An answer is needed')],
    completed: [GREEN, '✓', tr('Completed')],
    waiting: [MUTED, '○', tr('Queued')]
  }

  const label = id => STEP[id].label ?? id
  const active = task => STEPS.filter(step => task.steps[step.id].status === 'running').map(step => step.id)
  const finished = () => sim.tasks.every(task => kindOf(task) === 'completed')
  const headline = () => PROGRESS[finished() ? 'completed' : sim.paused ? 'paused' : sim.question ? 'needsAttention' : 'running']

  // Time of the current attempt on the screen's clock.
  const attemptTime = st => st.status === 'running' ? (sim.t - st.since) / (st.until - st.since) * st.cost : st.cost

  // Service steps end within a second. Their time only adds noise.
  function stepTime(task, id) {
    const st = task.steps[id]
    if (st.status === 'running') return elapsed(st.spent + attemptTime(st))
    return st.spent < 1 ? '' : elapsed(st.spent)
  }

  function look(task, id, tick) {
    const st = task.steps[id]
    const [tone, mark, status] = {
      asking: [GOLD, '?', tr('Waiting for an answer')],
      done: [GREEN, '✓', tr('Done')],
      held: [MUTED, '○', tr('Held')],
      running: [ORANGE, spinner(tick), tr('Running')],
      waiting: [MUTED, '○', tr('Not started')]
    }[st.status]
    return { tone, mark, status, time: stepTime(task, id), note: id === 'impl' && task.rejected ? tr('repair {n}', { n: 1 }) : '' }
  }

  // The tests of the verify step are the only program Git starts here.
  const actor = (task, id) => id === 'verify' && task.steps[id].status === 'running' ? 'npm' : STEP[id].who

  // The latest words of a step tell what it is doing now.
  function words(task, id) {
    const st = task.steps[id]
    const said = st.log.filter(([share, kind]) => share * st.cost <= attemptTime(st) && (kind === 'message' || kind === 'stdout'))
    return said.at(-1)?.[2] ?? STEP[id].about ?? ''
  }

  function waiting(task) {
    const step = STEPS.find(item => task.steps[item.id].status === 'waiting')
    const reason = step && blockedBy(task, step.id)
    return reason ? tr('Waits for {name}', { name: reason }) : tr('Queued')
  }

  // The rest of the route. Parallel steps share a stage.
  function ahead(task) {
    const levels = {}
    const stages = []
    for (const step of STEPS) {
      const level = Math.max(0, ...NEEDS[step.id].map(need => levels[need]))
      const left = !step.label && ['waiting', 'held'].includes(task.steps[step.id].status)
      levels[step.id] = level + (left ? 1 : 0)
      if (left) (stages[level] ??= []).push(step.id)
    }
    return stages.map(names => names.join(' + ')).join('  →  ')
  }

  // ------------------------------------------------------------------- logo

  const LOGO = [
    '..###3###..',
    '.####4####.',
    '####556####',
    '##34###788#',
    '012####9ooa',
    '012####9ooa',
    '##34###788#',
    '####556####',
    '.#########.',
    '..#######..'
  ]
  const CYCLE = 26
  const TRAIL = [229, 221, 214, 208, 166]
  const FLARE = [229, 221, 214, 208, 202]
  const PULSE = [202, 208, 214, 220, 220, 214, 208, 202]
  const BODY = 'var(--tty-fg)'

  function xterm(n) {
    if (n >= 232) {
      const v = 8 + (n - 232) * 10
      return `rgb(${v},${v},${v})`
    }
    const level = [0, 95, 135, 175, 215, 255]
    const i = n - 16
    return `rgb(${level[Math.floor(i / 36)]},${level[Math.floor(i / 6) % 6]},${level[i % 6]})`
  }

  function pixel(x, y, motion) {
    const cell = LOGO[y][x]
    const tint = (palette, age) => age >= 0 && age < palette.length ? xterm(palette[age]) : null

    if (cell === '.') return null
    if (motion.kind === 'intro') {
      if (cell !== '#' && cell !== 'o') return null
      const front = 2 * motion.frame
      const depth = x + y
      if (depth > front) return null
      if (cell === 'o') return tint(FLARE, Math.floor((front - depth) / 2)) ?? xterm(202)
      return tint(TRAIL.slice(0, 3), front - depth) ?? BODY
    }
    if (cell === '#') return BODY
    if (cell === 'o') {
      if (motion.kind === 'flow') return tint(FLARE, motion.frame % CYCLE - 9) ?? xterm(202)
      if (motion.kind === 'pulse') return xterm(PULSE[Math.floor(motion.frame / 2) % PULSE.length])
      return xterm(motion.color)
    }
    if (motion.kind === 'flow') return tint(TRAIL, motion.frame % CYCLE - parseInt(cell, 11))
    return null
  }

  function motionOf(tick) {
    const color = finished() ? 36 : 202
    if (quiet.matches) return { kind: 'still', color }
    if (tick < INTRO) return { kind: 'intro', frame: tick }

    const frame = tick - INTRO
    if (running() > 0) return { kind: 'flow', frame }
    return sim.question ? { kind: 'pulse', frame } : { kind: 'still', color }
  }

  function logo(tick) {
    const motion = motionOf(tick)
    return (line, row) => {
      for (let x = 0; x < LOGO[0].length; x++) line.pixel(pixel(x, 2 * row, motion), pixel(x, 2 * row + 1, motion))
    }
  }

  // ------------------------------------------------------------------ pages

  // A finished queue leaves its size in Git, a running one its open tasks.
  function facts() {
    if (sim.closed) return [[MUTED, tr('Files {files}', CHANGES)], [GREEN, `+${CHANGES.added}`], [RED, `−${CHANGES.removed}`]]

    const kinds = sim.tasks.map(kindOf)
    return [
      ['needsAttention', n => tr(['{n} waits for a decision', '{n} wait for a decision'], { n })],
      ['running', n => tr('{n} in progress', { n })],
      ['paused', n => tr('{n} paused', { n })],
      ['waiting', n => tr('{n} queued', { n })]
    ].map(([kind, words]) => [PROGRESS[kind][0], kinds.filter(item => item === kind).length, words])
      .filter(([, count]) => count)
      .map(([tone, count, words]) => [tone, words(count)])
  }

  function header(f) {
    const root = ui.page === 'queue' || ui.page === 'graph'
    const kinds = sim.tasks.map(kindOf)
    return termui.header(f, {
      project: PROJECT,
      place: BRANCH,
      state: headline(),
      clock: elapsed(sim.t),
      inks: root && kinds.map(kind => kind === 'waiting' ? FAINT : PROGRESS[kind][0]),
      done: kinds.filter(kind => kind === 'completed').length,
      total: total => tr(['of {total} job', 'of {total} jobs'], { total }),
      facts: facts(),
      logo: root && logo(f.tick)
    })
  }

  function current(line, task, tick) {
    const kind = kindOf(task)
    if (kind === 'completed') return
    if (kind !== 'running') return line.put(PROGRESS[kind][0], kind === 'waiting' ? waiting(task) : PROGRESS[kind][2])

    // Parallel steps without room for their names are counted.
    const ids = active(task)
    for (const [i, id] of ids.entries()) {
      if (i) line.spaces(GAP)
      const rest = ids.length - i
      if (ids.length > 1 && line.left < width(label(id)) + SLOT + (rest > 1 ? GAP + 2 : 0)) {
        return line.put(ORANGE, i ? `+${rest}` : tr(['{n} step', '{n} steps'], { n: rest }))
      }
      if (MARKS[actor(task, id)]) termui.putMark(line, actor(task, id), tick, false)
      line.put(ORANGE, label(id))
    }
  }

  // What the selected task is busy with, or what it asks the owner.
  function taskPanel(f, task, height) {
    const kind = kindOf(task)
    if (kind === 'completed') {
      const commit = f.line()
      commit.spaces(2)
      commit.put(MUTED, `${tr('Commit')}  `)
      commit.put(PLAIN, task.hash)
      return [...termui.clipped(f, PLAIN, task.steps.impl.message, 1), f.line(), commit]
    }

    const lines = kind === 'needsAttention' ? termui.clipped(f, PLAIN, QUESTION.message, height) : []
    const ids = active(task)
    const name = Math.max(0, ...ids.map(id => width(label(id))))
    const clock = Math.max(0, ...ids.map(id => width(stepTime(task, id))))
    for (const id of ids) {
      const line = f.line()
      line.act = `step:${id}`
      line.spaces(2)
      if (MARKS[actor(task, id)]) termui.putMark(line, actor(task, id), f.tick, false)
      else line.column(SLOT, ORANGE, spinner(f.tick))
      line.column(name, PLAIN, label(id))
      line.spaces(GAP)
      line.column(clock, MUTED, stepTime(task, id))
      line.spaces(GAP)
      line.put(PLAIN, words(task, id))
      lines.push(line)
    }
    if (ids.includes('impl') && task.steps.impl.turn === 'repair') {
      const line = f.line()
      line.spaces(2 + SLOT)
      line.put(MUTED, tr('Feedback of {check}', { check: 'review' }))
      line.spaces(GAP)
      line.put(PLAIN, task.steps.review.message)
      lines.push(line)
    }

    const route = ahead(task)
    if (route && (!lines.length || lines.length + 2 <= height)) {
      if (lines.length) lines.push(f.line())
      const line = f.line()
      line.spaces(2)
      line.put(MUTED, `${tr('Next')}  ${route}`)
      lines.push(line)
    }
    return lines.slice(0, height)
  }

  function queueLines(f, height) {
    const total = sim.tasks.length
    const bars = 2 * STEPS.length - 1
    const room = f.cols - 10
    const times = sim.tasks.map(task => task.started === null ? '' : elapsed((task.ended ?? sim.t) - task.started))
    const longest = Math.max(...times.map(width))
    const [meter, clock] = room <= 33 ? [0, 0] : room <= 57 ? [5, 0] : room < bars + 46 ? [5, longest] : [bars, longest]
    const taken = [meter, clock].filter(Boolean).reduce((sum, n) => sum + n + GAP, 0)
    const name = Math.max(1, Math.min(...[40, Math.max(...sim.tasks.map(task => width(task.title))), Math.floor((room - taken - GAP) * 3 / 5)]))

    const limit = height <= 9 ? 0 : height <= 15 ? 3 : 4
    const space = height - (limit ? limit + 3 : 0)
    const spaced = space + 1 >= total * 2
    const count = spaced ? total : Math.min(space, total)
    ui.queueScroll = clamp(clamp(ui.queueScroll, ui.task + 1 - count, ui.task), 0, total - count)

    const lines = []
    for (const task of sim.tasks.slice(ui.queueScroll, ui.queueScroll + count)) {
      const selected = task.index === ui.task
      const kind = kindOf(task)
      const line = f.line()
      line.act = `task:${task.index}`
      line.put(STRONG, selected ? '› ' : '  ')
      line.put(PROGRESS[kind][0], kind === 'running' ? spinner(f.tick) : PROGRESS[kind][1])
      line.spaces(2)
      line.put(MUTED, task.key)
      line.spaces(2)
      line.column(name, selected ? BOLD : kind === 'completed' || kind === 'waiting' ? MUTED : PLAIN, task.title)
      if (meter) {
        line.spaces(GAP)
        line.cell(meter, cell => {
          if (meter < bars) cell.put(MUTED, `${doneSteps(task)}/${STEPS.length}`)
          else if (task.started !== null && kind !== 'completed') {
            termui.segments(f, cell, STEPS.map(step => ['waiting', 'held'].includes(task.steps[step.id].status) ? FAINT : look(task, step.id, 0).tone), meter)
          }
        })
      }
      if (clock) {
        line.spaces(GAP)
        line.column(clock, MUTED, times[task.index])
      }
      line.spaces(GAP)
      current(line, task, f.tick)
      if (spaced && lines.length) lines.push(f.line())
      lines.push(line)
    }

    if (limit) {
      const task = sim.tasks[ui.task]
      const place = count < total ? tr('{n} of {total}', { n: ui.task + 1, total }) : ''
      lines.push(f.line(), termui.rule(f, [[MUTED, task.key], [PLAIN, '  '], [BOLD, task.title]], place), f.line(), ...taskPanel(f, task, limit))
    }
    return lines
  }

  function graphLines(f, height) {
    const task = sim.tasks[ui.task]
    const done = doneSteps(task)
    const view = termui.graph(f, height, {
      head: termui.trail(f, task, '', [[MUTED, `${done} ${tr(['of {total} step', 'of {total} steps'], { total: STEPS.length })}`]]),
      steps: STEPS.map(step => ({ ...step, who: actor(task, step.id) })),
      look: step => look(task, step.id, f.tick),
      selected: ui.step,
      scroll: ui.scroll,
      panel: (step, limit) => stepPanel(f, task, step.id, limit)
    })
    ui.scroll = view.scroll
    return view.lines
  }

  // What the step is for, then its latest news or what it waits for.
  function stepPanel(f, task, id, limit) {
    const st = task.steps[id]
    const lines = termui.clipped(f, MUTED, STEP[id].about, 1)
    const reason = blockedBy(task, id)
    const [tone, news] = st.status === 'asking' ? [PLAIN, QUESTION.message]
      : reason !== 'state' ? [MUTED, reason ? tr('Waits for {name}', { name: reason }) : tr('Waits for a free executor')]
      : st.status === 'running' && st.log.length ? [PLAIN, words(task, id)]
      : [PLAIN, STEP[id].who === 'Git' ? '' : st.message]
    if (news) {
      if (limit > 2) lines.push(f.line())
      lines.push(...termui.clipped(f, tone, news, limit - lines.length))
    }
    if (st.status === 'running' && st.turn === 'repair' && lines.length < limit) {
      lines.push(...termui.clipped(f, MUTED, `${tr('Feedback of {check}', { check: 'review' })}   ${task.steps.review.message}`, 1))
    }
    return lines
  }

  const ACTIONS = {
    $: ['command', '$'],
    Read: ['read', tr('Read file')],
    Grep: ['search', tr('Search')],
    update: ['edit', tr('Edit file')],
    add: ['edit', tr('Add file')]
  }

  const COUNTS = {
    command: n => tr(['{n} command', '{n} commands'], { n }),
    read: n => tr(['{n} file read', '{n} file reads'], { n }),
    search: n => tr(['{n} search', '{n} searches'], { n }),
    edit: n => tr(['{n} edit', '{n} edits'], { n })
  }

  // A step's session: the words of the agent, its calls folded between them.
  function sessionLines(f, height) {
    const task = sim.tasks[ui.task]
    const step = STEP[ui.step]
    const st = task.steps[step.id]
    const view = look(task, step.id, f.tick)
    const right = [[view.tone, `${view.mark} ${view.status}`]]
    if (view.time) right.push([PLAIN, `   ${view.time}`])

    const items = []
    const facts = [step.id === 'verify' ? tr('Command') : step.who]
    if (!st.attempt) {
      const reason = blockedBy(task, step.id)
      items.push(['text', MUTED, reason && reason !== 'state' ? tr('Waits for {name}', { name: reason }) : tr('Waits for a free executor')])
    } else {
      if (st.attempt > 1 && step.who !== 'Git') facts.push(tr('attempt {turn} of {turns}', { turn: st.attempt, turns: st.attempt }))
      if (st.turn === 'repair') items.push(['text', GOLD, tr('Feedback of {check}', { check: 'review' })], ['text', PLAIN, task.steps.review.message], ['gap'])
      if (step.id === 'verify') items.push(['text', BOLD, `$ ${step.command}`], ['gap'])
      items.push(...feed(st))
    }

    const head = [termui.trail(f, task, label(step.id), right)]
    if (st.attempt) head.push(f.line(), ...termui.text(f, [['text', MUTED, facts.join('  ·  ')]]))
    head.push(f.line())
    const rows = termui.text(f, items)
    const room = Math.max(0, height - head.length)
    return [...head, ...rows.slice(Math.max(0, rows.length - room))]
  }

  function feed(st) {
    const spent = attemptTime(st)
    const seen = st.log.filter(([share]) => share * st.cost <= spent)
    const items = []
    let calls = []

    const fold = live => {
      if (!calls.length) return
      const counts = new Map()
      for (const [, , name] of calls) {
        const [kind] = ACTIONS[name]
        counts.set(kind, (counts.get(kind) ?? 0) + 1)
      }
      const summary = [...counts].map(([kind, n]) => COUNTS[kind](n))
      const [share, , name, target] = calls.at(-1)
      const title = `${ACTIONS[name][1]} ${target}`
      items.push(['moment', elapsed(share * st.cost), MUTED, `▸ ${summary.join(' · ')}`])
      if (live) items.push(['moment', '', BLUE, tr('Now  {tool}', { tool: title })])
      else if (calls.length === 1) items.push(['moment', '', BLUE, title])
      items.push(['gap'])
      calls = []
    }

    seen.forEach((entry, i) => {
      const [share, kind, text] = entry
      const time = elapsed(share * st.cost)
      if (kind === 'tool') calls.push(entry)
      if (kind === 'stdout') items.push(['moment', time, PLAIN, `stdout  ${text}`])
      if (kind === 'message') {
        fold(false)
        items.push(['moment', time, PLAIN, `● ${text}`], ['gap'])
      }
      if (i === seen.length - 1) fold(st.status === 'running' && kind === 'tool')
    })

    if (st.status === 'done' && !st.log.some(([, kind]) => kind === 'stdout')) {
      const time = elapsed(st.cost)
      items.push(st.accepted === false ? ['moment', time, RED, `× ${tr('Rejected')}`] : ['moment', time, GREEN, `✓ ${tr('Accepted')}`])
    }
    if (st.status === 'asking') items.push(['text', BOLD, tr('Waiting for an answer · ? opens it')])
    return items
  }

  function questionLines(f) {
    if (!sim.question) return [termui.trail(f, null, tr('Questions')), f.line(), ...termui.text(f, [['text', MUTED, tr('There are no open questions')]])]

    const task = sim.tasks[QUESTION.task]
    return [termui.trail(f, task, 'impl'), f.line(), ...termui.text(f, [
      ['text', BOLD, QUESTION.message],
      ['gap'],
      ['field', 'spec', PLAIN, `spec/actual/${task.key}-${task.file}.md`]
    ])]
  }

  function helpLines(f) {
    const keys = [
      ['↑↓', tr('Select a job or a step, scroll the text')],
      ['Enter', tr('Open the graph of a job, then the session of a step. On a group, collapse or expand it. Also →')],
      ['Esc', tr('Go one level up, cancel the input or the reading of a source. Also ←')],
      ['g', tr('Go to the active step and follow it')],
      ['?', tr('Open the question, again for the next one')],
      ['p', tr('Suspend or continue the dispatch of new steps')],
      ...(ui.driver ? [['Ctrl+C', tr('Stop with a chance to resume')], ['q', tr('Continue in the background and free the terminal. Return to the view with ap watch')]] : [['q', tr('Close the view. For an observer Ctrl+C also leaves the work active')]])
    ]
    return [termui.trail(f, null, tr('Keys')), f.line(), ...termui.text(f, keys.map(([key, text]) => ['key', key, text]))]
  }

  function footer(f) {
    if (ui.prompt !== null) return termui.footer(f, { prompt: { label: `${tr('Answer')}  `, text: ui.prompt, submit: tr('send') } })

    const back = [BOLD, 'Esc', tr('Back'), 'Escape']
    const keys = sim.question && ui.page !== 'question' ? [[GOLD, '?', tr('Reply'), '?']] : []
    if (ui.page === 'queue' || ui.page === 'graph') {
      keys.push([BOLD, '↑↓', tr('Select'), 'ArrowDown'], [BOLD, 'Enter', tr('Open'), 'Enter'])
      if (ui.page === 'graph') keys.push(back)
      if (!sim.closed) keys.push([BOLD, 'p', sim.paused ? tr('Continue') : tr('Pause'), 'p'])
      keys.push([BOLD, 'h', tr('Help'), 'h'])
    } else {
      if (ui.page === 'question' && sim.question) keys.push([BOLD, 'Enter', tr('Reply'), 'Enter'])
      keys.push(back)
    }
    const last = ui.driver ? [[BOLD, 'Ctrl+C', tr('Stop'), 'stop'], [BOLD, 'q', tr('Detach'), 'q']] : [[BOLD, 'q', tr('Quit'), 'q']]
    // A phone has no Ctrl+C and no room for it.
    if (f.cols < 52 && ui.driver) last.shift()
    const notice = ui.message && performance.now() < ui.messageUntil ? [GOLD, ui.message] : null
    return termui.footer(f, { keys, last, notice })
  }

  function frame(cols, rows, tick) {
    const f = termui.canvas(cols, rows, tick)
    const lines = header(f)
    const bottom = footer(f)
    const space = Math.max(0, rows - lines.length - bottom.length)
    const pages = { queue: queueLines, graph: graphLines, session: sessionLines, question: questionLines, help: helpLines }
    const body = pages[ui.page](f, space).slice(0, space)
    while (body.length < space) body.push(f.line())
    return [...lines, ...body, ...bottom].slice(0, rows)
  }

  // ------------------------------------------------------------ the shell

  const PROMPT = [[MUTED, `~/work/${PROJECT}`], [ORANGE, ' ❯ ']]

  function shellFrame(cols, rows, tick) {
    const lines = []
    const add = parts => {
      for (const text of wrapParts(parts, cols)) lines.push(text)
    }

    for (const entry of shell.history) add(entry)
    if (shell.ready) {
      const caret = quiet.matches || Math.floor(tick / 7) % 2 === 0 ? [[STRONG, '▏']] : []
      add([...PROMPT, [BOLD, shell.typed], ...caret])
    }

    const start = Math.max(0, lines.length - rows)
    const visible = lines.slice(start)
    while (visible.length < rows) visible.push(new termui.Line(cols))
    return visible
  }

  function wrapParts(parts, cols) {
    const out = []
    let line = new termui.Line(cols)
    for (const [style, text] of parts) {
      for (const ch of text) {
        if (line.left === 0) {
          out.push(line)
          line = new termui.Line(cols)
        }
        line.push({ s: style, t: ch })
        line.left--
      }
    }
    out.push(line)
    return out
  }

  // ------------------------------------------------------------ interface

  const ui = {
    mode: 'shell',
    driver: true,
    page: 'queue',
    task: 0,
    step: 'impl',
    follow: true,
    track: true,
    scroll: 0,
    queueScroll: 0,
    prompt: null,
    message: '',
    messageUntil: 0,
    hover: ''
  }
  const shell = { history: [], typed: '', ready: true, typing: null }
  const view = { cols: 124, rows: 30, tick: 0, ticked: 0, last: 0, visible: false, launched: false, running: false, exitAt: 0, html: '' }
  const done = new Set()

  // Until the reader picks a task, the cursor follows the work: a question
  // first, then a running task. A task in progress keeps its place.
  function locate(first) {
    if (!ui.track) return
    const kinds = sim.tasks.map(kindOf)
    if (!first && ['needsAttention', 'running'].includes(kinds[ui.task])) return
    const next = ['needsAttention', 'running', 'paused', 'waiting'].map(kind => kinds.indexOf(kind)).find(index => index >= 0)
    ui.task = next ?? ui.task
  }

  // While following, the selected step is the task's first active one.
  function follow() {
    locate(false)
    if (!ui.follow) return
    const task = sim.tasks[ui.task]
    const busy = STEPS.find(step => ['running', 'asking'].includes(task.steps[step.id].status))
    const next = STEPS.find(step => task.steps[step.id].status !== 'done')
    ui.step = (busy ?? next ?? STEP.review).id
  }

  function say(text) {
    ui.message = text
    ui.messageUntil = performance.now() + 4200
  }

  function setPage(page) {
    if (ui.page !== page) ui.scroll = 0
    ui.page = page
    if (page === 'graph' || page === 'session') mark('graph')
  }

  function press(key) {
    if (ui.mode !== 'tui') return shellKey(key)

    if (ui.prompt !== null) {
      if (key === 'Escape') closePrompt()
      else if (key === 'Enter') submit()
      draw()
      return
    }

    sound('click')
    switch (key) {
      case 'ArrowDown': case 'j': case 'ArrowUp': case 'k': {
        const move = key === 'ArrowDown' || key === 'j' ? 1 : -1
        ui.track = false
        if (ui.page === 'queue') {
          ui.task = clamp(ui.task + move, 0, sim.tasks.length - 1)
          ui.follow = true
        } else if (ui.page === 'graph') {
          const at = STEPS.findIndex(step => step.id === ui.step)
          ui.step = STEPS[clamp(at + move, 0, STEPS.length - 1)].id
          ui.follow = false
        }
        follow()
        break
      }
      case 'Enter': case 'ArrowRight':
        if (ui.page === 'queue') {
          ui.track = false
          ui.follow = true
          follow()
          setPage('graph')
        } else if (ui.page === 'graph') {
          ui.track = false
          ui.follow = false
          setPage('session')
        } else if (ui.page === 'question' && key === 'Enter' && sim.question) openPrompt()
        break
      case 'Escape': case 'ArrowLeft':
        if (ui.page === 'session') setPage('graph')
        else if (ui.page === 'graph') setPage('queue')
        else if (ui.page !== 'queue') setPage(ui.back ?? 'queue')
        break
      case 'g':
        ui.track = true
        ui.follow = true
        follow()
        setPage('graph')
        break
      case 'h': case '?':
        if (!['question', 'help'].includes(ui.page)) ui.back = ui.page
        setPage(key === 'h' ? 'help' : 'question')
        break
      case 'p':
        if (sim.closed) break
        sim.paused = !sim.paused
        if (!sim.paused) settle()
        break
      case 'stop':
        say(tr('In a terminal Ctrl+C stops the run'))
        break
      case 'q':
        if (!ui.driver) leave()
        else if (sim.closed) exit()
        else hide()
        return
    }
    draw()
  }

  // The answer is typed into a real field, so any layout, paste or phone keyboard works.
  function openPrompt() {
    ui.prompt = ''
    input.value = ''
    input.focus({ preventScroll: true })
  }

  function closePrompt() {
    ui.prompt = null
    input.value = ''
    clearInterval(ui.typing)
    if (document.activeElement === input) tty.focus({ preventScroll: true })
  }

  function submit() {
    const text = ui.prompt.trim()
    if (!text || !sim.question) return

    closePrompt()
    answer(text)
    say(tr('The answer is recorded.'))
    setPage('queue')
    ui.task = QUESTION.task
    ui.track = false
    ui.follow = true
    follow()
    mark('answer')
    sound('tick')
  }

  // ---------------------------------------------------------------- tour

  function mark(step) {
    if (done.has(step)) return
    done.add(step)
    tourState()
  }

  function tourState() {
    const waiting = !sim?.question && !sim?.answered
    for (const [step, item] of tour) {
      item.classList.toggle('done', done.has(step))
      item.classList.toggle('waiting', step === 'answer' && waiting && !done.has(step))
    }
    // A hidden run makes reopening it the next thing to do.
    const hidden = ui.mode === 'shell' && view.running && !sim.closed
    const asked = ui.page === 'question' && sim?.question
    const next = hidden ? 'hide' : asked ? 'answer' : ['graph', 'answer', 'hide'].find(step => !done.has(step) && !(step === 'answer' && waiting))
    for (const [step, item] of tour) item.classList.toggle('now', step === next && view.running && !sim.closed)
    tour.get('hide').classList.toggle('done', done.has('hide') && !hidden)

    // After the run a step never tried restarts the scene.
    const over = sim?.closed && ui.mode !== 'tui'
    const text = {
      graph: over && !done.has('graph') ? tr('Again') : ui.page === 'graph' ? tr('Step session') : ui.page === 'session' || done.has('graph') ? tr('Opened') : tr('Open'),
      answer: done.has('answer') ? tr('Answer accepted')
        : !sim?.question ? tr('No question yet')
        : ui.mode !== 'tui' ? tr('Open ap watch')
        : ui.page !== 'question' ? tr('Open the question')
        : ui.prompt === null ? tr('Reply')
        : ui.prompt.trim() ? tr('Send')
        : tr('Insert an answer'),
      hide: hidden ? tr('Open ap watch') : over && !done.has('hide') ? tr('Again') : sim?.closed ? tr('Done') : done.has('hide') ? tr('Detach again') : tr('Detach')
    }
    for (const [step, item] of tour) {
      const label = find('.tour-act', item)
      if (label.textContent !== text[step]) label.textContent = text[step]
    }
  }

  // A tour step does the next keystroke for the reader.
  function act(step) {
    if (sim?.closed && ui.mode !== 'tui') {
      if (!done.has(step)) restart()
      return
    }
    if (ui.mode !== 'tui') {
      tty.focus({ preventScroll: true })
      if (!view.launched) launch(true)
      else if (view.running) reopen()
      return
    }
    if (step === 'graph') press(ui.page === 'queue' || ui.page === 'graph' ? 'Enter' : 'g')
    if (step === 'answer') {
      if (!sim.question) return
      if (ui.page !== 'question') press('?')
      else if (ui.prompt === null) press('Enter')
      else if (!ui.prompt.trim()) typeAnswer()
      else press('Enter')
    }
    // An open answer field takes q as a letter, so the step closes it first.
    if (step === 'hide') {
      if (ui.prompt !== null) closePrompt()
      press('q')
    }
    ;(ui.prompt === null ? tty : input).focus({ preventScroll: true })
  }

  function typeAnswer() {
    const chars = [...ANSWER]
    let i = 0
    clearInterval(ui.typing)
    ui.typing = setInterval(() => {
      if (ui.prompt === null || i >= chars.length) return clearInterval(ui.typing)
      ui.prompt += chars[i++]
      input.value = ui.prompt
      draw()
    }, quiet.matches ? 0 : 28)
  }

  function showToast(title, body) {
    toastTitle.textContent = title
    toastBody.textContent = body
    toast.hidden = false
    toast.classList.remove('in')
    void toast.offsetWidth
    toast.classList.add('in')
    clearTimeout(showToast.timer)
    showToast.timer = setTimeout(() => toast.classList.remove('in'), 6500)
  }

  function cue() {
    sound('ask')
    showToast('Autopilot', `${tr('An answer is needed')} · ${sim.tasks[QUESTION.task].key} ${sim.tasks[QUESTION.task].title} · ${PROJECT}`)
    tourState()
  }

  // ------------------------------------------------------------ lifecycle

  function shellKey(key) {
    if (key !== 'Enter') return
    if (!view.launched) launch(true)
    else if (shell.ready && view.running) reopen()
  }

  function reopen() {
    typeCommand('ap watch', watch)
  }

  function typeCommand(command, then) {
    clearInterval(shell.typing)
    shell.ready = true
    shell.typed = ''
    const chars = [...command]
    let i = 0
    shell.typing = setInterval(() => {
      if (i < chars.length) {
        shell.typed += chars[i++]
        draw()
        return
      }
      clearInterval(shell.typing)
      setTimeout(then, quiet.matches ? 0 : 380)
    }, quiet.matches ? 0 : Math.min(70, 1500 / chars.length))
  }

  function launch(focus) {
    if (focus) tty.focus({ preventScroll: true })
    if (view.launched) return
    view.launched = true
    typeCommand('ap run', () => {
      shell.history.push([...PROMPT, [BOLD, 'ap run']])
      shell.typed = ''
      shell.ready = false
      sim = fresh()
      view.running = true
      view.tick = 0
      Object.assign(ui, { mode: 'tui', driver: true, page: 'queue', task: 0, follow: true, track: true, scroll: 0, queueScroll: 0, prompt: null })
      settle()
      locate(true)
      follow()
      title('ap run')
      sound('boot')
      draw()
    })
  }

  // q in ap run frees the terminal, the run goes on in the background.
  function hide() {
    ui.mode = 'shell'
    ui.prompt = null
    shell.history.push([[PLAIN, tr('The run is in the background. To look at it open ap watch')]])
    shell.ready = true
    title('zsh')
    mark('hide')
    draw()
  }

  // The viewer opens the same run and answers questions too.
  function watch() {
    shell.history.push([...PROMPT, [BOLD, 'ap watch']])
    shell.typed = ''
    shell.ready = false
    Object.assign(ui, { mode: 'tui', driver: false, page: 'queue', follow: true, track: true, scroll: 0, prompt: null })
    locate(true)
    follow()
    title('ap watch')
    draw()
  }

  // q in ap watch closes the viewer only.
  function leave() {
    ui.mode = 'shell'
    ui.prompt = null
    shell.ready = true
    title('zsh')
    draw()
  }

  // The run is over: ap run leaves its screen at the next refresh, watch stays.
  function close(now) {
    sim.closed = true
    sound('done')
    restartButton.hidden = false
    showToast('Autopilot', `${tr('Completed')} · ${PROJECT}`)
    if (ui.mode === 'tui' && ui.driver) view.exitAt = now + (quiet.matches ? 0 : 3200)
  }

  // The first lines of the report that ap run prints at the end.
  function exit() {
    const steps = sim.tasks.length * STEPS.length
    shell.history.push(
      [[PLAIN, `${tr('Run {run}', { run: '…' })}  ·  ${tr('Git queue')}  ·  `], [GREEN, '✓ Completed']],
      [[PLAIN, tr('Done {ready} of {total}', { ready: steps, total: steps })]],
      [[PLAIN, `${tr('Files {files}', CHANGES)} · `], [GREEN, `+${CHANGES.added}`], [PLAIN, ' '], [RED, `−${CHANGES.removed}`]]
    )
    leave()
  }

  function restart() {
    clearInterval(shell.typing)
    clearInterval(ui.typing)
    Object.assign(shell, { history: [], typed: '', ready: true })
    Object.assign(view, { launched: false, running: false, exitAt: 0 })
    Object.assign(ui, { mode: 'shell', prompt: null, message: '' })
    done.clear()
    sim = fresh()
    restartButton.hidden = true
    toast.classList.remove('in')
    title('zsh')
    launch(true)
  }

  function title(command) {
    windowTitle.textContent = `~/work/${PROJECT} — ${command}`
  }

  // --------------------------------------------------------------- render

  function draw() {
    const lines = ui.mode === 'tui' ? frame(view.cols, view.rows, view.tick) : shellFrame(view.cols, view.rows, view.tick)
    const html = termui.paint(lines, ui.hover)
    if (html !== view.html) {
      view.html = html
      tty.innerHTML = html
    }
    tourState()
  }

  function step(now) {
    view.frame = 0
    const dt = view.last ? Math.min(.1, (now - view.last) / 1000) : 0
    view.last = now

    // The site's pause button stops this clock too. With reduced motion the run
    // still moves step by step, only spinners and the mark stand still.
    const paused = document.body.classList.contains('paused')
    if (view.running && !sim.closed && (!paused || quiet.matches)) {
      sim.t += dt * SPEED
      settle()
      if (finished()) close(now)
    }
    if (!paused && now - view.ticked >= FRAME) {
      view.tick++
      view.ticked = now
    }
    if (view.exitAt && now >= view.exitAt) {
      view.exitAt = 0
      exit()
    }

    if (ui.mode === 'tui') follow()
    draw()
    if (view.visible) view.frame = requestAnimationFrame(step)
    else view.last = 0
  }

  // The terminal keeps whole cells: font size follows the width, columns fill it.
  function fit() {
    const box = tty.parentElement
    const style = getComputedStyle(box)
    const room = box.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)
    const ratio = termui.ratio()

    // About 108 columns at the largest size the width allows, while the
    // window with its bars still fits the viewport. Extra width adds columns.
    // A phone gets a narrow terminal with readable type and airy rows instead
    // of many tiny columns: the screen already adapts to 40 columns.
    const narrow = room < 640
    const fitHeight = (innerHeight - 220) / (30 * 1.28)
    const font = narrow ? clamp(room / (48 * ratio), 11.5, 13.5) : clamp(Math.min(room / (108 * ratio), fitHeight), 12, 19)
    const cols = clamp(Math.floor(room / (font * ratio)), 40, 140)
    const rows = cols >= 70 ? 30 : 24
    const lead = narrow ? 1.55 : 1.28

    view.cols = cols
    view.rows = rows
    root.style.setProperty('--tty-font', font.toFixed(2) + 'px')
    root.style.setProperty('--tty-lead', lead)
    root.style.setProperty('--tty-cols', cols)
    root.style.setProperty('--tty-rows', rows)
    windowSize.textContent = `${cols}×${rows}`
    view.html = ''
    draw()
  }

  // -------------------------------------------------------------- events

  const KEYS = new Set(['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Enter', 'Escape', ...'gh?pqjk'])

  tty.addEventListener('keydown', event => {
    if (event.metaKey || event.ctrlKey || event.altKey) return
    // Only the keys of the screen are taken; the rest still scroll the page.
    const key = event.key

    // Keys typed while the answer is open land in its field.
    if (ui.prompt !== null && key !== 'Enter' && key !== 'Escape') {
      input.focus({ preventScroll: true })
      return
    }
    if (!KEYS.has(key)) return
    if (ui.mode !== 'tui' && key !== 'Enter') return
    event.preventDefault()
    press(key)
  })

  // On a phone the answer comes from the system keyboard through a hidden field.
  input.addEventListener('input', () => {
    if (ui.prompt === null) return
    ui.prompt = input.value
    draw()
  })
  input.addEventListener('keydown', event => {
    if (event.key !== 'Enter' && event.key !== 'Escape') return
    event.preventDefault()
    press(event.key)
  })

  tty.addEventListener('click', event => {
    const target = event.target.closest('[data-act]')
    if (ui.prompt !== null) input.focus({ preventScroll: true })
    else tty.focus({ preventScroll: true })
    if (!target) {
      if (ui.mode !== 'tui') shellKey('Enter')
      return
    }

    const [kind, value] = target.dataset.act.split(':')
    if (kind === 'key') {
      press(value)
      return
    }
    if (kind === 'task') {
      const index = Number(value)
      if (index === ui.task) press('Enter')
      else {
        ui.task = index
        ui.track = false
        ui.follow = true
        follow()
        sound('click')
        draw()
      }
    }
    if (kind === 'step') {
      ui.track = false
      if (ui.page === 'queue') {
        ui.step = value
        ui.follow = false
        setPage('session')
      } else if (value === ui.step) setPage('session')
      else {
        ui.step = value
        ui.follow = false
      }
      sound('click')
      draw()
    }
  })

  tty.addEventListener('pointermove', event => {
    const row = event.target.closest('.row')?.dataset.act ?? ''
    if (row === ui.hover) return
    ui.hover = row
    view.html = ''
    draw()
  })
  tty.addEventListener('pointerleave', () => {
    ui.hover = ''
    draw()
  })

  for (const [step, item] of tour) find('.tour-do', item)?.addEventListener('click', () => act(step))
  restartButton.addEventListener('click', restart)
  toast.addEventListener('click', () => {
    toast.classList.remove('in')
    if (ui.mode === 'tui' && sim.question) press('?')
    else if (ui.mode === 'shell' && sim.question) watch()
  })

  document.addEventListener('click', event => {
    const link = event.target.closest('[data-launch]')
    if (!link) return
    event.preventDefault()
    find('.window').scrollIntoView({ behavior: quiet.matches ? 'auto' : 'smooth', block: 'center' })
    setTimeout(() => launch(true), quiet.matches ? 0 : 700)
  })

  new IntersectionObserver(entries => {
    for (const entry of entries) {
      view.visible = entry.isIntersecting
      if (entry.intersectionRatio >= .45 && !view.launched) setTimeout(() => launch(false), quiet.matches ? 0 : 450)
      if (view.visible && !view.frame) view.frame = requestAnimationFrame(step)
    }
  }, { threshold: [0, .45] }).observe(tty)

  // Fitting changes the height of the observed box, so it runs on the next
  // frame and only when the width changed.
  let fitted = 0
  new ResizeObserver(([entry]) => {
    const width = entry.contentRect.width
    if (width !== fitted) requestAnimationFrame(() => {
      fitted = width
      fit()
    })
  }).observe(tty.parentElement)
  addEventListener('resize', fit)
  document.fonts.ready.then(fit)

  sim = fresh()
  title('zsh')
  root.classList.add('live')
  fit()
}

{
  const root = document.querySelector('.watch')
  if (root) runScreen(root)
}
