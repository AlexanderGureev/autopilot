// One painted shaft serves every scene. Its black is lifted to the page colour
// once, so the canvases sit on the page without a blend mode, which Safari
// would recomposite on every frame.
const shaft = new Promise((resolve, reject) => {
  const image = new Image()
  image.src = new URL('assets/shaft.webp', document.currentScript.src).href
  image.decode().then(() => {
    const art = document.createElement('canvas')
    art.width = image.naturalWidth
    art.height = image.naturalHeight

    const ctx = art.getContext('2d', { alpha: false })
    ctx.fillStyle = '#040404'
    ctx.fillRect(0, 0, art.width, art.height)
    ctx.globalCompositeOperation = 'lighter'
    ctx.drawImage(image, 0, 0)
    resolve(art)
  }, reject)
})

// Coordinates match the 1200 × 900 orthographic camera in art/Autopilot.blend.
function factory(canvas) {
  const ctx = canvas.getContext('2d', { alpha: false })
  let wall = null
  const ready = shaft.then(art => {
    wall = art
  })

  const { sin, cos, PI } = Math
  const tau = 2 * PI
  const paper = '#fff0d8'
  const brass = '#efb081'
  const copper = '#b26946'
  const shade = '#381913'
  const enamel = '#210f0e'
  const fire = '#ff6226'
  const honey = '#ffac53'
  const white = '#fffbe3'
  const routes = new Map()
  const workshop = 'M431 -220V99L365 137V187L137 283L98 319L88 461L103 506H270L251 584L218 621V702L247 731H424L539 833L551 859H1350V749H786L775 673L690 619V508H738L778 475V345L748 301H614L535 187V137L469 99V-220Z M401 205L215 283H291L324 319V487L308 508L287 584H401L441 625V695L539 782V673L651 619V508H577L547 475V344L579 307L499 205L488 217H411Z'
  const outline = new Path2D(workshop)
  let cursor
  let time = 0
  let cycle = 0

  function clamp(t) {
    return Math.max(0, Math.min(1, t))
  }

  function smooth(t) {
    t = clamp(t)
    return t * t * (3 - 2 * t)
  }

  function at(x, y, angle = 0, scale = 1) {
    ctx.save()
    ctx.translate(x, y)
    ctx.rotate(angle)
    ctx.scale(scale, scale)
  }

  function paint(shape, stroke, width, fill) {
    if (fill) {
      ctx.fillStyle = fill
      ctx.fill(shape)
    }

    if (stroke) {
      ctx.lineWidth = width
      ctx.strokeStyle = stroke
      ctx.stroke(shape)
    }
  }

  function path(d, stroke = paper, width = 1.5, fill) {
    if (!routes.has(d)) routes.set(d, new Path2D(d))
    paint(routes.get(d), stroke, width, fill)
  }

  function line(x, y, a, b, color = paper, width = 1.5) {
    ctx.beginPath()
    ctx.moveTo(x, y)
    ctx.lineTo(a, b)
    ctx.lineWidth = width
    ctx.strokeStyle = color
    ctx.stroke()
  }

  function rect(x, y, w, h, r, stroke = paper, width = 1.5, fill = shade) {
    const shape = new Path2D()
    shape.roundRect(x, y, w, h, r)
    paint(shape, stroke, width, fill)
  }

  function dot(x, y, r, fill = paper, stroke, width = 1.4) {
    const shape = new Path2D()
    shape.arc(x, y, r, 0, tau)
    paint(shape, stroke, width, fill)
  }

  // Reuse the same falloff for the reflections, sparks and incandescent glass.
  const light = document.createElement('canvas')
  light.width = light.height = 256
  const lens = light.getContext('2d')
  const gradient = lens.createRadialGradient(128, 128, 0, 128, 128, 128)
  gradient.addColorStop(0, '#ffab50')
  gradient.addColorStop(.11, '#ff6b20c0')
  gradient.addColorStop(.32, '#fb421463')
  gradient.addColorStop(.7, '#ec330918')
  gradient.addColorStop(1, '#e6220600')
  lens.fillStyle = gradient
  lens.fillRect(0, 0, 256, 256)

  function glow(x, y, r, strength, height = r) {
    ctx.save()
    ctx.globalCompositeOperation = 'lighter'
    ctx.globalAlpha *= strength
    ctx.drawImage(light, x - r, y - height, r * 2, height * 2)
    ctx.restore()
  }

  function arc(x, y, power, phase) {
    if (power <= 0) return

    at(x, y)
    ctx.globalAlpha = power

    for (let i = 0; i < 25; i++) {
      const age = (time * (1.7 + i % 7 * .17) + i * .381 + phase) % 1
      const u = (10 + i % 9 * 5) * sin(i * 2.4 + phase)
      const v = 20 + 54 * Math.abs(cos(i * 37 + phase))
      const length = .055 + i % 4 * .026
      const t = Math.max(0, age - length)
      ctx.globalAlpha = (1 - age) * power
      line(u * t, t * (t * 39 - v), u * age, age * (age * 39 - v), i % 2 ? '#ffb059' : white, i % 3 ? 1.25 : .7)
    }

    ctx.globalAlpha = power
    glow(0, 0, 68, .8)
    glow(0, 0, 59, .93, 5)
    glow(0, 0, 24, 1)
    dot(0, 0, 3 + sin(time * 52), white)
    ctx.restore()
  }

  function bot(x, y, scale, face, id, look = 0) {
    const t = time + 7 * id
    const dx = cursor.lightX - x
    const dy = cursor.lightY - y + 24
    const wave = 1 - smooth((Math.hypot(dx, dy) - 27) / 65)
    const open = smooth(Math.abs(t % 4.31 - 2) / .1)
    const gaze = look * (1 - wave) + face * wave * Math.tanh(dx / 20) * 1.8

    at(x, y, 0, scale)
    ctx.scale(face, 1)
    path('M-5 -5V0M5 -5V0M0 -18V-12', brass, 2.2)

    // The elbow swings clear of the helmet before the hand rises.
    for (const side of [-1, 1]) {
      const lift = side === 1 ? wave : 0
      const elbowX = side * (13 + 6 * lift)
      const handX = elbowX + side * (1.5 + lift * (2 + 1.8 * sin(9 * t)))
      const handY = -6 - 15 * lift
      line(side * 8, -10, elbowX, -10, brass, 1.8)
      line(elbowX, -10, handX, handY, brass, 1.8)
      dot(handX, handY, 2.3, paper)
    }

    rect(-8, -13, 16, 9, 3, brass, 1.6, enamel)
    line(-2, -8.5, 2, -8.5, fire, 1.8)

    at(0, -27 + .5 * sin(t * 2), .045 * wave * sin(t * 3))
    line(0, -10, 0, -17, brass, 1.6)
    glow(0, -18, 10, .82)
    dot(0, -18, 2.25, fire, paper, 1.2)
    rect(-15, -10.5, 30, 21, 7, paper, 1.85, '#240f0b')

    const eyeHeight = 1.4 + 4.6 * open
    for (const eye of [-5, 5]) {
      const px = eye + gaze
      glow(px, 0, 8, .44 * open)
      rect(px - 1.75, -eyeHeight / 2, 3.5, eyeHeight, 1.75, null, 0, white)
    }
    ctx.restore()
    ctx.restore()
  }

  function crate(x, y, angle = 0, loaded = false, size = 1) {
    at(x, y, angle, size * .83)
    glow(0, 0, 32, loaded ? .77 : .48)
    path('M-13 -9L-8 -14H13V8L8 13H-13Z', paper, 1.4, loaded ? '#dd5119' : '#883718')
    path('M-13 -9H8L13 -14M8 -9V13', paper, 1.3)
    rect(-12, -8, 19, 20, 1, null, 0, '#4d2115')
    if (loaded) {
      path('M-2.4 -4L3 2L-2.4 8L-8 2Z', white, 1.25, fire)
      glow(-2, 2, 14, .69)
    }
    ctx.restore()
  }

  function gem(x, y, size = 1) {
    at(x, y, 0, size * .87)
    glow(0, 0, 34, .89)
    path('M-14 -4L-8 -11H8L14 -4L0 12Z', white, 1.52, '#f96620')
    path('M-14 -4H14M0 12L-5 -4L0 -11L5 -4L0 12', paper, 1.1)
    glow(-2, -3, 12, .72)
    ctx.restore()
  }

  function charge(x, y, phase, size = 1) {
    at(x, y, phase * PI, .88 * size)
    const w = 6 - 2.7 * sin(phase * 6.9)
    glow(0, 0, 32, .72)
    rect(-w, -7.1, 2 * w, 14.2, 1.25, '#ffcd92', 1.3, '#ff651c')
    ctx.restore()
  }

  function conveyor(x, y, length, floor) {
    at(x, y)
    for (let i = 16; i < length - 18; i += 49) {
      line(i, 12, i, floor - y, brass, 1.6)
    }

    rect(0, 0, length, 13, 6.5, paper, 1.55, enamel)
    const count = Math.round((length - 18) / 31)
    for (let i = 0; i <= count; i++) {
      dot(9 + i * (length - 18) / count, 6.5, 2.5, enamel, brass, 1.35)
    }

    ctx.restore()
  }

  function balcony(x, y, width, scale, id, brace = true) {
    bot(x + 23, y, scale, -1, id)

    at(x, y)
    if (brace) line(30, 0, width, 22, copper, 1.4)
    line(45, 0, 45, -13, brass, 1.3)
    line(45, -13, width, -13, brass, 1.3)
    line(0, 0, width, 0, paper, 2)
    ctx.restore()
  }

  function cog(x, y) {
    const teeth = 10
    const r = 38
    at(x, y, -.51 * time)
    ctx.beginPath()
    for (let i = 0; i < teeth; i++) {
      for (const [a, radius] of [[0, .82], [.22, .82], [.293, 1], [.699, 1], [.78, .82]]) {
        const t = tau * (i + a) / teeth
        ctx.lineTo(r * radius * cos(t), r * radius * sin(t))
      }
    }
    ctx.closePath()
    ctx.fillStyle = '#60240ebf'
    ctx.fill()
    ctx.strokeStyle = brass
    ctx.lineWidth = 1.55
    ctx.stroke()
    dot(0, 0, 22, shade, brass, 1.55)
    for (let j = 0; j < 3; j++) {
      ctx.rotate(tau / 3)
      line(0, 0, 0, 22, brass, 1.55)
    }
    ctx.restore()
  }

  function split() {
    const direction = -cos(tau * (cycle - .39))
    const pulse = cos(tau * (cycle - .24)) ** 6

    for (const side of [-1, 1]) {
      at(450, 145)
      ctx.scale(side, 1)
      ctx.globalAlpha = .68 + .32 * direction * side
      path('M4 3L40 29M30 28L40 29L36 20', brass, 1.45)
      ctx.restore()
    }

    dot(450, 145, 4, shade, paper)
    glow(450, 145, 25, .1 + .6 * pulse)
    bot(450, 209, .85, 1, 0, 1.45 * direction)
    line(426, 209, 474, 209, paper, 1.8)
  }

  // Both tools take over from their incoming square at the same point in the cycle.
  function forming(phase) {
    return smooth((phase - .26) / .12)
  }

  function press() {
    const stamp = smooth((cycle - .11) * 5) - smooth((cycle - .42) * 3)
    const travel = smooth((cycle - .51) * 2.25)
    const x = 214 + travel * 75
    const bottom = 406 + 27 * stamp

    cog(214, 351)
    rect(209, 351, 10, bottom - 351, 1, brass, 1.4, enamel)
    dot(214, 351, 8, shade, paper, 1.6)
    dot(214, 351, 3, fire)
    rect(195, bottom - 9, 38, 9, 1.5, paper, 1.6, shade)
    line(201, bottom - 4.5, 227, bottom - 4.5, honey, 1.3)

    balcony(257, 409, 67, .91, 1)
    conveyor(126, 459, 147, 505)

    const size = forming(cycle)
    if (size > 0) crate(x, 459 - 12 * size, 0, false, size)
    arc(214, 436, smooth((cycle - .25) * 14) * (1 - smooth((cycle - .43) * 4)), .53)
  }

  function inspect() {
    const focus = .5 + sin(time * 6) * .15 + sin(time * 13) * .11
    const lift = 5 * sin(tau * cycle)
    const drop = smooth((cycle - .61) * 2.57)
    const origin = 624 + 45 * drop

    path('M624 301V349M644 301V334Q644 344 634 344', brass, 1.55)
    rect(612, 339, 24, 32 + lift, 3, paper, 1.55, enamel)
    rect(619, 371 + lift, 10, 11, 1.5, brass, 1.45, shade)
    line(616, 365 + lift, 632, 365 + lift, fire, 2)

    conveyor(570, 460, 84, 508)
    balcony(699, 410, 79, .93, 2)

    const energy = .22 + (1 - drop) * focus
    line(624, 382 + lift, 624, 439, fire, 3.7)
    line(624, 382 + lift, 624, 439, white, 1.5)
    glow(624, 407, 13, energy, 52)

    const size = forming(cycle)
    if (size > 0) gem(origin, 460 - 12 * size, size)
    arc(624, 439, energy, 1.7)
  }

  function verify() {
    const scan = 299 + 12 * sin(tau * cycle)
    const x = 259 + 81 * smooth(cycle)
    path('M299 585V616M349 585V600H367V585', brass, 1.5, shade)
    rect(276, 615, 46, 13, 2, brass, 1.4)
    line(scan - 7, 628, scan + 7, 628, white, 2)
    at(scan, 628)
    const beam = ctx.createLinearGradient(0, 0, 0, 64)
    beam.addColorStop(0, '#ffdd8fb0')
    beam.addColorStop(1, '#ffb97014')
    path('M-7 0H7L34 63H-34Z', null, 0, beam)
    ctx.restore()

    balcony(375, 642, 66, .81, 3)
    conveyor(244, 690, 162, 731)

    crate(x, 678)
    crate(x + 81, 678)
    line(358, 600, 358, 691, fire, 4.2)
    line(358, 600, 358, 691, paper, 1.4)
    glow(358, 643, 15, .71, 79)
    rect(350, 684, 16, 46, 1, paper, 1.5)
    dot(358, 692, 2.5, cycle > .45 ? honey : white)
  }

  function assemble() {
    const pick = smooth((cycle - .082) * 5) - smooth((cycle - .442) * 3.76)
    const spread = 13 * (1 - pick)
    const lower = smooth((cycle - .21) * 4) - smooth((cycle - .53) * 3)
    const slide = smooth((cycle - .54) * 2.26)

    path('M539 696H656M684 696H779', brass, 1.55)
    path('M650 691L658 710H682L690 691Z', paper, 1.55, shade)
    at(670, 710)
    for (const side of [-1, 1]) {
      ctx.save()
      ctx.scale(side, 1)
      const dx = 25 + spread - lower * 9
      const dy = 25 + 12 * lower
      line(10, 0, dx, dy, brass, 2.4)
      line(dx, dy, 10 + spread, dy * 2, paper, 2.4)
      dot(10, 0, 5, enamel, paper, 1.6)
      dot(dx, dy, 3.8, shade, paper, 1.6)
      ctx.restore()
    }
    ctx.restore()

    balcony(718, 749, 68, .89, 4, false)
    conveyor(554, 821, 679, 859)

    if (cycle < .562) gem(670, 677 + smooth(cycle * 5) * 83 + lower * 25, 1 - smooth((cycle - .42) * 7))
    crate(586 + 84 * slide, 809)
    for (let i = 0; i < 7; i++) crate(670 + 84 * (slide + i), 809, 0, i > 0 || cycle > .43)
    arc(670, 797, smooth((cycle - .33) * 11) * (1 - smooth((cycle - .51) * 4)), 2.2)
  }

  // Interpolate between equal-distance samples even at high refresh rates.
  function track(d) {
    const route = document.createElementNS('http://www.w3.org/2000/svg', 'path')
    route.setAttribute('d', d)
    const length = route.getTotalLength()
    const count = Math.ceil(length * 2)
    const points = Array.from({ length: count + 1 }, (_, i) => route.getPointAtLength(i / count * length))

    function sample(t) {
      const position = t * count
      const i = Math.min(Math.floor(position), count - 1)
      const a = points[i]
      const b = points[i + 1]

      return {
        x: a.x + (b.x - a.x) * (position - i),
        y: a.y + (b.y - a.y) * (position - i)
      }
    }

    return { length, sample }
  }

  // Each packet travels down the shared inlet, turns at the hub, then exits
  // along its branch. A half-cycle offset alternates arrivals at the hub.
  function feed(d, duration, turns) {
    const { length, sample } = track(d)
    const inletSpeed = 76
    const turnDelay = .075
    const braking = .25
    const travel = duration - turnDelay + braking / 2
    const entryRate = inletSpeed * travel / length
    const spin = (turns - .5) * inletSpeed / length

    return () => {
      for (let age = duration + cycle; age > -2.5; age--) {
        // Slow on both sides of the turn without stopping at the junction.
        const elapsed = age - turnDelay * Math.tanh(age / .25)
        if (elapsed < 0) {
          charge(450, 110 + elapsed * inletSpeed, .5 + elapsed * spin)
          continue
        }

        const finish = age - duration
        const size = 1 - forming(finish)
        if (!size) continue

        // Match the inlet velocity, then brake to rest under the tool.
        const brake = clamp(finish / braking)
        const u = clamp((elapsed - braking * brake ** 2 / 2) / travel)
        const t = u + (entryRate - 1) * u * (1 - u) ** 2
        const { x, y } = sample(t)
        charge(x, y, .5 + (turns - .5) * t, size)
      }
    }
  }

  function rail(d, amount, render) {
    const { sample } = track(d)

    return () => {
      for (let i = 0; i < amount; i++) {
        const t = (i + cycle) / amount
        const { x, y } = sample(t)
        render(x, y, t)
      }
    }
  }

  function tumble(x, y, t) {
    crate(x, y, sin(t * tau) * .26, false, 1 - .15 * sin(t * PI))
  }

  const routesInMotion = [
    feed('M450 110C450 135 405 139 385 182Q377 199 363 205L168 286Q127 304 127 336V405Q127 451 167 451H214', 7, 3),
    feed('M450 110C450 132 494 149 518 185L590 291Q599 304 591 324Q584 341 584 366V418Q584 451 604 451H624', 5.5, 2.5),
    rail('M289 447V505L271 584Q247 622 259 678', 2, tumble),
    rail('M669 448L670 677', 2, (x, y) => gem(x, y)),
    rail('M421 678V699Q421 705 435 716L529 799Q540 809 555 809H586', 2, tumble)
  ]

  // Embers follow repeatable trajectories even when playback is paused.
  function dust(left, top, right, bottom) {
    for (let i = 1; i <= 450; i++) {
      const k = (i * .4325 + time * (.036 + i % 9 * .005)) % 1
      const x = 440 + 350 * sin(i * 51.741) + 6 * sin(k * tau)
      const y = 940 * ((i * .705244) % 1) - k * 82
      if (x < left || x > right || y < top || y > bottom) continue
      ctx.globalAlpha = .81 * sin(k * PI)
      dot(x, y, .42 + (i % 5) * .234, i % 3 ? honey : paper)
      if (i % 4 === 0) glow(x, y, 6, .8)
    }
    ctx.globalAlpha = 1
  }

  // At start the power runs down the shaft from the inlet, with a few
  // fluorescent stutters at the front.
  function blackout(power, left, top, right, bottom) {
    if (power >= 1) return

    const front = -160 + power * 1260
    const stutter = power < .5 ? .55 + .45 * Math.sign(sin(power * 91) + sin(power * 37 + 1)) : 1
    const shade = ctx.createLinearGradient(0, front - 210, 0, front + 30)
    shade.addColorStop(0, '#04040400')
    shade.addColorStop(.75, '#040404b8')
    shade.addColorStop(1, '#040404f5')

    ctx.save()
    ctx.fillStyle = shade
    ctx.fillRect(left, top, right - left, bottom - top)
    ctx.globalAlpha = 1 - stutter
    ctx.fillStyle = '#040404'
    ctx.fillRect(left, top, right - left, Math.max(0, front - top))
    ctx.restore()
  }

  function draw(seconds, view, pointer, power = 1) {
    if (!wall) return
    cursor = pointer
    time = seconds
    cycle = (time / 1.94) % 1

    const scale = canvas.width / view.width
    ctx.setTransform(scale, 0, 0, scale, -view.x * scale, -view.y * scale)
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'
    if (view.changed) {
      ctx.fillStyle = '#040404'
      ctx.fillRect(view.x - 1, view.y - 1, view.width + 2, canvas.height / scale + 2)
    }

    // At rest only repaint the lit part of the canvas visible through the aperture.
    const { x, y } = view.center
    const left = Math.max(0, x - view.radius)
    const right = Math.min(1200, x + view.radius)
    const top = Math.max(0, y - view.radius)
    const bottom = Math.min(900, y + view.radius)
    ctx.save()
    ctx.beginPath()
    ctx.rect(left, top, right - left, bottom - top)
    ctx.clip()
    ctx.drawImage(wall, 0, 0, 1200, 900)

    ctx.save()
    ctx.clip(outline, 'evenodd')
    ctx.translate(pointer.x * 1.25, pointer.y * 1.25)
    if (pointer.lightX > 0) glow(pointer.lightX, pointer.lightY, 112, .22)

    dust(left, top, right, bottom)
    if (top < 220) split()
    for (const move of routesInMotion) move()
    if (top < 510 && left < 324) press()
    if (top < 510 && right > 545) inspect()
    if (bottom > 580 && left < 443) verify()
    if (bottom > 650 && right > 530) assemble()
    ctx.restore()
    paint(outline, '#ffebd3ce', 1.35)
    blackout(power, left, top, right, bottom)
    ctx.restore()
  }

  return { draw, ready }
}
