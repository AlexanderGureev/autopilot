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
  find('.sound-state').textContent = on ? 'Звук вкл.' : 'Звук выкл.'
  if (on && paused) toggleMotion(false)
  else syncAudio()
}

soundButtons.forEach(button => button.addEventListener('click', () => setSound(sound.getAttribute('aria-pressed') !== 'true')))

function toggleMotion(stop) {
  paused = stop
  document.body.classList.toggle('paused', stop)
  motion.title = stop ? 'Запустить анимацию' : 'Приостановить анимацию'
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
  { x: 208, y: 396, span: 291, label: 'impl', uses: 'implementation@1' },
  { x: 663, y: 405, span: 283, label: 'architecture ∥ performance', uses: 'check = true' },
  { x: 328, y: 658, span: 271, label: 'verify', uses: 'verification@1' },
  { x: 660, y: 741, span: 299, label: 'deliver', uses: 'git.deliver@1' }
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
  focusLabel.innerHTML = `<b>0${Math.max(0, page) + 1}</b><span>${room.label}</span><span>${room.uses}</span>`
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
scene.wall.addEventListener('load', requestDraw)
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
  Promise.all([document.fonts.ready, scene.wall.decode().catch(() => {})]),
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
const reveals = findAll('.chat-head h2, .watch-head h2, .anatomy-head h2, .bench-head h2, .resume h2, .start h2')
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

// Anatomy: leaders run from each field to its meaning; pointing at either lights both.
const blueprint = find('.blueprint')
const leaders = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
const fieldRows = findAll('.specimen .row[data-field]')
const notes = findAll('.note')
leaders.classList.add('leaders')
leaders.setAttribute('aria-hidden', 'true')
blueprint.append(leaders)

function annotate() {
  if (getComputedStyle(leaders).display === 'none') return

  const origin = blueprint.getBoundingClientRect()
  const list = find('.notes').getBoundingClientRect()
  const placed = []
  let floor = 0

  for (const note of notes) {
    const row = fieldRows.find(r => r.dataset.field === note.dataset.field)
    const box = row.getBoundingClientRect()
    const anchorY = box.top - list.top + box.height / 2
    const top = Math.max(anchorY - 16, floor)
    note.style.top = top + 'px'
    floor = top + note.offsetHeight + 10
    placed.push({ note, row, from: { x: box.right - origin.left + 15, y: box.top - origin.top + box.height / 2 }, to: { x: list.left - origin.left + note.offsetLeft - 12, y: list.top - origin.top + top + 16 } })
  }
  find('.notes').style.height = floor + 'px'
  drawing = -1

  leaders.innerHTML = ''
  for (const item of placed) {
    const { from, to } = item
    const bend = to.x - 26 - Math.abs(to.y - from.y) * .4
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
    path.setAttribute('d', `M${from.x} ${from.y}H${Math.max(from.x + 8, bend)}L${to.x - 26} ${to.y}H${to.x}`)
    leaders.append(path)
    item.path = path
    item.length = path.getTotalLength()
    path.style.strokeDasharray = item.length
  }
  annotate.placed = placed
}

new ResizeObserver(annotate).observe(blueprint)
document.fonts.ready.then(annotate)

let drawing = -1

whileVisible(blueprint, () => {
  const box = blueprint.getBoundingClientRect()
  const p = quiet.matches ? 1 : clamp((innerHeight * .82 - box.top) / (box.height * .8))
  if (p === drawing && annotate.placed) return
  drawing = p

  ;(annotate.placed || []).forEach(({ note, row, path, length }, i, all) => {
    const lit = clamp(p * (all.length + 1.5) - i)
    note.style.setProperty('--lit', lit)
    row.style.setProperty('--lit', lit)
    path.style.strokeDashoffset = length * (1 - lit)
  })
  if (!annotate.placed) notes.forEach(note => note.style.setProperty('--lit', 1))
})

function highlight(field, on) {
  findAll(`[data-field="${field}"]`).forEach(element => element.classList.toggle('hot', on))
  const item = (annotate.placed || []).find(entry => entry.note.dataset.field === field)
  item?.path.classList.toggle('hot', on)
}

for (const element of [...fieldRows, ...notes]) {
  element.addEventListener('pointerenter', () => highlight(element.dataset.field, true))
  element.addEventListener('pointerleave', () => highlight(element.dataset.field, false))
}

// The numeral gains weight as it comes into view; crates ride in along the belt.
const eight = find('.eight')
const belt = find('.belt')
const crates = findAll('li', belt)

whileVisible(eight, () => {
  const box = eight.getBoundingClientRect()
  const p = quiet.matches ? 1 : clamp((innerHeight * .92 - box.top) / (innerHeight * .62))

  eight.style.setProperty('--weight', Math.round(120 + 560 * ease(p, 0, 1)))
  eight.style.setProperty('--fill', ease(p, .45, 1).toFixed(3))
})

whileVisible(belt, () => {
  const box = belt.getBoundingClientRect()
  const p = quiet.matches ? 1 : clamp((innerHeight * .96 - box.top) / (innerHeight * .5))

  belt.style.setProperty('--roll', (scrollY * .5).toFixed(1))
  crates.forEach((crate, i) => crate.style.setProperty('--in', ease(p * 1.5 - i * .12, 0, 1).toFixed(3)))
})

// The page is a run: every section is a step on the rail, and the status line
// on top reports it the way `autopilot watch` would.
const hud = find('.hud')
const rail = find('.rail')
const railItems = findAll('.rail li')
const sections = railItems.map(item => find(find('a', item).getAttribute('href')))
const titles = ['Одно сообщение агенту', 'Один экран, все блокеры', 'Пример: от задачи до коммита', 'Зачем это нужно', 'Язык процесса', 'Песочница', 'Надёжность', 'Быстрый старт']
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
    ? { state: '✓ Completed', step: 'все шаги пройдены', tone: 'ok' }
    : { state: '▶ Running', step: titles[Math.max(0, active)], tone: '' })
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

