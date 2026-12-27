const find = (selector, root = document) => root.querySelector(selector)
const findAll = (selector, root = document) => [...root.querySelectorAll(selector)]
const motion = find('#motion')
const sound = find('#sound')
const compact = matchMedia('(max-width: 760px), (max-aspect-ratio: 1/1)')
const quiet = matchMedia('(prefers-reduced-motion: reduce)')
let paused = quiet.matches

function clamp(value, low = 0, high = 1) {
  return Math.max(low, Math.min(high, value))
}

function mix(a, b, t) {
  return a + (b - a) * t
}

function ease(t, a, b) {
  const u = clamp((t - a) / (b - a))
  return u * u * (3 - 2 * u)
}

// Short, resonant notes mark each handoff. Audio starts only on a button press.
let audio
let lastBeat = -1

function score(seconds) {
  const beat = Math.floor(seconds / 1.94 * 8)
  if (!audio || audio.state !== 'running' || lastBeat === beat) return
  lastBeat = beat

  const bar = [0, 2, 4, 1][Math.floor(beat / 8) % 4]
  const notes = [110, 164.81, 220, 277.18, 329.63, 440, 659.25, 880]
  const start = audio.currentTime

  function note(pitch, length, volume, type = 'sine') {
    const voice = audio.createOscillator()
    const gain = audio.createGain()

    voice.type = type
    voice.frequency.value = pitch
    gain.gain.setValueAtTime(0, start)
    gain.gain.linearRampToValueAtTime(volume, start + Math.min(.028, length / 12))
    gain.gain.exponentialRampToValueAtTime(.0001, start + length)
    voice.connect(gain).connect(audio.destination)
    voice.start(start)
    voice.stop(start + length)
  }

  if (beat % 8 === 0) note(notes[bar] / 2, 3.2, .085)
  if (beat % 4 === 2) note(73.42, .21, .051, 'triangle')
  if (beat % 2 === 1) note(1260, .048, .008, 'triangle')
  if (beat % 3 !== 0) note(notes[(bar + beat % 7) % 8], 1.12, .033)
}

// Short synthetic sounds for events on the page. They play only while the sound is on.
function sfx(kind) {
  if (!audio || audio.state !== 'running') return

  const now = audio.currentTime

  function tone(type, from, to, length, volume, delay = 0) {
    const voice = audio.createOscillator()
    const gain = audio.createGain()
    const start = now + delay

    voice.type = type
    voice.frequency.setValueAtTime(from, start)
    voice.frequency.exponentialRampToValueAtTime(to, start + length)
    gain.gain.setValueAtTime(0, start)
    gain.gain.linearRampToValueAtTime(volume, start + Math.min(.012, length / 6))
    gain.gain.exponentialRampToValueAtTime(.0001, start + length)
    voice.connect(gain).connect(audio.destination)
    voice.start(start)
    voice.stop(start + length + .02)
  }

  const kinds = {
    tick: () => tone('triangle', 2300, 1700, .035, .018),
    click: () => tone('square', 900, 150, .07, .03),
    low: () => tone('sine', 150, 92, .38, .09),
    ask: () => {
      tone('sine', 660, 660, .2, .035)
      tone('sine', 880, 880, .26, .035, .13)
    },
    done: () => [523.25, 659.25, 783.99].forEach((pitch, i) => tone('sine', pitch, pitch, .9, .03, i * .07)),
    cut: () => {
      tone('sine', 95, 32, .7, .16)
      tone('sawtooth', 120, 40, .25, .025)
    },
    boot: () => {
      tone('sawtooth', 60, 220, .9, .018)
      tone('sine', 220, 440, .6, .03, .5)
    }
  }
  kinds[kind]?.()
}

const soundButtons = [sound, find('.island-sound')]

function syncAudio() {
  if (!audio) return
  if (document.hidden || paused || sound.getAttribute('aria-pressed') !== 'true') audio.suspend()
  else audio.resume()
}

function setSound(on) {
  audio ??= new AudioContext()
  soundButtons.forEach(button => button.setAttribute('aria-pressed', on))
  find('.sound-state').textContent = on ? tr('Sound on') : tr('Sound off')
  if (on && paused) toggleMotion(false)
  else syncAudio()
}

soundButtons.forEach(button => button.addEventListener('click', () => setSound(sound.getAttribute('aria-pressed') !== 'true')))

function toggleMotion(stop) {
  paused = stop
  document.body.classList.toggle('paused', stop)
  motion.title = stop ? tr('Start the animation') : tr('Pause the animation')
  motion.setAttribute('aria-label', motion.title)
  find('use', motion).setAttribute('href', stop ? '#play' : '#pause')
  syncAudio()
  requestDraw()
}

motion.addEventListener('click', () => toggleMotion(!paused))
quiet.addEventListener('change', e => toggleMotion(e.matches))

