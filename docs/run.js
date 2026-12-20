// `ap run` in the browser. The screen follows the layout, colours and words of
// the terminal UI in src/cli/watch for the queue from the conversation above:
// five specs, the implement-heavy graph with two parallel checks, three executors and
// one question from an agent. Nothing is executed and time runs faster. Keys
// and clicks open the same pages as in a terminal.
function runScreen(root) {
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

  const RUN = '1797612450118274000-4127'
  const PROJECT = 'shop'
  const BRANCH = 'main'
  const FLOW = 'implement-heavy'
  const SPEED = 20
  const SLOTS = 3
  const FRAME = 80
  const INTRO = 14
  const ANSWER = 'Только CSV. Excel сделаем отдельной задачей.'

  const TASKS = [
    { id: 'J1', spec: '010', name: 'Экспорт в CSV', file: 'export-csv', code: ['src/orders/export-csv.ts', 'src/orders/table.tsx'], hash: '4f2a9c1' },
    { id: 'J2', spec: '011', name: 'Фильтр по дате', file: 'date-filter', code: ['src/orders/date-filter.tsx', 'src/orders/query.ts'], hash: 'b71e03d' },
    { id: 'J3', spec: '012', name: 'Импорт клиентов', file: 'import-clients', code: ['src/clients/import.ts', 'src/clients/csv.ts'], hash: '9c5d2e8' },
    { id: 'J4', spec: '013', name: 'Тёмная тема', file: 'dark-theme', code: ['src/theme/dark.css', 'src/theme/switch.tsx'], hash: 'e03a7f4' },
    { id: 'J5', spec: '014', name: 'Поиск по заказам', file: 'order-search', code: ['src/orders/search.ts', 'src/orders/table.tsx'], hash: '16b8d5a' }
  ]

  // Real seconds of work. J2 goes back once with remarks, J3 asks a question.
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
    { id: 'prepare', label: 'Подготовка', who: 'git', after: '│' },
    { id: 'impl', who: 'codex', uses: 'spec.author@1', after: '│', about: 'Автор в дереве задания' },
    { id: 'snapshot', who: 'git', uses: 'git.snapshot@1', after: '├─╮', about: 'Снимок подготовленного рабочего дерева задания' },
    { id: 'architecture', who: 'codex', uses: 'project.architecture@1', check: true, rails: '  │', after: '│ │', about: 'Проверить архитектуру изменения' },
    { id: 'review', who: 'claude', uses: 'project.review@1', check: true, lane: 1, rails: '│  ', after: '│ │', about: 'Проверить код и тесты' },
    { id: 'verify', who: 'git', command: 'npm test', uses: 'git.verify@1', before: '├─╯', after: '│', about: 'Проверка снимка и создание коммита автора' },
    { id: 'candidate', who: 'git', uses: 'git.candidate@1', after: '│', about: 'Интеграция с предыдущим результатом и повтор verify на SHA кандидата' },
    { id: 'deliver', who: 'git', uses: 'git.deliver@1', after: '│', about: 'Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.' },
    { id: 'cleanup', label: 'Очистка', who: 'git', about: 'Освободить собственные чистые деревья после приёмки' }
  ]
  const STEP = Object.fromEntries(STEPS.map(step => [step.id, step]))
  const NEEDS = {
    prepare: [], impl: ['prepare'], snapshot: ['impl'], architecture: ['snapshot'], review: ['snapshot'],
    verify: ['architecture', 'review'], candidate: ['verify'], deliver: ['candidate'], cleanup: ['deliver']
  }
  const NEXT = Object.fromEntries(STEPS.map(step => [step.id, STEPS.filter(other => NEEDS[other.id].includes(step.id)).map(other => other.id)]))

  // `ap plan` captured from the real CLI for the same project: specs 010–014
  // added to main, workflows/implement-heavy.toml as on the page, maxParallel = 3 and
  // npm test as the verification. The directory is a sample path and hashes are abbreviated.
  const PLAN = `План очереди  ·  refs/heads/main  ·  задач 5  ·  редакция 1  ·  maxParallel = 3  ·  maxRetries = 0
Каталог  /Users/you/work/shop
timeout ограничивает запуск программы. wait --timeout завершает ожидание наблюдателя. longRunningAfter только уведомляет.
Исходная база  d9b27846…
Задача J1  ·  specs / "010"  export-csv  ·  git:d9b27846…  ·  SHA-256 13635e0e…  ·  implement-heavy  ·  приоритет 1  ·  зависимости нет
    specs  ·  обязательная проверка J1/snapshot.tree до J1/verify
Задача J2  ·  specs / "011"  date-filter  ·  git:d9b27846…  ·  SHA-256 8048e187…  ·  implement-heavy  ·  приоритет 2  ·  зависимости нет
    specs  ·  обязательная проверка J2/snapshot.tree до J2/verify
Задача J3  ·  specs / "012"  import-clients  ·  git:d9b27846…  ·  SHA-256 c34babbf…  ·  implement-heavy  ·  приоритет 3  ·  зависимости нет
    specs  ·  обязательная проверка J3/snapshot.tree до J3/verify
Задача J4  ·  specs / "013"  dark-theme  ·  git:d9b27846…  ·  SHA-256 e15ba38c…  ·  implement-heavy  ·  приоритет 4  ·  зависимости нет
    specs  ·  обязательная проверка J4/snapshot.tree до J4/verify
Задача J5  ·  specs / "014"  order-search  ·  git:d9b27846…  ·  SHA-256 d510fa9a…  ·  implement-heavy  ·  приоритет 5  ·  зависимости нет
    specs  ·  обязательная проверка J5/snapshot.tree до J5/verify
Приёмка в результат запуска  ·  J1 → J2 → J3 → J4 → J5
Проверка  npm test  ·  предел доработок проекта 1
Вход J1/spec = «spec/actual/010-export-csv.md»
Вход J2/spec = «spec/actual/011-date-filter.md»
Вход J3/spec = «spec/actual/012-import-clients.md»
Вход J4/spec = «spec/actual/013-dark-theme.md»
Вход J5/spec = «spec/actual/014-order-search.md»
∥ Независимые ветки могут идти параллельно в пределах лимитов и ресурсов.
  J1/@base  локально  [@base]  ·  Зафиксировать принятую базу, создать отдельное рабочее дерево  ·  ∥ J2/@base, J3/@base, J4/@base, J5/@base
  J2/@base  локально  [@base]  ·  Зафиксировать принятую базу, создать отдельное рабочее дерево
  J3/@base  локально  [@base]  ·  Зафиксировать принятую базу, создать отдельное рабочее дерево
  J4/@base  локально  [@base]  ·  Зафиксировать принятую базу, создать отдельное рабочее дерево
  J5/@base  локально  [@base]  ·  Зафиксировать принятую базу, создать отдельное рабочее дерево
  J1  процесс implement-heavy  [@workflow/implement-heavy]  ·  Код, два параллельных ревью, тесты и коммит запуска  ·  ∥ J2, J3, J4, J5
    input.J1/spec → J1.spec
    J1 ждёт J1/@base
    J1/deliver.commit → J1.commit
  J1/impl  codex  [spec.author@1]  ·  Автор в дереве задания  ·  ∥ J2/impl, J3/impl, J4/impl, J5/impl
    Вызов J1 · @workflow/implement-heavy
    input.J1/spec → J1/impl.spec
    Предел возвратов  maxRepairs = 1
  J1/snapshot  локально  [git.snapshot@1]  ·  Снимок подготовленного рабочего дерева задания  ·  ∥ J2/snapshot, J3/snapshot, J4/snapshot, J5/snapshot
    Вызов J1 · @workflow/implement-heavy
    J1/impl → J1/snapshot (after)
    J1/snapshot ждёт J1/@base
    Проверки одной редакции  J1/architecture ∥ J1/review
    Замечания и предыдущий результат ↩ J1/impl  ·  maxRepairs = 1
    После доработки заново  J1/architecture, J1/review
  J1/architecture  codex  [project.architecture@1]  ·  Проверить архитектуру изменения  ·  обязательная проверка  ·  ∥ J1/review, J2/architecture, J2/review, J3/architecture, J3/review, J4/architecture, J4/review, J5/architecture, J5/review
    Вызов J1 · @workflow/implement-heavy
    J1/snapshot.tree → J1/architecture.subject
  J1/review  claude  [project.review@1]  ·  Проверить код и тесты  ·  обязательная проверка
    Вызов J1 · @workflow/implement-heavy
    J1/snapshot.tree → J1/review.subject
  J1/verify  локально  [git.verify@1]  ·  Проверка снимка и создание коммита автора  ·  ∥ J2/verify, J3/verify, J4/verify, J5/verify  ·  объединение
    Вызов J1 · @workflow/implement-heavy
    J1/snapshot.tree → J1/verify.subject
    J1/architecture → J1/verify (after)
    J1/review → J1/verify (after)
  J1/candidate  локально  [git.candidate@1]  ·  Интеграция с предыдущим результатом и повтор verify на SHA кандидата
    Вызов J1 · @workflow/implement-heavy
    J1/verify.commit → J1/candidate.source
    J1/candidate ждёт J1/architecture
    J1/candidate ждёт J1/review
    Повтор verify на коммите кандидата и сверка файлов
  J1/deliver  локально  [git.deliver@1]  ·  Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.
    Вызов J1 · @workflow/implement-heavy
    J1/candidate.commit → J1/deliver.candidate
    J1/deliver ждёт J1/architecture
    J1/deliver ждёт J1/review
    Сверка объекта и приёмка пары SHA в журнал запуска
  J2  процесс implement-heavy  [@workflow/implement-heavy]  ·  Код, два параллельных ревью, тесты и коммит запуска
    input.J2/spec → J2.spec
    J2 ждёт J2/@base
    J2/deliver.commit → J2.commit
  J2/impl  codex  [spec.author@1]  ·  Автор в дереве задания
    Вызов J2 · @workflow/implement-heavy
    input.J2/spec → J2/impl.spec
    Предел возвратов  maxRepairs = 1
  J2/snapshot  локально  [git.snapshot@1]  ·  Снимок подготовленного рабочего дерева задания
    Вызов J2 · @workflow/implement-heavy
    J2/impl → J2/snapshot (after)
    J2/snapshot ждёт J2/@base
    Проверки одной редакции  J2/architecture ∥ J2/review
    Замечания и предыдущий результат ↩ J2/impl  ·  maxRepairs = 1
    После доработки заново  J2/architecture, J2/review
  J2/architecture  codex  [project.architecture@1]  ·  Проверить архитектуру изменения  ·  обязательная проверка
    Вызов J2 · @workflow/implement-heavy
    J2/snapshot.tree → J2/architecture.subject
  J2/review  claude  [project.review@1]  ·  Проверить код и тесты  ·  обязательная проверка
    Вызов J2 · @workflow/implement-heavy
    J2/snapshot.tree → J2/review.subject
  J2/verify  локально  [git.verify@1]  ·  Проверка снимка и создание коммита автора  ·  объединение
    Вызов J2 · @workflow/implement-heavy
    J2/snapshot.tree → J2/verify.subject
    J2/architecture → J2/verify (after)
    J2/review → J2/verify (after)
  J2/candidate  локально  [git.candidate@1]  ·  Интеграция с предыдущим результатом и повтор verify на SHA кандидата  ·  ∥ @cleanup/J1  ·  объединение
    Вызов J2 · @workflow/implement-heavy
    J2/verify.commit → J2/candidate.source
    J2/candidate ждёт J1/architecture
    J2/candidate ждёт J1/deliver
    J2/candidate ждёт J1/review
    J2/candidate ждёт J2/architecture
    J2/candidate ждёт J2/review
    Повтор verify на коммите кандидата и сверка файлов
  J2/deliver  локально  [git.deliver@1]  ·  Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.
    Вызов J2 · @workflow/implement-heavy
    J2/candidate.commit → J2/deliver.candidate
    J2/deliver ждёт J1/architecture
    J2/deliver ждёт J1/review
    J2/deliver ждёт J2/architecture
    J2/deliver ждёт J2/review
    Сверка объекта и приёмка пары SHA в журнал запуска
  J3  процесс implement-heavy  [@workflow/implement-heavy]  ·  Код, два параллельных ревью, тесты и коммит запуска
    input.J3/spec → J3.spec
    J3 ждёт J3/@base
    J3/deliver.commit → J3.commit
  J3/impl  codex  [spec.author@1]  ·  Автор в дереве задания
    Вызов J3 · @workflow/implement-heavy
    input.J3/spec → J3/impl.spec
    Предел возвратов  maxRepairs = 1
  J3/snapshot  локально  [git.snapshot@1]  ·  Снимок подготовленного рабочего дерева задания
    Вызов J3 · @workflow/implement-heavy
    J3/impl → J3/snapshot (after)
    J3/snapshot ждёт J3/@base
    Проверки одной редакции  J3/architecture ∥ J3/review
    Замечания и предыдущий результат ↩ J3/impl  ·  maxRepairs = 1
    После доработки заново  J3/architecture, J3/review
  J3/architecture  codex  [project.architecture@1]  ·  Проверить архитектуру изменения  ·  обязательная проверка
    Вызов J3 · @workflow/implement-heavy
    J3/snapshot.tree → J3/architecture.subject
  J3/review  claude  [project.review@1]  ·  Проверить код и тесты  ·  обязательная проверка
    Вызов J3 · @workflow/implement-heavy
    J3/snapshot.tree → J3/review.subject
  J3/verify  локально  [git.verify@1]  ·  Проверка снимка и создание коммита автора  ·  объединение
    Вызов J3 · @workflow/implement-heavy
    J3/snapshot.tree → J3/verify.subject
    J3/architecture → J3/verify (after)
    J3/review → J3/verify (after)
  J3/candidate  локально  [git.candidate@1]  ·  Интеграция с предыдущим результатом и повтор verify на SHA кандидата  ·  ∥ @cleanup/J2  ·  объединение
    Вызов J3 · @workflow/implement-heavy
    J3/verify.commit → J3/candidate.source
    J3/candidate ждёт J1/architecture
    J3/candidate ждёт J1/review
    J3/candidate ждёт J2/architecture
    J3/candidate ждёт J2/deliver
    J3/candidate ждёт J2/review
    J3/candidate ждёт J3/architecture
    J3/candidate ждёт J3/review
    Повтор verify на коммите кандидата и сверка файлов
  J3/deliver  локально  [git.deliver@1]  ·  Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.
    Вызов J3 · @workflow/implement-heavy
    J3/candidate.commit → J3/deliver.candidate
    J3/deliver ждёт J1/architecture
    J3/deliver ждёт J1/review
    J3/deliver ждёт J2/architecture
    J3/deliver ждёт J2/review
    J3/deliver ждёт J3/architecture
    J3/deliver ждёт J3/review
    Сверка объекта и приёмка пары SHA в журнал запуска
  J4  процесс implement-heavy  [@workflow/implement-heavy]  ·  Код, два параллельных ревью, тесты и коммит запуска
    input.J4/spec → J4.spec
    J4 ждёт J4/@base
    J4/deliver.commit → J4.commit
  J4/impl  codex  [spec.author@1]  ·  Автор в дереве задания
    Вызов J4 · @workflow/implement-heavy
    input.J4/spec → J4/impl.spec
    Предел возвратов  maxRepairs = 1
  J4/snapshot  локально  [git.snapshot@1]  ·  Снимок подготовленного рабочего дерева задания
    Вызов J4 · @workflow/implement-heavy
    J4/impl → J4/snapshot (after)
    J4/snapshot ждёт J4/@base
    Проверки одной редакции  J4/architecture ∥ J4/review
    Замечания и предыдущий результат ↩ J4/impl  ·  maxRepairs = 1
    После доработки заново  J4/architecture, J4/review
  J4/architecture  codex  [project.architecture@1]  ·  Проверить архитектуру изменения  ·  обязательная проверка
    Вызов J4 · @workflow/implement-heavy
    J4/snapshot.tree → J4/architecture.subject
  J4/review  claude  [project.review@1]  ·  Проверить код и тесты  ·  обязательная проверка
    Вызов J4 · @workflow/implement-heavy
    J4/snapshot.tree → J4/review.subject
  J4/verify  локально  [git.verify@1]  ·  Проверка снимка и создание коммита автора  ·  объединение
    Вызов J4 · @workflow/implement-heavy
    J4/snapshot.tree → J4/verify.subject
    J4/architecture → J4/verify (after)
    J4/review → J4/verify (after)
  J4/candidate  локально  [git.candidate@1]  ·  Интеграция с предыдущим результатом и повтор verify на SHA кандидата  ·  ∥ @cleanup/J3  ·  объединение
    Вызов J4 · @workflow/implement-heavy
    J4/verify.commit → J4/candidate.source
    J4/candidate ждёт J1/architecture
    J4/candidate ждёт J1/review
    J4/candidate ждёт J2/architecture
    J4/candidate ждёт J2/review
    J4/candidate ждёт J3/architecture
    J4/candidate ждёт J3/deliver
    J4/candidate ждёт J3/review
    J4/candidate ждёт J4/architecture
    J4/candidate ждёт J4/review
    Повтор verify на коммите кандидата и сверка файлов
  J4/deliver  локально  [git.deliver@1]  ·  Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.
    Вызов J4 · @workflow/implement-heavy
    J4/candidate.commit → J4/deliver.candidate
    J4/deliver ждёт J1/architecture
    J4/deliver ждёт J1/review
    J4/deliver ждёт J2/architecture
    J4/deliver ждёт J2/review
    J4/deliver ждёт J3/architecture
    J4/deliver ждёт J3/review
    J4/deliver ждёт J4/architecture
    J4/deliver ждёт J4/review
    Сверка объекта и приёмка пары SHA в журнал запуска
  J5  процесс implement-heavy  [@workflow/implement-heavy]  ·  Код, два параллельных ревью, тесты и коммит запуска
    input.J5/spec → J5.spec
    J5 ждёт J5/@base
    J5/deliver.commit → J5.commit
  J5/impl  codex  [spec.author@1]  ·  Автор в дереве задания
    Вызов J5 · @workflow/implement-heavy
    input.J5/spec → J5/impl.spec
    Предел возвратов  maxRepairs = 1
  J5/snapshot  локально  [git.snapshot@1]  ·  Снимок подготовленного рабочего дерева задания
    Вызов J5 · @workflow/implement-heavy
    J5/impl → J5/snapshot (after)
    J5/snapshot ждёт J5/@base
    Проверки одной редакции  J5/architecture ∥ J5/review
    Замечания и предыдущий результат ↩ J5/impl  ·  maxRepairs = 1
    После доработки заново  J5/architecture, J5/review
  J5/architecture  codex  [project.architecture@1]  ·  Проверить архитектуру изменения  ·  обязательная проверка
    Вызов J5 · @workflow/implement-heavy
    J5/snapshot.tree → J5/architecture.subject
  J5/review  claude  [project.review@1]  ·  Проверить код и тесты  ·  обязательная проверка
    Вызов J5 · @workflow/implement-heavy
    J5/snapshot.tree → J5/review.subject
  J5/verify  локально  [git.verify@1]  ·  Проверка снимка и создание коммита автора  ·  объединение
    Вызов J5 · @workflow/implement-heavy
    J5/snapshot.tree → J5/verify.subject
    J5/architecture → J5/verify (after)
    J5/review → J5/verify (after)
  J5/candidate  локально  [git.candidate@1]  ·  Интеграция с предыдущим результатом и повтор verify на SHA кандидата  ·  ∥ @cleanup/J4  ·  объединение
    Вызов J5 · @workflow/implement-heavy
    J5/verify.commit → J5/candidate.source
    J5/candidate ждёт J1/architecture
    J5/candidate ждёт J1/review
    J5/candidate ждёт J2/architecture
    J5/candidate ждёт J2/review
    J5/candidate ждёт J3/architecture
    J5/candidate ждёт J3/review
    J5/candidate ждёт J4/architecture
    J5/candidate ждёт J4/deliver
    J5/candidate ждёт J4/review
    J5/candidate ждёт J5/architecture
    J5/candidate ждёт J5/review
    Повтор verify на коммите кандидата и сверка файлов
  J5/deliver  локально  [git.deliver@1]  ·  Сверка и приёмка пары SHA в журнал запуска. Ветка пользователя остаётся прежней.
    Вызов J5 · @workflow/implement-heavy
    J5/candidate.commit → J5/deliver.candidate
    J5/deliver ждёт J1/architecture
    J5/deliver ждёт J1/review
    J5/deliver ждёт J2/architecture
    J5/deliver ждёт J2/review
    J5/deliver ждёт J3/architecture
    J5/deliver ждёт J3/review
    J5/deliver ждёт J4/architecture
    J5/deliver ждёт J4/review
    J5/deliver ждёт J5/architecture
    J5/deliver ждёт J5/review
    Сверка объекта и приёмка пары SHA в журнал запуска
  @cleanup/J1  локально  [@cleanup]  ·  Освободить собственные чистые деревья после приёмки
    @cleanup/J1 ждёт J1
    @cleanup/J1 ждёт J1/architecture
    @cleanup/J1 ждёт J1/review
    Уборка собственных деревьев с сохранением ссылок
  @cleanup/J2  локально  [@cleanup]  ·  Освободить собственные чистые деревья после приёмки
    @cleanup/J2 ждёт J1/architecture
    @cleanup/J2 ждёт J1/review
    @cleanup/J2 ждёт J2
    @cleanup/J2 ждёт J2/architecture
    @cleanup/J2 ждёт J2/review
    Уборка собственных деревьев с сохранением ссылок
  @cleanup/J3  локально  [@cleanup]  ·  Освободить собственные чистые деревья после приёмки
    @cleanup/J3 ждёт J1/architecture
    @cleanup/J3 ждёт J1/review
    @cleanup/J3 ждёт J2/architecture
    @cleanup/J3 ждёт J2/review
    @cleanup/J3 ждёт J3
    @cleanup/J3 ждёт J3/architecture
    @cleanup/J3 ждёт J3/review
    Уборка собственных деревьев с сохранением ссылок
  @cleanup/J4  локально  [@cleanup]  ·  Освободить собственные чистые деревья после приёмки
    @cleanup/J4 ждёт J1/architecture
    @cleanup/J4 ждёт J1/review
    @cleanup/J4 ждёт J2/architecture
    @cleanup/J4 ждёт J2/review
    @cleanup/J4 ждёт J3/architecture
    @cleanup/J4 ждёт J3/review
    @cleanup/J4 ждёт J4
    @cleanup/J4 ждёт J4/architecture
    @cleanup/J4 ждёт J4/review
    Уборка собственных деревьев с сохранением ссылок
  @cleanup/J5  локально  [@cleanup]  ·  Освободить собственные чистые деревья после приёмки
    @cleanup/J5 ждёт J1/architecture
    @cleanup/J5 ждёт J1/review
    @cleanup/J5 ждёт J2/architecture
    @cleanup/J5 ждёт J2/review
    @cleanup/J5 ждёт J3/architecture
    @cleanup/J5 ждёт J3/review
    @cleanup/J5 ждёт J4/architecture
    @cleanup/J5 ждёт J4/review
    @cleanup/J5 ждёт J5
    @cleanup/J5 ждёт J5/architecture
    @cleanup/J5 ждёт J5/review
    Уборка собственных деревьев с сохранением ссылок
Программы могут изменять файлы проекта и использовать ресурсы системы. Подробности — ap plan --json`

  const QUESTION = {
    task: 2,
    id: `Q1-${RUN}`,
    message: 'Импортировать клиентов только из CSV или ещё из Excel?'
  }

  let sim

  function fresh() {
    return {
      t: 0,
      paused: false,
      attempts: 0,
      question: null,
      answered: null,
      closed: false,
      tasks: TASKS.map((task, index) => ({
        ...task,
        index,
        title: `${task.spec}  ${task.name}`,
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

  function blockedBy(task, id) {
    const st = task.steps[id]
    if (st.status !== 'waiting') return 'state'

    const missing = NEEDS[id].find(need => task.steps[need].status !== 'done')
    if (missing) return `dependency ${task.id}/${missing}`

    const previous = sim.tasks[task.index - 1]
    if (id === 'candidate' && previous && previous.steps.deliver.status !== 'done') return `dependency ${previous.id}/deliver`
    return null
  }

  function kindOf(task) {
    const states = STEPS.map(step => task.steps[step.id].status)
    if (states.every(state => state === 'done')) return 'completed'
    if (states.includes('asking')) return 'needsAttention'
    if (states.includes('running')) return 'running'
    if (sim.paused) return 'paused'
    return 'waiting'
  }

  function runKind() {
    if (sim.tasks.every(task => kindOf(task) === 'completed')) return 'completed'
    if (sim.question) return 'needsAttention'
    if (sim.paused) return 'paused'
    return 'running'
  }

  // What the agent shows in its session while it works, at shares of the attempt.
  function script(task, id, turn) {
    const [main, other] = task.code
    const spec = `spec/actual/${task.spec}-${task.file}.md`

    if (id === 'impl' && turn === 'repair') return [
      [0, 'message', `Читаю замечания ревью для спеки ${task.spec}.`],
      [.25, 'tool', '$', `rg -n "localeCompare" ${main}`],
      [.4, 'result', `${main}:18:  rows.filter(r => r.date.localeCompare(from) >= 0)`],
      [.6, 'tool', 'update', main],
      [.78, 'tool', '$', 'npm test -- orders'],
      [.94, 'result', 'Tests: 21 passed, 21 total'],
      [1, 'message', 'Даты сравниваются через Date. Тест на границу месяца добавлен.']
    ]
    if (id === 'impl' && turn === 'answer') return [
      [0, 'message', `Получил ответ владельца. Продолжаю работу по спеке ${task.spec}.`],
      [.3, 'tool', 'add', main],
      [.5, 'tool', 'add', other],
      [.72, 'tool', '$', 'npm test -- clients'],
      [.92, 'result', 'Tests: 9 passed, 9 total'],
      [1, 'message', 'Импорт из CSV готов. Excel оставлен для отдельной задачи.']
    ]
    if (id === 'impl') {
      if (task.index === QUESTION.task) return [
        [0, 'message', `Читаю ${spec}`],
        [.35, 'tool', '$', 'rg -n "import" src/clients'],
        [.55, 'result', 'src/clients/list.tsx:4:import { Client } from "./types"'],
        [1, 'message', QUESTION.message]
      ]
      return [
        [0, 'message', `Читаю ${spec}`],
        [.14, 'tool', '$', `rg -n "${task.file.split('-')[0]}" src`],
        [.24, 'result', `${other}:12:export function ${task.index === 3 ? 'ThemeSwitch' : 'OrdersTable'}() {`],
        [.42, 'tool', 'add', main],
        [.58, 'tool', 'update', other],
        [.76, 'tool', '$', 'npm test'],
        [.92, 'result', 'Tests: 18 passed, 18 total'],
        [1, 'message', `Спека ${task.spec} выполнена, лог записан, проверки проходят.`]
      ]
    }
    if (id === 'architecture') return [
      [0, 'message', `Сверяю границы модулей для спеки ${task.spec}.`],
      [.3, 'tool', '$', 'git diff --stat HEAD~1'],
      [.45, 'result', `${main} | 64 ++++, ${other} | 12 +-`],
      [1, 'message', 'Архитектура одобрена.']
    ]
    if (id === 'review') {
      const rejects = task.index === 1 && !task.rejected
      return [
        [0, 'message', `Проверяю код и тесты спеки ${task.spec}.`],
        [.25, 'tool', 'Read', main],
        [.5, 'tool', 'Grep', 'toISOString'],
        [1, 'message', rejects ? 'Фильтр сравнивает даты строками. Нужно сравнение через Date и тест на границу месяца.' : 'Замечаний нет.']
      ]
    }
    if (id === 'verify') return [
      [0, 'stdout', '> shop@1.0.0 test'],
      [.4, 'stdout', 'PASS  src/orders/table.test.tsx'],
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

    st.status = 'running'
    st.accepted = null
    st.attempt++
    st.since = sim.t
    st.until = sim.t + length * SPEED
    st.cost = COST[id] ?? length * SPEED
    st.log = script(task, id, st.turn)
    sim.attempts++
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
      sim.question = { ...QUESTION, opened: sim.t }
      cue('ask')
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

    if (id === 'deliver') cue('deliver')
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

  // ------------------------------------------------------- terminal layout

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
  const VIOLET = 'v'
  const CLAUDE = 'c'
  const SPARK = 'k'
  const GAP = 4
  const SLOT = 3
  const SPINNER = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏']
  const MARKS = {
    claude: { frames: ['✻', '✽', '✻', '✶', '✢', '✶'], pace: 2, color: CLAUDE },
    codex: { frames: ['>_', '> '], pace: 6, color: null }
  }

  const width = text => [...text].length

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
      const n = Math.max(0, Math.min(count, this.left))
      if (!n) return
      this.push({ s: PLAIN, t: ' '.repeat(n) })
      this.left -= n
    }

    put(style, text, act) {
      if (this.left <= 0 || !text) return

      let chars = [...text.replace(/[\n\t]/g, ' ')]
      const cut = chars.length > this.left
      if (cut) chars = chars.slice(0, this.left - 1)

      this.push({ s: style, t: chars.join('') + (cut ? '…' : ''), a: act })
      this.left -= chars.length + (cut ? 1 : 0)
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

    right(style, text) {
      this.spaces(this.left - width(text))
      this.put(style, text)
    }

    sides(right, fill) {
      const used = right.reduce((sum, [, text]) => sum + width(text), 0)
      if (used + 12 > this.left) return fill(this)

      this.cell(this.left - used, fill)
      for (const [style, text, act] of right) this.put(style, text, act)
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

  function elapsed(seconds) {
    const s = Math.max(0, Math.floor(seconds))
    const clock = String(Math.floor(s / 60) % 60).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
    return s >= 3600 ? `${Math.floor(s / 3600)}:${clock}` : clock
  }

  function stamp(seconds) {
    const ms = Math.round(seconds * 1000)
    return `+${elapsed(ms / 1000)}.${String(ms % 1000).padStart(3, '0')}`
  }

  const PROGRESS = {
    running: [ORANGE, '●', 'В работе'],
    paused: [GOLD, 'Ⅱ', 'Пауза'],
    needsAttention: [GOLD, '◆', 'Нужно решение'],
    completed: [GREEN, '✓', 'Завершено'],
    waiting: [MUTED, '○', 'Ожидание']
  }

  function state(task, id, tick) {
    const st = task.steps[id]
    switch (st.status) {
      case 'asking': return [GOLD, '?', 'Ждёт ответа']
      case 'done': return [GREEN, '✓', 'Готово']
      case 'held': return [GOLD, '◌', 'Задержан']
      case 'running': return [ORANGE, SPINNER[tick % SPINNER.length], 'Выполняется']
      default: return [MUTED, '○', 'Ожидает']
    }
  }

  // Time of the current attempt on the screen's clock.
  const attemptTime = st => st.status === 'running' ? (sim.t - st.since) / (st.until - st.since) * st.cost : st.cost

  function stepTime(task, id) {
    const st = task.steps[id]
    if (st.status === 'running') return elapsed(st.spent + attemptTime(st))
    if (!st.attempt) return '—'
    return st.spent < 1 ? '< 1 с' : elapsed(st.spent)
  }

  const label = id => STEP[id].label ?? id

  // Agents carry the mark of their own CLI; Git is blue, a command stays plain.
  function actor(task, id, full) {
    const step = STEP[id]
    if (step.who === 'git' && step.command && task.steps[id].status === 'running') return { style: PLAIN, name: full ? step.command : step.command.split(' ')[0] }
    if (step.who === 'git') return { style: BLUE, name: 'Git' }
    return { style: VIOLET, name: step.who, mark: MARKS[step.who] }
  }

  const actorWidth = who => width(who.name) + (who.mark ? SLOT : 0)

  function putMark(line, mark, working, muted) {
    const frame = working === null ? 0 : Math.floor(working / mark.pace) % mark.frames.length
    const style = mark.color ?? (muted ? MUTED : BOLD)
    line.cell(SLOT, cell => cell.put(style, mark.frames[frame]))
  }

  function putActor(line, who, focus, working) {
    const style = !focus ? MUTED : who.mark ? (who.mark.color ?? BOLD) : who.style
    if (who.mark) putMark(line, who.mark, working, !focus)
    line.put(style, who.name)
  }

  function waitText(reason) {
    if (reason?.startsWith('dependency ')) {
      const node = reason.slice(11)
      return node.endsWith('/deliver') ? `Ждёт доставки ${node.split('/')[0]}` : `Ждёт ${node}`
    }
    return 'Ждёт свободного исполнителя'
  }

  function taskWait(task) {
    for (const step of STEPS) {
      const reason = blockedBy(task, step.id)
      if (reason === 'state') continue
      if (reason?.includes('/deliver')) return waitText(reason)
      if (!reason) return waitText('maxParallel')
    }
    return 'Ожидает'
  }

  // ---------------------------------------------------------------- frames

  const LOGO = [
    '..###33###..',
    '.####44####.',
    '####5566####',
    '###44##77###',
    '##33####888#',
    '012#####9ooa',
    '012#####9ooa',
    '##33####888#',
    '###44##77###',
    '####5566####',
    '.##########.',
    '..########..'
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
    if (quiet.matches) return { kind: 'still', color: { completed: 36, needsAttention: 214 }[runKind()] ?? 202 }
    if (tick < INTRO) return { kind: 'intro', frame: tick }

    const frame = tick - INTRO
    const kind = runKind()
    if (running() > 0) return { kind: 'flow', frame }
    if (kind === 'needsAttention') return { kind: 'pulse', frame }
    return { kind: 'still', color: kind === 'completed' ? 36 : 202 }
  }

  function logo(line, row, motion) {
    for (let x = 0; x < 12; x++) line.pixel(pixel(x, 2 * row, motion), pixel(x, 2 * row + 1, motion))
  }

  function bar(line, task, compact, tick) {
    const done = doneSteps(task)
    const total = STEPS.length
    const count = compact ? `/${total}` : ` из ${total} шагов`
    const gap = compact ? 1 : 3
    const size = Math.min(44, line.left - (String(done).length + width(count) + gap))
    const ink = id => task.steps[id].status === 'waiting' ? FAINT : state(task, id, 0)[0]

    if (size >= 8) {
      const seg = Math.floor((size + 1) / total)
      if (seg >= 3 || compact && seg >= 2) {
        STEPS.forEach((step, i) => {
          if (i > 0) line.spaces(1)
          const tone = ink(step.id)
          if (tone === ORANGE && !quiet.matches) {
            const at = Math.floor(tick / 2) % (seg + 3)
            for (let x = 0; x < seg - 1; x++) line.put(x === at ? SPARK : ORANGE, '━')
          } else {
            line.put(tone, '━'.repeat(seg - 1))
          }
        })
      } else {
        let x = 0
        while (x < size) {
          const tone = ink(STEPS[Math.floor(x * total / size)].id)
          const from = x
          while (x < size && ink(STEPS[Math.floor(x * total / size)].id) === tone) x++
          line.put(tone, '━'.repeat(x - from))
        }
      }
      line.spaces(gap)
    }
    line.put(BOLD, String(done))
    line.put(MUTED, count)
  }

  function queueCounts(line, cols) {
    const total = sim.tasks.length
    line.put(BOLD, `Очередь · ${total} ${total === 1 ? 'задача' : total < 5 ? 'задачи' : 'задач'}`)

    for (const [kind, tone, name] of [
      ['completed', GREEN, 'готово'],
      ['running', ORANGE, 'в работе'],
      ['needsAttention', GOLD, 'требуют внимания'],
      ['paused', GOLD, 'на паузе'],
      ['waiting', MUTED, 'ждут']
    ]) {
      const count = sim.tasks.filter(task => kindOf(task) === kind).length
      if (count === 0 && !(cols >= 60 && ['completed', 'running', 'waiting'].includes(kind))) continue

      const word = kind === 'waiting' && count === 1 ? 'ждёт' : kind === 'needsAttention' && count === 1 ? 'требует внимания' : name
      const item = `${count} ${word}`
      const gap = cols < 76 ? 2 : 4
      if (line.left < width(item) + gap) continue
      line.spaces(gap)
      line.put(count > 0 ? tone : MUTED, item)
    }
  }

  function queueBar(line) {
    const total = sim.tasks.length * STEPS.length
    const done = sim.tasks.reduce((sum, task) => sum + doneSteps(task), 0)
    const count = `${done} из ${total} ${total % 10 === 1 && total % 100 !== 11 ? 'шага' : 'шагов'}`
    const size = Math.min(44, line.left - width(count) - 3)

    if (size >= 8) {
      const filled = Math.floor(size * done / total)
      line.put(GREEN, '━'.repeat(filled))
      line.put(FAINT, '─'.repeat(size - filled))
      line.spaces(3)
    }
    line.put(BOLD, count)
  }

  function header(f) {
    const [tone, icon, text] = PROGRESS[runKind()]
    const clock = `   ${elapsed(sim.t)}`
    const crew = sim.closed ? [] : [[MUTED, '   Исполнители  '], [PLAIN, `${running()} из ${SLOTS}`]]
    const status = [[tone, `${icon} ${text}`], [BOLD, clock]]

    const title = line => {
      line.put(BOLD, 'Autopilot')
      if (f.cols >= 76) line.put(FAINT, '  nightly')
      line.put(STRONG, ui.driver ? '   RUN' : '   WATCH')
    }
    const place = line => {
      line.put(PLAIN, PROJECT)
      line.put(FAINT, '  /  ')
      line.put(BLUE, BRANCH)
    }

    if (f.size === 'large') {
      const rows = [f.line()]
      const motion = motionOf(f.tick)
      for (let y = 0; y < 6; y++) {
        const line = f.line()
        line.spaces(2)
        logo(line, y, motion)
        line.spaces(4)
        if (y === 0) line.sides(status, title)
        if (y === 1) line.sides(crew, place)
        if (y === 3) queueCounts(line, f.cols)
        if (y === 4) queueBar(line)
        rows.push(line)
      }
      rows.push(f.line())
      return rows
    }

    const first = f.line()
    first.spaces(2)
    first.sides(status, line => {
      title(line)
      line.spaces(4)
      place(line)
    })
    const counts = f.line()
    counts.spaces(2)
    queueCounts(counts, f.cols)
    const third = f.line()
    third.spaces(2)
    third.sides(crew, queueBar)

    const rows = [first, counts, third]
    if (f.rows >= 16) rows.push(f.line())
    return rows
  }

  function tabList() {
    const tabs = [['o', 'Очередь', ui.page === 'queue'], ['g', 'Граф', ui.page === 'graph']]
    if (ui.page === 'session') tabs.push(['\r', 'Сессия', true])
    tabs.push(['f', 'План', ui.page === 'plan'], ['d', 'Детали', ui.page === 'details'], ['?', 'Вопросы', ui.page === 'question'])
    if (ui.page === 'help') tabs.push(['h', 'Помощь', true])
    return tabs
  }

  function tabs(f) {
    const names = f.line()
    const under = f.line()
    names.spaces(2)
    under.spaces(2)

    const badge = key => key === '?' && sim.question ? ' 1' : ''
    const size = (key, name) => 2 + width(name) + width(badge(key))
    const list = tabList()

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
      const act = `key:${key === '\r' ? 'Enter' : key}`
      names.put(current ? STRONG : FAINT, key === '\r' ? '↵' : key, act)
      names.put(PLAIN, ' ', act)
      names.put(current ? BOLD : MUTED, name, act)
      names.put(GOLD, badge(key), act)
      names.spaces(4)
      under.put(current ? ORANGE : FAINT, (current ? '━' : '─').repeat(span))
      under.put(FAINT, '────')
    }
    under.put(FAINT, '─'.repeat(under.left))
    return [names, under, f.line()]
  }

  function taskHeading(f, task) {
    const line = f.line()
    line.spaces(2)
    const meter = Math.min(line.left >= 58 ? 20 : 7, Math.floor(line.left / 3))
    line.cell(line.left - meter - 2, cell => {
      cell.put(BLUE, task.id)
      cell.spaces(2)
      cell.put(BOLD, task.title)
      cell.put(FAINT, '  ·  ')
      cell.put(MUTED, FLOW)
      cell.spaces(2)
    })
    line.spaces(2)
    bar(line, task, true, f.tick)
    return line
  }

  const active = task => STEPS.filter(step => task.steps[step.id].status === 'running').map(step => step.id)

  function taskStatus(task) {
    const kind = kindOf(task)
    if (kind === 'needsAttention') return [GOLD, `? Нужен ответ · ${QUESTION.message}`]
    if (kind === 'waiting') return [MUTED, `○ ${taskWait(task)}`]
    const [tone, mark, name] = PROGRESS[kind]
    return [tone, `${mark} ${name}`]
  }

  function current(line, task, tick) {
    if (kindOf(task) !== 'running') {
      const [tone, text] = taskStatus(task)
      line.put(tone, text)
      return
    }

    const ids = active(task)
    for (const [i, id] of ids.entries()) {
      const name = label(id)
      const who = actor(task, id, false)
      const icon = who.mark && line.left > width(name) + 4 ? who.mark : null
      const size = width(name) + (icon ? SLOT : 0)
      const more = ids.length - i

      if (i > 0 && line.left < 3 + size + (more > 1 ? 4 : 0)) {
        line.put(MUTED, `  +${more}`)
        break
      }
      if (i > 0) line.put(MUTED, ' + ')
      line.cell(Math.min(size, line.left - (more > 1 ? 4 : 0)), cell => {
        if (icon) putMark(cell, icon, tick, false)
        cell.put(ORANGE, name)
      })
    }
  }

  function taskPanel(f, task, height) {
    const lines = [taskHeading(f, task)]

    if (kindOf(task) !== 'running') {
      const [tone, text] = taskStatus(task)
      const line = f.line()
      line.spaces(2)
      line.put(tone, text)
      lines.push(line)
    }

    const following = []
    const ids = active(task)
    for (const [i, id] of ids.entries()) {
      const line = f.line()
      line.spaces(2)
      if (lines.length + 1 === height && i + 1 < ids.length) {
        line.put(MUTED, `Ещё ${ids.length - i} · Enter откроет граф`)
        lines.push(line)
        break
      }

      const who = actor(task, id, false)
      const [tone, mark, text] = state(task, id, f.tick)
      const status = line.left < 52 ? `  ${mark} ${stepTime(task, id)}` : `  ${mark} ${text}   ${stepTime(task, id)}`
      line.sides([[tone, status]], left => {
        left.cell(Math.min(Math.floor(left.left / 2), 22), cell => putActor(cell, who, true, f.tick))
        left.spaces(2)
        left.put(PLAIN, label(id))
      })
      line.act = `step:${id}`
      lines.push(line)
      for (const next of NEXT[id]) if (!following.includes(next)) following.push(next)
    }

    if (following.length) {
      const line = f.line()
      line.spaces(2)
      line.put(MUTED, 'Далее  ')
      line.put(PLAIN, following.map(label).join(', '))
      lines.push(line)
    }
    return lines.slice(0, height)
  }

  function queueLines(f, height) {
    const lines = []
    const idWidth = 4
    const available = f.cols - 4 - idWidth
    const flow = available >= 86 ? Math.min(Math.max(width(FLOW), 8), Math.min(available - 78, 24)) + 2 : 0
    const meter = available <= 27 ? 0 : available <= 75 ? 7 : 21
    const name = Math.min(Math.floor((available - meter - flow) * 3 / 7), 36)

    if (height >= 5) {
      const head = f.line()
      head.spaces(4)
      head.column(idWidth, FAINT, 'ID')
      head.column(name, FAINT, 'ЗАДАЧА')
      head.column(flow, FAINT, 'WORKFLOW')
      head.column(meter, FAINT, 'ШАГИ')
      head.put(FAINT, head.left < 17 ? 'СЕЙЧАС' : 'СЕЙЧАС / ОЖИДАНИЕ')
      lines.push(head)
    }

    const panel = height >= 10 ? 6 : 0
    const room = Math.max(0, height - lines.length - panel)
    const spaced = room >= sim.tasks.length * 2
    const count = spaced ? sim.tasks.length : room
    ui.queueScroll = Math.min(Math.max(Math.min(ui.queueScroll, ui.task), ui.task + 1 - count), Math.max(0, sim.tasks.length - count))

    for (const task of sim.tasks.slice(ui.queueScroll, ui.queueScroll + count)) {
      const selected = task.index === ui.task
      const muted = kindOf(task) === 'completed'
      const line = f.line()
      line.act = `task:${task.index}`
      line.put(STRONG, selected ? '  › ' : '    ')
      line.column(idWidth, selected ? BLUE : MUTED, task.id)
      line.cell(name - 1, cell => cell.put(selected ? BOLD : muted ? MUTED : PLAIN, task.title))
      line.spaces(1)
      if (flow > 0) {
        line.column(flow - 2, MUTED, FLOW)
        line.spaces(2)
      }
      if (meter > 0) {
        line.cell(meter - 2, cell => bar(cell, task, true, f.tick))
        line.spaces(2)
      }
      current(line, task, f.tick)
      lines.push(line)
      if (spaced) lines.push(f.line())
    }

    if (panel > 0) {
      const rule = f.line()
      rule.spaces(2)
      if (sim.tasks.length > count) rule.put(MUTED, `${ui.task + 1} / ${sim.tasks.length}  `)
      rule.put(FAINT, '─'.repeat(rule.left))
      lines.push(rule)
      lines.push(...taskPanel(f, sim.tasks[ui.task], panel - 1))
    }
    return lines
  }

  // The graph keeps one row per step; the two checks branch and join.
  function graphLines(f, height) {
    const task = sim.tasks[ui.task]
    const rails = Math.min(3, Math.max(1, Math.floor(f.cols / 5)))
    const columns = { name: 18, actor: 16, status: 12, time: 7 }
    const total = () => 4 + rails + 2 + columns.name + ['actor', 'status', 'time'].reduce((sum, key) => sum + (columns[key] > 0 ? columns[key] + GAP : 0), 0)
    while (total() > f.cols) {
      if (columns.actor > 12) columns.actor--
      else if (columns.name > 12) columns.name--
      else if (columns.time > 0) columns.time = 0
      else if (columns.status > 0) columns.status = 0
      else if (columns.actor > 0) columns.actor = 0
      else if (columns.name > 1) columns.name--
      else break
    }
    const panel = height >= 16 ? 5 : height >= 10 ? 3 : 0

    const lines = []
    if (height >= 8) {
      const titles = f.line()
      titles.spaces(4 + rails + 2)
      titles.column(columns.name, FAINT, 'ШАГ')
      if (columns.actor) {
        titles.spaces(GAP)
        titles.column(columns.actor, FAINT, 'ИСПОЛНИТЕЛЬ')
      }
      if (columns.status) {
        titles.spaces(GAP)
        titles.column(columns.status, FAINT, 'СОСТОЯНИЕ')
      }
      if (columns.time) {
        titles.spaces(GAP)
        titles.right(FAINT, 'ВРЕМЯ')
      }
      lines.push(titles)
    }

    const count = Math.max(0, height - lines.length - panel)
    const compact = count < STEPS.length * 2 - 1
    const connector = text => {
      const line = f.line()
      line.spaces(4)
      line.column(rails, FAINT, text)
      return line
    }
    const rows = []
    let focus = 0

    STEPS.forEach((step, i) => {
      if (step.before) {
        if (!compact && rows.length && /^[ │]*$/.test(STEPS[i - 1].after)) rows.pop()
        rows.push(connector(step.before))
      }
      if (step.id === ui.step) focus = rows.length
      rows.push(node(f, task, step, rails, columns))
      if (i + 1 < STEPS.length && (!compact || NEXT[step.id].length > 1)) rows.push(connector(step.after))
    })

    ui.scroll = Math.min(Math.max(Math.min(ui.scroll, focus), focus + 1 - count), Math.max(0, rows.length - count))
    lines.push(...rows.slice(ui.scroll, ui.scroll + count))
    const gap = Math.min(lines.length + 2, height - panel)
    while (lines.length < gap) lines.push(f.line())

    if (panel > 0) {
      const rule = f.line()
      rule.spaces(2)
      if (compact) rule.put(FAINT, `${STEPS.findIndex(step => step.id === ui.step) + 1} / ${STEPS.length}  `)
      rule.put(FAINT, '─'.repeat(rule.left))
      lines.push(rule)
      if (panel === 5) lines.push(f.line())
      lines.push(...stepPanel(f, task, ui.step, panel === 5))
    }
    return lines
  }

  function node(f, task, step, rails, columns) {
    const id = step.id
    const selected = id === ui.step
    const [tone, mark, status] = state(task, id, f.tick)
    const muted = tone === MUTED
    const busy = [ORANGE, GOLD, RED].includes(tone)

    const line = f.line()
    line.act = `step:${id}`
    line.spaces(2)
    line.put(STRONG, selected ? '›' : ' ')
    line.spaces(1)
    const start = (step.lane ?? 0) * 2
    const track = step.rails ?? '   '
    line.put(FAINT, [...track].slice(0, start).join(''))
    line.put(tone, mark)
    line.column(rails - start - 1, FAINT, [...track].slice(start + 1).join(''))
    line.spaces(2)

    line.cell(columns.name, cell => {
      cell.put(selected ? BOLD : muted ? MUTED : PLAIN, label(id))
      if (step.check) cell.put(BLUE, ' ◇')
    })
    if (columns.actor) {
      line.spaces(GAP)
      line.cell(columns.actor, cell => putActor(cell, actor(task, id, false), busy || selected && !muted, tone === ORANGE ? f.tick : null))
    }
    if (columns.status) {
      line.spaces(GAP)
      line.column(columns.status, tone, status)
    }
    if (columns.time) {
      line.spaces(GAP)
      line.right(tone === ORANGE ? PLAIN : selected && !muted ? BOLD : MUTED, stepTime(task, id))
    }
    return line
  }

  function stepPanel(f, task, id, full) {
    const step = STEP[id]
    const st = task.steps[id]
    const [tone, mark, status] = state(task, id, f.tick)
    const clock = stepTime(task, id)

    const title = f.line()
    title.spaces(2)
    const right = [[tone, `${mark} ${status}`]]
    if (clock !== '—') right.push([FAINT, '   '], [PLAIN, clock])
    title.sides(right, line => {
      line.put(BOLD, label(id))
      if (step.check) line.put(BLUE, '   ◇ проверка')
    })

    const note = f.line()
    note.spaces(2)
    const reason = blockedBy(task, id)
    if (st.status === 'asking') note.put(GOLD, `?  ${QUESTION.message}`)
    else if (st.status === 'waiting' && reason !== 'state') note.put(MUTED, waitText(reason ?? 'maxParallel'))
    else if (step.about && st.message && step.who !== 'git') {
      note.put(PLAIN, step.about)
      note.put(FAINT, '   →   ')
      note.put(MUTED, st.message)
    } else note.put(PLAIN, step.about ?? step.uses ?? '')

    const links = f.line()
    links.spaces(2)
    links.put(MUTED, 'Исполнитель  ')
    putActor(links, actor(task, id, true), true, tone === ORANGE ? f.tick : null)
    const incoming = NEEDS[id]
    if (incoming.length) {
      links.put(MUTED, '      После  ')
      links.put(PLAIN, incoming.map(label).join(', '))
    }
    if (NEXT[id].length) {
      links.put(MUTED, '      Далее  ')
      links.put(PLAIN, NEXT[id].map(label).join(', '))
    }

    return full ? [title, note, links] : [title, note]
  }

  // A step's session: who works on it now and what that program reports.
  function sessionLines(f, height) {
    const task = sim.tasks[ui.task]
    const id = ui.step
    const step = STEP[id]
    const st = task.steps[id]
    const [tone, icon, status] = state(task, id, f.tick)
    const node = `${task.id}/${id}`
    const phase = id === 'impl' ? ' · Author' : ''
    const items = []

    let head = `${node}   ${icon} ${status}`
    if (st.status === 'running') head += ` · ${step.who === 'git' ? (step.command ? 'Команда' : 'Git') : step.who}${phase}`
    if (st.status === 'asking') head += ` · ? ${QUESTION.id}`
    items.push(['text', tone, head])

    if (!st.attempt) {
      items.push(['text', MUTED, 'Попыток ещё не было'])
      return paintItems(f, items).slice(0, height)
    }

    const who = step.who === 'git' ? (step.command ? 'Команда' : 'Git') : step.who
    const rejected = st.accepted === false
    const state_ = st.status === 'running' ? [ORANGE, 'выдано'] : st.status === 'asking' ? [GOLD, 'блокировка'] : rejected ? [RED, 'отклонено'] : [GREEN, 'принято']
    const spent = attemptTime(st)
    const shares = st.log.filter(([share]) => share * st.cost <= spent)
    const last = shares.at(-1)?.[0] ?? 0
    items.push(['text', state_[0], `Слежение  ${st.attempt}/${st.attempt} · ${who}${phase} · ${state_[1]}`])
    items.push(['text', MUTED, `${f.cols < 50 ? 'Время' : 'Длительность'} ${elapsed(spent)} · Активность ${elapsed(Math.max(0, spent - last * st.cost))} назад`])

    const turn = st.turn === 'repair' ? ' · доработка' : st.turn === 'answer' ? ` · ответ на ${QUESTION.id}` : ''
    items.push(['text', MUTED, `+00:00  Выдано ${task.id}:${node}:${st.attempt}${turn}`])
    if (step.who === 'git') {
      items.push(['text', PLAIN, `Ветка  ${BRANCH}`])
      if (step.command) items.push(['text', BOLD, `$ ${step.command}`])
    } else {
      items.push(['text', PLAIN, `Сеанс  ${session(task, id)}`])
    }

    const length = st.cost
    for (const [share, kind, a, b] of shares) {
      const at = stamp(share * length + (kind === 'message' && share === 1 ? 0 : .028))
      if (kind === 'message') items.push(['text', PLAIN, `${at}  Сообщение  ${a}`])
      if (kind === 'tool') items.push(['text', BLUE, `${at}  Инструмент  ${a} ${b}`])
      if (kind === 'result') items.push(['text', MUTED, `${at}  ${step.who === 'claude' ? 'Результат' : '✓ Результат'}  ${a}`])
      if (kind === 'stdout') items.push(['text', PLAIN, `${at}  stdout  ${a}`])
    }

    if (st.status !== 'running') {
      const at = stamp(length + .041)
      const outcome = st.status === 'asking' ? 'blocked' : 'completed'
      const message = st.status === 'asking' ? QUESTION.message : rejected ? '' : st.message
      items.push(['text', PLAIN, `${at}  Итог  exit 0 · ${outcome}${message ? ' · ' + message : ''}`])
      if (st.status === 'asking') {
        items.push(['text', GOLD, `${at}  Движок  блокировка`])
        items.push(['text', GOLD, `${at}  Вопрос ${QUESTION.id} · ${QUESTION.message}`])
        items.push(['text', GOLD, 'Ждёт ответа · ? открыть'])
      } else if (rejected) {
        items.push(['text', RED, 'Проверка вернула accepted=false'])
        items.push(['text', RED, `${at}  Движок  отрицательный вердикт`])
      } else {
        items.push(['text', GREEN, `${at}  Движок  принято`])
      }
    }

    const rows = paintItems(f, items)
    return rows.slice(Math.max(0, rows.length - height))
  }

  function session(task, id) {
    const seed = (task.index + 1) * 7919 + id.length * 104729
    const hex = n => (seed * n % 0xffff).toString(16).padStart(4, '0')
    return `019b${hex(3)}-${hex(5)}-7${hex(7).slice(1)}-a${hex(11).slice(1)}-${hex(13)}${hex(17)}${hex(19)}`
  }

  function paintItems(f, items) {
    const size = Math.max(8, f.cols - 2)
    const rows = []
    const push = parts => {
      const line = f.line()
      line.spaces(2)
      for (const [style, text] of parts) line.put(style, text)
      rows.push(line)
    }

    for (const [kind, a, b, c] of items) {
      if (kind === 'head') {
        if (rows.length && rows.at(-1).parts.length) rows.push(f.line())
        push([[BOLD, a]])
      }
      if (kind === 'field') {
        const indent = Math.min(size - 1, Math.max(width(a) + 1, Math.min(16, Math.floor(size / 3))))
        wrap(c, size - indent).forEach((text, i) => {
          const head = i === 0 ? a : ''
          push([[MUTED, head], [PLAIN, ' '.repeat(Math.max(0, indent - width(head)))], [b, text]])
        })
      }
      if (kind === 'key') {
        const indent = Math.min(size - 1, Math.max(width(a) + 1, Math.min(20, Math.floor(size / 2))))
        wrap(b, size - indent).forEach((text, i) => {
          const key = i === 0 ? a : ''
          push([[BOLD, key], [PLAIN, ' '.repeat(Math.max(0, indent - width(key)))], [PLAIN, text]])
        })
      }
      if (kind === 'text') for (const text of wrap(b, size)) push([[a, text]])
      if (kind === 'gap') rows.push(f.line())
    }
    return rows
  }

  function overview() {
    const [tone, icon, text] = PROGRESS[runKind()]
    const items = [
      ['field', 'Состояние', tone, `${icon} ${text}  ·  ${elapsed(sim.t)}`],
      ['field', 'Запуск', PLAIN, RUN],
      ['field', 'Каталог', PLAIN, `/Users/you/work/${PROJECT}`],
      ['field', 'Ветка', PLAIN, BRANCH],
      ['field', 'Версия очереди', PLAIN, '1'],
      ['field', 'Исполнители', PLAIN, `${running()} из ${SLOTS}`],
      ['field', 'Шагов на экране', PLAIN, String(sim.tasks.length * STEPS.length)],
      ['field', 'Действия в демо', PLAIN, `${sim.attempts} · фазы объединены. CLI считает каждую выдачу, включая служебные фазы.`]
    ]
    if (sim.question) {
      items.push(['field', 'Решение', PLAIN, 'Требуется ответ владельца.'])
      items.push(['field', 'Дальше', BLUE, `autopilot show ${QUESTION.id} --run ${RUN}`])
    } else if (runKind() !== 'completed') {
      if (!sim.paused) items.push(['field', 'Решение', PLAIN, 'Участие владельца не требуется.'])
      items.push(['field', 'Дальше', BLUE, `autopilot wait --run ${RUN} --for 'attention,completed'`])
    }

    const now = sim.tasks.flatMap(task => active(task).map(id => [task, id]))
    if (now.length) {
      items.push(['head', 'Сейчас выполняются'])
      for (const [task, id] of now) {
        items.push(['field', `${task.id}/${label(id)}`, ORANGE, `${elapsed(attemptTime(task.steps[id]))}  ·  ${actor(task, id, false).name}  ·  ${task.id}:${task.id}/${id}:${task.steps[id].attempt}`])
      }
    }
    return items
  }

  // The plan page shows the run overview and then `ap plan` of this queue,
  // styled the way src/cli/watch/pages.rs styles it: the title bold, step lines
  // plain, links and settings muted.
  function planItems() {
    const items = overview()
    items.push(['head', 'Связи всех задач'])
    PLAN.split('\n').forEach((line, i) => {
      const step = line.startsWith('  ') && !line.startsWith('   ') && !line.includes(' → ') && !line.includes(' ждёт ')
      items.push(['text', i === 0 ? BOLD : step ? PLAIN : MUTED, line])
    })
    return items
  }

  function detailItems(task, id) {
    const step = STEP[id]
    const st = task.steps[id]
    const [tone, mark, status] = state(task, id, 0)
    const items = [
      ['field', 'Состояние', tone, `${mark} ${status}  ·  ${stepTime(task, id)}`],
      ['field', 'Исполнитель', actor(task, id, true).style, actor(task, id, true).name]
    ]
    if (step.uses) items.push(['field', 'Операция', PLAIN, step.uses])
    if (step.check) items.push(['field', 'Проверка', BLUE, '◇ обязательная'])
    if (step.about) items.push(['field', 'Описание', PLAIN, step.about])
    if (st.message && st.status !== 'running') items.push(['field', 'Сообщение', tone, st.message])
    if (st.attempt) items.push(['field', 'Попытка', PLAIN, `${task.id}:${task.id}/${id}:${st.attempt}`])
    if (st.status === 'asking') items.push(['field', 'Вопрос', GOLD, `${QUESTION.id}  ·  ? открыть`])
    if (NEEDS[id].length) items.push(['field', 'Зависимости', PLAIN, NEEDS[id].map(need => `${task.id}/${label(need)}`).join(', ')])

    const ports = {
      impl: [['spec ← input.' + task.id + '/spec'], []],
      snapshot: [[], ['tree ← ' + (task.steps.snapshot.status === 'done' ? `${task.id}/snapshot.tree · v${task.steps.impl.attempt + 2}` : '—')]],
      architecture: [[`subject ← ${task.id}/snapshot.tree`], [`accepted ← ${st.accepted === null ? '—' : st.accepted}`]],
      review: [[`subject ← ${task.id}/snapshot.tree`], [`accepted ← ${st.accepted === null ? '—' : st.accepted}`]],
      verify: [[`subject ← ${task.id}/snapshot.tree`], ['commit ← ' + (st.status === 'done' ? task.hash : '—')]],
      candidate: [[`source ← ${task.id}/verify.commit`], ['commit ← ' + (st.status === 'done' ? task.hash : '—')]],
      deliver: [[`candidate ← ${task.id}/candidate.commit`], ['commit ← ' + (st.status === 'done' ? task.hash : '—')]]
    }[id]
    if (ports) {
      items.push(['head', 'Входы'], ...ports[0].map(text => ['text', PLAIN, text]))
      items.push(['head', 'Выходы'], ...ports[1].map(text => ['text', PLAIN, text]))
    }

    if (id === 'impl' || step.check) {
      items.push(['head', `Проверки  ·  ${task.id}/impl`])
      items.push(['field', 'Доработки', PLAIN, `осталось ${task.rejected && task.index === 1 ? 0 : 1} из 1`])
      for (const check of ['architecture', 'review']) {
        const accepted = task.steps[check].status === 'done' ? task.steps[check].accepted : null
        const verdict = accepted === true ? [GREEN, '✓ принято'] : accepted === false ? [RED, '× отклонено'] : [MUTED, '○ ожидается']
        items.push(['field', `${task.id}/${check}`, verdict[0], `${verdict[1]}  ·  tree`])
      }
    }
    return items
  }

  function questionItems() {
    const task = sim.tasks[QUESTION.task]
    if (!sim.question) return ['Вопросы', '', [['text', MUTED, 'Нет открытых запросов']]]

    const items = [
      ['text', BOLD, QUESTION.message],
      ['gap'],
      ['head', `base  ·  ${task.id}/@base.base`],
      ['text', PLAIN, 'c3a1f09e5d7b2846e0f19a3c7d52b8e41f6a0c93'],
      ['head', `spec  ·  input.${task.id}/spec`],
      ['text', PLAIN, `spec/actual/${task.spec}-${task.file}.md`],
      ['head', 'Подробности'],
      ['field', 'Запрос', PLAIN, QUESTION.id],
      ['field', 'Операция', PLAIN, 'spec.author@1'],
      ['field', 'Попытка', PLAIN, `${task.id}:${task.id}/impl:1`],
      ['field', 'Каталог', PLAIN, `/Users/you/.local/state/autopilot/${RUN}/work/${task.id}-0/author`],
      ['field', 'Сеанс', PLAIN, session(task, 'impl')],
      ['gap'],
      ['text', MUTED, `t  ответить текстом  ·  :answer ${QUESTION.id} --file ПУТЬ  для ответа из файла`]
    ]
    return ['Вопрос', `${task.id}/impl`, items]
  }

  function helpItems() {
    return [
      ['head', 'Просмотр'],
      ['key', 'o', 'Открыть очередь задач'],
      ['key', '↑ ↓   Enter', 'Выбрать задачу и открыть её граф'],
      ['key', '← →', 'Соседняя вкладка по кругу'],
      ['key', '↑ ↓   j k', 'Выбрать строку или прокрутить текст'],
      ['key', 'Enter', 'Сессия шага или свернуть и раскрыть группу'],
      ['key', '[  ]', 'Предыдущая и следующая попытка'],
      ['key', 'G', 'К концу ленты последнего процесса или операции'],
      ['text', MUTED, 'Выбор попытки или прокрутка вверх останавливают слежение. Сессия доступна только для чтения.'],
      ['key', 'g', 'Граф и слежение за активным шагом'],
      ['key', 'f  d', 'Полный план, детали шага'],
      ['key', 'Esc', 'Назад на один уровень или отмена ввода'],
      ['head', 'Управление'],
      ['key', 'p', 'Пауза или продолжение выдачи новых шагов'],
      ['key', '?', 'Открыть следующий вопрос'],
      ['key', 't', 'Ввести текст ответа'],
      ['key', 'a  r', 'Подготовить одобрение или отказ'],
      ['key', ':', 'Ввести команду, Esc для отмены'],
      ...(ui.driver ? [['key', 'q', 'Скрыть экран до завершения'], ['key', 'Ctrl+C', 'Остановить с возможностью resume']] : [['key', 'q  Ctrl+C', 'Закрыть просмотр']]),
      ['head', 'Команды очереди'],
      ['key', ':add 010', 'Добавить задачу'],
      ['key', ':move J2 --first', 'Поднять задачу в очереди'],
      ['key', ':remove J2', 'Снять задачу'],
      ['head', 'Ответ на вопрос'],
      ['key', ':answer ID --approve', ''],
      ['key', ':answer ID --reject', ''],
      ['key', ':answer ID --file ПУТЬ', '']
    ]
  }

  function textPage(f, height) {
    const task = sim.tasks[ui.task]
    const [title, note, items] = ui.page === 'question' ? questionItems()
      : ui.page === 'plan' ? ['Полный план', '@queue', planItems()]
      : ui.page === 'help' ? ['Клавиши', '', helpItems()]
      : [label(ui.step), '', detailItems(task, ui.step)]
    const rows = paintItems(f, items)
    const count = Math.max(0, height - 2)
    ui.scroll = Math.max(0, Math.min(ui.scroll, rows.length - count))

    const head = f.line()
    head.spaces(2)
    const range = rows.length > count ? `${ui.scroll + 1}–${ui.scroll + count} из ${rows.length}` : ''
    head.sides([[FAINT, range]], line => {
      line.put(BOLD, title)
      if (note) {
        line.put(FAINT, '  ·  ')
        line.put(MUTED, note)
      }
    })
    return [head, f.line(), ...rows.slice(ui.scroll, ui.scroll + count)]
  }

  function notice() {
    if (ui.message && performance.now() < ui.messageUntil) return [GOLD, ui.message]
    if (sim.question && ui.page !== 'question') return [GOLD, 'Нужен ответ  ·  нажмите ?']
    if (sim.paused) return [GOLD, 'Пауза  ·  p продолжить']
    return null
  }

  function footer(f) {
    const line = f.line()
    line.spaces(2)

    if (ui.prompt !== null) {
      const keys = [[BOLD, 'Enter', 'key:Enter'], [MUTED, ' отправить   ', 'key:Enter'], [BOLD, 'Esc', 'key:Escape'], [MUTED, ' отмена', 'key:Escape']]
      line.sides(keys, left => {
        left.put(STRONG, 'Ответ  ')
        let tail = [...ui.prompt]
        while (tail.length + 2 > left.left && tail.length) tail.shift()
        left.put(PLAIN, tail.join(''))
        left.put(ORANGE, '▏')
      })
    } else {
      const keys = {
        queue: [['↑↓', 'Выбор', 'ArrowDown'], ['Enter', f.cols < 52 ? 'Граф' : 'Граф задачи', 'Enter']],
        graph: [['↑↓', 'Выбор', 'ArrowDown'], ['Enter', 'Сессия', 'Enter'], ['d', 'Детали', 'd'], ['Esc', 'Очередь', 'Escape']],
        session: [['[ ]', 'Попытка', '['], ['G', 'Слежение', 'G'], ['↑↓', 'Прокрутка', 'ArrowDown'], ['Esc', 'Граф', 'Escape'], ['d', 'Детали', 'd']],
        question: sim.question ? [['t', 'Ответить', 't'], ['?', 'Следующий', '?'], ['g', 'Граф', 'g']] : [['?', 'Следующий', '?'], ['g', 'Граф', 'g']]
      }[ui.page] ?? [['↑↓', 'Прокрутка', 'ArrowDown'], ['Esc', 'Назад', 'Escape']]
      keys.push(['←→', 'Вкладки', 'ArrowRight'])
      if (!sim.closed) keys.push(['p', sim.paused ? 'Продолжить' : 'Пауза', 'p'])
      keys.push(['h', 'Помощь', 'h'], [':', 'Команда', ':'])
      if (ui.driver) keys.push(['^C', 'Стоп', 'stop'])

      const quit = ui.driver ? 'Свернуть' : 'Выход'
      const note = notice()
      const reserve = note ? width(note[1]) + 4 : 0
      if (reserve > line.left) return paintItems(f, [['text', ...note]])
      let room = Math.max(0, line.left - reserve - width(quit) - 2)
      line.sides([note ?? [PLAIN, '']], left => {
        for (const [key, text, code] of keys) {
          const size = width(key) + width(text) + 4
          if (size > room) continue
          room -= size
          left.put(BOLD, key, `key:${code}`)
          left.put(MUTED, ` ${text}`, `key:${code}`)
          left.spaces(3)
        }
        left.put(BOLD, 'q', 'key:q')
        left.put(MUTED, ` ${quit}`, 'key:q')
      })
    }
    return f.rows >= 16 ? [f.line(), line] : [line]
  }

  function frame(cols, rows, tick) {
    const size = cols >= 70 && rows >= 30 ? 'large' : rows >= 20 ? 'medium' : 'small'
    const f = { cols, rows, tick, size: ui.page === 'session' && size === 'large' ? 'medium' : size, line: () => new Line(cols) }

    const lines = header(f)
    if (f.size !== 'small') lines.push(...tabs(f))
    const bottom = footer(f)
    if (['graph', 'details'].includes(ui.page)) lines.push(taskHeading(f, sim.tasks[ui.task]))

    const space = Math.max(0, rows - lines.length - bottom.length)
    const body = ui.page === 'queue' ? queueLines(f, space)
      : ui.page === 'graph' ? graphLines(f, space)
      : ui.page === 'session' ? sessionLines(f, space)
      : textPage(f, space)
    while (body.length < space) body.push(f.line())

    return [...lines, ...body.slice(0, space), ...bottom].slice(0, rows)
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
    while (visible.length < rows) visible.push(new Line(cols))
    return visible
  }

  function wrapParts(parts, cols) {
    const out = []
    let line = new Line(cols)
    for (const [style, text] of parts) {
      for (const ch of text) {
        if (line.left === 0) {
          out.push(line)
          line = new Line(cols)
        }
        line.push({ s: style, t: ch })
        line.left--
      }
    }
    out.push(line)
    return out
  }

  // ------------------------------------------------------------- painting

  const SAFE = /[ -~ -ÿЁ-џ–—…›↑↓]/
  const BOX = { '━': 'b-h2', '─': 'b-h1', '│': 'b-v', '├': 'b-vr', '╮': 'b-ld', '╯': 'b-lu', '▏': 'b-bar' }
  const escape = text => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

  function glyphs(text) {
    let html = ''
    let plain = ''
    const flush = () => {
      html += escape(plain)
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
        html += `<i class="gl">${escape(ch)}</i>`
      }
    }
    flush()
    return html
  }

  function paint(lines) {
    return lines.map(line => {
      let html = ''
      for (const part of line.parts) {
        if (part.px) {
          const top = part.top ?? 'transparent'
          const bottom = part.bottom ?? 'transparent'
          html += `<i class="px" style="--t:${top};--b:${bottom}"></i>`
          continue
        }
        const attrs = (part.s ? ` class="${part.s}"` : '') + (part.a ? ` data-act="${part.a}"` : '')
        html += attrs ? `<span${attrs}>${glyphs(part.t)}</span>` : glyphs(part.t)
      }
      const act = line.act ? ` data-act="${line.act}"` : ''
      const hot = line.act && line.act === ui.hover ? ' hot' : ''
      return `<span class="ln${line.act ? ' row' : ''}${hot}"${act}>${html || ' '}</span>`
    }).join('')
  }

  // ------------------------------------------------------------ interface

  const ui = {
    mode: 'shell',
    driver: true,
    page: 'queue',
    task: 0,
    step: 'impl',
    follow: true,
    scroll: 0,
    queueScroll: 0,
    prompt: null,
    message: '',
    messageUntil: 0,
    hover: ''
  }
  const shell = { history: [], typed: '', ready: true, typing: null }
  const view = { cols: 124, rows: 30, tick: 0, ticked: 0, last: 0, visible: false, launched: false, running: false, logged: false, exitAt: 0, html: '' }
  const done = new Set()

  // While following, the selected step is the task's first active one.
  function follow() {
    if (!ui.follow) return
    const task = sim.tasks[ui.task]
    const busy = STEPS.find(step => ['running', 'asking'].includes(task.steps[step.id].status))
    const waiting = STEPS.find(step => task.steps[step.id].status !== 'done')
    ui.step = (busy ?? waiting ?? STEPS.at(-1)).id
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

    const lists = { queue: sim.tasks.length, graph: STEPS.length }
    sound('click')
    switch (key) {
      case 'ArrowDown': case 'j': case 'ArrowUp': case 'k': {
        const down = key === 'ArrowDown' || key === 'j'
        if (ui.page === 'queue') {
          ui.task = Math.min(lists.queue - 1, Math.max(0, ui.task + (down ? 1 : -1)))
          ui.follow = true
          follow()
        } else if (ui.page === 'graph') {
          const at = STEPS.findIndex(step => step.id === ui.step)
          ui.step = STEPS[Math.min(lists.graph - 1, Math.max(0, at + (down ? 1 : -1)))].id
          ui.follow = false
        } else {
          ui.scroll = Math.max(0, ui.scroll + (down ? 1 : -1))
        }
        break
      }
      case 'Enter':
        if (ui.page === 'queue') {
          ui.follow = true
          follow()
          setPage('graph')
        } else if (ui.page === 'graph') setPage('session')
        break
      case 'Escape':
        if (ui.page === 'session') setPage('graph')
        else if (ui.page === 'graph') setPage('queue')
        else if (ui.page !== 'queue') setPage(ui.back ?? 'queue')
        break
      case 'o': setPage('queue'); break
      case 'g':
        ui.follow = true
        follow()
        setPage('graph')
        break
      case 'f': ui.back = ui.page; setPage('plan'); break
      case 'd': ui.back = ui.page; setPage('details'); break
      case 'h': ui.back = ui.page; setPage('help'); break
      case '?':
        if (sim.question) {
          ui.task = QUESTION.task
          ui.step = 'impl'
          mark('open')
        }
        ui.back = ui.page === 'question' ? ui.back : ui.page
        setPage('question')
        break
      case 't':
        if (ui.page === 'question' && sim.question) openPrompt()
        break
      case 'p':
        if (!sim.closed) {
          sim.paused = !sim.paused
          if (!sim.paused) settle()
        }
        break
      case 'ArrowRight': case 'ArrowLeft': case 'Tab': {
        const keys = tabList()
        const at = keys.findIndex(tab => tab[2])
        const next = keys[(at + (key === 'ArrowLeft' ? keys.length - 1 : 1)) % keys.length][0]
        press(next === '\r' ? 'Enter' : next)
        return
      }
      case '[': case ']': case 'G':
        ui.follow = key === 'G'
        break
      case ':':
        say('Команды доступны в настоящем терминале')
        break
      case 'stop':
        say('Ctrl+C остановит запуск до resume. Здесь показан пример')
        break
      case 'q':
        if (ui.driver && !sim.closed) hide()
        else if (ui.driver) exit()
        else leave()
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
    say('Ответ ' + QUESTION.id + ' записан.')
    setPage('queue')
    ui.task = QUESTION.task
    ui.follow = true
    follow()
    mark('answer')
    sound('tick')
  }

  // ---------------------------------------------------------------- tour

  function mark(step) {
    if (step === 'open') return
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
    const next = hidden ? 'hide' : ['graph', 'answer', 'hide'].find(step => !done.has(step) && !(step === 'answer' && waiting))
    for (const [step, item] of tour) item.classList.toggle('now', step === next && view.running && !sim.closed)
    tour.get('hide').classList.toggle('done', done.has('hide') && !hidden)

    // After the run a step never tried restarts the scene.
    const over = sim?.closed && ui.mode !== 'tui'
    const text = {
      graph: over && !done.has('graph') ? 'Заново' : ui.page === 'graph' ? 'Сессия шага' : ui.page === 'session' || done.has('graph') ? 'Открыто' : 'Открыть',
      answer: done.has('answer') ? 'Ответ принят'
        : !sim?.question ? 'Ждёт вопроса'
        : ui.mode !== 'tui' ? 'Открыть ap watch'
        : ui.page !== 'question' ? 'Открыть вопрос'
        : ui.prompt === null ? 'Ответить'
        : ui.prompt.trim() ? 'Отправить'
        : 'Вставить ответ',
      hide: hidden ? 'Открыть ap watch' : over && !done.has('hide') ? 'Заново' : sim?.closed ? 'Готово' : done.has('hide') ? 'Свернуть снова' : 'Свернуть'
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
      else if (view.running && !sim.closed) reopen()
      return
    }
    if (step === 'graph') {
      press(ui.page === 'graph' ? 'Enter' : ui.page === 'queue' ? 'Enter' : 'g')
    }
    if (step === 'answer') {
      if (!sim.question) return
      if (ui.page !== 'question') press('?')
      else if (ui.prompt === null) press('t')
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

  function cue(kind) {
    if (kind === 'ask') {
      sound('ask')
      const active = Math.round(WORK[QUESTION.task].impl * SPEED * 1000)
      showToast('Autopilot', `Owner decision · ${TASKS[QUESTION.task].id} · ${active} ms active · last activity ${1797612450118 + Math.round(sim.t * 1000)} ms UTC · autopilot show ${QUESTION.id} --run ${RUN}`)
      tourState()
    }
    if (kind === 'deliver') sound('tick')
  }

  // ------------------------------------------------------------ lifecycle

  function shellKey(key) {
    if (key !== 'Enter') return
    if (!view.launched) launch(true)
    else if (shell.ready && !sim.closed) reopen()
  }

  function reopen() {
    typeCommand(`ap watch --run ${RUN}`, watch)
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
      Object.assign(ui, { mode: 'tui', driver: true, page: 'queue', task: 0, follow: true, scroll: 0, queueScroll: 0, prompt: null })
      settle()
      follow()
      title('ap run')
      sound('boot')
      draw()
    })
  }

  // q in ap run hides the screen; the run goes on in the same terminal.
  function hide() {
    ui.mode = 'shell'
    ui.prompt = null
    shell.history.push([[PLAIN, `Выполнение продолжается. Для просмотра откройте ap watch --run ${RUN}`]])
    shell.ready = false
    mark('hide')
    draw()
  }

  // Another terminal opens the same run; watch answers questions too.
  function watch() {
    shell.history = [[...PROMPT, [BOLD, `ap watch --run ${RUN}`]]]
    shell.typed = ''
    shell.ready = false
    Object.assign(ui, { mode: 'tui', driver: false, page: sim.question ? 'question' : 'queue', follow: true, scroll: 0, prompt: null })
    if (sim.question) ui.task = QUESTION.task
    follow()
    title('ap watch')
    draw()
  }

  // q in watch closes the viewer only.
  function leave() {
    ui.mode = 'shell'
    ui.prompt = null
    shell.ready = true
    title('zsh')
    if (sim.closed) history()
    draw()
  }

  // The run is over: ap run leaves its screen at the next refresh, watch stays.
  function close(now) {
    sim.closed = true
    sound('done')
    showToast('Autopilot', `Completed · run · ${Math.round(sim.t * 1000)} ms active · last activity ${1797612450118 + Math.round(sim.t * 1000)} ms UTC · autopilot status --run ${RUN}`)
    if (ui.mode === 'tui' && ui.driver) view.exitAt = now + (quiet.matches ? 0 : 1600)
    else if (ui.mode === 'shell') {
      shell.ready = true
      title('zsh')
      history()
    }
  }

  function exit() {
    ui.mode = 'shell'
    ui.prompt = null
    shell.ready = true
    title('zsh')
    history()
  }

  function history() {
    if (view.logged) return
    view.logged = true
    const log = [...sim.tasks].reverse().map(task => [[GOLD, task.hash], [PLAIN, ` Autopilot ${RUN}/${task.id}-0 ${task.id}:${task.id}/${task.index ? 'candidate' : 'verify'}:3`]])
    const logCommand = `git log --first-parent --oneline -6 ${sim.tasks.at(-1).hash}`
    typeCommand(logCommand, () => {
      shell.history.push([...PROMPT, [BOLD, logCommand]], ...log, [[GOLD, 'a83b7e0'], [PLAIN, ' Конвейер implement-heavy и спеки 010–014']])
      shell.typed = ''
      restartButton.hidden = false
      draw()
    })
  }

  function restart() {
    clearInterval(shell.typing)
    clearInterval(ui.typing)
    Object.assign(shell, { history: [], typed: '', ready: true })
    Object.assign(view, { launched: false, running: false, logged: false, exitAt: 0 })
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
    const html = paint(lines)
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
      if (runKind() === 'completed') close(now)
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
    const probe = document.createElement('span')
    probe.textContent = '0'.repeat(100)
    probe.style.cssText = 'position:absolute;visibility:hidden;white-space:pre;font:100px var(--mono)'
    document.body.append(probe)
    const ratio = probe.getBoundingClientRect().width / 100 / 100
    probe.remove()

    // About 124 columns at the largest size the width allows, while the
    // window with its bars still fits the viewport. Extra width adds columns.
    // A phone gets a narrow terminal with readable type and airy rows instead
    // of many tiny columns: the screen already adapts to 40 columns.
    const clamp = (value, low, high) => Math.min(high, Math.max(low, value))
    const narrow = room < 640
    const fitHeight = (innerHeight - 220) / (30 * 1.28)
    const font = narrow ? clamp(room / (44 * ratio), 11.5, 13.5) : clamp(Math.min(room / (124 * ratio), fitHeight), 12, 17)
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

  const KEYS = new Set(['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Enter', 'Escape', ...'ogfdh?tpqjk[]G:'])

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
        ui.follow = true
        follow()
        sound('click')
        draw()
      }
    }
    if (kind === 'step') {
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