// Recovery: a watch screen in the real format, a power switch that cuts the
// whole page, and a resume that reconciles before it asks to repeat anything.
const consoleBox = find('.console')
const tui = find('.tui')
const powerSwitch = find('.switch')
const hint = find('.resume-hint')
const resumeButton = find('.resume-run')
const runId = '1797459601835728000-17993'
const keys = [
  'j/k выбор   Enter сессия   d детали   g граф   q выход',
  `ap status --run ${runId}`,
  `ap events --run ${runId} --timeline`
]
const demo = { nodes: [], clock: 0, phase: 'running', last: 0, history: 0, question: null, prompt: '' }

function freshRun() {
  demo.clock = 52
  demo.phase = 'running'
  demo.history = 14
  demo.question = null
  demo.prompt = ''
  demo.recovered = false
  demo.request = 3
  demo.asking = null
  demo.nodes = [
    { id: 'write', uses: 'project.write@1', status: 'succeeded' },
    { id: 'review', uses: 'project.review@1', check: true, status: 'running', started: 52, length: 9, extra: '1:review:1' },
    { id: 'facts', uses: 'project.facts@1', check: true, status: 'running', started: 52, length: 15, extra: '1:facts:1' },
    { id: 'approve', uses: 'project.approve@1', status: 'waiting', extra: 'ждёт review, facts' },
    { id: 'export', uses: 'project.export@1', status: 'waiting', extra: 'dependency approve' }
  ]
  consoleBox.dataset.power = 'on'
  powerSwitch.setAttribute('aria-pressed', 'true')
  powerSwitch.disabled = false
  resumeButton.hidden = true
  hint.innerHTML = 'Выключите питание, пока идут <b>проверки</b>'
}

function escapeText(text) {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;')
}