const canvas = find('canvas')
const scene = factory(canvas)
const hero = find('.hero')
const viewport = find('.stage')
const focusFrame = find('.focus')
const focusLabel = find('.focus-label')
const chatSection = find('.chat')
const runSection = find('.watch')
const processSection = find('.process')
const pin = find('.process-pin')
const slides = findAll('.slides article')
const dial = findAll('.dial li')
const rooms = [
  { x: 208, y: 396, span: 291, label: 'Codex' },
  { x: 663, y: 405, span: 283, label: tr('Codex and Claude Code') },
  { x: 328, y: 658, span: 271, label: 'npm test' },
  { x: 660, y: 741, span: 299, label: 'Git' }
]
const roomMap = find('.rooms')
const roomLinks = findAll('.rooms a')
const current = { ...rooms[0] }
let page = -1
let path = 0
let previousTime
let elapsed = .75
let intro = null
let frame = 0
let geometry
let dirty = true
let live = true
let lastScroll

// Titles roll inside a mask, code lines arrive one after another.
slides.forEach(slide => {
  slide.hidden = false
  const title = find('h2', slide)
  title.innerHTML = '<span>' + title.innerHTML + '</span>'
  const code = find('pre code', slide)
  code.innerHTML = code.innerHTML.split('\n').map((line, i) => `<span class="ln" style="--i:${i}">${line || ' '}</span>`).join('')
})

function setPage(index) {
  if (index === page) return

  page = index
  slides.forEach((slide, i) => {
    slide.classList.toggle('on', i === page)
    slide.classList.toggle('past', page >= 0 && i < page)
    slide.inert = i !== page
  })
  find('.back').disabled = page <= 0
  find('.next').disabled = page >= rooms.length - 1

  const room = rooms[Math.max(0, page)]
  focusLabel.innerHTML = `<b>0${Math.max(0, page) + 1}</b><span>${room.label}</span>`
}

// Scrolling, not a timer, decides which room is in view.
function scrollToRoom(index) {
  const { processTop, span } = geometry
  const target = processTop + span * clamp(index / (rooms.length - 1))
  scrollTo({ top: target + 2, behavior: quiet.matches ? 'auto' : 'smooth' })
}

roomLinks.forEach((link, index) => {
  link.addEventListener('click', event => {
    event.preventDefault()
    scrollToRoom(index)
  })
})
roomMap.addEventListener('focusin', event => {
  if (event.target.matches(':focus-visible') && hero.offsetHeight > viewport.clientHeight) {
    hero.scrollIntoView({ block: 'end', behavior: 'instant' })
  }
})

find('.next').addEventListener('click', () => scrollToRoom(page + 1))
find('.back').addEventListener('click', () => scrollToRoom(page - 1))
find('.slide-nav').addEventListener('keydown', e => {
  if (e.key === 'ArrowLeft') scrollToRoom(page - 1)
  if (e.key === 'ArrowRight') scrollToRoom(page + 1)
})

function layout() {
  const width = viewport.clientWidth
  const height = viewport.clientHeight
  const heroHeight = hero.offsetHeight
  const textBottom = find('.intro').getBoundingClientRect().bottom + scrollY
  const size = compact.matches ? Math.min(width * 1.09, heroHeight - textBottom - 38) : Math.min(width * .64, height)
  const scale = Math.min(Math.max(1.25, window.devicePixelRatio), 2, 2900 / Math.max(width, height))
  const processTop = processSection.getBoundingClientRect().top + scrollY
  const chatTop = chatSection.getBoundingClientRect().top + scrollY

  canvas.width = Math.round(width * scale)
  canvas.height = Math.round(height * scale)
  geometry = {
    width, height, heroHeight, size, processTop,
    chatTop, chatBottom: runSection.getBoundingClientRect().bottom + scrollY,
    span: processSection.offsetHeight - pin.offsetHeight,
    pinHeight: pin.offsetHeight,
    x: compact.matches ? width * .505 : width * .713,
    y: compact.matches ? textBottom + 7 : (height - size) * .5,
    targetX: focusFrame.offsetLeft + focusFrame.offsetWidth / 2,
    targetY: focusFrame.offsetTop + focusFrame.offsetHeight / 2,
    targetSize: focusFrame.offsetWidth
  }
  roomLinks.forEach((link, index) => {
    const room = rooms[index]
    const scale = size / 900
    link.style.left = geometry.x + (room.x - 450) * scale + 'px'
    link.style.top = geometry.y + room.y * scale + 'px'
    link.style.width = (room.span - 61) * scale + 'px'
    link.style.height = (room.height ?? 200) * scale + 'px'
  })

  lastScroll = null
  dirty = false
}

const pointer = { x: 0, y: 0, lightX: -300, lightY: 0 }
let cursor = null
addEventListener('pointermove', event => {
  if (event.pointerType === 'mouse') cursor = event
})
document.documentElement.addEventListener('pointerleave', () => cursor = null)

