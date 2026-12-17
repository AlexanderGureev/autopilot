// One message to an agent. The request is on screen from the start, the agent's
// commands turn its words into a graph, and the queue runs through it with up to
// three agents at once. Nothing is called: commands, graph and the order of work
// repeat a real session with maxParallel = 3, time is compressed.
function conversation(root) {
  const quiet = matchMedia('(prefers-reduced-motion: reduce)')
  const narrow = matchMedia('(max-width: 560px)')
  const find = (selector, base = root) => base.querySelector(selector)
  const findAll = (selector, base = root) => [...base.querySelectorAll(selector)]

  const talk = find('.talk')
  const thread = find('.thread')
  const [request, tools, started, question, reply, answer, summary] = findAll('.thread > .msg')
  const toolsHead = find('.tools-head')
  const toolsTitle = find('.tools-title')
  const steps = findAll('.steps li', tools)
  const answerStep = find('.steps p', answer)
  const summaryTitle = toolsTitle.textContent

  const keys = ['code', 'arch', 'review', 'tests', 'commit']
  const flow = find('.flow')
  const wires = find('.wires')
  const ops = new Map(keys.map(key => [key, find(`.op[data-key="${key}"]`)]))
  const pair = find('.ops-pair')
  const edges = [['code', 'arch'], ['code', 'review'], ['arch', 'tests'], ['review', 'tests'], ['tests', 'commit']]
  const jobs = findAll('.job')
  const ids = jobs.map(job => find('.task small', job).textContent.split(' · ')[0])
  const hashes = jobs.map(job => job.dataset.hash)
  const trails = jobs.map(job => new Map(findAll('.trail i', job).map(segment => [segment.dataset.k, segment])))
  const sayings = jobs.map(job => find('.say', job))
  const boardState = find('.board-state')
  const boardLoad = find('.board-load')
  const loadText = find('.load-text')
  const lamps = findAll('.slots i')
  const boardBranch = find('.board-branch b')
  const again = find('.again')

  const words = new Map(findAll('.word').map(word => [word.dataset.to, word]))
  const parts = new Map([
    ['code', [ops.get('code')]],
    ['pair', [pair, ops.get('arch'), ops.get('review')]],
    ['tests', [ops.get('tests')]],
    ['commit', [ops.get('commit')]],
    ['tasks', [find('.jobs')]],
    ['run', [boardState]],
    ['slots', [boardLoad]]
  ])
  const hovers = new Map([...parts, ['tasks', findAll('.task')]])

  const queue = schedule()
  const at = timeline()
  const tokens = new Map()
  const paths = new Map()
  let placed = ''
  let clock = 0
  let played = false
  let visible = false
  let frame = 0
  let last = 0
  let folded = null

  // A model of the queue under maxParallel = 3, ordered by the queue like the real
  // scheduler. Both checks repeat after a repair, and commits land in queue order.
  // Claude Code sends 011 back once; 012 waits for the owner's answer.
  function schedule() {
    const length = { arch: 1, review: 1.2, tests: .6, commit: .4, fix: 1 }
    const coding = [1.7, 2, 2.4, 1.8, 1.5]
    const slots = 3
    const answerDelay = 2.75
    const state = coding.map(() => Object.fromEntries(keys.map(key => [key, 'idle'])))
    const until = coding.map(() => ({}))
    const flags = coding.map(() => ({ asked: false, rejected: false, fixing: false, fixAt: 0, left: null }))
    const events = []
    let ask = null
    let t = 0

    const put = (job, key, value) => {
      state[job][key] = value
      events.push({ t, job, key, state: value })
    }
    const running = () => state.reduce((sum, nodes) => sum + keys.filter(key => nodes[key] === 'run' || nodes[key] === 'fix').length, 0)
    const settled = value => value === 'done' || value === 'back'

    while (state.some(nodes => nodes.commit !== 'done') && t < 60) {
      // Finish whatever is due.
      for (let job = 0; job < coding.length; job++) {
        for (const key of keys) {
          const value = state[job][key]
          if ((value !== 'run' && value !== 'fix') || t < until[job][key]) continue

          if (key === 'code' && job === 2 && !flags[job].asked) {
            flags[job].asked = true
            flags[job].left = 1
            ask = t
            put(job, 'code', 'ask')
            continue
          }

          const rejected = key === 'review' && job === 1 && !flags[job].rejected
          if (rejected) flags[job].rejected = true
          put(job, key, rejected ? 'back' : 'done')

          if (key === 'code') {
            put(job, 'arch', 'wait')
            put(job, 'review', 'wait')
          }
          if ((key === 'arch' || key === 'review') && settled(state[job].arch) && settled(state[job].review)) {
            if (state[job].arch === 'back' || state[job].review === 'back') {
              flags[job].fixing = true
              flags[job].fixAt = t + .6
              put(job, 'code', 'wait')
            } else {
              put(job, 'tests', 'wait')
            }
          }
          if (key === 'tests') put(job, 'commit', 'wait')
        }
      }

      // The answer returns 012 to the queue like any other ready step.
      if (ask !== null && state[2].code === 'ask' && t >= ask + answerDelay) put(2, 'code', 'queued')

      // Start ready steps in queue order while there are free slots.
      for (let job = 0; job < coding.length; job++) {
        for (const key of keys) {
          const value = state[job][key]
          const ready = value === 'wait' || value === 'queued' || (key === 'code' && value === 'idle')
          if (!ready || running() >= slots) continue
          if (key === 'commit' && job > 0 && state[job - 1].commit !== 'done') continue
          if (key === 'code' && flags[job].fixing && t < flags[job].fixAt) continue

          const fix = key === 'code' && flags[job].fixing
          if (fix) {
            flags[job].fixing = false
            put(job, 'arch', 'idle')
            put(job, 'review', 'idle')
          }

          until[job][key] = t + (key !== 'code' ? length[key] : fix ? length.fix : flags[job].left ?? coding[job])
          if (key === 'code') flags[job].left = null
          put(job, key, fix ? 'fix' : 'run')
        }
      }

      t = Math.round((t + .05) * 100) / 100
    }

    return { events, ask, end: t }
  }

  // Every moment of the scene is a time on one clock, so any frame can be drawn from scratch.
  function timeline() {
    const at = { steps: [] }

    let t = .5
    for (const length of [.7, 2.1, .8, .9, .8]) {
      at.steps.push([t, t + length])
      t += length + .15
    }

    const build = at.steps[1][0] + .25
    at.parts = {
      code: build,
      pair: build + .45,
      tests: build + .9,
      commit: build + 1.3,
      tasks: at.steps[3][0] + .1,
      run: at.steps[4][0] + .1,
      slots: at.steps[4][0] + .4
    }
    at.jobs = jobs.map((_, i) => at.parts.tasks + .45 + i * .1)
    at.run = at.steps[4][1]
    at.fold = at.run + .6
    at.started = at.run + .8
    at.ask = at.run + queue.ask + .35
    at.reply = at.ask + 1.3
    at.answer = [at.reply + .5, at.reply + 1.05]
    at.summary = at.run + queue.end + .35
    at.done = at.summary + .4
    return at
  }

  // States of every task at a moment of the run, and what each went through.
  function statesAt(t) {
    const states = jobs.map(() => ({ node: Object.fromEntries(keys.map(key => [key, 'idle'])), fixed: false, asked: false }))
    if (t < 0) return states

    for (const event of queue.events) {
      if (event.t > t) break
      const job = states[event.job]
      job.node[event.key] = event.state
      if (event.state === 'fix') job.fixed = true
      if (event.state === 'ask') job.asked = true
    }
    return states
  }

  // Where each task stands in the graph. A task in its checks is in two places at once.
  function placement(states) {
    const wanted = new Map()

    states.forEach(({ node }, job) => {
      const checking = node.code === 'done' && node.tests === 'idle'

      if (['run', 'fix', 'ask', 'queued'].includes(node.code)) wanted.set(`${job}:code`, node.code)
      for (const key of ['arch', 'review']) {
        if (['wait', 'run', 'back'].includes(node[key]) || (node[key] === 'done' && checking)) wanted.set(`${job}:${key}`, node[key])
      }
      for (const key of ['tests', 'commit']) {
        if (node[key] === 'wait' || node[key] === 'run') wanted.set(`${job}:${key}`, node[key])
      }
    })
    return wanted
  }

  const glyphs = { fix: ' ↺', ask: ' ?', back: ' ✗', done: ' ✓' }

  // Tokens move by FLIP: they are re-parented, then slide from where they were.
  function placeTokens(wanted, animate) {
    const before = new Map()
    if (animate) for (const [key, token] of tokens) before.set(key, token.getBoundingClientRect())

    const gone = []
    for (const [key, token] of tokens) {
      if (wanted.has(key)) continue
      gone.push({ key, token, rect: before.get(key) })
      token.remove()
      tokens.delete(key)
    }

    for (const [key, state] of wanted) {
      const [job, op] = key.split(':')
      const shelf = find('.toks', ops.get(op))
      let token = tokens.get(key)

      if (!token) {
        token = document.createElement('span')
        token.className = 'tok'
        token.dataset.job = job
        tokens.set(key, token)
      }

      set(token, 'data-state', state)
      token.textContent = ids[job] + (glyphs[state] ?? '')
      if (token.parentNode !== shelf) shelf.append(token)
    }

    // Tokens inside a step stay in queue order.
    for (const op of ops.values()) {
      const shelf = find('.toks', op)
      const sorted = [...shelf.children].sort((a, b) => a.dataset.job - b.dataset.job)
      if (sorted.some((token, i) => token !== shelf.children[i])) shelf.append(...sorted)
    }

    if (!animate) return

    const used = new Set()
    for (const [key, token] of tokens) {
      const now = token.getBoundingClientRect()
      const job = key.split(':')[0]
      let from = before.get(key)

      if (!from) {
        const source = gone.find(item => item.key.startsWith(job + ':') && item.rect && !used.has(item.key))
        if (source) {
          from = source.rect
          used.add(source.key)
        }
      }

      if (!from) {
        token.animate([{ opacity: 0, transform: 'scale(.5)' }, { opacity: 1, transform: 'none' }], { duration: 380, easing: 'cubic-bezier(.16, 1, .3, 1)' })
        continue
      }

      const dx = from.left - now.left
      const dy = from.top - now.top
      if (Math.abs(dx) + Math.abs(dy) > 1) token.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }], { duration: 620, easing: 'cubic-bezier(.65, 0, .35, 1)' })
    }

    // The other half of a split task joins its heir; a commit drops into the branch.
    for (const item of gone) {
      if (used.has(item.key) || !item.rect) continue
      const job = item.key.split(':')[0]
      const heir = [...tokens.entries()].find(([key]) => key.startsWith(job + ':'))
      const target = item.key.endsWith(':commit') ? boardBranch.getBoundingClientRect() : heir?.[1].getBoundingClientRect()
      ghost(item.token, item.rect, target)
    }
  }

  function ghost(token, from, to) {
    const copy = token.cloneNode(true)
    copy.classList.add('ghost')
    copy.style.left = from.left + 'px'
    copy.style.top = from.top + 'px'
    document.body.append(copy)

    const end = to ? `translate(${to.left - from.left}px, ${to.top - from.top}px) scale(.8)` : 'scale(.5)'
    copy.animate([{ transform: 'none', opacity: 1 }, { transform: end, opacity: 0 }], { duration: 620, easing: 'cubic-bezier(.65, 0, .35, 1)' }).finished.then(() => copy.remove())
  }

  // Wires follow the layout: left to right on a wide board, top to bottom on a phone.
  function wire() {
    const box = flow.getBoundingClientRect()

    for (const [from, to] of edges) {
      const a = ops.get(from).getBoundingClientRect()
      const b = ops.get(to).getBoundingClientRect()
      let path = paths.get(from + to)
      let d

      if (!path) {
        path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
        wires.append(path)
        paths.set(from + to, path)
      }

      if (b.left >= a.right - 1) {
        const x1 = a.right - box.left
        const y1 = a.top + a.height / 2 - box.top
        const x2 = b.left - box.left
        const y2 = b.top + b.height / 2 - box.top
        const c = (x2 - x1) / 2
        d = `M${x1} ${y1}C${x1 + c} ${y1} ${x2 - c} ${y2} ${x2} ${y2}`
      } else {
        const x1 = a.left + a.width / 2 - box.left
        const y1 = a.bottom - box.top
        const x2 = b.left + b.width / 2 - box.left
        const y2 = b.top - box.top
        const c = (y2 - y1) / 2
        d = `M${x1} ${y1}C${x1} ${y1 + c} ${x2} ${y2 - c} ${x2} ${y2}`
      }

      path.setAttribute('d', d)
      path.style.setProperty('--length', Math.ceil(path.getTotalLength()))
    }
    render(clock)
  }

  // What the queue row says about a task, in the words of `autopilot queue`.
  function saying(job, states) {
    const short = narrow.matches
    const { node, fixed, asked } = states[job]
    const { code, arch, review, tests, commit } = node
    const pick = (wide, small) => short ? small : wide

    if (commit === 'done') return ['ok', `✓ ${hashes[job]}` + (short ? '' : fixed ? ' · после правок' : asked ? ' · ответ Q7' : '')]
    if (commit === 'run') return ['busy', 'коммит']
    if (commit === 'wait' && job > 0 && states[job - 1].node.commit !== 'done') return ['', pick(`○ коммит после ${ids[job - 1]}`, `○ после ${ids[job - 1]}`)]
    if (commit === 'wait' || tests === 'wait') return ['', pick('○ ждёт исполнителя', '○ ждёт')]
    if (tests === 'run') return ['busy', 'npm test']
    if (code === 'fix') return ['busy', pick('↺ Codex правит замечания', '↺ правит')]
    if (code === 'ask') return ['ask', pick('? вопрос Q7, ждёт вас', '? Q7')]
    if (code === 'queued') return ['', pick('○ ответ есть, ждёт исполнителя', '○ ждёт')]
    if (arch === 'back' || review === 'back') return ['bad', pick('✗ замечания от Claude Code', '✗ замечания')]
    if (arch === 'run' && review === 'run') return ['busy', pick('Codex и Claude Code проверяют', 'проверяют')]
    if (review === 'run') return ['busy', pick('Claude Code проверяет', 'ревью')]
    if (arch === 'run') return ['busy', pick('Codex проверяет архитектуру', 'архитектура')]
    if (arch === 'wait' || review === 'wait') return ['', pick('○ ждёт исполнителя', '○ ждёт')]
    if (code === 'run') return ['busy', pick('Codex пишет код', 'пишет')]
    return ['', pick('○ в очереди', '○ очередь')]
  }

  function set(element, name, value) {
    if (element.getAttribute(name) !== value) element.setAttribute(name, value)
  }

  function show(element, on) {
    element.classList.toggle('shown', on)
  }

  function render(t, animate = false) {
    const before = thread.scrollHeight

    // The agent's commands, folded into one line once the queue is running.
    show(tools, t >= at.steps[0][0])
    steps.forEach((step, i) => {
      show(step, t >= at.steps[i][0])
      set(step, 'data-state', t < at.steps[i][1] ? 'run' : 'done')
    })
    const fold = folded ?? t >= at.fold
    tools.classList.toggle('folded', fold)
    set(toolsHead, 'aria-expanded', String(!fold))
    set(toolsHead, 'data-state', t < at.run ? 'run' : 'done')
    toolsTitle.textContent = t < at.run ? 'Собираю конвейер…' : summaryTitle

    show(started, t >= at.started)
    show(question, t >= at.ask)
    show(reply, t >= at.reply)
    show(answer, t >= at.answer[0])
    set(answerStep, 'data-state', t < at.answer[1] ? 'run' : 'done')
    show(summary, t >= at.summary)

    // Words of the request become the graph, the queue, the run and its limit.
    for (const [key, time] of Object.entries(at.parts)) words.get(key).classList.toggle('used', t >= time)
    for (const key of ['code', 'tests', 'commit']) set(ops.get(key), 'data-on', String(t >= at.parts[key] + .45))
    for (const element of [pair, ops.get('arch'), ops.get('review')]) set(element, 'data-on', String(t >= at.parts.pair + .45))
    set(boardLoad, 'data-on', String(t >= at.parts.slots + .45))
    jobs.forEach((job, i) => set(job, 'data-on', String(t >= at.jobs[i])))

    // The run: tokens in the graph, rows in the queue, all read from one schedule.
    const states = statesAt(t < at.run ? -1 : t - at.run)
    const wanted = placement(states)
    const signature = [...wanted].join()
    if (signature !== placed) {
      placed = signature
      placeTokens(wanted, animate)
    }

    let busy = 0
    let delivered = 0
    for (const { node } of states) {
      busy += keys.filter(key => node[key] === 'run' || node[key] === 'fix').length
      if (node.commit === 'done') delivered++
    }

    for (const [key, op] of ops) {
      const passed = states.filter(({ node }) => node[key] === 'done').length
      const text = passed ? `✓ ${passed}` : ''
      const count = find('em', op)
      if (count.textContent !== text) count.textContent = text
      op.classList.toggle('busy', [...wanted].some(([token, state]) => token.endsWith(':' + key) && (state === 'run' || state === 'fix')))
    }

    for (const [from, to] of edges) {
      const path = paths.get(from + to)
      path?.classList.toggle('on', ops.get(from).dataset.on === 'true' && ops.get(to).dataset.on === 'true')
      path?.classList.toggle('live', ops.get(to).classList.contains('busy'))
    }

    jobs.forEach((_, job) => {
      const [tone, text] = saying(job, states)
      set(sayings[job], 'data-tone', tone)
      if (sayings[job].textContent !== text) sayings[job].textContent = text

      for (const [key, segment] of trails[job]) {
        const state = states[job].node[key]
        set(segment, 'data-state', state === 'queued' ? 'wait' : state)
      }
    })

    const asking = t >= at.ask && t < at.answer[1]
    const status = t < at.jobs[0] ? ['', '', 'очередь пуста']
      : t < at.run ? ['idle', '○ Waiting', 'исполнителей 0']
      : delivered === jobs.length ? ['ok', '✓ Completed', 'исполнителей 0']
      : asking ? ['ask', '? Needs attention  Q7', `исполнителей ${busy}`]
      : ['busy', '▶ Running', `исполнителей ${busy}`]

    set(boardState, 'data-tone', status[0])
    boardState.textContent = status[1]
    loadText.textContent = status[2]
    lamps.forEach((lamp, i) => lamp.classList.toggle('on', i < busy))
    boardBranch.textContent = `${delivered}/${jobs.length}`
    again.hidden = quiet.matches || t < at.done

    if (thread.scrollHeight !== before) thread.scrollTo({ top: thread.scrollHeight, behavior: quiet.matches ? 'auto' : 'smooth' })
  }

  // Short flourishes fire only when the clock passes their moment, never on a jump.
  function cue(from, to) {
    const crossed = time => from < time && time <= to
    const sound = kind => typeof sfx === 'function' && sfx(kind)

    for (const [key, time] of Object.entries(at.parts)) {
      if (crossed(time)) fly(words.get(key), parts.get(key)[0])
    }
    at.steps.forEach(([, end]) => crossed(end) && sound('tick'))
    if (crossed(at.ask)) sound('ask')
    if (crossed(at.summary)) sound('done')

    for (const event of queue.events) {
      if (event.key === 'commit' && event.state === 'done' && crossed(at.run + event.t)) sound('tick')
    }
  }

  // A copy of the words travels from the message to the part of the board it created.
  function fly(word, target) {
    if (quiet.matches || !word || !target) return

    // A phrase can wrap; it takes off from where it begins.
    const from = word.getClientRects()[0]
    const to = target.getBoundingClientRect()
    const flyer = document.createElement('span')
    flyer.className = 'flyer'
    flyer.textContent = word.textContent
    document.body.append(flyer)

    const dx = to.left + to.width / 2 - (from.left + flyer.offsetWidth / 2)
    const dy = to.top + to.height / 2 - (from.top + from.height / 2)
    flyer.style.left = from.left + 'px'
    flyer.style.top = from.top + 'px'
    flyer.animate([
      { transform: 'translate(0, 0) scale(1)', opacity: 0 },
      { transform: 'translate(0, -6px) scale(1.04)', opacity: 1, offset: .15 },
      { transform: `translate(${dx}px, ${dy}px) scale(.7)`, opacity: .9, offset: .85 },
      { transform: `translate(${dx}px, ${dy}px) scale(.6)`, opacity: 0 }
    ], { duration: 640, easing: 'cubic-bezier(.65, 0, .35, 1)' }).finished.then(() => flyer.remove())
  }

  function advance(dt) {
    const from = clock
    clock = Math.min(at.done, clock + dt)

    const smooth = dt < .25 && !quiet.matches
    if (smooth) cue(from, clock)
    render(clock, smooth)
  }

  function tick(now) {
    frame = 0
    const dt = last ? Math.min(.1, (now - last) / 1000) : 0
    last = now

    if (!document.body.classList.contains('paused')) advance(dt)
    if (visible && played && clock < at.done) frame = requestAnimationFrame(tick)
    else last = 0
  }

  function play() {
    if (!frame) frame = requestAnimationFrame(tick)
  }

  function restart() {
    clock = 0
    folded = null
    played = true
    render(0)
    play()
  }

  // Pointing at a word lights what it became, and the other way round.
  for (const [key, word] of words) {
    const group = [word, ...hovers.get(key)]
    for (const element of group) {
      element.addEventListener('pointerenter', () => group.forEach(item => item.classList.add('hot')))
      element.addEventListener('pointerleave', () => group.forEach(item => item.classList.remove('hot')))
    }
  }

  toolsHead.addEventListener('click', () => {
    folded = !tools.classList.contains('folded')
    render(clock)
  })
  again.addEventListener('click', restart)
  narrow.addEventListener('change', () => render(clock))
  quiet.addEventListener('change', () => {
    if (quiet.matches) clock = at.done
    render(clock)
  })

  new IntersectionObserver(entries => {
    for (const entry of entries) {
      visible = entry.isIntersecting
      if (entry.intersectionRatio >= .35) played = true
      if (visible && played) play()
    }
  }, { threshold: [0, .35] }).observe(talk)

  new ResizeObserver(wire).observe(flow)
  document.fonts.ready.then(wire)

  show(request, true)
  root.classList.add('live')
  if (quiet.matches) {
    clock = at.done
    played = true
  }
  render(clock)
}

{
  const root = document.querySelector('.chat')
  if (root) conversation(root)
}
