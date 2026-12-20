// Simulate the shipped examples in the browser. The CLI owns full validation.
function workbench(root) {
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)')
  const svgNS = 'http://www.w3.org/2000/svg'
  const find = selector => root.querySelector(selector)
  const textarea = find('textarea')
  const paint = find('.paint')
  const gutter = find('.gutter')
  const graph = find('.graph')
  const viewer = find('.viewer')
  const planOut = find('.plan-out')
  const runButton = find('.run')
  const stateLine = find('.state')
  const announcer = find('.sr-only')
  const log = find('.log')
  const tabs = [...root.querySelectorAll('.files button')]
  const views = [...root.querySelectorAll('.views button')]

  const builtins = {
    'spec.author@1': { kind: 'agent', executor: 'codex', description: 'Автор в дереве задания', inputs: { spec: 'string' }, outputs: {} },
    'git.snapshot@1': { kind: 'local', description: 'Снимок подготовленного рабочего дерева задания', inputs: {}, outputs: { tree: 'string' } },
    'git.verify@1': { kind: 'local', description: 'Проверка снимка и создание коммита автора', inputs: { subject: 'string' }, outputs: { commit: 'string' } },
    'git.candidate@1': { kind: 'local', description: 'Интеграция с предыдущим результатом и повтор verify на SHA кандидата', inputs: { source: 'string' }, outputs: { commit: 'string' } },
    'git.deliver@1': { kind: 'local', description: 'Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.', inputs: { candidate: 'string' }, outputs: { commit: 'string', base: 'string' } }
  }

  const article = {
    'project.write@1': { kind: 'agent', executor: 'codex', outputs: { draft: 'artifact' } },
    'project.review@1': { kind: 'agent', executor: 'claude', description: 'Проверяет статью и сообщает вердикт и замечания', inputs: { subject: 'artifact' }, outputs: { accepted: 'boolean' } },
    'project.facts@1': { kind: 'agent', executor: 'codex', inputs: { subject: 'artifact' }, outputs: { accepted: 'boolean' } },
    'project.approve@1': { kind: 'approval', inputs: { question: 'string', subject: 'artifact' }, outputs: { subject: 'artifact' } },
    'project.export@1': { kind: 'external', argv: ['export-report'], inputs: { document: 'artifact' } },
    'project.collect@1': { kind: 'agent', executor: 'codex', inputs: { topic: 'string' }, outputs: { notes: 'string' } },
    'project.compose@1': { kind: 'agent', executor: 'codex', inputs: { left: 'string', right: 'string' }, outputs: { draft: 'artifact' } },
    'project.submission@1': { kind: 'workflow', workflow: 'submission', inner: 'write', innerUses: 'project.compose@1', repairs: 1, inputs: { left: 'string', right: 'string' }, outputs: { draft: 'artifact' } }
  }

  const presets = {
    checks: {
      directory: 'examples/checks',
      maxParallel: 1,
      operations: {
        'project.format@1': { kind: 'command', description: 'Print the format step', argv: ['/bin/echo', 'format'] },
        'project.test@1': { kind: 'command', description: 'Print the test step', argv: ['/bin/echo', 'test'] }
      },
      source: `version = 1
description = "Run format, then test"

[[nodes]]
id = "format"
uses = "project.format@1"

[[nodes]]
id = "test"
uses = "project.test@1"
after = ["format"]
`
    },
    article: {
      directory: 'examples/article',
      maxParallel: 2,
      operations: article,
      critic: 'facts',
      note: 'Год первого запуска указан неверно, проверьте источник.',
      source: `version = 1
inputs = []
outputs = {}

[[nodes]]
id = "write"
uses = "project.write@1"
maxRepairs = 2

[[nodes]]
id = "review"
uses = "project.review@1"
inputs.subject = { from = "write.draft" }
check = true

[[nodes]]
id = "facts"
uses = "project.facts@1"
inputs.subject = { from = "write.draft" }
check = true

[[nodes]]
id = "approve"
uses = "project.approve@1"
inputs.subject = { from = "write.draft" }
inputs.question = { value = "Разрешить экспорт этой редакции?" }
after = ["review", "facts"]

[[nodes]]
id = "export"
uses = "project.export@1"
inputs.document = { from = "approve.subject" }
`
    },
    report: {
      directory: 'examples/article',
      maxParallel: 2,
      operations: article,
      critic: 'review',
      note: 'Во втором разделе нет вывода, допишите итог.',
      source: `version = 1
description = "Два исследования, вложенный автор, две рецензии, согласование и экспорт"
inputs = []
outputs = {}

[[nodes]]
id = "left"
uses = "project.collect@1"
inputs.topic = { value = "История" }

[[nodes]]
id = "right"
uses = "project.collect@1"
inputs.topic = { value = "Применение" }

[[nodes]]
id = "article"
uses = "project.submission@1"
inputs.left = { from = "left.notes" }
inputs.right = { from = "right.notes" }

[[nodes]]
id = "review"
uses = "project.review@1"
inputs.subject = { from = "article.draft" }
check = true

[[nodes]]
id = "facts"
uses = "project.facts@1"
inputs.subject = { from = "article.draft" }
check = true

[[nodes]]
id = "approve"
uses = "project.approve@1"
inputs.subject = { from = "article.draft" }
inputs.question = { value = "Разрешить экспорт этой редакции?" }
after = ["review", "facts"]

[[nodes]]
id = "export"
uses = "project.export@1"
inputs.document = { from = "approve.subject" }
`
    },
    implement: {
      directory: 'examples/development',
      maxParallel: 2,
      resources: { gpu: 1 },
      spec: '010',
      title: 'inventory',
      operations: {
        'project.arch-review@1': { kind: 'agent', executor: 'codex', inputs: { subject: 'string' }, outputs: { accepted: 'boolean' } },
        'project.perf-review@1': { kind: 'agent', executor: 'claude', inputs: { subject: 'string' }, outputs: { accepted: 'boolean' } },
        'project.audit@1': { kind: 'agent', executor: 'codex', inputs: { commit: 'string' } },
        'project.report@1': { kind: 'agent', executor: 'codex', inputs: { topic: 'string' } }
      },
      critic: 'performance',
      note: 'Цикл выделяет память на каждой итерации.',
      source: `version = 1
description = "Две рецензии дерева до проверки, аудит кандидата до доставки"
inputs = ["spec"]

[[nodes]]
id = "impl"
uses = "spec.author@1"
inputs.spec = { from = "input.spec" }
maxRepairs = 1

[[nodes]]
id = "snapshot"
uses = "git.snapshot@1"
after = ["impl"]

[[nodes]]
id = "architecture"
uses = "project.arch-review@1"
inputs.subject = { from = "snapshot.tree" }
check = true

[[nodes]]
id = "performance"
uses = "project.perf-review@1"
inputs.subject = { from = "snapshot.tree" }
check = true

[[nodes]]
id = "verify"
uses = "git.verify@1"
inputs.subject = { from = "snapshot.tree" }
after = ["architecture", "performance"]

[[nodes]]
id = "candidate"
uses = "git.candidate@1"
inputs.source = { from = "verify.commit" }

[[nodes]]
id = "audit"
uses = "project.audit@1"
inputs.commit = { from = "candidate.commit" }

[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "candidate.commit" }
after = ["audit"]

[outputs]
commit = { from = "deliver.commit" }
`
    }
  }

  // ---------------------------------------------------------------- TOML

  // A strict reader for the part of TOML that workflows use. It keeps the line
  // of every key so the editor can point at the exact place of a mistake.
  function parse(text) {
    const doc = {}
    const nodes = []
    let table = doc
    let block = null
    let pos = 0
    let line = 0

    function fail(message, at = line) {
      throw { message: 'expected TOML: ' + message, line: at }
    }

    function spaces() {
      while (text[pos] === ' ' || text[pos] === '\t' || text[pos] === '\r') pos++
    }

    function comment() {
      if (text[pos] === '#') while (pos < text.length && text[pos] !== '\n') pos++
    }

    function blank() {
      for (;;) {
        spaces()
        comment()
        if (text[pos] !== '\n') return
        pos++
        line++
      }
    }

    function key() {
      const parts = []
      for (;;) {
        spaces()
        if (text[pos] === '"') {
          parts.push(basic())
        } else {
          const match = /^[A-Za-z0-9_-]+/.exec(text.slice(pos, pos + 120))
          if (!match) fail(parts.length ? 'invalid key' : 'invalid statement')
          parts.push(match[0])
          pos += match[0].length
        }
        spaces()
        if (text[pos] !== '.') return parts
        pos++
      }
    }

    function basic() {
      const start = line
      let value = ''
      pos++
      for (;;) {
        const c = text[pos]
        if (c === undefined || c === '\n') fail('invalid basic string, expected `"`', start)
        if (c === '"') {
          pos++
          return value
        }
        if (c === '\\') {
          const next = text[pos + 1]
          const escapes = { n: '\n', t: '\t', '"': '"', '\\': '\\', r: '\r' }
          if (next === 'u') {
            value += String.fromCharCode(parseInt(text.slice(pos + 2, pos + 6), 16))
            pos += 6
            continue
          }
          if (!(next in escapes)) fail('invalid escape sequence')
          value += escapes[next]
          pos += 2
          continue
        }
        value += c
        pos++
      }
    }

    function value() {
      const c = text[pos]
      const rest = text.slice(pos, pos + 40)

      if (c === '"') return basic()

      if (c === "'") {
        const end = text.indexOf("'", pos + 1)
        const stop = text.indexOf('\n', pos)
        if (end < 0 || (stop >= 0 && stop < end)) fail('invalid literal string, expected `\'`')
        const result = text.slice(pos + 1, end)
        pos = end + 1
        return result
      }

      if (c === '[') {
        const start = line
        const items = []
        pos++
        for (;;) {
          blank()
          if (pos >= text.length) fail('unclosed array, expected `]`', start)
          if (text[pos] === ']') {
            pos++
            return items
          }
          items.push(value())
          blank()
          if (text[pos] === ',') {
            pos++
            continue
          }
          if (text[pos] !== ']') fail('unclosed array, expected `]`', start)
        }
      }

      if (c === '{') {
        const inline = {}
        pos++
        spaces()
        if (text[pos] === '}') {
          pos++
          return inline
        }
        for (;;) {
          const path = key()
          if (text[pos] !== '=') fail('key with no value, expected `=`')
          pos++
          spaces()
          assign(inline, path, value())
          spaces()
          if (text[pos] === ',') {
            pos++
            continue
          }
          if (text[pos] === '}') {
            pos++
            return inline
          }
          fail('invalid inline table, expected `}`')
        }
      }

      const word = /^(true|false)(?![A-Za-z0-9_-])/.exec(rest)
      if (word) {
        pos += word[0].length
        return word[0] === 'true'
      }

      const number = /^[+-]?\d[\d_]*(\.\d+)?([eE][+-]?\d+)?(?![A-Za-z0-9_.-])/.exec(rest)
      if (number) {
        pos += number[0].length
        return Number(number[0].replace(/_/g, ''))
      }

      fail('string values must be quoted, expected literal string')
    }

    function assign(target, path, item) {
      let cursor = target
      for (const part of path.slice(0, -1)) {
        cursor[part] ??= {}
        if (typeof cursor[part] !== 'object' || Array.isArray(cursor[part])) fail('duplicate key')
        cursor = cursor[part]
      }
      const last = path[path.length - 1]
      if (last in cursor) fail('duplicate key')
      cursor[last] = item
    }

    for (;;) {
      blank()
      if (pos >= text.length) break

      const start = line
      if (text[pos] === '[') {
        const many = text[pos + 1] === '['
        pos += many ? 2 : 1
        const path = key()
        if (text.slice(pos, pos + (many ? 2 : 1)) !== (many ? ']]' : ']')) fail('invalid table header, expected `' + (many ? ']]' : ']') + '`')
        pos += many ? 2 : 1

        if (many && path.join('.') === 'nodes') {
          doc.nodes ??= []
          if (!Array.isArray(doc.nodes)) fail('duplicate key')
          table = {}
          doc.nodes.push(table)
          block = { start, end: start, keys: {} }
          nodes.push(block)
        } else {
          table = {}
          assign(doc, path, table)
          block = null
        }
      } else {
        const path = key()
        if (text[pos] !== '=') fail('key with no value, expected `=`')
        pos++
        spaces()
        assign(table, path, value())
        if (block) {
          block.keys[path[0]] ??= start
          block.keys[path.join('.')] = start
          block.end = line
        }
      }

      spaces()
      comment()
      if (pos < text.length && text[pos] !== '\n') fail('expected newline, found `' + text[pos] + '`')
    }

    return { doc, nodes }
  }

  // ---------------------------------------------------------------- plan

  const fields = ['id', 'check', 'maxRepairs', 'uses', 'inputs', 'after', 'when', 'resources']

  function describe(value) {
    if (typeof value === 'string') return `string ${JSON.stringify(value)}`
    if (typeof value === 'boolean') return `boolean \`${value}\``
    if (typeof value === 'number') return `integer \`${value}\``
    return Array.isArray(value) ? 'sequence' : 'map'
  }

  function list(values) {
    return '[' + values.map(v => JSON.stringify(v)).join(', ') + ']'
  }

  // Mirrors the compiler's order: shape, identity, operations, ports, links, cycles.
  function compile(text, preset, name) {
    const file = `workflows/${name}.toml`
    const { doc, nodes: blocks } = parse(text)
    const catalog = { ...builtins, ...preset.operations }
    const at = (i, name) => blocks[i] ? blocks[i].keys[name] ?? blocks[i].start : 0
    const fail = (message, line) => {
      throw { message: `${file} ${message}`, line }
    }

    if (doc.version === undefined) throw { message: `${file}  missing field \`version\``, line: 0 }
    if (doc.version !== 1) {
      const line = text.split('\n').findIndex(row => /^\s*version\s*=/.test(row))
      throw { message: `${file}: expected workflow name and version 1, got ${name}@${doc.version}`, line }
    }

    for (const name of Object.keys(doc)) {
      if (!['version', 'description', 'inputs', 'outputs', 'nodes'].includes(name)) {
        throw { message: `${file}: unknown field \`${name}\`, expected one of \`version\`, \`description\`, \`inputs\`, \`outputs\`, \`nodes\``, line: 0 }
      }
    }

    const declared = Array.isArray(doc.inputs) ? doc.inputs : []
    const raw = doc.nodes ?? []
    const nodes = []
    const byId = new Map()

    raw.forEach((item, i) => {
      const id = typeof item.id === 'string' ? item.id : ''
      const where = `${id} nodes[${i}]`

      if (item.id === undefined) throw { message: `${file}  nodes[${i}]: missing field \`id\``, line: at(i) }
      for (const name of Object.keys(item)) {
        if (!fields.includes(name)) fail(`${where}.${name}: unknown field \`${name}\`, expected one of ${fields.map(f => '`' + f + '`').join(', ')}`, at(i, name))
      }
      if (typeof item.id !== 'string') fail(`${where}.id: invalid type: ${describe(item.id)}, expected a string`, at(i, 'id'))
      if (item.uses === undefined) fail(`${where}: missing field \`uses\``, at(i))
      if (typeof item.uses !== 'string') fail(`${where}.uses: invalid type: ${describe(item.uses)}, expected a string`, at(i, 'uses'))
      if (item.after !== undefined && (!Array.isArray(item.after) || item.after.some(a => typeof a !== 'string'))) fail(`${where}.after: invalid type: ${describe(item.after)}, expected a sequence`, at(i, 'after'))
      if (item.check !== undefined && typeof item.check !== 'boolean') fail(`${where}.check: invalid type: ${describe(item.check)}, expected a boolean`, at(i, 'check'))
      if (item.maxRepairs !== undefined && !(Number.isInteger(item.maxRepairs) && item.maxRepairs >= 0)) fail(`${where}.maxRepairs: invalid type: ${describe(item.maxRepairs)}, expected u32`, at(i, 'maxRepairs'))
      if (item.resources !== undefined && !Array.isArray(item.resources)) fail(`${where}.resources: invalid type: ${describe(item.resources)}, expected a sequence`, at(i, 'resources'))

      const inputs = item.inputs ?? {}
      if (typeof inputs !== 'object' || Array.isArray(inputs)) fail(`${where}.inputs: invalid type: ${describe(inputs)}, expected a map`, at(i, 'inputs'))
      for (const [port, binding] of Object.entries(inputs)) {
        const keys = binding && typeof binding === 'object' ? Object.keys(binding) : []
        if (keys.length !== 1 || !['from', 'value'].includes(keys[0]) || (keys[0] === 'from' && typeof binding.from !== 'string')) {
          fail(`${where}.inputs.${port}: data did not match any variant of untagged enum Binding (expected { from = ... } or { value = ... })`, at(i, 'inputs.' + port))
        }
      }

      const node = { ...item, inputs, after: item.after ?? [], resources: item.resources ?? [], index: i, lines: blocks[i] }
      nodes.push(node)
    })

    for (const node of nodes) {
      if (node.id === 'input' || byId.has(node.id) || !/^[A-Za-z0-9_-]+$/.test(node.id)) fail(`expected unique non-reserved node id, got ${JSON.stringify(node.id)}`, at(node.index, 'id'))
      byId.set(node.id, node)
    }

    const available = Object.keys(catalog).sort()
    for (const node of nodes) {
      node.op = catalog[node.uses]
      if (!node.op) fail(`${node.id}: expected available operation ${list(available)}, got ${node.uses}. See autopilot get operations`, at(node.index, 'uses'))

      const expected = Object.keys(node.op.inputs ?? {}).sort()
      const got = Object.keys(node.inputs).sort()
      if (expected.join() !== got.join()) fail(`${node.id}.inputs: expected ${list(expected)}, got ${list(got)}`, at(node.index, got.length ? 'inputs' : 'uses'))
    }

    // Resolves `node.output` and `input.name`, returning the producer and its type.
    function reference(node, ref, where, line) {
      if (ref.startsWith('input.')) {
        const name = ref.slice(6)
        if (!declared.includes(name)) fail(`${where}: expected declared input, got ${ref}`, line)
        return { node: 'input', output: name, type: 'string' }
      }

      const dot = ref.indexOf('.')
      const source = byId.get(ref.slice(0, dot))
      const output = ref.slice(dot + 1)
      const type = source?.op.outputs?.[output]
      if (dot < 1 || !type) fail(`${where}: expected local node.output, got ${JSON.stringify(ref)}`, line)
      return { node: source.id, output, type }
    }

    const edges = []
    for (const node of nodes) {
      node.deps = new Set()

      for (const [port, binding] of Object.entries(node.inputs).sort()) {
        if (!('from' in binding)) continue
        const line = at(node.index, 'inputs.' + port)
        const source = reference(node, binding.from, `${node.id}.inputs.${port}`, line)
        const wanted = node.op.inputs[port]
        if (wanted !== source.type) fail(`${node.id}.inputs.${port}: expected ${wanted}, got ${source.type}`, line)
        if (source.node === 'input') continue
        node.deps.add(source.node)
        edges.push({ from: source.node, to: node.id, kind: 'from', port, output: source.output })
      }

      for (const name of node.after) {
        if (!byId.has(name)) fail(`${node.id}.after: expected local node, got ${JSON.stringify(name)}`, at(node.index, 'after'))
        node.deps.add(name)
        if (!edges.some(e => e.from === name && e.to === node.id)) edges.push({ from: name, to: node.id, kind: 'after' })
      }

      if (node.when !== undefined) {
        if (typeof node.when !== 'object' || typeof node.when.from !== 'string') fail(`${node.id}.when: expected { from = ..., eq = ... }`, at(node.index, 'when'))
        const source = reference(node, node.when.from, `${node.id}.when`, at(node.index, 'when'))
        if (source.node !== 'input') {
          node.deps.add(source.node)
          if (!edges.some(e => e.from === source.node && e.to === node.id)) edges.push({ from: source.node, to: node.id, kind: 'after' })
        }
      }

      for (const name of node.resources) {
        if (!preset.resources?.[name]) fail(`${node.id}: expected resource with capacity >= 1, got undeclared ${name}`, at(node.index, 'resources'))
      }
    }

    // A check reads the producer's subject and answers with a boolean verdict.
    const checksOf = new Map()
    for (const node of nodes) {
      if (!node.check) continue
      const subject = node.inputs.subject
      if (!subject?.from || subject.from.startsWith('input.') || node.op.outputs?.accepted !== 'boolean') fail(`${node.id}: unconditional check requires subject reference and boolean accepted`, at(node.index, 'check'))
      const producer = subject.from.split('.')[0]
      node.producer = producer
      if (!checksOf.has(producer)) checksOf.set(producer, [])
      checksOf.get(producer).push(node.id)
    }
    for (const node of nodes) {
      if (node.maxRepairs !== undefined && !['agent', 'external'].includes(node.op.kind)) fail(`${node.id}: maxRepairs belongs to the producer`, at(node.index, 'maxRepairs'))
      node.budget = node.op.kind === 'workflow' ? node.op.repairs ?? 0 : node.maxRepairs ?? 0
    }

    for (const snapshot of nodes.filter(node => node.uses === 'git.snapshot@1')) {
      const authors = (snapshot.after ?? []).filter(id => byId.get(id)?.maxRepairs !== undefined)
      if (authors.length > 1) fail('Неоднозначный автор снимка', at(snapshot.index, 'after'))
      snapshot.author = authors[0]
      snapshot.budget = byId.get(snapshot.author)?.budget ?? 0
    }

    // Tarjan's components report every node on a cycle at once, like the CLI.
    const order = []
    const marks = new Map()
    const stack = []
    let counter = 0
    function visit(id) {
      const mark = { index: counter, low: counter, open: true }
      counter++
      marks.set(id, mark)
      stack.push(id)
      for (const dep of byId.get(id).deps) {
        if (!marks.has(dep)) {
          visit(dep)
          mark.low = Math.min(mark.low, marks.get(dep).low)
        } else if (marks.get(dep).open) {
          mark.low = Math.min(mark.low, marks.get(dep).index)
        }
      }
      if (mark.low === mark.index) {
        const group = []
        let member
        do {
          member = stack.pop()
          marks.get(member).open = false
          group.push(member)
        } while (member !== id)
        if (group.length > 1 || byId.get(id).deps.has(id)) fail(`expected acyclic links, cycle among ${list(group.sort())}`, at(byId.get(group.sort()[0]).index))
        order.push(id)
      }
    }
    for (const node of nodes) if (!marks.has(node.id)) visit(node.id)

    for (const [name, binding] of Object.entries(doc.outputs ?? {})) {
      const ref = binding?.from
      const dot = ref ? ref.indexOf('.') : -1
      if (dot < 1 || !byId.get(ref.slice(0, dot))?.op.outputs?.[ref.slice(dot + 1)]) {
        throw { message: `${file} outputs.${name}: expected local node.output, got ${JSON.stringify(ref ?? '')}`, line: text.split('\n').findIndex(l => l.trim().startsWith(name)) }
      }
    }

    // Everyone downstream of a reviewed producer waits for all of its checks.
    const ancestors = new Map()
    for (const id of order) {
      const set = new Set()
      for (const dep of byId.get(id).deps) {
        set.add(dep)
        for (const far of ancestors.get(dep)) set.add(far)
      }
      ancestors.set(id, set)
    }
    for (const node of nodes) {
      node.waits = new Set(node.deps)
      for (const [producer, checks] of checksOf) {
        if (!ancestors.get(node.id).has(producer) || checks.includes(node.id)) continue
        checks.forEach(check => node.waits.add(check))
      }
    }

    return { nodes, byId, edges, order, checksOf, outputs: doc.outputs ?? {}, description: doc.description }
  }

  // ------------------------------------------------------------- ap plan

  // The text of `ap plan` (src/cli/plan.rs) for the checked graph. A direct
  // workflow is planned as is. The development example is planned as the queue
  // after `ap add`: one job J1 with the Git steps around its graph.
  function planText(plan, preset, name) {
    const queue = Boolean(preset.spec)
    const steps = queue ? jobSteps(plan, preset, name) : workflowSteps(plan, preset)
    const header = queue ? queueHeader(plan, preset, name) : [`<i>План ${name}@2  ·  задача 1  ·  maxParallel = ${preset.maxParallel}  ·  maxRetries = 0</i>`, `<i>Каталог  ~/autopilot/${preset.directory}</i>`]
    header.splice(2, 0, '<i>timeout ограничивает запуск программы. wait --timeout завершает ожидание наблюдателя. longRunningAfter только уведомляет.</i>')
    const tail = []

    if (!queue) {
      for (const [port, ref] of Object.entries(plan.outputs).sort()) tail.push(`${escape(resolve(plan, ref.from))} → outputs.${port}`)
    }
    tail.push(`<i>Программы могут изменять файлы проекта и использовать ресурсы системы. Подробности — ap plan${queue ? '' : ' --workflow=' + name} --json</i>`)

    const out = queue ? [...addition(preset, name), '', '<b>ap plan</b>'] : [`<b>ap plan --workflow ${name}</b>`]
    return [...out, ...header, ...planLines(steps), ...tail].join('\n')
  }

  function addition(preset, name) {
    return [
      `<b>ap add ${preset.spec} --workflow ${name}</b>`,
      'Среда refs/heads/main  ·  задач 0 → 1',
      `Добавление  ${job(preset, name)}`,
      'Приоритет       J1',
      'Интеграция      J1',
      'Доставка до     —',
      'Доставка после  J1',
      'Изменения записаны.',
      'Полный план — ap plan.'
    ]
  }

  const job = (preset, name) => `J1  ·  specs / "${preset.spec}"  ${preset.title}  ·  ${name}  ·  приоритет 1  ·  зависимости нет`

  function queueHeader(plan, preset, name) {
    const lines = [
      `План очереди  ·  refs/heads/main  ·  задач 1  ·  редакция 1  ·  maxParallel = ${preset.maxParallel}  ·  maxRetries = 0`,
      `Каталог  ~/autopilot/${preset.directory}`,
      ...Object.entries(preset.resources ?? {}).map(([resource, limit]) => `Ресурс ${resource}  ·  лимит ${limit}`),
      `Задача ${job(preset, name)}`,
      'Приёмка в результат запуска  ·  J1',
      'Подготовка  npm ci'
    ]
    if (plan.nodes.some(node => node.uses === 'spec.author@1')) lines.push('Проверка  vp run verify  ·  предел доработок проекта 2')
    lines.push('Разрешение конфликтов  project.resolve@1  ·  codex', `Вход J1/spec = «spec/actual/${preset.spec}-${preset.title}.md»`)
    return lines.map(line => `<i>${escape(line)}</i>`)
  }

  function action(op) {
    if (op.kind === 'workflow') return 'процесс ' + op.workflow
    if (op.kind === 'approval') return 'согласование версии владельцем'
    if (op.argv) return (op.kind === 'external' ? 'external  ' : '') + op.argv.join(' ')
    return op.executor ?? 'локально'
  }

  function brief(text) {
    const chars = [...text]
    return chars.length > 96 ? chars.slice(0, 96).join('') + '…' : text
  }

  function literal(value) {
    if (Array.isArray(value)) return `список из ${value.length} элементов`
    if (value && typeof value === 'object') return `объект из ${Object.keys(value).length} полей`
    return typeof value === 'string' ? `«${brief(value)}»` : JSON.stringify(value)
  }

  // A reference to a nested workflow reads from the step inside it.
  function resolve(plan, ref, prefix = '') {
    const dot = ref.indexOf('.')
    const node = plan.byId.get(ref.slice(0, dot))
    const local = node?.op.kind === 'workflow' ? `${node.id}/${node.op.inner}${ref.slice(dot)}` : ref
    return prefix + local
  }

  // Inputs are [port, text, reference]: a reference names the step it reads from.
  function planStep(plan, node, prefix, input) {
    const source = from => from.startsWith('input.') && input ? input(from) : resolve(plan, from, prefix)
    return {
      id: prefix + node.id,
      uses: node.uses,
      op: node.op,
      check: node.check,
      resources: node.resources,
      inputs: Object.entries(node.inputs).sort().map(([port, binding]) => 'from' in binding ? [port, source(binding.from), true] : [port, literal(binding.value), false]),
      after: [...node.after].sort().map(id => prefix + id),
      when: node.when && { from: source(node.when.from), eq: literal(node.when.eq) },
      needs: new Set([...node.waits].map(id => prefix + id)),
      exports: []
    }
  }

  function review(plan, node, author, prefix) {
    const checks = plan.checksOf.get(node.id)
    return checks && { checks: checks.map(id => prefix + id).sort(), author: node.author ? prefix + node.author : author, max: node.budget }
  }

  function workflowSteps(plan, preset, prefix = '', input) {
    const steps = []
    for (const node of plan.nodes) {
      const own = planStep(plan, node, prefix, input)
      if (node.op.kind !== 'workflow') {
        own.review = review(plan, node, own.id, prefix)
        steps.push(own)
        continue
      }

      // The call exports what its inner step produces; the inner step gets the call's inputs.
      const inner = own.id + '/' + node.op.inner
      own.exports = Object.keys(node.op.outputs).sort().map(port => [port, `${inner}.${port}`])
      own.children = [inner]
      steps.push(own, {
        id: inner,
        uses: node.op.innerUses,
        op: preset.operations[node.op.innerUses],
        inputs: own.inputs,
        after: [],
        needs: new Set(own.needs),
        exports: [],
        parent: own.id,
        review: review(plan, node, inner, prefix)
      })
    }
    return steps
  }

  // `ap add` puts the graph inside J1: a base step before it, cleanup after it.
  function jobSteps(plan, preset, name) {
    const input = from => from.replace('input.', 'input.J1/')
    const inside = workflowSteps(plan, preset, 'J1/', input)
    for (const item of inside) {
      item.parent ??= 'J1'
      if (item.inputs.some(([, from, ref]) => ref && from.startsWith('J1/@base.'))) item.needs.add('J1/@base')
      item.prepare = !['git.deliver@1', 'git.snapshot@1','spec.author@1'].includes(item.uses)
    }

    const base = { id: 'J1/@base', prepare: true, uses: '@base', op: { kind: 'local', description: 'Зафиксировать принятую базу, создать отдельное рабочее дерево' }, inputs: [], after: [], needs: new Set(), exports: [] }
    const call = {
      id: 'J1',
      uses: '@workflow/' + name,
      op: { kind: 'workflow', workflow: name, description: plan.description },
      inputs: [['spec', 'input.J1/spec', true]],
      after: [],
      needs: new Set(['J1/@base']),
      exports: Object.entries(plan.outputs).sort().map(([port, ref]) => [port, resolve(plan, ref.from, 'J1/')]),
      children: inside.map(item => item.id)
    }
    const checks = inside.filter(item => item.check).map(item => item.id)
    const cleanup = { id: '@cleanup/J1', uses: '@cleanup', op: { kind: 'local', description: 'Освободить собственные чистые деревья после приёмки' }, inputs: [], after: [], needs: new Set(['J1', ...checks]), exports: [] }
    return [base, call, ...inside, cleanup]
  }

  function planLines(steps) {
    const byId = new Map(steps.map(item => [item.id, item]))
    const ancestors = new Map()
    const depth = item => item.parent ? 1 + depth(byId.get(item.parent)) : 0

    // Waiting for a call waits for everything inside it; a nested step also
    // follows its enclosing call.
    const reach = item => {
      if (ancestors.has(item.id)) return ancestors.get(item.id)
      const set = new Set()
      ancestors.set(item.id, set)
      const add = (id, inside) => {
        set.add(id)
        for (const far of reach(byId.get(id))) set.add(far)
        if (inside) for (const child of byId.get(id).children ?? []) add(child, true)
      }
      for (const id of item.needs) add(id, true)
      for (let parent = item.parent; parent; parent = byId.get(parent).parent) add(parent, false)
      return set
    }
    steps.forEach(reach)

    // The deepest ready group first, then fewer predecessors, then by name.
    const order = []
    const pending = steps.map(item => item.id).sort()
    while (pending.length) {
      const ready = pending.filter(id => [...ancestors.get(id)].every(a => order.includes(a)))
      const next = ready.reduce((best, id) => {
        const a = [-depth(byId.get(id)), ancestors.get(id).size]
        const b = [-depth(byId.get(best)), ancestors.get(best).size]
        return a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]) ? id : best
      })
      pending.splice(pending.indexOf(next), 1)
      order.push(next)
    }

    const levels = new Map()
    const branches = []
    for (const id of order) {
      const level = Math.max(-1, ...[...ancestors.get(id)].map(a => levels.get(a))) + 1
      levels.set(id, level)
      ;(branches[level] ??= []).push(id)
    }

    const lines = []
    if (branches.some(group => group.length > 1)) lines.push('∥ Независимые ветки могут идти параллельно в пределах лимитов и ресурсов.')

    order.forEach((id, index) => {
      const item = byId.get(id)
      let head = `<b>${escape(id)}</b>  ${escape(action(item.op))}  [${escape(item.uses)}]`
      if (item.op.description) head += `  ·  ${escape(brief(item.op.description))}`
      if (item.check) head += '  ·  обязательная проверка'
      if (item.resources?.length) head += `  ·  ресурсы ${item.resources.join(', ')}`
      const peers = branches[levels.get(id)]
      if (peers.length > 1 && peers[0] === id) head += `  ·  ∥ ${peers.slice(1).join(', ')}`

      const before = order.slice(0, index)
      const nearest = before.filter(prev => ancestors.get(id).has(prev) && !before.some(other => other !== prev && ancestors.get(id).has(other) && ancestors.get(other).has(prev)))
      if (nearest.length > 1) head += '  ·  объединение'
      lines.push('  ' + head)

      const implicit = new Set(item.needs)
      for (const [port, text, ref] of item.inputs) {
        if (ref) implicit.delete(text.slice(0, text.indexOf('.')))
        lines.push(`    ${ref ? escape(text) : `<em>${escape(text)}</em>`} → ${escape(id)}.${port}`)
      }
      for (const after of item.after) {
        implicit.delete(after)
        lines.push(`    ${escape(after)} → ${escape(id)} (after)`)
      }
      if (item.when) {
        implicit.delete(item.when.from.slice(0, item.when.from.indexOf('.')))
        lines.push(`    ${escape(item.when.from)} → ${escape(id)} (when == ${escape(item.when.eq)})`)
      }
      for (const need of [...implicit].sort()) lines.push(`    ${escape(id)} ждёт ${escape(need)}`)
      for (const [port, source] of item.exports) lines.push(`    ${escape(source)} → ${escape(id)}.${port}`)
      if (item.prepare) lines.push('    С подготовкой рабочего дерева')
      if (item.review) {
        lines.push(`    Проверки одной редакции  ${item.review.checks.join(' ∥ ')}`)
        lines.push(`    Замечания и предыдущий результат ↩ ${escape(item.review.author)}  ·  maxRepairs = ${item.review.max}`)
        lines.push(`    После доработки заново  ${item.review.checks.join(', ')}`)
      }
    })
    return lines
  }

  function count(n, one, few, many) {
    const tens = n % 100
    const units = n % 10
    const word = tens > 10 && tens < 20 ? many : units === 1 ? one : units > 1 && units < 5 ? few : many
    return `${n} ${word}`
  }

  function escape(text) {
    return String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  }

  // ---------------------------------------------------------------- editor

  const span = (kind, text) => `<span class="${kind}">${escape(text)}</span>`

  // Colours one line by scanning it, so markup never leaks into later rules.
  function colour(line) {
    const header = /^(\s*)(\[\[?[^\]]*\]?\]?)(.*)$/.exec(line)
    if (header) return escape(header[1]) + span('t', header[2]) + values(header[3])

    const pair = /^(\s*)([A-Za-z0-9_."@-]+)(\s*=)(.*)$/.exec(line)
    if (pair) return escape(pair[1]) + span('k', pair[2]) + span('p', pair[3]) + values(pair[4])

    return values(line)
  }

  function values(text) {
    let out = ''
    let i = 0
    while (i < text.length) {
      const c = text[i]
      const rest = text.slice(i)

      if (c === '"') {
        let j = i + 1
        while (j < text.length && text[j] !== '"') j += text[j] === '\\' ? 2 : 1
        out += span('s', text.slice(i, j + 1))
        i = j + 1
        continue
      }
      if (c === '#') {
        out += span('c', rest)
        break
      }

      const word = /^(true|false|-?\d+(?:\.\d+)?)(?![\w.-])/.exec(rest)
      if (word && (i === 0 || /[\s=[,{]/.test(text[i - 1]))) {
        out += span('n', word[0])
        i += word[0].length
        continue
      }

      const name = /^[A-Za-z0-9_-]+(?=\s*=)/.exec(rest)
      if (name) {
        out += span('k', name[0])
        i += name[0].length
        continue
      }

      out += '{}[],='.includes(c) ? span('p', c) : escape(c)
      i++
    }
    return out
  }

  function highlight(text, error, focus) {
    return text.split('\n').map((line, i) => {
      let html = colour(line)
      if (error && error.line === i) html = `<span class="bad">${html || ' '}</span>`
      if (focus && i >= focus.start && i <= focus.end) html = `<span class="hl">${html || ' '}</span>`
      return html
    }).join('\n') + '\n'
  }

  // ---------------------------------------------------------------- state

  let presetName = 'article'
  let preset = presets.article
  let plan = null
  let error = null
  let focus = null
  let view = 'graph'
  let layoutCache = null
  const elements = new Map()
  const sim = { phase: 'idle', time: 0, nodes: new Map(), packets: [], repairs: new Map(), asking: null }

  function fileName() {
    return 'workflows/' + tabs.find(tab => tab.dataset.preset === presetName).textContent
  }

  function workflowName() {
    return fileName().replace(/^workflows\/|\.toml$/g, '')
  }

  function assignment() {
    return `autopilot add ${preset.spec} --workflow ${workflowName()}`
  }

  function refresh() {
    const text = textarea.value
    try {
      plan = compile(text, preset, workflowName())
      error = null
    } catch (problem) {
      error = { message: problem.message ?? String(problem), line: problem.line ?? 0 }
      if (!error.message.startsWith('workflows/')) error.message = fileName() + ': ' + error.message
    }

    paint.innerHTML = highlight(text, error, focus)
    const lines = text.split('\n').length
    gutter.innerHTML = Array.from({ length: lines }, (_, i) => error && error.line === i ? `<span class="err">${i + 1}</span>` : i + 1).join('\n')
    syncScroll()

    if (!error) render()
    if (sim.phase === 'idle') {
      log.innerHTML = error
        ? '<li><span>—</span><b>plan</b><i class="bad">exit 2 · запуск невозможен</i></li>'
        : '<li><span>—</span><b>plan</b><i class="ok">exit 0 · план проверен, ничего не запущено</i></li>'
    }
    graph.classList.toggle('stale', !!error)
    runButton.disabled = !!error
    planOut.innerHTML = error ? `<span class="err">${escape(error.message)}</span>` : planText(plan, preset, workflowName())
    status()
  }

  function syncScroll() {
    paint.style.transform = `translate(${-textarea.scrollLeft}px, ${-textarea.scrollTop}px)`
    gutter.scrollTop = textarea.scrollTop
  }

  textarea.addEventListener('input', () => {
    stop()
    refresh()
  })
  textarea.addEventListener('scroll', syncScroll)
  textarea.addEventListener('keydown', event => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault()
      if (!error) start()
    }
  })

  // The caret line selects the node it belongs to.
  function caretNode() {
    if (!plan) return null
    const line = textarea.value.slice(0, textarea.selectionStart).split('\n').length - 1
    return plan.nodes.find(node => line >= node.lines.start && line <= node.lines.end + 1)?.id ?? null
  }

  for (const type of ['keyup', 'click', 'focus']) {
    textarea.addEventListener(type, () => hover(caretNode(), false))
  }
  textarea.addEventListener('blur', () => hover(null, false))

  function hover(id, scroll) {
    for (const [key, element] of elements) element.classList.toggle('hot', key === id)
    graph.querySelectorAll('.edge').forEach(edge => edge.classList.toggle('hot', !!id && (edge.dataset.from === id || edge.dataset.to === id)))

    const node = id && plan?.byId.get(id)
    focus = node ? { start: node.lines.start, end: node.lines.end } : null
    paint.innerHTML = highlight(textarea.value, error, focus)

    if (node && scroll) {
      const lineHeight = parseFloat(getComputedStyle(textarea).lineHeight)
      const top = node.lines.start * lineHeight
      if (top < textarea.scrollTop || top + 5 * lineHeight > textarea.scrollTop + textarea.clientHeight) {
        textarea.scrollTo({ top: top - lineHeight * 2, behavior: 'smooth' })
      }
    }
  }

  // ---------------------------------------------------------------- graph

  const kindLabel = op => ({
    agent: `agent · ${op.executor}`,
    workflow: `workflow · ${op.workflow}`,
    approval: 'approval · вы',
    command: 'command',
    external: 'external',
    local: 'встроенный'
  })[op.kind]

  // Layers come from the longest path; inside a layer, parents' order decides.
  function arrange() {
    const layer = new Map()
    for (const id of plan.order) {
      const deps = [...plan.byId.get(id).deps]
      layer.set(id, deps.length ? Math.max(...deps.map(d => layer.get(d))) + 1 : 0)
    }
    const depth = Math.max(0, ...layer.values()) + 1
    const rows = Array.from({ length: depth }, () => [])
    for (const node of plan.nodes) rows[layer.get(node.id)].push(node.id)

    // One width for the whole drawing, wide enough for the longest label.
    const longest = Math.max(...plan.nodes.map(node => Math.max(node.id.length * 8.2, (kindLabel(node.op).length + 4) * 6.4)))
    const narrow = viewer.clientWidth < 520
    const width = Math.round(Math.min(236, Math.max(narrow ? 150 : 178, longest + 74)))
    const gap = 26
    const place = new Map()
    rows.forEach((row, r) => {
      if (r > 0) {
        const center = id => {
          const parents = [...plan.byId.get(id).deps].map(d => place.get(d).x)
          return parents.reduce((a, b) => a + b, 0) / parents.length
        }
        row.sort((a, b) => center(a) - center(b) || plan.byId.get(a).index - plan.byId.get(b).index)
      }
      const span = row.length * width + (row.length - 1) * gap
      row.forEach((id, i) => place.set(id, { x: -span / 2 + width / 2 + i * (width + gap), row: r }))
    })

    let y = 0
    const heights = rows.map(row => Math.max(...row.map(id => plan.byId.get(id).op.kind === 'workflow' ? 70 : 54)))
    const tops = heights.map(h => {
      const top = y
      y += h + 44
      return top
    })
    for (const [id, spot] of place) {
      spot.h = plan.byId.get(id).op.kind === 'workflow' ? 70 : 54
      spot.y = tops[spot.row] + heights[spot.row] / 2
      spot.w = width
    }

    const xs = [...place.values()].map(p => p.x)
    return { place, rows, bounds: { left: Math.min(...xs) - width / 2, right: Math.max(...xs) + width / 2, top: 0, bottom: y - 44 } }
  }

  // Orthogonal wires with rounded corners; long ones take a lane beside the column.
  function route(edge, layout) {
    const a = layout.place.get(edge.from)
    const b = layout.place.get(edge.to)
    const x1 = a.x
    const y1 = a.y + a.h / 2
    const x2 = b.x - (edge.kind === 'after' ? 10 : 0) * Math.sign(b.x - a.x || 0)
    const y2 = b.y - b.h / 2 - 2
    const r = 10

    const blocked = [...layout.place.entries()].some(([id, p]) => id !== edge.from && id !== edge.to && p.row > a.row && p.row < b.row && Math.abs(p.x - x1) < p.w / 2 + 6)
    const end = { x: x2, y: y2 }
    if (!blocked && Math.abs(x1 - x2) < 1) return { ...end, d: `M${x1} ${y1}V${y2}` }

    if (!blocked) {
      const mid = y2 - 22
      const dir = Math.sign(x2 - x1)
      return { ...end, d: `M${x1} ${y1}V${mid - r}Q${x1} ${mid} ${x1 + dir * r} ${mid}H${x2 - dir * r}Q${x2} ${mid} ${x2} ${mid + r}V${y2}` }
    }

    const lane = layout.bounds.right + 26
    const top = y1 + 16
    const bottom = y2 - 18
    return { ...end, d: `M${x1} ${y1}V${top - r}Q${x1} ${top} ${x1 + r} ${top}H${lane - r}Q${lane} ${top} ${lane} ${top + r}V${bottom - r}Q${lane} ${bottom} ${lane - r} ${bottom}H${x2 + r}Q${x2} ${bottom} ${x2} ${bottom + r}V${y2}` }
  }

  function element(name, attributes = {}, parent) {
    const el = document.createElementNS(svgNS, name)
    for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value)
    parent?.append(el)
    return el
  }

  let edgeLayer
  let nodeLayer
  let packetLayer

  function render() {
    if (!edgeLayer) {
      edgeLayer = element('g', { class: 'edges' }, graph)
      nodeLayer = element('g', { class: 'nodes' }, graph)
      packetLayer = element('g', { class: 'packets' }, graph)
    }

    if (!plan.nodes.length) {
      edgeLayer.replaceChildren()
      nodeLayer.replaceChildren()
      elements.clear()
      return
    }

    const layout = arrange()
    layoutCache = layout

    // Fit the drawing into the space above the legend, enlarging small graphs a little.
    const box = viewer.getBoundingClientRect()
    const pad = box.width < 520 ? 14 : 30
    const legend = box.width < 520 ? 70 : 48
    const narrow = box.width < 520
    const bounds = { left: layout.bounds.left - (narrow ? 10 : 40), right: layout.bounds.right + (narrow ? 40 : 60), top: layout.bounds.top - 24, bottom: layout.bounds.bottom + 12 }
    const room = { width: box.width - pad * 2, height: box.height - pad - legend }
    const scale = Math.min(1.2, room.width / (bounds.right - bounds.left), room.height / (bounds.bottom - bounds.top))
    const centerX = (bounds.left + bounds.right) / 2
    const centerY = (bounds.top + bounds.bottom) / 2

    graph.setAttribute('viewBox', `${centerX - box.width / 2 / scale} ${centerY - (pad / 2 + room.height / 2) / scale} ${box.width / scale} ${box.height / scale}`)

    edgeLayer.innerHTML = ''
    for (const edge of plan.edges) {
      const { d, x, y } = route(edge, layout)
      edge.path = element('path', { d, class: 'edge ' + edge.kind, 'data-from': edge.from, 'data-to': edge.to }, edgeLayer)
      element('path', { d: `M${x - 4} ${y - 6}L${x + 4} ${y - 6}L${x} ${y + 1}Z`, class: 'head' }, edgeLayer)
    }

    for (const [id, el] of elements) {
      if (!plan.byId.has(id)) {
        el.remove()
        elements.delete(id)
      }
    }

    for (const node of plan.nodes) {
      const spot = layout.place.get(node.id)
      let el = elements.get(node.id)
      const signature = [node.uses, node.check, node.budget, node.when ? 1 : 0, node.resources.join(), spot.w, spot.h].join('|')

      if (!el || el.dataset.signature !== signature) {
        const fresh = !el
        el?.remove()
        el = element('g', { class: 'node', 'data-id': node.id }, nodeLayer)
        el.dataset.signature = signature
        el.style.transform = `translate(${spot.x}px, ${spot.y}px)`
        if (fresh) el.animate([{ opacity: 0, filter: 'blur(4px)' }, { opacity: 1, filter: 'blur(0)' }], { duration: 600, delay: spot.row * 70, easing: 'cubic-bezier(.16,1,.3,1)', fill: 'backwards' })
        drawNode(el, node, spot)
        el.addEventListener('pointerenter', () => hover(node.id, true))
        el.addEventListener('pointerleave', () => hover(caretNode(), false))
        el.addEventListener('click', () => {
          const { start } = plan.byId.get(node.id).lines
          const offset = textarea.value.split('\n').slice(0, start + 1).join('\n').length + 1
          textarea.focus({ preventScroll: true })
          textarea.setSelectionRange(offset, offset)
          hover(node.id, true)
        })
        elements.set(node.id, el)
      }
      el.style.transform = `translate(${spot.x}px, ${spot.y}px)`
      nodeLayer.append(el)
    }

    paintState()
  }

  function drawNode(el, node, { w, h }) {
    const left = -w / 2
    const top = -h / 2
    element('rect', { class: 'box', x: left, y: top, width: w, height: h, rx: 11 }, el)
    element('rect', { class: 'ring', x: left, y: top, width: w, height: h, rx: 11, pathLength: 226 }, el)

    const glyph = element('svg', { class: 'glyph', x: left + 13, y: node.op.kind === 'workflow' ? top + 13 : -11, width: 22, height: 22, viewBox: '0 0 24 24' }, el)
    element('use', { href: '#kind-' + (node.op.kind === 'local' ? 'command' : node.op.kind) }, glyph)

    const textTop = node.op.kind === 'workflow' ? top + 22 : -1
    element('text', { class: 'name', x: left + 46, y: textTop }, el).textContent = node.id
    element('text', { class: 'kind', x: left + 46, y: textTop + 15 }, el).textContent = kindLabel(node.op)

    if (node.op.kind === 'workflow') {
      element('rect', { class: 'group', x: left + 46, y: top + 44, width: w - 60, height: 18, rx: 5 }, el)
      element('text', { class: 'group-label inner', x: left + 54, y: top + 56.5 }, el).textContent = `↳ ${node.op.inner}`
    }

    // Badges sit on the top edge like tags on a drawing.
    const badges = []
    if (node.check) badges.push(['check', '#ffb36b', '#1a0d03'])
    if (node.budget) badges.push([`↺ ${node.budget}`, '#2a2522', '#d8cbbf'])
    if (node.when) badges.push(['when', '#2a2522', '#d8cbbf'])
    for (const name of node.resources) badges.push([name, '#2a2522', '#d8cbbf'])
    let x = -left - 10
    for (const [label, fill, color] of badges) {
      const width = label.length * 6.1 + 12
      x -= width
      element('rect', { class: 'badge-box', x, y: top - 8, width, height: 16, rx: 4, fill }, el)
      element('text', { class: 'badge', x: x + 6, y: top + 3.5, fill: color }, el).textContent = label
      x -= 5
    }

    element('text', { class: 'mark', x: -left - 18, y: node.op.kind === 'workflow' ? top + 31 : 5, 'text-anchor': 'middle' }, el)
  }

  // ---------------------------------------------------------------- run

  const length = op => ({ agent: 2.3, command: .7, external: .9, local: 1.1, workflow: 2.7 })[op.kind] ?? 1

  function reset() {
    packetLayer?.replaceChildren()
    edgeLayer?.querySelectorAll('.repair').forEach(path => path.remove())
    sim.time = 0
    sim.nodes = new Map(plan.nodes.map(node => [node.id, { state: 'waiting', attempt: 0, round: 0 }]))
    sim.packets = []
    sim.repairs = new Map()
    sim.asking = null
    sim.reason = ''
    closeAsk()
    log.innerHTML = ''
  }

  function start() {
    if (!plan || error) return
    reset()
    sim.phase = 'running'
    if (preset.spec) {
      note('—', assignment(), '', 'go')
      note('—', 'autopilot run', '', 'go')
    } else {
      note('—', 'autopilot run --workflow ' + workflowName(), '', 'go')
    }
    loop()
    status()
  }

  function stop() {
    if (sim.phase === 'idle') return
    sim.phase = 'idle'
    if (plan) reset()
    paintState()
    status()
  }

  runButton.addEventListener('click', () => {
    if (sim.phase === 'running' || sim.phase === 'asking') stop()
    else start()
  })

  function clock() {
    const s = Math.floor(sim.time)
    return String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
  }

  function note(id, text, detail = '', tone = '') {
    const item = document.createElement('li')
    item.innerHTML = `<span>${clock()}</span><b>${escape(id)}</b><i class="${tone}">${escape(text)}${detail ? ' · ' + escape(detail) : ''}</i>`
    log.append(item)
    while (log.children.length > 4) log.firstElementChild.remove()
  }

  function ready(node) {
    const states = sim.nodes
    for (const dep of node.waits) {
      if (states.get(dep).state !== 'done') return `dependency ${dep}`
    }
    if (sim.packets.some(p => p.to === node.id)) return 'transfer'
    return ''
  }

  function schedule() {
    const running = plan.nodes.filter(n => sim.nodes.get(n.id).state === 'running' && n.op.kind !== 'approval')
    for (const id of plan.order.slice()) {
      const node = plan.byId.get(id)
      const state = sim.nodes.get(id)
      if (state.state !== 'waiting') continue

      const reason = ready(node)
      if (reason) {
        state.reason = reason
        continue
      }

      if (node.op.kind === 'approval') {
        state.state = 'asking'
        sim.phase = 'asking'
        sim.asking = node.id
        note(node.id, '? ждёт вашего ответа', '', 'ask')
        openAsk(node)
        sound('ask')
        continue
      }

      if (running.length >= preset.maxParallel) {
        state.reason = 'maxParallel'
        continue
      }
      const busy = node.resources.find(name => running.filter(n => n.resources.includes(name)).length >= preset.resources[name])
      if (busy) {
        state.reason = `resource ${busy}`
        continue
      }

      state.state = 'running'
      state.attempt++
      state.started = sim.time
      state.length = length(node.op) * (state.round ? .75 : 1) * (.85 + ((id.length * 37 + state.attempt * 11) % 30) / 100)
      running.push(node)
      const who = node.op.executor ?? node.op.workflow ?? node.op.kind
      note(node.id, state.attempt > 1 ? `▶ попытка ${state.attempt}` : '▶ start', who, 'go')
    }
  }

  function finish(node) {
    const state = sim.nodes.get(node.id)

    if (node.check) {
      const material = plan.byId.get(node.producer)
      const producer = material.author ? plan.byId.get(material.author) : material
      const checks = plan.checksOf.get(node.producer)
      const critic = checks.includes(preset.critic) ? preset.critic : [...checks].sort().pop()
      const firstRound = (sim.repairs.get(producer.id) ?? 0) === 0 && !state.passed
      state.state = firstRound && node.id === critic ? 'rejected' : 'done'
      if (state.state === 'rejected') {
        note(node.id, '✗ замечание', preset.note ?? 'нужна доработка', 'bad')
        sound('low')
      }
      else note(node.id, '✓ accepted', '', 'ok')

      const group = checks.map(id => sim.nodes.get(id))
      if (group.some(s => s.state === 'running' || s.state === 'waiting')) return
      if (!group.some(s => s.state === 'rejected')) {
        group.forEach(s => s.passed = true)
        return
      }

      // All verdicts of one version go back to the author together.
      const used = sim.repairs.get(producer.id) ?? 0
      if (used >= producer.budget) {
        sim.phase = 'blocked'
        sim.reason = `${checks.filter(id => sim.nodes.get(id).state === 'rejected').join(', ')} rejected, maxRepairs = ${producer.budget} исчерпан. Решение за владельцем.`
        note(producer.id, '? доработки закончились', '', 'ask')
        return
      }

      sim.repairs.set(producer.id, used + 1)
      if (material !== producer) {
        const snapshot = sim.nodes.get(material.id)
        snapshot.state = 'waiting'
        snapshot.round++
      }
      const author = sim.nodes.get(producer.id)
      author.state = 'waiting'
      author.round++
      for (const id of checks) {
        const check = sim.nodes.get(id)
        if (check.state === 'rejected') send(id, producer.id, 'note', returnPath(id, producer.id))
        check.state = 'waiting'
        check.round++
      }
      note(producer.id, `↺ доработка ${used + 1}/${producer.budget}`, 'все замечания одним списком', 'ask')
      setTimeout(() => edgeLayer.querySelectorAll('.repair').forEach(path => path.remove()), 1400)
      return
    }

    state.state = 'done'
    note(node.id, '✓ succeeded', '', 'ok')
    for (const edge of plan.edges.filter(e => e.from === node.id)) {
      send(edge.from, edge.to, edge.kind === 'after' ? 'signal' : 'cargo', edge.path)
    }
  }

  function returnPath(from, to) {
    const a = layoutCache.place.get(from)
    const b = layoutCache.place.get(to)
    const side = a.x >= b.x ? 1 : -1
    const x1 = a.x + side * a.w / 2
    const x2 = b.x + side * b.w / 2
    const out = Math.max(x1, x2) * side + 34
    return element('path', { d: `M${x1} ${a.y}C${out * side} ${a.y} ${out * side} ${b.y} ${x2} ${b.y}`, class: 'edge repair' }, edgeLayer)
  }

  function send(from, to, kind, path) {
    const shape = kind === 'signal'
      ? element('circle', { r: 3.5, class: 'spark' }, packetLayer)
      : element('rect', { width: 10, height: 10, rx: 2, class: kind === 'note' ? 'packet note' : 'packet' }, packetLayer)
    const total = path.getTotalLength()
    sim.packets.push({ from, to, kind, path, total, shape, progress: 0, speed: 1 / Math.max(.45, total / 260) })
  }

  function step(dt) {
    sim.time += dt

    const animate = !reducedMotion.matches && !document.body.classList.contains('paused')
    for (const packet of sim.packets) {
      packet.progress = animate ? Math.min(1, packet.progress + dt * packet.speed) : 1
      if (packet.progress === 1) continue
      const point = packet.path.getPointAtLength(packet.total * (1 - (1 - packet.progress) ** 2))
      if (packet.kind === 'signal') {
        packet.shape.setAttribute('cx', point.x)
        packet.shape.setAttribute('cy', point.y)
      } else {
        packet.shape.setAttribute('transform', `translate(${point.x - 5} ${point.y - 5}) rotate(${packet.progress * 270} 5 5)`)
      }
    }
    for (const packet of sim.packets.filter(p => p.progress >= 1)) {
      packet.shape.remove()
      if (packet.kind === 'cargo') sound('tick')
    }
    sim.packets = sim.packets.filter(p => p.progress < 1)

    if (sim.phase !== 'running' && sim.phase !== 'asking') return

    for (const node of plan.nodes) {
      const state = sim.nodes.get(node.id)
      if (state.state === 'running' && sim.time - state.started >= state.length) finish(node)
    }

    if (sim.phase === 'running' || sim.phase === 'asking') schedule()

    if (plan.nodes.every(node => sim.nodes.get(node.id).state === 'done') && !sim.packets.length) {
      sim.phase = 'done'
      note('—', '✓ Completed', '', 'ok')
      sound('done')
    }
  }

  let last = 0
  let frame = 0
  function loop() {
    if (frame) return
    last = performance.now()
    const tick = now => {
      frame = 0
      const dt = Math.min(.1, (now - last) / 1000)
      last = now
      if (plan && !error) step(dt)
      paintState()
      status()
      if (sim.phase === 'running' || sim.phase === 'asking' || sim.packets.length) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
  }

  function paintState() {
    if (!plan) return
    for (const node of plan.nodes) {
      const el = elements.get(node.id)
      const state = sim.nodes.get(node.id)?.state ?? 'waiting'
      if (!el) continue
      el.classList.toggle('running', state === 'running')
      el.classList.toggle('done', state === 'done')
      el.classList.toggle('rejected', state === 'rejected')
      el.classList.toggle('asking', state === 'asking')
      const mark = el.querySelector('.mark')
      mark.textContent = { done: '✓', rejected: '✗', asking: '?', blocked: '?' }[state] ?? ''
      mark.setAttribute('fill', { done: '#9edaab', rejected: '#ff5d6c', asking: '#ffd27a' }[state] ?? '#fff')
      const attempt = sim.nodes.get(node.id)?.attempt ?? 0
      const kind = el.querySelector('.kind')
      kind.textContent = attempt > 1 ? `${node.op.executor ?? node.op.kind} · попытка ${attempt}` : kindLabel(node.op)
      const inner = el.querySelector('.inner')
      if (inner) inner.textContent = state === 'running' ? `▶ ${node.op.inner}` : `↳ ${node.op.inner}`
    }
  }

  function status() {
    const tone = { idle: '', running: 'busy', asking: 'ask', blocked: 'ask', done: 'ok', rejected: 'ask' }
    let title = '○ Ready'
    let detail = 'Нажмите «Запустить» или ⌘↵ в редакторе.'

    if (error) {
      announcer.dataset.phase = 'error'
      announcer.textContent = 'План не собран: ' + error.message
      stateLine.className = 'state bad'
      stateLine.innerHTML = `<b>✗ План не собран</b><span>${escape(error.message)}</span>`
      runButton.querySelector('span').textContent = 'Запустить'
      return
    }

    if (sim.phase === 'running') {
      const active = plan.nodes.filter(n => sim.nodes.get(n.id).state === 'running').map(n => n.id)
      const waiting = plan.nodes.filter(n => sim.nodes.get(n.id).state === 'waiting' && sim.nodes.get(n.id).reason === 'maxParallel').map(n => n.id)
      title = '▶ Running  ' + clock()
      detail = (active.join(', ') || 'передача результатов') + (waiting.length ? `\n○ ${waiting.join(', ')}: maxParallel = ${preset.maxParallel}` : '')
    } else if (sim.phase === 'asking') {
      title = '? Needs attention'
      detail = `${sim.asking}: ${plan.byId.get(sim.asking).inputs.question?.value ?? 'нужно ваше решение'}`
    } else if (sim.phase === 'blocked' || sim.phase === 'rejected') {
      title = '? Needs attention'
      detail = sim.reason
    } else if (sim.phase === 'done') {
      const attempts = [...sim.nodes.values()].reduce((sum, s) => sum + s.attempt, 0)
      const repairs = [...sim.repairs.values()].reduce((a, b) => a + b, 0)
      title = '✓ Completed  ' + clock()
      detail = `${count(plan.nodes.length, 'шаг', 'шага', 'шагов')}, ${count(attempts, 'попытка', 'попытки', 'попыток')}` + (repairs ? `, ${count(repairs, 'доработка', 'доработки', 'доработок')}` : '')
    } else {
      detail = `План собран: ${count(plan.nodes.length, 'шаг', 'шага', 'шагов')}, ${count(plan.edges.length, 'связь', 'связи', 'связей')}.` + '\nНажмите «Запустить» или ⌘↵ в редакторе.'
    }

    if (announcer.dataset.phase !== sim.phase) {
      announcer.dataset.phase = sim.phase
      announcer.textContent = sim.phase === 'idle' ? '' : title.replace(/\s+\d\d:\d\d$/, '') + '. ' + detail
    }

    const html = `<b>${title}</b><span>${escape(detail)}</span>`
    stateLine.className = 'state ' + (tone[sim.phase] ?? '')
    if (stateLine.innerHTML !== html) stateLine.innerHTML = html
    const busy = sim.phase === 'running' || sim.phase === 'asking'
    runButton.classList.toggle('busy', busy)
    runButton.querySelector('use').setAttribute('href', busy ? '#reset' : '#play')
    runButton.querySelector('span').textContent = busy ? 'Стоп' : sim.phase === 'idle' ? 'Запустить' : 'Ещё раз'
  }

  // ---------------------------------------------------------------- approval

  let ask = null

  function openAsk(node) {
    closeAsk()
    const el = elements.get(node.id)
    const box = viewer.getBoundingClientRect()
    const rect = el.querySelector('.box').getBoundingClientRect()
    const subject = node.inputs.subject?.from ?? ''
    ask = document.createElement('div')
    ask.className = 'ask-pop'
    ask.innerHTML = `<small>? ${escape(node.id)} · approval</small><p>${escape(node.inputs.question?.value ?? 'Одобрить?')}</p><small style="color:#8c8986;margin-top:8px">версия ${escape(subject)}</small><div><button type="button" class="yes">Одобрить</button><button type="button" class="no">Отклонить</button></div>`
    const right = rect.right - box.left + 14
    const fits = right + 268 < box.width
    ask.style.left = (fits ? right : Math.max(12, rect.left - box.left + rect.width / 2 - 134)) + 'px'
    ask.style.top = (fits ? rect.top - box.top - 30 : rect.bottom - box.top + 12) + 'px'
    viewer.append(ask)
    ask.querySelector('.yes').addEventListener('click', () => answer(node, true))
    ask.querySelector('.no').addEventListener('click', () => answer(node, false))
  }

  function closeAsk() {
    ask?.remove()
    ask = null
  }

  function answer(node, yes) {
    closeAsk()
    sound(yes ? 'click' : 'low')
    const state = sim.nodes.get(node.id)
    if (yes) {
      sim.phase = 'running'
      sim.asking = null
      state.attempt = 1
      note(node.id, '✓ одобрено владельцем', '', 'ok')
      state.state = 'done'
      for (const edge of plan.edges.filter(e => e.from === node.id)) send(edge.from, edge.to, edge.kind === 'after' ? 'signal' : 'cargo', edge.path)
    } else {
      state.state = 'rejected'
      sim.phase = 'rejected'
      sim.reason = `${node.id} rejected, resume for reconsideration`
      note(node.id, '✗ отклонено', 'экспорт не выполнен', 'bad')
    }
    loop()
  }

  // The page owns the audio; the workbench only names its events.
  function sound(kind) {
    if (typeof sfx === 'function') sfx(kind)
  }

  // ---------------------------------------------------------------- wiring

  function choose(name) {
    stop()
    presetName = name
    preset = presets[name]
    tabs.forEach(tab => tab.setAttribute('aria-selected', tab.dataset.preset === name))
    textarea.value = preset.source
    textarea.scrollTop = 0
    focus = null
    for (const el of elements.values()) el.remove()
    elements.clear()
    sim.nodes = new Map()
    log.innerHTML = ''
    refresh()
  }

  tabs.forEach(tab => tab.addEventListener('click', () => choose(tab.dataset.preset)))
  views.forEach(button => button.addEventListener('click', () => {
    view = button.dataset.view
    views.forEach(b => b.setAttribute('aria-pressed', b === button))
    planOut.hidden = view !== 'plan'
    root.classList.toggle('reading', view === 'plan')
  }))

  new ResizeObserver(() => plan && !error && render()).observe(viewer)

  choose('article')

  // The first visit starts a run by itself, so the graph is seen working.
  new IntersectionObserver(([entry], observer) => {
    if (!entry.isIntersecting) return
    observer.disconnect()
    if (sim.phase === 'idle' && !error && !reducedMotion.matches) start()
  }, { threshold: .45 }).observe(viewer)
}

{
  const root = document.querySelector('.bench')
  if (root) workbench(root)
}