// The camera rides along the rooms and pulls back halfway between two of them.
function frameRoom(position) {
  const last = rooms.length - 1
  const i = Math.min(Math.floor(position), last - 1)
  const local = quiet.matches ? Math.round(position - i) : ease(position - i, .22, .78)
  const a = rooms[i]
  const b = rooms[i + 1]

  return {
    x: mix(a.x, b.x, local),
    y: mix(a.y, b.y, local),
    span: mix(a.span, b.span, local) * (1 + .62 * Math.sin(Math.PI * local))
  }
}

function draw(now) {
  frame = 0
  if (dirty) layout()

  const { width, height, heroHeight, size, x, y, targetX, targetY, targetSize, processTop, span, pinHeight, chatTop, chatBottom } = geometry

  // The conversation and the run screen slide over the shaft like a sheet; while
  // they cover the whole screen there is nothing to draw. Scrolling wakes the scene up again.
  if (scrollY >= chatTop && scrollY + height <= chatBottom) {
    previousTime = null
    lastScroll = null
    return
  }

  // The hero leaves first; the camera flies into the rooms only when the example comes in.
  const leave = (scrollY + height - heroHeight) / height
  const t = (scrollY + height - processTop) / height
  const progress = quiet.matches ? Number(t > .5) : ease(t, .14, .96)
  const delta = previousTime ? Math.min(.06, (now - previousTime) / 1000) : 0
  previousTime = now

  if (!paused) {
    elapsed += delta
    score(elapsed)
  }

  // Follow the page with a little inertia so a wheel notch reads as a camera move.
  const travel = clamp((scrollY - processTop) / span) * (rooms.length - 1)
  const smoothing = quiet.matches ? 1 : 1 - Math.exp(-delta * 7)
  path = Math.abs(path - travel) < .0005 ? travel : mix(path, travel, smoothing)
  const moving = path !== travel
  Object.assign(current, frameRoom(path))

  setPage(t > .55 ? Math.round(travel) : -1)
  dial.forEach((item, i) => {
    item.style.setProperty('--fill', t > .55 ? clamp(travel + 1 - i) : 0)
    item.classList.toggle('on', t > .55 && i === Math.round(travel))
  })

  // Track one point in world space as the framing changes from the graph to a room.
  const pinTop = Math.min(Math.max(scrollY, processTop), processTop + processSection.offsetHeight - pinHeight) - scrollY
  const zoom = size / 900
  const ratio = mix(zoom, targetSize / current.span, progress)
  const heroY = y - Math.min(scrollY, heroHeight - height)
  const cx = mix(x + (current.x - 450) * zoom, targetX, progress)
  const cy = mix(heroY + current.y * zoom, pinTop + targetY, progress)
  const view = { width: width / ratio, x: current.x - cx / ratio, y: current.y - cy / ratio }
  const hover = cursor && !paused && !quiet.matches
  pointer.x = mix(pointer.x, hover ? cursor.clientX / width * 2 - 1 : 0, .09)
  pointer.y = mix(pointer.y, hover ? cursor.clientY / height * 2 - 1 : 0, .09)
  pointer.lightX = hover ? view.x + cursor.clientX / ratio : -300
  pointer.lightY = hover ? view.y + cursor.clientY / ratio : 0

  const close = quiet.matches ? progress : ease(t, .1, .68)
  const aperture = mix(size * 1.27, targetSize * .592, close)
  view.radius = Math.max(aperture, targetSize) / ratio
  view.center = current
  view.changed = lastScroll !== scrollY || moving

  if (view.changed) {
    const top = -view.y * ratio
    const bottom = top + ratio * 900
    const vignette = 'radial-gradient(circle ' + aperture + 'px at ' + cx + 'px ' + cy + 'px, #000 69%, transparent 100%)'
    const fade = 'linear-gradient(transparent ' + top + 'px, black ' + (top + 69 * ratio) + 'px, black ' + (bottom - 50 * ratio) + 'px, transparent ' + bottom + 'px)'

    viewport.style.maskImage = [close ? vignette : '', top > 0 || bottom < height ? fade : ''].filter(Boolean).join(',')
    // The scene stays pinned while the hero copy starts to scroll away.
    roomMap.inert = leave > .14
    roomMap.style.translate = '0 ' + Math.min(.14, Math.max(0, leave)) * height + 'px'
    find('.controls').inert = leave > (compact.matches ? .16 : .38)
    find('.intro').inert = leave > .445
    hero.style.setProperty('--show', 1 - ease(leave, .21, .445))
    hero.style.setProperty('--player', 1 - ease(leave, .02, compact.matches ? .16 : .38))
    processSection.style.setProperty('--show', ease(t, .572, .776))
    lastScroll = moving ? null : scrollY
  }

  const power = intro === null ? 0 : quiet.matches ? 1 : clamp((elapsed - intro) / 2.2)
  scene.draw(elapsed, view, pointer, power)
  if (!paused || moving || power < 1) requestDraw()
}

function requestDraw() {
  if (!frame && live && !document.hidden) frame = requestAnimationFrame(draw)
}

function resize() {
  dirty = true
  requestDraw()
}

