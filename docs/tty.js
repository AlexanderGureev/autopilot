// The terminal screen of Autopilot in the browser. Layout, colours and words
// follow src/cli/watch. The queue demo (run.js) and the recovery demo (site.js)
// describe their own run and share everything that puts it on the screen.
const termui = (() => {
  const PLAIN = ''
  const BOLD = 'b'
  const MUTED = 'm'
  const FAINT = 'f'
  const ORANGE = 'o'
  const STRONG = 's'
  const GOLD = 'y'
  const GREEN = 'g'
  const RED = 'r'
  const BLUE = 'u'
  const CLAUDE = 'c'
  const SPARK = 'k'
  const GAP = 3
  const SLOT = 3
  const SPINNER = [...'⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏']

  // Agents carry the mark of their own CLI, everything else keeps a plain name.
  const MARKS = {
    codex: { frames: ['>_', '> '], pace: 6 },
    claude: { frames: ['✻', '✽', '✻', '✶', '✢', '✶'], pace: 2, color: CLAUDE }
  }

  const width = text => [...text].length
  const clamp = (value, low, high) => Math.min(high, Math.max(low, value))
  const spinner = tick => SPINNER[tick % SPINNER.length]

  // ------------------------------------------------------------------ cells

  class Line {
    constructor(cols) {
      this.parts = []
      this.left = cols
    }

    push(part) {
      const last = this.parts.at(-1)
      if (last && !part.px && !last.px && last.s === part.s && last.a === part.a) last.t += part.t
      else this.parts.push(part)
    }

    spaces(count) {
      const n = clamp(count, 0, this.left)
      if (n) this.push({ s: PLAIN, t: ' '.repeat(n) })
      this.left -= n
    }

    put(style, text, act) {
      if (this.left <= 0 || !text) return

      let chars = [...text.replace(/[\n\t]/g, ' ')]
      if (chars.length > this.left) chars = [...chars.slice(0, this.left - 1), '…']
      this.push({ s: style, t: chars.join(''), a: act })
      this.left -= chars.length
    }

    pixel(top, bottom) {
      if (this.left <= 0) return
      this.push({ px: true, top, bottom })
      this.left--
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

    // The right block stays whole, the left one ends two cells before it.
    sides(right, fill) {
      const used = right.reduce((sum, [, text]) => sum + width(text), 0)
      if (used + 12 > this.left) return fill(this)

      this.cell(this.left - used, line => line.cell(line.left - (used ? 2 : 0), fill))
      for (const [style, text, act] of right) this.put(style, text, act)
    }
  }

  function wrap(text, size) {
    const lines = []
    for (const raw of text.split('\n')) {
      let rest = [...raw]
      while (rest.length > size) {
        const space = rest.slice(0, size).lastIndexOf(' ')
        const split = space > size / 2 ? space : size
        lines.push(rest.slice(0, split).join(''))
        rest = rest.slice(split)
        while (rest[0] === ' ') rest.shift()
      }
      lines.push(rest.join(''))
    }
    return lines
  }

  function elapsed(seconds) {
    const s = Math.max(0, Math.floor(seconds))
    const clock = String(Math.floor(s / 60) % 60).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
    return s >= 3600 ? `${Math.floor(s / 3600)}:${clock}` : clock
  }

  const outOf = (n, one, many) => n % 10 === 1 && n % 100 !== 11 ? one : many

  // A frame: its size, the clock of the animation and empty lines.
  const canvas = (cols, rows, tick) => ({ cols, rows, tick, line: () => new Line(cols) })

  // ------------------------------------------------------------------ parts

  function putMark(line, who, working, quiet) {
    const mark = MARKS[who]
    const frame = working === null ? 0 : Math.floor(working / mark.pace) % mark.frames.length
    line.cell(SLOT, cell => cell.put(mark.color ?? (quiet ? MUTED : BOLD), mark.frames[frame]))
  }

  function putActor(line, who, focus, working) {
    const mark = MARKS[who]
    if (mark) putMark(line, who, working, !focus)
    line.put(!focus ? MUTED : mark ? mark.color ?? BOLD : PLAIN, who)
  }

  // One dash per item in display order. A thin line is what lies ahead.
  function segments(f, line, inks, size) {
    const dash = (tone, count) => line.put(tone, (tone === FAINT ? '─' : '━').repeat(Math.max(0, count)))
    const seg = Math.floor((size + 1) / inks.length)

    if (seg >= 2) {
      inks.forEach((tone, i) => {
        if (i) line.spaces(1)
        // A light spark runs through the segments in progress.
        const at = Math.floor(f.tick / 2) % (seg + 3)
        if (tone !== ORANGE || at >= seg - 1) return dash(tone, seg - 1)
        dash(tone, at)
        dash(SPARK, 1)
        dash(tone, seg - 2 - at)
      })
      return
    }

    for (let x = 0; x < size;) {
      const tone = inks[Math.floor(x * inks.length / size)]
      const from = x
      while (x < size && inks[Math.floor(x * inks.length / size)] === tone) x++
      dash(tone, x - from)
    }
  }

  function scale(f, line, view, reserve) {
    const total = view.inks.length
    const count = ` из ${total} ${outOf(total, view.one, view.many)}`
    const digits = String(view.done)
    const size = Math.min(line.left - width(digits) - width(count) - 3 - reserve, Math.max(2 * total - 1, 44))

    if (size >= 12) {
      segments(f, line, view.inks, size)
      line.spaces(3)
    }
    line.put(BOLD, digits)
    line.put(MUTED, count)
  }

  function list(line, facts) {
    facts.forEach(([tone, text], i) => {
      if (i) line.spaces(3)
      line.put(tone, text)
    })
  }

  // Where the run works, how far it is and what it still needs.
  function header(f, view) {
    const [tone, icon, text] = view.state
    const state = [[tone, `${icon} ${text}`], [BOLD, `   ${view.clock}`]]
    const place = line => {
      line.put(BOLD, view.project)
      line.put(FAINT, '  /  ')
      line.put(MUTED, view.place)
    }

    if (view.logo && f.cols >= 70 && f.rows >= 30) {
      const rows = [f.line()]
      for (let y = 0; y < 5; y++) {
        const line = f.line()
        line.spaces(2)
        view.logo(line, y)
        line.spaces(4)
        if (y === 0) line.sides(state, place)
        if (y === 2) scale(f, line, view, 0)
        if (y === 4) list(line, view.facts)
        rows.push(line)
      }
      return [...rows, f.line(), f.line()]
    }

    const first = f.line()
    first.spaces(2)
    first.sides(state, place)
    const rows = [f.line(), first]
    if (view.inks) {
      const second = f.line()
      second.spaces(2)
      scale(f, second, view, view.facts.reduce((sum, [, item]) => sum + width(item) + 3, 0))
      second.spaces(3)
      list(second, view.facts)
      rows.push(second)
    }
    return [...rows, f.line()]
  }

  // The way down from the queue to this page, with its state on the right.
  function trail(f, task, step, right = []) {
    const line = f.line()
    line.spaces(2)
    line.sides(right, left => {
      if (task) {
        left.put(MUTED, task.key)
        left.spaces(2)
        left.put(step ? PLAIN : BOLD, task.title)
        if (step) left.put(FAINT, '  ›  ')
      }
      left.put(BOLD, step)
    })
    return line
  }

  // A rule opens the panel and names what the panel is about.
  function rule(f, parts, right = '') {
    const line = f.line()
    line.spaces(2)
    line.put(FAINT, '── ')
    for (const [style, text] of parts) line.put(style, text)
    line.spaces(1)
    const tail = right ? width(right) + 4 : 0
    line.put(FAINT, '─'.repeat(Math.max(0, line.left - tail)))
    if (tail) {
      line.put(MUTED, ` ${right} `)
      line.put(FAINT, '─'.repeat(line.left))
    }
    return line
  }

  function clipped(f, style, text, limit) {
    const lines = wrap(text, Math.max(8, f.cols - 2)).filter(Boolean)
    return lines.slice(0, limit).map((row, i) => {
      const line = f.line()
      line.spaces(2)
      line.put(style, row + (i + 1 === limit && lines.length > limit ? '…' : ''))
      return line
    })
  }

  const panelLimit = height => height <= 9 ? 0 : height <= 15 ? 2 : 4

  // Steps top to bottom, parallel ones on their own rail. `look` tells how a
  // step is doing: its tone, mark, state in words, time and a note for people.
  function graph(f, height, { head, steps, look, selected, scroll = 0, panel }) {
    const lines = []
    if (head) {
      lines.push(head)
      if (height >= 10) lines.push(f.line())
    }

    const states = new Map(steps.map(step => [step.id, look(step)]))
    const widest = text => Math.max(...steps.map(text))
    const name = widest(step => width(step.label ?? step.id))
    const columns = {
      name: clamp(name, 8, 40),
      actor: clamp(widest(step => width(step.who) + (MARKS[step.who] ? SLOT : 0)), 3, 24),
      time: widest(step => width(states.get(step.id).time))
    }
    const taken = () => 2 + 3 + 2 + columns.name + ['actor', 'time'].reduce((sum, key) => sum + (columns[key] ? columns[key] + GAP : 0), 0)
    if (taken() > f.cols) columns.time = 0
    if (taken() > f.cols) columns.actor = 0

    const limit = panelLimit(height)
    const count = Math.max(0, height - lines.length - (limit ? limit + 3 : 0))
    const compact = count < steps.length * 2 - 1
    const connector = text => {
      const line = f.line()
      line.spaces(2)
      line.column(3, FAINT, text)
      return line
    }

    const rows = []
    let focus = 0
    steps.forEach((step, i) => {
      if (step.before) {
        if (!compact && /^[ │]*$/.test(steps[i - 1].after)) rows.pop()
        rows.push(connector(step.before))
      }
      if (step.id === selected) focus = rows.length
      rows.push(node(f, step, states.get(step.id), columns, step.id === selected))
      if (i + 1 < steps.length && (!compact || /[╮]/.test(step.after))) rows.push(connector(step.after))
    })

    const top = clamp(clamp(scroll, focus + 1 - count, focus), 0, Math.max(0, rows.length - count))
    lines.push(...rows.slice(top, top + count))

    if (limit) {
      const at = steps.findIndex(step => step.id === selected)
      const step = steps[at]
      const { tone, status } = states.get(selected)
      const place = rows.length > count ? `${at + 1} из ${steps.length}` : ''
      lines.push(f.line(), rule(f, [[BOLD, step.label ?? step.id], [PLAIN, '   '], [tone, status]], place), f.line())
      lines.push(...panel(step, limit).slice(0, limit))
    }
    return { lines, scroll: top }
  }

  function node(f, step, look, columns, selected) {
    const { tone, mark, status, time, note } = look
    const busy = [ORANGE, GOLD, RED].includes(tone)
    const line = f.line()
    line.act = `step:${step.id}`
    line.put(STRONG, selected ? '› ' : '  ')

    const start = (step.lane ?? 0) * 2
    const track = [...(step.rails ?? '   ')]
    line.put(FAINT, track.slice(0, start).join(''))
    line.put(tone, mark)
    line.column(2 - start, FAINT, track.slice(start + 1).join(''))
    line.spaces(2)

    line.column(columns.name, selected ? BOLD : busy ? PLAIN : MUTED, step.label ?? step.id)
    if (columns.actor) {
      line.spaces(GAP)
      line.cell(columns.actor, cell => putActor(cell, step.who, busy, tone === ORANGE ? f.tick : null))
    }
    if (columns.time) {
      line.spaces(GAP)
      line.column(columns.time, busy ? PLAIN : MUTED, time)
    }

    // The icons tell the routine states. Words are for what needs a person.
    line.spaces(GAP)
    if (tone === GOLD || tone === RED) line.put(tone, status)
    else if (note) line.put(MUTED, note)
    return line
  }

  // Lists of text: a paragraph, a labelled value, a moment of a session, a key.
  function text(f, items) {
    const size = Math.max(8, f.cols - 2)
    const rows = []
    const push = parts => {
      const line = f.line()
      line.spaces(2)
      for (const [style, value] of parts) line.put(style, value)
      rows.push(line)
    }
    const hang = (indent, tone, head, style, value) => wrap(value, size - indent).forEach((row, i) => {
      push([[tone, (i ? '' : head).padEnd(indent)], [style, row]])
    })

    for (const [kind, a, b, c] of items) {
      if (kind === 'text') for (const row of wrap(b, size)) push([[a, row]])
      if (kind === 'moment') hang(9, FAINT, a, b, c)
      if (kind === 'field') hang(Math.min(16, Math.floor(size / 3)), MUTED, a, b, c)
      if (kind === 'key') hang(Math.min(26, Math.floor(size / 3)), BOLD, a, PLAIN, b)
      if (kind === 'head') push([[BOLD, a]])
      if (kind === 'gap') rows.push(f.line())
    }
    return rows
  }

  // Keys go from the most useful one, a narrow screen drops them from the end.
  // The last ones always stay: they tell how to leave.
  function footer(f, { keys, last, notice, prompt }) {
    const line = f.line()
    line.spaces(2)

    if (prompt) {
      const hints = [[BOLD, 'Enter', 'key:Enter'], [MUTED, ` ${prompt.submit}   `, 'key:Enter'], [BOLD, 'Esc', 'key:Escape'], [MUTED, ' отмена', 'key:Escape']]
      line.sides(f.cols < 60 ? hints.slice(0, 2) : hints, left => {
        left.put(STRONG, prompt.label)
        if (prompt.text === undefined) return
        const tail = [...prompt.text]
        while (tail.length + 2 > left.left && tail.length) tail.shift()
        left.put(PLAIN, tail.join(''))
        left.put(ORANGE, '▏')
      })
      return [f.line(), line]
    }

    const size = ([, key, label]) => width(key) + width(label) + 4
    let room = line.left - last.reduce((sum, key) => sum + size(key), 0)
    if (notice && width(notice[1]) + 4 > room) notice = null
    if (notice) room -= width(notice[1]) + 2

    line.sides(notice ? [notice] : [], left => {
      const shown = keys.filter(key => {
        const fits = size(key) <= room
        if (fits) room -= size(key)
        return fits
      })
      for (const [i, [style, key, label, code]] of [...shown, ...last].entries()) {
        if (i) left.spaces(3)
        const act = code && `key:${code}`
        left.put(style, key, act)
        left.put(MUTED, ` ${label}`, act)
      }
    })
    return [f.line(), line]
  }

  // --------------------------------------------------------------- painting

  // Box lines are drawn in CSS and other symbols sit in one cell, because the
  // web font has neither.
  const SAFE = /[ -~ -ÿЁ-џ–—…›↑↓]/
  const BOX = { '━': 'b-h2', '─': 'b-h1', '│': 'b-v', '├': 'b-vr', '╮': 'b-ld', '╯': 'b-lu', '▏': 'b-bar' }
  const escape = value => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

  function glyphs(value) {
    let html = ''
    const chars = [...value]
    for (let i = 0; i < chars.length; i++) {
      const ch = chars[i]
      if (BOX[ch]) {
        let run = 1
        while ((ch === '━' || ch === '─') && chars[i + run] === ch) run++
        html += `<i class="bx ${BOX[ch]}"${run > 1 ? ` style="width:${run}ch"` : ''}></i>`
        i += run - 1
      } else {
        html += SAFE.test(ch) ? escape(ch) : `<i class="gl">${escape(ch)}</i>`
      }
    }
    return html
  }

  function paint(lines, hover) {
    return lines.map(line => {
      const html = line.parts.map(part => {
        if (part.px) return `<i class="px" style="--t:${part.top ?? 'transparent'};--b:${part.bottom ?? 'transparent'}"></i>`
        const attrs = (part.s ? ` class="${part.s}"` : '') + (part.a ? ` data-act="${part.a}"` : '')
        return attrs ? `<span${attrs}>${glyphs(part.t)}</span>` : glyphs(part.t)
      }).join('')
      const act = line.act ? ` data-act="${line.act}"` : ''
      return `<span class="ln${line.act ? ' row' : ''}${line.act && line.act === hover ? ' hot' : ''}"${act}>${html || ' '}</span>`
    }).join('')
  }

  // The width of one cell for a font of one pixel.
  function ratio() {
    const probe = document.createElement('span')
    probe.textContent = '0'.repeat(100)
    probe.style.cssText = 'position:absolute;visibility:hidden;white-space:pre;font:100px var(--mono)'
    document.body.append(probe)
    const size = probe.getBoundingClientRect().width / 100 / 100
    probe.remove()
    return size
  }

  return {
    PLAIN, BOLD, MUTED, FAINT, ORANGE, STRONG, GOLD, GREEN, RED, BLUE, GAP, SLOT, MARKS,
    Line, canvas, width, clamp, elapsed, spinner, outOf,
    putMark, segments, header, trail, rule, clipped, panelLimit, graph, text, footer, paint, ratio
  }
})()
