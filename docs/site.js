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
  { x: 663, y: 405, span: 283, label: 'architecture ∥ review', uses: 'check = true' },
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
const titles = ['Одно сообщение агенту', 'Один экран, все блокеры', 'Пример: от задачи до коммита', 'Что меняется', 'Язык процесса', 'Песочница', 'Надёжность', 'Быстрый старт']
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

function escapeText(text) {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;')
}

// Recovery: `ap run` of the article example on a monitor and a power switch that
// cuts the whole page. Then `resume` drives the run without a screen, and the
// monitor shows `ap watch`. Layout, colours, states and words repeat the terminal
// UI of the same run captured in a PTY. Time runs faster, nothing is executed.
{
  const consoleBox = find('.console')
  const tui = find('.tui')
  const powerSwitch = find('.switch')
  const hint = find('.resume-hint')
  const resumeButton = find('.resume-run')
  const runId = '1797459601835728000-17993'
  const version = find('.colophon span')?.textContent.match(/\d+\.\d+\.\d+/)?.[0] ?? '0.1.2'

  const PLAIN = ''
  const BOLD = 'b'
  const MUTED = 'm'
  const FAINT = 'f'
  const ORANGE = 'o'
  const STRONG = 's'
  const GOLD = 'y'
  const GREEN = 'g'
  const BLUE = 'u'
  const CLAUDE = 'c'
  const SPARK = 'k'
  const ROWS = 22
  const GAP = 4
  const SLOT = 3
  const SPINNER = [...'⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏']

  const STEPS = [
    { id: 'write', uses: 'project.write@1', who: 'codex', after: '├─╮' },
    { id: 'facts', uses: 'project.facts@1', who: 'codex', check: true, rails: '  │', after: '│ │' },
    { id: 'review', uses: 'project.review@1', who: 'claude', check: true, lane: 1, rails: '│  ', after: '│ │' },
    { id: 'approve', uses: 'project.approve@1', who: 'Владелец', before: '├─╯', after: '│' },
    { id: 'export', uses: 'project.export@1', who: 'export-report' }
  ]
  const MARKS = {
    codex: { frames: ['>_', '> '], pace: 6 },
    claude: { frames: ['✻', '✽', '✻', '✶', '✢', '✶'], pace: 2, color: CLAUDE }
  }
  const STATES = {
    done: [GREEN, '✓', 'Готово'],
    stale: [GOLD, '!', 'Нужна сверка'],
    asking: [GOLD, '?', 'Ждёт ответа'],
    blocked: [GOLD, '!', 'Блокировка'],
    held: [GOLD, '◌', 'Задержан'],
    waiting: [MUTED, '○', 'Ожидает']
  }
  const REQUESTS = { facts: 'Q1', review: 'Q2', approve: 'Q3' }

  const demo = { steps: {}, last: 0 }
  const view = { cols: 80 }
  const width = text => [...text].length
  const later = (ms, next) => setTimeout(next, quiet.matches ? 0 : ms)

  // ------------------------------------------------------------ the run

  function freshRun() {
    Object.assign(demo, {
      phase: 'run',
      driver: true,
      clock: 8,
      page: 'graph',
      focus: 'facts',
      asking: null,
      prompt: null,
      accepted: false,
      recovered: false
    })
    demo.steps = {
      write: { status: 'done', length: 4 },
      facts: { status: 'running', since: 4, length: 13 },
      review: { status: 'running', since: 4, length: 19 },
      approve: { status: 'waiting' },
      export: { status: 'waiting' }
    }

    consoleBox.dataset.power = 'on'
    powerSwitch.setAttribute('aria-pressed', 'true')
    powerSwitch.disabled = false
    resumeButton.hidden = true
    hint.innerHTML = 'Выключите питание, пока идут <b>проверки</b>'
  }

  const request = id => `${REQUESTS[id]}-${runId}`

  function question(id) {
    if (id === 'approve') return 'Разрешить экспорт этой редакции?'
    const step = STEPS.find(item => item.id === id)
    return `1:${id}:1: no confirmed result after interruption, effects unknown\nРазрешить один повтор ${id} ${step.uses}? Возможен повтор внешнего эффекта.`
  }

  const count = status => STEPS.filter(step => demo.steps[step.id].status === status).length

  function look(id, tick) {
    const st = demo.steps[id]
    return st.status === 'running' ? [ORANGE, SPINNER[tick % SPINNER.length], 'Выполняется'] : STATES[st.status]
  }

  function elapsed(seconds) {
    const s = Math.max(0, Math.floor(seconds))
    return String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
  }

  function stepTime(id) {
    const st = demo.steps[id]
    if (st.status === 'running') return elapsed(demo.clock - st.since)
    return st.status === 'done' ? elapsed(st.length) : '—'
  }

  // The screen follows the step that works or waits for an answer.
  function follow() {
    const active = STEPS.find(step => ['asking', 'running'].includes(demo.steps[step.id].status))
    if (active) demo.focus = active.id
  }

  function advance(seconds) {
    if (demo.phase === 'off') return
    demo.clock += seconds
    if (!['run', 'resumed'].includes(demo.phase)) return

    for (const step of STEPS) {
      const st = demo.steps[step.id]
      if (st.status === 'running' && demo.clock - st.since >= st.length) {
        st.status = 'done'
        st.length = demo.clock - st.since
        sfx('tick')
      }
    }
    follow()

    if (count('running') === 0) checked()
  }

  // Both checks passed: the run asks the owner about the export, as it would anyway.
  function checked() {
    demo.steps.approve.status = 'asking'
    demo.steps.export.status = 'held'
    demo.phase = 'done'
    follow()

    run.override = { state: '? Needs attention', step: `approve  ${REQUESTS.approve}`, tone: 'ask' }
    report()
    sfx('ask')
    finish(demo.recovered
      ? '<b>Ничего не потеряно.</b> write не перезапускался, повторились только прерванные проверки.'
      : 'Не успели? Запустите сценарий заново и выключите питание раньше.')
  }

  function finish(text) {
    hint.innerHTML = text
    powerSwitch.disabled = true
    offer('↺ Ещё раз', freshRun, true)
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
    demo.driver = false
    for (const step of STEPS) {
      if (demo.steps[step.id].status === 'running') demo.steps[step.id].status = 'stale'
    }

    powerSwitch.setAttribute('aria-pressed', 'false')
    powerSwitch.disabled = true
    consoleBox.dataset.power = 'off'
    setPower('off')
    run.override = { state: '✗ Interrupted', step: 'питание отключено', tone: 'bad' }
    report()
    hint.innerHTML = '<b>Ведущий процесс отключён</b> посреди проверок'
    offer('<span>❯</span>autopilot resume', resume)
  })

  // Resume walks the finished steps first. A step whose outcome is unknown is
  // not repeated: the owner gets a question about each of them.
  function resume() {
    sfx('boot')
    demo.phase = 'stale'
    powerSwitch.setAttribute('aria-pressed', 'true')
    consoleBox.dataset.power = 'boot'
    setPower('boot')
    later(1200, () => setPower('on'))
    hint.innerHTML = 'Сверка: write закончился до сбоя, исход facts и review неизвестен'

    const finished = railItems.filter(item => item.classList.contains('done') || item.classList.contains('now'))
    finished.forEach((item, i) => later(300 + i * 220, () => {
      flash(item, 'flash', 260)
      sfx('tick')
      run.override = { state: '↻ resume', step: `сверка ${i + 1}/${finished.length}`, tone: '' }
      report()
    }))
    later(900 + finished.length * 220, ask)
  }

  function ask() {
    for (const step of STEPS) {
      const st = demo.steps[step.id]
      if (st.status === 'stale') st.status = 'asking'
      else if (st.status === 'waiting') st.status = 'held'
    }
    demo.phase = 'ask'
    sfx('ask')
    hint.innerHTML = '<b>Повтор только с вашего согласия.</b> Шаг мог успеть изменить что-то снаружи'
    openQuestion()
  }

  function openQuestion() {
    const next = STEPS.find(step => demo.steps[step.id].status === 'asking')
    demo.page = 'question'
    demo.asking = next.id
    demo.focus = next.id
    run.override = { state: '? Needs attention', step: `${next.id}  ${REQUESTS[next.id]}`, tone: 'ask' }
    report()
    offer(`<span>a</span>Одобрить повтор ${next.id}`, () => approve(next.id))
  }

  // `a` puts the answer on the command line; Enter sends it.
  function approve(id) {
    demo.prompt = `answer ${request(id)} --approve`
    later(700, () => {
      demo.prompt = null
      demo.page = 'graph'
      demo.asking = null
      demo.accepted = true
      demo.steps[id].status = 'blocked'
      for (const step of STEPS) {
        if (demo.steps[step.id].status === 'held') demo.steps[step.id].status = 'waiting'
      }
      follow()
      sfx('tick')

      if (count('asking')) return later(900, openQuestion)
      demo.phase = 'accepted'
      demo.focus = 'facts'
      run.override = { state: 'Ⅱ Paused', step: 'нужен resume', tone: 'ask' }
      report()
      hint.innerHTML = 'Повтор разрешён. Продолжит его <code>resume</code>'
      offer('<span>❯</span>autopilot resume', carryOn)
    })
  }

  function carryOn() {
    for (const step of STEPS) {
      const st = demo.steps[step.id]
      if (st.status !== 'blocked') continue
      st.status = 'running'
      st.since = demo.clock
      st.length = step.id === 'facts' ? 4 : 6
    }
    demo.phase = 'resumed'
    demo.accepted = false
    demo.recovered = true
    follow()

    run.override = null
    report()
    hint.innerHTML = 'Повторяются только прерванные проверки'
  }

  // ------------------------------------------------------------ the screen

  class Line {
    constructor(size) {
      this.parts = []
      this.left = size
    }

    push(style, text) {
      const last = this.parts.at(-1)
      if (last && last.s === style) last.t += text
      else this.parts.push({ s: style, t: text })
    }

    spaces(n) {
      const size = Math.max(0, Math.min(n, this.left))
      if (size) this.push(PLAIN, ' '.repeat(size))
      this.left -= size
    }

    put(style, text) {
      if (this.left <= 0 || !text) return

      let chars = [...text.replace(/\n/g, ' ')]
      if (chars.length > this.left) chars = [...chars.slice(0, this.left - 1), '…']
      this.push(style, chars.join(''))
      this.left -= chars.length
    }

    cell(size, fill) {
      const extra = Math.max(0, this.left - size)
      this.left -= extra
      fill(this)
      this.spaces(this.left)
      this.left = extra
    }

    column(size, style, text) {
      this.cell(size, line => line.put(style, text))
    }

    right(style, text) {
      this.spaces(this.left - width(text))
      this.put(style, text)
    }

    sides(right, fill) {
      const used = right.reduce((sum, [, text]) => sum + width(text), 0)
      if (used + 12 > this.left) return fill(this)

      this.cell(this.left - used, fill)
      for (const [style, text] of right) this.put(style, text)
    }
  }

  function wrap(text, size) {
    const lines = []
    for (const raw of text.split('\n')) {
      let rest = [...raw]
      while (rest.length > size) {
        const head = rest.slice(0, size).join('')
        const space = head.lastIndexOf(' ')
        const split = space > size / 2 ? space : size
        lines.push(rest.slice(0, split).join(''))
        rest = rest.slice(split)
        while (rest[0] === ' ') rest.shift()
      }
      lines.push(rest.join(''))
    }
    return lines
  }

  function progress() {
    if (count('asking') || demo.accepted) return [GOLD, '◆', 'Нужно решение']
    if (demo.phase === 'stale') return [GOLD, 'Ⅱ', 'Пауза']
    return [ORANGE, '●', 'В работе']
  }

  function header(f) {
    const [tone, icon, text] = progress()

    const first = f.line()
    first.spaces(2)
    first.sides([[tone, `${icon} ${text}`], [BOLD, `   ${elapsed(demo.clock)}`]], line => {
      line.put(BOLD, 'Autopilot')
      if (f.cols >= 76) line.put(FAINT, `  v${version}`)
      line.put(STRONG, demo.driver ? '   RUN' : '   WATCH')
      line.spaces(4)
      line.put(PLAIN, 'article')
    })

    const second = f.line()
    second.spaces(2)
    const busy = count('running') + count('stale')
    second.sides([[MUTED, '   Исполнители  '], [PLAIN, `${busy} из 2`]], line => line.put(PLAIN, 'blog'))

    const third = f.line()
    third.spaces(2)
    bar(third, f.tick)

    return [first, second, third, f.line()]
  }

  // One segment per step in graph order, coloured by its state.
  function bar(line, tick) {
    const done = String(count('done'))
    const total = ` из ${STEPS.length} шагов`
    const size = Math.min(44, line.left - (width(done) + width(total) + 3))
    const seg = Math.floor((size + 1) / STEPS.length)

    STEPS.forEach((step, i) => {
      if (i) line.spaces(1)
      const tone = demo.steps[step.id].status === 'waiting' ? FAINT : look(step.id, tick)[0]
      if (tone === ORANGE && !quiet.matches) {
        const at = Math.floor(tick / 2) % (seg + 3)
        for (let x = 0; x < seg - 1; x++) line.put(x === at ? SPARK : ORANGE, '━')
      } else {
        line.put(tone, '━'.repeat(seg - 1))
      }
    })
    line.spaces(3)
    line.put(BOLD, done)
    line.put(MUTED, total)
  }

  function tabs(f) {
    const names = f.line()
    const under = f.line()
    names.spaces(2)
    under.spaces(2)

    const asking = count('asking')
    const list = [['g', 'Граф', demo.page === 'graph'], ['o', 'Сводка', false], ['f', 'План', false], ['d', 'Детали', false], ['?', 'Вопросы', demo.page === 'question']]
    const badge = key => key === '?' && asking ? ` ${asking}` : ''
    const size = (key, name) => 2 + width(name) + width(badge(key))

    // The active tab stays visible on a narrow strip.
    let visible = list
    let used = 0
    for (const [key, name, current] of list) {
      used += size(key, name) + 4
      if (current) {
        while (used > names.left && !visible[0][2]) {
          used -= size(visible[0][0], visible[0][1]) + 4
          visible = visible.slice(1)
        }
        break
      }
    }

    for (const [key, name, current] of visible) {
      const span = size(key, name)
      if (names.left < span && !current) break
      names.put(current ? STRONG : FAINT, key)
      names.put(PLAIN, ' ')
      names.put(current ? BOLD : MUTED, name)
      names.put(GOLD, badge(key))
      names.spaces(4)
      under.put(current ? ORANGE : FAINT, (current ? '━' : '─').repeat(span))
      under.put(FAINT, '────')
    }
    under.put(FAINT, '─'.repeat(under.left))

    return [names, under, f.line()]
  }

  function graph(f, height) {
    const rails = 3
    const columns = { name: 18, actor: 16, status: 12, time: 7 }
    const total = () => 4 + rails + 2 + columns.name + ['actor', 'status', 'time'].reduce((sum, key) => sum + (columns[key] ? columns[key] + GAP : 0), 0)
    while (total() > f.size) {
      if (columns.actor > 12) columns.actor--
      else if (columns.name > 12) columns.name--
      else if (columns.time) columns.time = 0
      else if (columns.status) columns.status = 0
      else break
    }

    const titles = f.line()
    titles.spaces(4 + rails + 2)
    titles.column(columns.name, FAINT, 'ШАГ')
    for (const [key, text] of [['actor', 'ИСПОЛНИТЕЛЬ'], ['status', 'СОСТОЯНИЕ']]) {
      if (!columns[key]) continue
      titles.spaces(GAP)
      titles.column(columns[key], FAINT, text)
    }
    if (columns.time) {
      titles.spaces(GAP)
      titles.right(FAINT, 'ВРЕМЯ')
    }

    const connector = text => {
      const line = f.line()
      line.spaces(4)
      line.column(rails, FAINT, text)
      return line
    }
    const rows = []
    STEPS.forEach((step, i) => {
      if (step.before) {
        if (/^[ │]*$/.test(STEPS[i - 1].after)) rows.pop()
        rows.push(connector(step.before))
      }
      rows.push(node(f, step, rails, columns))
      if (i + 1 < STEPS.length) rows.push(connector(step.after))
    })

    const lines = [titles, ...rows]
    while (lines.length < height - 3) lines.push(f.line())

    const rule = f.line()
    rule.spaces(2)
    rule.put(FAINT, '─'.repeat(rule.left))
    return [...lines, rule, ...panel(f)]
  }

  function node(f, step, rails, columns) {
    const id = step.id
    const selected = id === demo.focus
    const [tone, mark, status] = look(id, f.tick)
    const muted = tone === MUTED
    const busy = [ORANGE, GOLD].includes(tone)

    const line = f.line()
    line.spaces(2)
    line.put(STRONG, selected ? '›' : ' ')
    line.spaces(1)
    const start = (step.lane ?? 0) * 2
    const track = [...(step.rails ?? '   ')]
    line.put(FAINT, track.slice(0, start).join(''))
    line.put(tone, mark)
    line.column(rails - start - 1, FAINT, track.slice(start + 1).join(''))
    line.spaces(2)

    line.cell(columns.name, cell => {
      cell.put(selected ? BOLD : muted ? MUTED : PLAIN, id)
      if (step.check) cell.put(BLUE, ' ◇')
    })
    if (columns.actor) {
      line.spaces(GAP)
      line.cell(columns.actor, cell => actor(cell, step, busy || selected && !muted, tone === ORANGE ? f.tick : null))
    }
    if (columns.status) {
      line.spaces(GAP)
      line.column(columns.status, tone, status)
    }
    if (columns.time) {
      line.spaces(GAP)
      line.right(tone === ORANGE ? PLAIN : selected && !muted ? BOLD : MUTED, stepTime(id))
    }
    return line
  }

  // Agents carry the mark of their own CLI.
  function actor(line, step, focus, working) {
    const mark = MARKS[step.who]
    if (mark) {
      const frame = working === null ? 0 : Math.floor(working / mark.pace) % mark.frames.length
      line.cell(SLOT, cell => cell.put(mark.color ?? (focus ? BOLD : MUTED), mark.frames[frame]))
    }
    line.put(!focus ? MUTED : mark ? (mark.color ?? BOLD) : PLAIN, step.who)
  }

  function panel(f) {
    const step = STEPS.find(item => item.id === demo.focus)
    const st = demo.steps[step.id]
    const [tone, mark, status] = look(step.id, f.tick)
    const clock = stepTime(step.id)

    const title = f.line()
    title.spaces(2)
    const right = [[tone, `${mark} ${status}`]]
    if (clock !== '—') right.push([FAINT, '   '], [PLAIN, clock])
    title.sides(right, line => {
      line.put(BOLD, step.id)
      if (step.check) line.put(BLUE, '   ◇ проверка')
    })

    const note = f.line()
    note.spaces(2)
    if (st.status === 'asking') note.put(GOLD, `?  ${question(step.id)}`)
    else if (st.status === 'blocked') note.put(MUTED, 'repeat approved, reconciliation required')
    else note.put(PLAIN, step.uses)

    return [title, note]
  }

  function questionPage(f, height) {
    const id = demo.asking
    const step = STEPS.find(item => item.id === id)
    const size = f.size - 2
    const rows = []
    const push = parts => {
      const line = f.line()
      line.spaces(2)
      for (const [style, text] of parts) line.put(style, text)
      rows.push(line)
    }
    const head = text => {
      if (rows.length && rows.at(-1).parts.length) rows.push(f.line())
      push([[BOLD, text]])
    }
    const field = (name, value) => {
      const indent = Math.min(16, Math.floor(size / 3))
      push([[MUTED, name], [PLAIN, ' '.repeat(indent - width(name))], [PLAIN, value]])
    }

    for (const text of wrap(question(id), size)) push([[BOLD, text]])
    rows.push(f.line())
    push([[PLAIN, 'Одобрение разрешит повтор действия.']])
    field('Версия', `1:${id}:1:3`)
    head('subject  ·  write.draft')
    push([[PLAIN, 'draft.md']])
    head('Подробности')
    field('Предмет', `${id} ${step.uses}`)
    field('Запрос', request(id))

    const room = height - 2
    const top = f.line()
    top.spaces(2)
    top.sides([[FAINT, rows.length > room ? `1–${room} из ${rows.length}` : '']], line => {
      line.put(BOLD, 'Вопрос')
      line.put(FAINT, '  ·  ')
      line.put(MUTED, id)
    })
    return [top, f.line(), ...rows.slice(0, room)]
  }

  function notice() {
    if (demo.phase === 'stale') return [GOLD, 'Исполнитель отключён  ·  ap resume']
    if (demo.accepted) return [GOLD, 'Ответ принят · для продолжения выполните ap resume']
    if (count('asking') && demo.page !== 'question') return [GOLD, 'Нужен ответ  ·  нажмите ?']
    return null
  }

  function footer(f) {
    const line = f.line()
    line.spaces(2)

    if (demo.prompt !== null) {
      line.sides([[BOLD, 'Enter'], [MUTED, ' отправить   '], [BOLD, 'Esc'], [MUTED, ' отмена']], left => {
        left.put(STRONG, ': ')
        const tail = [...demo.prompt]
        while (tail.length + 2 > left.left && tail.length) tail.shift()
        left.put(PLAIN, tail.join(''))
        left.put(ORANGE, '▏')
      })
      return [f.line(), line]
    }

    const keys = demo.page === 'question'
      ? [['a', 'Одобрить'], ['r', 'Отклонить'], ['?', 'Следующий'], ['g', 'Граф'], ['←→', 'Вкладки']]
      : [['↑↓', 'Выбор'], ['Enter', 'Сессия'], ['d', 'Детали'], ['←→', 'Вкладки'], ['p', 'Пауза'], ['h', 'Помощь'], [':', 'Команда']]
    if (demo.driver) keys.push(['^C', 'Отмена'])
    const quit = demo.driver ? 'Свернуть' : 'Выход'
    const note = notice()
    let room = Math.max(0, line.left - (note ? width(note[1]) + 4 : 0) - width(quit) - 2)

    line.sides([note ?? [PLAIN, '']], left => {
      for (const [key, text] of keys) {
        const size = width(key) + width(text) + 4
        if (size > room) continue
        room -= size
        left.put(BOLD, key)
        left.put(MUTED, ` ${text}`)
        left.spaces(3)
      }
      left.put(BOLD, 'q')
      left.put(MUTED, ` ${quit}`)
    })
    return [f.line(), line]
  }

  // The terminal keeps a two-column margin on the right, as the real one does.
  function frame(cols, tick) {
    const f = { cols, size: cols - 2, tick, line: () => new Line(cols - 2) }
    const top = [...header(f), ...tabs(f)]
    const bottom = footer(f)
    const space = ROWS - top.length - bottom.length

    const body = demo.page === 'question' ? questionPage(f, space) : graph(f, space)
    while (body.length < space) body.push(f.line())
    return [...top, ...body.slice(0, space), ...bottom]
  }

  // Box lines are drawn in CSS and other symbols sit in one cell, because the
  // web font has neither. The same rule paints the ap run screen.
  const SAFE = /[ -~ -ÿЁ-џ–—…›↑↓]/
  const BOX = { '━': 'b-h2', '─': 'b-h1', '│': 'b-v', '├': 'b-vr', '╮': 'b-ld', '╯': 'b-lu', '▏': 'b-bar' }

  function glyphs(text) {
    let html = ''
    let plain = ''
    const flush = () => {
      html += escapeText(plain)
      plain = ''
    }

    const chars = [...text]
    for (let i = 0; i < chars.length; i++) {
      const ch = chars[i]
      if (BOX[ch]) {
        flush()
        let run = 1
        while ((ch === '━' || ch === '─') && chars[i + run] === ch) run++
        html += `<i class="bx ${BOX[ch]}"${run > 1 ? ` style="width:${run}ch"` : ''}></i>`
        i += run - 1
      } else if (SAFE.test(ch)) {
        plain += ch
      } else {
        flush()
        html += `<i class="gl">${escapeText(ch)}</i>`
      }
    }
    flush()
    return html
  }

  function paint(lines) {
    tui.innerHTML = lines.map(line => {
      const html = line.parts.map(part => part.s ? `<span class="${part.s}">${glyphs(part.t)}</span>` : glyphs(part.t)).join('')
      return `<span class="ln">${html || ' '}</span>`
    }).join('')
  }

  // Eighty columns while the type stays readable, the narrow layout otherwise.
  function fit() {
    const probe = document.createElement('span')
    probe.textContent = '0'.repeat(100)
    probe.style.cssText = 'position:absolute;visibility:hidden;white-space:pre;font:100px var(--mono)'
    document.body.append(probe)
    const ratio = probe.getBoundingClientRect().width / 100 / 100
    probe.remove()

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

// The first message to an agent is copied as it reads on the page.
const brief = find('#brief')
const briefButton = find('.brief-copy')
const briefLabel = find('span', briefButton)

briefButton.addEventListener('click', async () => {
  const text = brief.textContent.replace(/\s+/g, ' ').trim()
  try {
    await navigator.clipboard.writeText(text)
    briefLabel.textContent = 'Скопировано'
    find('use', briefButton).setAttribute('href', '#ok')
  } catch {
    getSelection().selectAllChildren(brief)
    briefLabel.textContent = 'Текст выделен'
  }
  setTimeout(() => {
    briefLabel.textContent = 'Скопировать сообщение'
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