new ResizeObserver(resize).observe(find('main'))
addEventListener('resize', resize)
addEventListener('scroll', requestDraw, { passive: true })
document.fonts.ready.then(resize)
scene.ready.then(requestDraw, () => {})
document.addEventListener('visibilitychange', () => {
  syncAudio()
  requestDraw()
})
new IntersectionObserver(([entry]) => {
  live = entry.isIntersecting && entry.intersectionRatio > 0
  syncAudio()
  requestDraw()
}, { threshold: .001 }).observe(viewport)

toggleMotion(paused)

// The lights come on once the scene and the type are ready, never later than a second.
Promise.race([
  Promise.all([document.fonts.ready, scene.ready.catch(() => {})]),
  new Promise(done => setTimeout(done, 1100))
]).then(() => {
  intro = elapsed
  document.body.classList.add('on')
  requestDraw()
})

// The primary buttons keep a soft light under the pointer.
findAll('.primary').forEach(button => {
  button.addEventListener('pointermove', event => {
    const box = button.getBoundingClientRect()
    button.style.setProperty('--mx', event.clientX - box.left + 'px')
    button.style.setProperty('--my', event.clientY - box.top + 'px')
  })
})

// Section titles rise out of a mask the first time they are seen, and the mono
// captions decode like a terminal catching up.
const glyphs = '▮▯░▒/\\|<>_=+01'
const reveals = findAll('.chat-head h2, .watch-head h2, .bench-head h2, .resume h2, .start h2')
const captions = findAll('main .eyebrow').filter(caption => !caption.closest('.hero'))

for (const title of reveals) {
  title.classList.add('reveal')
  title.innerHTML = '<span>' + title.innerHTML + '</span>'
}

function decode(caption) {
  const text = caption.textContent
  const begin = performance.now()

  function step(now) {
    const done = clamp((now - begin) / 650) * text.length
    caption.textContent = [...text].map((char, i) => i < done || char === ' ' ? char : glyphs[Math.floor(Math.random() * glyphs.length)]).join('')
    if (done < text.length) requestAnimationFrame(step)
  }

  if (!quiet.matches) requestAnimationFrame(step)
}

const seen = new IntersectionObserver(entries => {
  for (const entry of entries) {
    if (!entry.isIntersecting) continue
    seen.unobserve(entry.target)
    entry.target.classList.add('seen')
    if (entry.target.classList.contains('eyebrow')) decode(entry.target)
  }
}, { threshold: .35 })
;[...reveals, ...captions].forEach(element => seen.observe(element))

// Scroll progress of a tall section with a pinned child.
function pinned(section) {
  const box = section.getBoundingClientRect()
  return clamp(-box.top / Math.max(1, box.height - innerHeight))
}

// Watches a block only while it is on screen.
function whileVisible(element, onFrame) {
  let visible = false
  let id = 0

  function tick(now) {
    id = 0
    onFrame(now)
    if (visible) id = requestAnimationFrame(tick)
  }

  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting
    if (visible && !id) id = requestAnimationFrame(tick)
  }).observe(element)
}

// Manifesto: words light up as you read; the chain beside them is your manual
// work until the answer arrives and Autopilot takes it over.
const glue = find('.glue')
const glueText = find('.glue-text')
const flow = find('.glue-flow')
const stops = findAll('.stop', flow)
const links = findAll('.link', flow)
const words = []

for (const node of [...glueText.childNodes]) {
  if (node.nodeType === Node.TEXT_NODE) {
    const fragment = document.createDocumentFragment()
    for (const part of node.textContent.split(/(\s+)/)) {
      if (!part) continue
      if (/^\s+$/.test(part)) {
        fragment.append(part)
        continue
      }
      const word = document.createElement('span')
      word.textContent = part
      fragment.append(word)
      words.push(word)
    }
    node.replaceWith(fragment)
  } else {
    words.push(node)
  }
}

const chips = findAll('.chip', glueText)
const marks = chips.map(chip => words.indexOf(chip))

let gluePosition = -1

whileVisible(glue, () => {
  const p = pinned(glue)
  if (p === gluePosition) return
  gluePosition = p

  const reading = quiet.matches ? 1 : clamp((p - .04) / .6)
  const done = quiet.matches ? 1 : ease(p, .66, .8)
  const front = reading * (words.length + 3)

  words.forEach((word, i) => {
    const lit = clamp((front - i) / 3)
    word.style.setProperty('--lit', lit)
    if (word.classList.contains('chip')) word.classList.toggle('lit', lit > .6)
  })

  stops.forEach((stop, i) => {
    const lit = clamp((front - marks[i]) / 3)
    stop.style.setProperty('--lit', lit)
    stop.classList.toggle('lit', lit > .6)
  })
  links.forEach((link, i) => {
    link.style.setProperty('--draw', clamp((front - marks[i] - 2) / Math.max(1, marks[i + 1] - marks[i])))
  })

  flow.classList.toggle('auto', done > .5)
  glue.style.setProperty('--reveal', done)
})

