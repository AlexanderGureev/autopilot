// One message to an agent. The request is on screen from the start, the agent's
// commands turn its words into a graph, check the plan and fill the queue. The
// run itself goes on in the next section, in ap run. Nothing is called: the
// commands and the files repeat a real session, time is compressed.
function conversation(root) {
  const quiet = matchMedia('(prefers-reduced-motion: reduce)')
  const find = (selector, base = root) => base.querySelector(selector)
  const findAll = (selector, base = root) => [...base.querySelectorAll(selector)]

  const talk = find('.talk')
  const thread = find('.thread')
  const [request, tools, reply] = findAll('.thread > .msg')
  const toolsHead = find('.tools-head')
  const toolsTitle = find('.tools-title')
  const steps = findAll('.steps li', tools)
  const summaryTitle = toolsTitle.textContent

  const keys = ['code', 'arch', 'review', 'tests', 'commit']
  const flow = find('.flow')
  const wires = find('.wires')
  const ops = new Map(keys.map(key => [key, find(`.op[data-key="${key}"]`)]))
  const pair = find('.ops-pair')
  const edges = [['code', 'arch'], ['code', 'review'], ['arch', 'tests'], ['review', 'tests'], ['tests', 'commit']]
  const jobs = findAll('.job')
  const bell = find('.bell')
  const boardState = find('.board-state')
  const boardLoad = find('.board-load')
  const handoff = find('.handoff')

  const words = new Map(findAll('.word').map(word => [word.dataset.to, word]))
  const parts = new Map([
    ['code', [ops.get('code')]],
    ['pair', [pair, ops.get('arch'), ops.get('review')]],
    ['tests', [ops.get('tests')]],
    ['commit', [ops.get('commit')]],
    ['tasks', [find('.jobs')]],
    ['slots', [boardLoad]],
    ['notify', [bell]]
  ])
  const hovers = new Map([...parts, ['tasks', findAll('.task')]])

  const at = timeline()
  const paths = new Map()
  let clock = 0
  let played = false
  let visible = false
  let frame = 0
  let last = 0
  let folded = null

  // Every moment of the scene is a time on one clock, so any frame can be drawn from scratch.
  function timeline() {
    const at = { steps: [] }

    let t = .5
    for (const length of [.7, 2.4, .9, .8]) {
      at.steps.push([t, t + length])
      t += length + .15
    }

    const build = at.steps[1][0] + .25
    at.parts = {
      code: build,
      pair: build + .45,
      tests: build + .9,
      commit: build + 1.3,
      slots: build + 1.65,
      notify: build + 1.95,
      tasks: at.steps[3][0] + .1
    }
    at.jobs = jobs.map((_, i) => at.parts.tasks + .45 + i * .1)
    at.queued = at.steps[3][1]
    at.fold = at.queued + .5
    at.reply = at.queued + .7
    at.done = at.reply + .5
    return at
  }

  function set(element, name, value) {
    if (element.getAttribute(name) !== value) element.setAttribute(name, value)
  }

  function show(element, on) {
    element.classList.toggle('shown', on)
  }

  function render(t) {
    const before = thread.scrollHeight

    // The agent's commands, folded into one line once the queue is filled.
    show(tools, t >= at.steps[0][0])
    steps.forEach((step, i) => {
      show(step, t >= at.steps[i][0])
      set(step, 'data-state', t < at.steps[i][1] ? 'run' : 'done')
    })
    const fold = folded ?? t >= at.fold
    tools.classList.toggle('folded', fold)
    set(toolsHead, 'aria-expanded', String(!fold))
    set(toolsHead, 'data-state', t < at.queued ? 'run' : 'done')
    toolsTitle.textContent = t < at.queued ? tr('Building the workflow…') : summaryTitle
    show(reply, t >= at.reply)

    // Words of the request become the graph, the limit, the signal and the queue.
    for (const [key, time] of Object.entries(at.parts)) words.get(key).classList.toggle('used', t >= time)
    for (const key of ['code', 'tests', 'commit']) set(ops.get(key), 'data-on', String(t >= at.parts[key] + .45))
    for (const element of [pair, ops.get('arch'), ops.get('review')]) set(element, 'data-on', String(t >= at.parts.pair + .45))
    set(boardLoad, 'data-on', String(t >= at.parts.slots + .45))
    set(bell, 'data-on', String(t >= at.parts.notify + .45))
    jobs.forEach((job, i) => set(job, 'data-on', String(t >= at.jobs[i])))

    for (const [from, to] of edges) {
      paths.get(from + to)?.classList.toggle('on', ops.get(from).dataset.on === 'true' && ops.get(to).dataset.on === 'true')
    }

    const queued = t >= at.jobs.at(-1)
    boardState.textContent = queued ? tr(['{n} task in the queue', '{n} tasks in the queue'], { n: jobs.length }) : tr('The queue is empty')
    set(boardState, 'data-tone', queued ? 'idle' : '')
    set(handoff, 'data-on', String(t >= at.done))

    if (thread.scrollHeight !== before) thread.scrollTo({ top: thread.scrollHeight, behavior: quiet.matches ? 'auto' : 'smooth' })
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

  // Short flourishes fire only when the clock passes their moment, never on a jump.
  function cue(from, to) {
    const crossed = time => from < time && time <= to
    const sound = kind => typeof sfx === 'function' && sfx(kind)

    for (const [key, time] of Object.entries(at.parts)) {
      if (crossed(time)) fly(words.get(key), parts.get(key)[0])
    }
    at.steps.forEach(([, end]) => crossed(end) && sound('tick'))
    if (crossed(at.reply)) sound('done')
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

    if (dt < .25 && !quiet.matches) cue(from, clock)
    render(clock)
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