// The demo pairs each watch state with read-only commands for that run.
function renderConsole(now) {
  const running = demo.nodes.filter(node => node.status === 'running')
  const label = {
    running: `▶ Running  ${Math.floor(demo.clock)}s`,
    off: `▶ Running  ${Math.floor(demo.clock)}s`,
    ask: `? Needs attention  ${demo.asking?.id}  ${demo.asking?.request}`,
    approval: `? Needs attention  approve  Q${demo.request}`
  }[demo.phase]
  const compact = tui.clientWidth < 500
  const title = `${label}  ·  ${running.length} в работе  #${demo.history}`
  const focus = demo.phase === 'ask' ? demo.asking.id : demo.phase === 'approval' ? 'approve' : 'write'

  let body
  if (demo.question) {
    body = demo.question.map(line => `<span class="ask">${escapeText(line)}</span>`).join('\n')
  } else {
    body = demo.nodes.map(node => {
      const row = `${node.id === focus ? '>' : ' '}  ${node.id}  ${compact ? '' : node.uses + (node.check ? ' check  ' : '  ')}<span class="${node.status}">${node.status}</span>  <span class="dim">${node.extra ?? ''}</span>`
      return node.id === focus ? `<span class="sel">${row}</span>` : row
    }).join('\n')
  }

  const caret = Math.floor(now / 550) % 2 ? '' : '<span class="caret"></span>'
  const prompt = demo.prompt ? `<span class="prompt">${escapeText(demo.prompt)}</span>${caret}` : ''
  tui.innerHTML = `<span class="tui-main"><span class="title">${escapeText(title)}</span>\n${body}</span><span class="tui-keys">${(compact ? keys.slice(1) : keys).join('\n')}\n${prompt}</span>`
}

function advanceRun(seconds) {
  if (demo.phase !== 'running') return
  demo.clock += seconds

  for (const node of demo.nodes) {
    if (node.status === 'running' && demo.clock - node.started >= node.length) {
      node.status = 'succeeded'
      node.extra = ''
      demo.history += 2
      sfx('tick')
    }
  }

  const checks = demo.nodes.filter(node => node.check)
  const pending = checks.find(node => node.status !== 'succeeded')
  if (pending) {
    demo.nodes[3].extra = 'ждёт ' + checks.filter(node => node.status !== 'succeeded').map(node => node.id).join(', ')
    return
  }

  demo.request++
  demo.nodes[3].extra = 'Q' + demo.request
  demo.phase = 'approval'
  demo.history += 1
  sfx('ask')
  finishDemo(demo.recovered
    ? '<b>Ничего не потеряно.</b> write не перезапускался, повтор достался только прерванному шагу.'
    : 'Не успели? Запустите сценарий заново и выключите питание раньше.')
}

function finishDemo(text) {
  hint.innerHTML = text
  powerSwitch.disabled = true
  resumeButton.hidden = false
  resumeButton.className = 'resume-run ghost'
  resumeButton.innerHTML = '↺ Ещё раз'
  resumeButton.onclick = freshRun
}

function setPower(state) {
  if (state === 'on') delete document.body.dataset.power
  else document.body.dataset.power = state
}

powerSwitch.addEventListener('click', () => {
  if (demo.phase !== 'running') return

  sfx('cut')
  demo.phase = 'off'
  powerSwitch.setAttribute('aria-pressed', 'false')
  consoleBox.dataset.power = 'off'
  setPower('off')
  run.override = { state: '✗ Interrupted', step: 'питание отключено', tone: 'bad' }
  report()
  hint.innerHTML = `<b>Ведущий процесс отключён.</b> Нужна сверка. Проверьте <code>ap status --run ${runId}</code>`
  resumeButton.hidden = false
  resumeButton.className = 'resume-run'
  resumeButton.innerHTML = '<span>❯</span>autopilot resume'
  resumeButton.onclick = resume
  powerSwitch.disabled = true
})

// Resume walks the finished steps in order before anything runs again.
function resume() {
  sfx('boot')
  resumeButton.hidden = true
  powerSwitch.setAttribute('aria-pressed', 'true')
  consoleBox.dataset.power = 'boot'
  setPower('boot')
  setTimeout(() => setPower('on'), quiet.matches ? 0 : 1200)

  const finished = railItems.filter(item => item.classList.contains('done') || item.classList.contains('now'))
  finished.forEach((item, i) => setTimeout(() => {
    flash(item, 'flash', 260)
    sfx('tick')
    run.override = { state: '↻ resume', step: `сверка ${i + 1}/${finished.length}`, tone: '' }
    report()
  }, quiet.matches ? 0 : 300 + i * 220))

  const interrupted = demo.nodes.filter(node => node.status === 'running')
  interrupted.forEach(node => {
    node.status = 'blocked'
    node.extra = 'stopped, external effects unknown'
    node.request = 'Q' + ++demo.request
  })
  setTimeout(() => ask(interrupted), quiet.matches ? 0 : 400 + finished.length * 220)
}