// The page is a run: every section is a step on the rail, and the status line
// on top reports it the way `autopilot watch` would.
const hud = find('.hud')
const rail = find('.rail')
const railItems = findAll('.rail li')
const sections = railItems.map(item => find(find('a', item).getAttribute('href')))
const titles = [tr('One message to the agent'), tr('One screen, the whole queue'), tr('Example: from a task to a commit'), tr('What changes'), tr('Sandbox'), tr('Reliability'), tr('Quick start')]
const island = find('.island')
const islandState = find('.island-state')
const islandStep = find('.island-step')
const islandCount = find('.island-count')
const islandClock = find('.island-clock')
const finale = find('.finale')
const run = { active: -1, started: null, finished: null, override: null }

function stamp(ms) {
  const s = Math.max(0, Math.floor(ms / 1000))
  return String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
}

function nodeTop(index) {
  return index / (railItems.length - 1) * (rail.clientHeight - 9)
}

// A packet carries the finished step down to the next one.
function carry(from, to) {
  if (quiet.matches || from < 0) return

  const packet = document.createElement('b')
  packet.className = 'rail-packet'
  rail.append(packet)
  packet.animate([
    { transform: `translateY(${nodeTop(from)}px) rotate(0deg)` },
    { transform: `translateY(${nodeTop(to)}px) rotate(270deg)` }
  ], { duration: 650, easing: 'cubic-bezier(.65, 0, .35, 1)' }).finished.then(() => packet.remove())
}

function flash(element, className, time) {
  element.classList.remove(className)
  void element.offsetWidth
  element.classList.add(className)
  setTimeout(() => element.classList.remove(className), time)
}

function report() {
  const middle = innerHeight * .5
  const boxes = sections.map(section => section.getBoundingClientRect())
  const done = finale.getBoundingClientRect().top < innerHeight * .7
  let active = -1

  boxes.forEach((box, i) => {
    if (box.top <= middle) active = i
  })

  const box = boxes[Math.max(0, active)]
  const fraction = active < 0 ? 0 : clamp((middle - box.top) / box.height)
  const progress = done ? 1 : active < 0 ? 0 : Math.min(1, (active + fraction) / (railItems.length - 1))

  // A step finishes when the next one starts.
  if (active > run.active && run.active >= 0) {
    carry(run.active, active)
    flash(island, 'pulse', 900)
    sfx('tick')
  }
  if (active >= 0 && run.started === null) run.started = performance.now()
  if (done && run.finished === null) {
    run.finished = performance.now()
    sfx('done')
  }
  if (!done) run.finished = null
  run.active = active

  railItems.forEach((item, i) => {
    item.classList.toggle('done', done || i < active)
    item.classList.toggle('now', !done && i === active)
  })
  rail.style.setProperty('--progress', progress.toFixed(4))
  hud.style.setProperty('--hud', active >= 0 || scrollY > innerHeight * .5 ? 1 : 0)

  const state = run.override ?? (done
    ? { state: `✓ ${tr('Completed')}`, step: tr('all steps are done'), tone: 'ok' }
    : { state: `● ${tr('In progress')}`, step: titles[Math.max(0, active)], tone: '' })
  islandState.textContent = state.state
  islandStep.textContent = state.step
  islandCount.textContent = `${done ? railItems.length : Math.max(0, active) + 1}/${railItems.length}`
  island.dataset.tone = state.tone
  tickClock()
}

function tickClock() {
  const end = run.finished ?? performance.now()
  islandClock.textContent = run.started === null ? '00:00' : stamp(end - run.started)
}

let reporting = 0
addEventListener('scroll', () => {
  reporting ||= requestAnimationFrame(() => {
    reporting = 0
    report()
  })
}, { passive: true })
addEventListener('resize', report)
setInterval(() => run.finished === null && !paused && tickClock(), 1000)
report()

function escapeText(text) {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;')
}

// Recovery: `ap run` of the article example on a monitor and a power switch that
// cuts the whole page in the middle of a check. `ap resume` opens the same
// screen, keeps the finished steps and asks before it repeats the broken one.
// Time runs faster, nothing is executed.
{
  const { PLAIN, BOLD, MUTED, FAINT, ORANGE, GOLD, GREEN, elapsed, spinner } = termui
  const consoleBox = find('.console')
  const tui = find('.tui')
  const powerSwitch = find('.switch')
  const hint = find('.resume-hint')
  const resumeButton = find('.resume-run')
  const ROWS = 22

  const STEPS = [
    { id: 'write', who: 'codex', after: '├─╮' },
    { id: 'facts', who: 'codex', rails: '  │', after: '│ │' },
    { id: 'review', who: 'claude', about: tr('Reviews the article and returns a verdict and issues'), lane: 1, rails: '│  ', after: '│ │' },
    { id: 'approve', who: tr('Owner'), before: '├─╯', after: '│' },
    { id: 'export', who: 'export-report' }
  ]
  const STATES = {
    done: [GREEN, '✓', tr('Done')],
    stale: [GOLD, '!', tr('Reconciliation is needed')],
    asking: [GOLD, '?', tr('Waiting for an answer')],
    waiting: [MUTED, '○', tr('Not started')]
  }
  const QUESTIONS = {
    review: tr('Allow one retry of {subject}? The external effect may repeat.', { subject: 'review' }),
    approve: tr('Allow this version to be exported?')
  }

  const demo = { steps: {}, last: 0 }
  const view = { cols: 80 }
  const later = (ms, next) => setTimeout(next, quiet.matches ? 0 : ms)

  function freshRun() {
    Object.assign(demo, { phase: 'run', clock: 8, focus: 'review', recovered: false })
    demo.steps = {
      write: { status: 'done', length: 4 },
      facts: { status: 'done', length: 3 },
      review: { status: 'running', since: 4, length: 19 },
      approve: { status: 'waiting' },
      export: { status: 'waiting' }
    }

    consoleBox.dataset.power = 'on'
    powerSwitch.setAttribute('aria-pressed', 'true')
    powerSwitch.disabled = false
    resumeButton.hidden = true
    hint.innerHTML = tr('Turn the power off while the <b>review</b> is running')
  }

  function advance(seconds) {
    if (demo.phase !== 'run') return

    demo.clock += seconds
    const review = demo.steps.review
    if (demo.clock - review.since < review.length) return

    // The check passed: the run asks the owner about the export, as it would anyway.
    Object.assign(review, { status: 'done', length: demo.clock - review.since })
    demo.steps.approve.status = 'asking'
    demo.focus = 'approve'
    demo.phase = 'done'
    run.override = { state: `? ${tr('An answer is needed')}`, step: 'approve', tone: 'ask' }
    report()
    sfx('ask')
    hint.innerHTML = demo.recovered
      ? tr('<b>Nothing is lost.</b> Only the interrupted review ran again')
      : tr('Too late? Try once more')
    powerSwitch.disabled = true
    offer(`↺ ${tr('Once more')}`, freshRun, true)
  }

  function offer(html, action, ghost = false) {
    resumeButton.hidden = false
    resumeButton.className = ghost ? 'resume-run ghost' : 'resume-run'
    resumeButton.innerHTML = html
    resumeButton.onclick = () => {
      sfx('click')
      resumeButton.hidden = true
      action()
    }
  }

  function setPower(state) {
    if (state === 'on') delete document.body.dataset.power
    else document.body.dataset.power = state
  }

  powerSwitch.addEventListener('click', () => {
    if (demo.phase !== 'run') return

    sfx('cut')
    demo.phase = 'off'
    demo.steps.review = { status: 'stale', length: demo.clock - demo.steps.review.since }
    powerSwitch.setAttribute('aria-pressed', 'false')
    powerSwitch.disabled = true
    consoleBox.dataset.power = 'off'
    setPower('off')
    run.override = { state: `× ${tr('Interrupted')}`, step: tr('the power is off'), tone: 'bad' }
    report()
    hint.innerHTML = tr('<b>The work was cut off</b> in the middle of a review')
    offer('<span>❯</span>ap resume', resume)
  })

  // Resume keeps the finished steps. A step whose outcome is unknown is not
  // repeated on its own: the owner decides.
  function resume() {
    sfx('boot')
    demo.phase = 'stale'
    powerSwitch.setAttribute('aria-pressed', 'true')
    consoleBox.dataset.power = 'boot'
    setPower('boot')
    later(1200, () => setPower('on'))
    hint.innerHTML = tr('Checking what managed to finish')

    const finished = railItems.filter(item => item.classList.contains('done') || item.classList.contains('now'))
    finished.forEach((item, i) => later(300 + i * 160, () => {
      flash(item, 'flash', 260)
      sfx('tick')
    }))
    later(900 + finished.length * 160, () => {
      demo.phase = 'ask'
      demo.steps.review.status = 'asking'
      sfx('ask')
      run.override = { state: `? ${tr('An answer is needed')}`, step: 'review', tone: 'ask' }
      report()
      hint.innerHTML = tr('Finished work is in place. <b>A retry needs your consent</b>')
      offer(tr('Allow the retry'), approve)
    })
  }

  function approve() {
    demo.steps.review = { status: 'running', since: demo.clock, length: 6 }
    demo.phase = 'run'
    demo.recovered = true
    powerSwitch.disabled = true
    run.override = null
    report()
    hint.innerHTML = tr('Only the interrupted review runs again')
  }

  // ------------------------------------------------------------ the screen

  function look(step, tick) {
    const st = demo.steps[step.id]
    const [tone, mark, status] = st.status === 'running' ? [ORANGE, spinner(tick), tr('Running')] : STATES[st.status]
    const time = st.status === 'running' ? elapsed(demo.clock - st.since) : st.length ? elapsed(st.length) : ''
    return { tone, mark, status, time, note: '' }
  }

  function panel(f, step, limit) {
    const st = demo.steps[step.id]
    const news = st.status === 'asking' ? QUESTIONS[step.id] : st.status === 'running' ? tr('Reading the draft with the eyes of an editor.') : ''
    const about = step.about ? [...termui.clipped(f, MUTED, step.about, 1), f.line()] : []
    return [...about, ...termui.clipped(f, PLAIN, news, limit - about.length)]
  }

  function frame(cols, tick) {
    const f = termui.canvas(cols - 2, ROWS, tick)
    const asking = STEPS.some(step => demo.steps[step.id].status === 'asking')
    const stopped = demo.phase === 'off' || demo.phase === 'stale'
    const top = termui.header(f, {
      project: 'blog',
      place: 'article',
      state: stopped ? [GOLD, 'Ⅱ', tr('Stopped')] : asking ? [GOLD, '?', tr('An answer is needed')] : [ORANGE, '●', tr('In progress')],
      clock: elapsed(demo.clock),
      inks: STEPS.map(step => demo.steps[step.id].status === 'waiting' ? FAINT : look(step, 0).tone),
      done: STEPS.filter(step => demo.steps[step.id].status === 'done').length,
      total: total => tr(['of {total} step', 'of {total} steps'], { total }),
      facts: []
    })
    const bottom = termui.footer(f, {
      keys: [...(asking ? [[GOLD, '?', tr('Reply')]] : []), [BOLD, '↑↓', tr('Select')], [BOLD, 'Enter', tr('Open')], [BOLD, 'p', tr('Pause')]],
      last: [[BOLD, 'Ctrl+C', tr('Stop')], [BOLD, 'q', tr('Detach')]]
    })
    const space = ROWS - top.length - bottom.length
    const { lines } = termui.graph(f, space, {
      steps: STEPS,
      look: step => look(step, tick),
      selected: demo.focus,
      panel: (step, limit) => panel(f, step, limit)
    })
    while (lines.length < space) lines.push(f.line())
    return [...top, ...lines.slice(0, space), ...bottom]
  }

  // The screen changes a few times a second; the page only re-renders those frames.
  let painted = ''

  function paint(lines) {
    const html = termui.paint(lines)
    if (html === painted) return
    painted = html
    tui.innerHTML = html
  }

  // Eighty columns while the type stays readable, the narrow layout otherwise.
  function fit() {
    const ratio = termui.ratio()
    const room = tui.clientWidth
    const line = tui.clientHeight / ROWS
    view.cols = room / (80 * ratio) >= 9.5 ? 80 : 56
    const font = Math.min(room / (view.cols * ratio), line / 1.15)
    tui.style.setProperty('--tui-font', font.toFixed(2) + 'px')
    tui.style.setProperty('--lh', line.toFixed(2) + 'px')
  }

  island.addEventListener('click', () => {
    if (document.body.dataset.power === 'off') consoleBox.scrollIntoView({ block: 'center', behavior: quiet.matches ? 'auto' : 'smooth' })
  })

  freshRun()
  new ResizeObserver(fit).observe(tui)
  document.fonts.ready.then(fit)
  whileVisible(consoleBox, now => {
    const delta = demo.last ? Math.min(.1, (now - demo.last) / 1000) : 0
    demo.last = now
    if (!paused || (quiet.matches && demo.recovered)) advance(delta)
    paint(frame(view.cols, paused ? 0 : Math.floor(now / 80)))
  })
}