// Every interrupted attempt gets its own question; nothing repeats unapproved.
function ask(queue) {
  const node = queue.find(item => item.status === 'blocked')
  if (!node) return carryOn(queue)

  demo.history += 2
  demo.phase = 'ask'
  demo.asking = { id: node.id, request: node.request }
  demo.question = [
    `${node.request}  "${node.id}"`,
    `ap inspect --attempt 1:${node.id}:1 --run ${runId}`,
    `ap logs --attempt 1:${node.id}:1 --run ${runId}`,
    'stopped, external effects unknown',
    `Разрешить один повтор ${node.id} ${node.uses}? Возможен повтор внешнего эффекта.`
  ]
  run.override = { state: '? Needs attention', step: `${node.id}  ${node.request}`, tone: 'ask' }
  report()
  sfx('ask')
  hint.textContent = 'До повтора проверьте вывод и внешние последствия шага'
  resumeButton.hidden = false
  resumeButton.className = 'resume-run'
  resumeButton.innerHTML = `<span>❯</span>answer ${node.request} --approve`
  resumeButton.onclick = () => {
    sfx('click')
    resumeButton.hidden = true
    demo.prompt = `: answer ${node.request} --approve`
    setTimeout(() => {
      node.status = 'waiting'
      node.extra = 'retry approved'
      demo.prompt = ''
      ask(queue)
    }, quiet.matches ? 0 : 650)
  }
}

function carryOn(queue) {
  queue.forEach(node => {
    node.status = 'running'
    node.started = demo.clock
    node.length = 3 + node.length * .25
    node.extra = `1:${node.id}:2`
  })
  demo.question = null
  demo.asking = null
  demo.history += 2
  demo.phase = 'running'
  demo.recovered = true
  run.override = null
  report()
  hint.innerHTML = queue.length > 1 ? 'Повторяются только прерванные шаги' : 'Повторяется только прерванный шаг'
}

island.addEventListener('click', () => {
  if (document.body.dataset.power === 'off') consoleBox.scrollIntoView({ block: 'center', behavior: quiet.matches ? 'auto' : 'smooth' })
})

freshRun()
whileVisible(consoleBox, now => {
  const delta = demo.last ? Math.min(.1, (now - demo.last) / 1000) : 0
  demo.last = now
  if (!paused || (quiet.matches && demo.recovered)) advanceRun(delta)
  renderConsole(paused ? 0 : now)
})

// The terminal replays one checked-in session. It never invokes a shell.
const terminal = find('.terminal')
const session = find('.session')
const screen = find('.screenful code')
const chapters = findAll('.chapters li')
const directory = find('#directory')
const copied = find('#copied')
const clipboardButton = find('#clipboard')
const commands = find('#quickstart').textContent
const output = findAll('.script samp')

// Only the replay interleaves output with the three paragraphs of the shell block.
const script = commands.split('\n\n').flatMap((text, chapter) => [
  { chapter },
  { kind: 'kbd', text, html: escapeText(text).replace(/^(\s*)(curl|cd|export|sh|tar|autopilot|set|printf) /gm, '$1<b>$2</b> ') },
  { kind: 'samp', html: output[chapter].innerHTML, cwd: output[chapter].dataset.cwd }
])
let player = 0

// Plays the script from a position; jumping renders everything before it at once.
function play(from = 0) {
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

    shown.push(item.kind === 'kbd' ? `<kbd>${item.html}</kbd>` : `<samp>${item.html}</samp>`)
    doneInChapter++
    if (item.cwd) directory.textContent = item.cwd
  }

  if (quiet.matches) {
    const end = from + 3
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
      paint(`<kbd class="typing">${typed}<span class="caret"></span></kbd>`)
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
find('#replay').addEventListener('click', () => play(0))
clipboardButton.addEventListener('click', async () => {
  try {
    await navigator.clipboard.writeText(commands)
    copied.textContent = 'Скопировано'
    find('use', clipboardButton).setAttribute('href', '#ok')
  } catch {
    player++
    screen.textContent = commands
    session.scrollTop = 0
    getSelection().selectAllChildren(screen)
    copied.textContent = 'Текст выделен'
  }
  setTimeout(() => {
    copied.textContent = ''
    find('use', clipboardButton).setAttribute('href', '#copy')
  }, 2200)
})

new IntersectionObserver(([entry], observer) => {
  if (!entry.isIntersecting) return
  observer.disconnect()
  play(0)
}, { threshold: .35 }).observe(terminal)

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