// The terminal replays a checked-in session: one command per step and the lines
// that matter. The copy button gives the whole script. Nothing is executed.
const terminal = find('.terminal')
const session = find('.session')
const screen = find('.screenful code')
const chapters = findAll('.chapters li')
const directory = find('#directory')
const copied = find('#copied')
const clipboardButton = find('#clipboard')
const commands = find('#quickstart').textContent

const script = findAll('.script samp').flatMap((output, chapter) => {
  const press = output.dataset.key !== undefined
  const text = press ? output.dataset.key : output.dataset.run
  const html = press ? escapeText(text) : escapeText(text).replace(/^(\S+)/, '<b>$1</b>')
  return [
    { chapter },
    { kind: 'kbd', press, text, html },
    { kind: 'samp', html: output.innerHTML.replace(/^\n|\s+$/g, ''), cwd: output.dataset.cwd }
  ]
})
let player = 0

// Plays the script from a position; jumping renders everything before it at once.
function play(from = 0, showAll = false) {
  const take = ++player
  const shown = []
  let chapter = 0
  let doneInChapter = 0

  function paint(partial = '') {
    screen.innerHTML = shown.join('\n') + (shown.length ? '\n' : '') + partial
    session.scrollTop = session.scrollHeight
  }

  function mark() {
    chapters.forEach((item, i) => {
      item.classList.toggle('on', i === chapter)
      item.style.setProperty('--done', i < chapter ? 1 : i === chapter ? doneInChapter / 2 : 0)
    })
  }

  function render(item) {
    if (item.chapter !== undefined) {
      chapter = item.chapter
      doneInChapter = 0
      if (chapter === 0) directory.textContent = '~'
      return
    }

    shown.push(item.kind === 'kbd' ? `<kbd${item.press ? ' class="key"' : ''}>${item.html}</kbd>` : `<samp>${item.html}</samp>`)
    doneInChapter++
    if (item.cwd) directory.textContent = item.cwd
  }

  if (quiet.matches) {
    const end = showAll ? script.length : from + 3
    script.slice(0, end).forEach(render)
    mark()
    paint()
    return
  }

  script.slice(0, from).forEach(render)
  mark()
  paint('<span class="caret"></span>')

  let index = from
  const wait = (ms, next) => setTimeout(() => take === player && next(), ms)

  function step() {
    if (index >= script.length) {
      mark()
      paint('<kbd><span class="caret"></span></kbd>')
      return
    }

    const item = script[index++]
    if (item.chapter !== undefined) {
      render(item)
      mark()
      return wait(500, step)
    }

    if (item.kind === 'samp') {
      const rows = item.html.split('\n')
      let row = 0
      const next = () => {
        row++
        paint(`<samp>${rows.slice(0, row).join('\n')}</samp>`)
        if (row < rows.length) return wait(40, next)
        render(item)
        mark()
        wait(650, step)
      }
      return next()
    }

    // Commands are typed with a slightly human rhythm; tags and entities are copied whole.
    // Long commands, like the install line, speed up to fit about two seconds.
    let typed = ''
    let char = 0
    const source = item.html
    const pace = Math.min(1, 40 / item.text.length)
    const type = () => {
      if (source[char] === '<' || source[char] === '&') {
        const close = source.indexOf(source[char] === '<' ? '>' : ';', char)
        typed += source.slice(char, close + 1)
        char = close + 1
      } else {
        typed += source[char++]
      }
      paint(`<kbd class="${item.press ? 'key ' : ''}typing">${typed}<span class="caret"></span></kbd>`)
      if (char < source.length) return wait((24 + Math.random() * 50) * pace, type)
      render(item)
      mark()
      wait(380, step)
    }
    wait(300, type)
  }
  step()
}

chapters.forEach((item, c) => find('button', item).addEventListener('click', () => play(script.findIndex(x => x.chapter === c))))
find('#replay').addEventListener('click', () => play(0, true))
clipboardButton.addEventListener('click', async () => {
  try {
    await navigator.clipboard.writeText(commands)
    copied.textContent = tr('Copied')
    find('use', clipboardButton).setAttribute('href', '#ok')
  } catch {
    player++
    screen.textContent = commands
    session.scrollTop = 0
    getSelection().selectAllChildren(screen)
    copied.textContent = tr('The text is selected')
  }
  setTimeout(() => {
    copied.textContent = ''
    find('use', clipboardButton).setAttribute('href', '#copy')
  }, 2200)
})

if (quiet.matches) {
  play(0, true)
} else {
  new IntersectionObserver(([entry], observer) => {
    if (!entry.isIntersecting) return
    observer.disconnect()
    play(0, true)
  }, { threshold: .35 }).observe(terminal)
}

// The first message to an agent is copied as it reads on the page.
const brief = find('#brief')
const briefButton = find('.brief-copy')
const briefLabel = find('span', briefButton)

briefButton.addEventListener('click', async () => {
  const text = brief.textContent.replace(/\s+/g, ' ').trim()
  try {
    await navigator.clipboard.writeText(text)
    briefLabel.textContent = tr('Copied')
    find('use', briefButton).setAttribute('href', '#ok')
  } catch {
    getSelection().selectAllChildren(brief)
    briefLabel.textContent = tr('The text is selected')
  }
  setTimeout(() => {
    briefLabel.textContent = tr('Copy the message')
    find('use', briefButton).setAttribute('href', '#copy')
  }, 2200)
})

// The last conveyor of the shaft carries finished work out of the page.
const dock = find('.dock')
const dockCanvas = find('canvas', dock)
const dockScene = factory(dockCanvas)
const still = { x: 0, y: 0, lightX: -300, lightY: 0 }
let dockView = null
let dockPower = 1

function frameDock() {
  const scale = Math.min(2, Math.max(1, devicePixelRatio))
  const aspect = dock.clientWidth / dock.clientHeight
  const width = Math.max(compact.matches ? 680 : 970, 270 * aspect)
  // Keep the right edge of the painted shaft inside the fade of the mask.
  const crop = { x: 1222 - width / 2, y: 735 }

  dockCanvas.width = Math.round(dock.clientWidth * scale)
  dockCanvas.height = Math.round(dock.clientHeight * scale)
  dockView = { width, x: crop.x - width / 2, y: crop.y - width / aspect / 2, radius: width, center: { x: crop.x, y: crop.y }, changed: true }
}

new ResizeObserver(frameDock).observe(dock)
whileVisible(dock, now => {
  if (!dockView || (paused && !dockView.changed)) return

  const off = document.body.dataset.power === 'off'
  dockPower = off ? 0 : Math.min(1, dockPower + .02)
  dockScene.draw(now / 1000, dockView, still, dockPower)
  dockView.changed = false
})
