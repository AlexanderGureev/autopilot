# Инварианты исполнения

Выберите гарантию в таблице. Ссылка в столбце «Проверка» ведёт к границам и командам повтора.

- **Model Checked** — [перебор порядков событий](architecture.md#проверка-модели-исполнения) на заданном графе. Глубина N включает все пробы после 0…N−1 новых записей.
- **Simulation** — конкретные истории с заданными входами и ответами. Два уровня в строке означают, что сценарии проверяют случаи за пределами перебора.

| ID | Гарантия | Проверка | Уровень |
| --- | --- | --- | --- |
| `INV-001` | Stop и Cancel навсегда отзывают исходные резервы A и B | [Допуск](#admission) | Model Checked |
| `INV-002` | Один ID попытки получает не более одного допуска | [Допуск](#admission) | Model Checked |
| `INV-003` | От Pause до Resume или Retry с явным продолжением допуск запрещён | [Допуск](#admission) | Model Checked |
| `INV-004` | До допуска Finished отклоняется. После отзыва он не даёт успеха и не открывает C | [Допуск](#admission) | Model Checked |
| `INV-005` | C получает оба принятых выхода с верными источниками, ID и версиями только вне паузы и без Stop или Cancel в истории | [Допуск](#admission) | Model Checked |
| `INV-006` | При неизвестном исходе повтор требует согласия по действующему вопросу | [Повтор](#retry) | Model Checked |
| `INV-007` | Одно согласие разрешает одну новую попытку с новым ID в границах модели | [Повтор](#retry) | Model Checked |
| `INV-008` | После согласия до выдачи нужна новая сверка Unknown той же попытки | [Повтор](#retry) | Model Checked |
| `INV-009` | Успех действующей T1 до выдачи T2 закрывает вопрос и исключает повтор | [Повтор](#retry) | Model Checked |
| `INV-010` | Дубликат факта не создаёт вопрос или выдачу | [Повтор](#retry) | Model Checked |
| `INV-011` | Число резервов не превышает `maxParallel` | [Ресурсы](#resources) | Model Checked |
| `INV-012` | У GPU не более одного владельца | [Ресурсы](#resources) | Model Checked |
| `INV-013` | Резерв принадлежит попытке с выдачи до подтверждения освобождения | [Ресурсы](#resources) | Model Checked |
| `INV-014` | Выдача запрещена от Stop до Resume или Retry с явным продолжением и навсегда после Cancel | [Ресурсы](#resources) | Model Checked |
| `INV-015` | При разрешённой выдаче после Finished или Wake заняты оба слота и GPU | [Ресурсы](#resources) | Model Checked |
| `INV-016` | С выдачи T2 поздний факт T1 не меняет T2, узел или выдачи | [Изоляция](#isolation) | Model Checked + Simulation |
| `INV-017` | Cancel фиксирует состав очереди. Закрытие ждёт освобождения всех резервов | [Отмена](#cancel) | Model Checked + Simulation |
| `INV-018` | Успех требует завершённой работы и доступных выходов. Закрытый итог неизменен | [Завершение](#closure) | Simulation |
| `INV-019` | Первый отзыв живой попытки даёт одну остановку. Её результат не принимается | [Квитанции](#timeout) | Model Checked |
| `INV-020` | Сверка сохраняет доказанные факты и отклоняет противоречия. Успех действующей попытки принимается один раз после освобождения | [Квитанции](#timeout) | Model Checked |
| `INV-021` | Автоповтор требует подтверждённой причины, срока и остатка общего лимита хода. Согласие учитывается отдельно | [Лимиты](#limits) | Model Checked + Simulation |
| `INV-022` | Вход, условие и экспорт используют принятую редакцию | [Материалы](#material) | Simulation |
| `INV-023` | Экспорт требует согласия по открытому вопросу о том же материале | [Согласие](#approval) | Model Checked + Simulation |
| `INV-024` | Все вердикты относятся к одной редакции. Отказы образуют один раунд | [Рецензии](#review) | Model Checked + Simulation |
| `INV-025` | Программа запускается только после записи допуска на актуальной версии | [Запись](#commit) | Simulation |
| `INV-026` | Повтор прежнего назначения и его замена исключают друг друга | [Замена](#replacement) | Model Checked + Simulation |
| `INV-027` | Проверки, согласия и успешная сверка цели относятся к одной паре коммитов | [Приёмка](#delivery) | Model Checked + Simulation |
| `INV-028` | Каждая принятая пара продолжает результат в порядке поставок | [Порядок](#order) | Model Checked + Simulation |

Только запись продвигает обход. План меняется только при `Revise`. Конфликт, отказ, устаревший ответ и избыточная команда оставляют план, журнал и состояние прежними. Проверяются также повторные запросы и закрытые ID.

**Как читать результат.** Код 0 подтверждает весь ограниченный обход, `data.history` показывает одну ветвь. Seed не сокращает поиск. При `scenario_mismatch` смотрите ID, начало, кратчайшее продолжение и команду повтора в `error.message`. При равенстве важен порядок начал, затем запросов.

Модели проверяют решения по переданным фактам. Они не доказывают завершение всех запусков и однократность внешнего эффекта. Реальные процессы, SQLite на диске, Git и терминал проверяет `cargo test --locked --offline --test integration`.

Далее T — попытка, Q — вопрос, J — задание, V — редакция. Время запросов равно длине журнала в миллисекундах, кроме модели срока с шагом 1 с.

<a name="admission"></a>

## INV-001–INV-005. Допуск и передача результатов

**parallel-join · 6 записей после Begin.** Зарезервированы A и B. Варианты по порядку — Pause, Resume, Stop, Cancel, затем Admit и успешный Finished для A, затем для B.

- `Stop → Resume → Admit(A)` отклоняет допуск. После паузы с продолжением он разрешён один раз. Преждевременный Finished отклоняется.
- `Admit(A) → Cancel → Finished(A)` сохраняет факт без успеха A. C не выдаётся.
- В обоих порядках завершения C получает `A.text = first` слева и `B.text = ok` справа. Более поздней записи приёмки соответствует большая версия.

```sh
autopilot simulate --scenario model-check-admission --seed 42 --json
```

<a name="retry"></a>

## INV-006–INV-010. Восстановление и повтор

**protocol · 6 записей после Unknown(T1).** Шаг `one` допущен, группа остановлена, открыт Q1. Варианты — Resume, Wake, Unknown и Success для T1, согласие и отказ по каждому вопросу. С выдачи T2 добавляются её Admit, Unknown и Success.

- `Approve(Q1) → Wake` не выдаёт T2. `Approve(Q1) → Unknown(T1) → Wake` выдаёт её один раз. Повтор Unknown до изменения фактов избыточен.
- `Reject(Q1) → Resume` открывает Q2. Согласие по Q1 устарело.
- Даже после согласия и новой сверки успех действующей T1 до выдачи T2 сохраняет `first`. Материал T2 — `ok`.

Автоповтор, отзыв резерва до допуска и таймер проверяются отдельно.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

<a name="resources"></a>

## INV-011–INV-015. Удержание и освобождение ресурсов

**resources · 4 записи после допуска A и E.** Два слота, один GPU. A–D требуют GPU, E и F только слот. Пробы — Stop, Cancel, Resume, Wake, Unknown(A), Busy(A), Released(A), Done(A), Done(E). У Unknown нет подтверждения остановки, у Busy группа работает.

`Busy(A) → Done(E) → Released(A) → Wake` передаёт слот E задаче F. Только после освобождения A задача B получает GPU, хотя вопрос о повторе A открыт. После Cancel освобождение обоих резервов закрывает запуск. Новые назначения в этой модели не исполняются.

```sh
autopilot simulate --scenario model-check-resources --seed 42 --json
```

<a name="isolation"></a>

## INV-016. Изоляция попыток

В пределах шести записей [модели повтора](#retry) после выдачи T2 даже до её допуска поздний успех T1 не меняет резерв, квитанцию и вопрос T2. До выдачи действует INV-009.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

**Simulation**

После согласия по Q2 последовательность `Success(T1) → Wake` не создаёт выдачу. Только `Unknown(T2) → Wake` открывает T3.

```sh
autopilot simulate --scenario engine-state --seed 42 --json
```

<a name="cancel"></a>

## INV-017. Окончательная отмена

**local, checks · 3 записи после допуска J1/format.** Пробы — Cancel, добавление J2 до её первой записи, отказ исходной попытки с остановкой группы, Resume.

`Add(J2) → Cancel` сохраняет J2. При обратном порядке правка отклоняется. `Cancel → Finished` освобождает последний слот и закрывает запуск с кодом 4.

```sh
autopilot simulate --scenario model-check-cancel --seed 42 --json
```

**Simulation**

Клиенты проверяют правки после Stop, запрет даже предпросмотра после Cancel и конфликт старого подтверждения. Отмена закрывает вопрос об отзыве, сохраняет неизвестный исход соседа.

```sh
autopilot simulate --scenario queue-control --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
```

<a name="closure"></a>

## INV-018. Успех и окончательность

**Simulation**

В Git снятие последней задачи сохраняет базу и открытую очередь. После пополнения второй Begin не нужен. В local снятие отказавшей задачи может оставить только успешные и закрыть очередь. Пустой прямой граф без обязательных выходов успешен.

Незакрытый вопрос, живая попытка, отказ вложенной проверки или отсутствие обязательного выхода исключают успех. До закрытия допустима доработка. После закрытия поздние факты, ответы, Resume и Wake итог не меняют.

```sh
autopilot simulate --scenario queue-control --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario nested-failure --seed 42 --json
autopilot simulate --scenario missing-output --seed 42 --json
autopilot simulate --scenario conditions --seed 42 --json
autopilot simulate --scenario operator --seed 42 --json
autopilot simulate --scenario parallel-review --seed 42 --json
```

<a name="timeout"></a>

## INV-019–INV-020. Отзыв, квитанции и повтор

**protocol · срок 1 с, без автоповторов.** Успех X возвращает `first`, Y — `ok`.

| Начало | Пробы по порядку | Глубина |
| --- | --- | --- |
| Допущена T1 | Таймер T1, Stop, Cancel, X с живой группой и эффектом, слабая сверка с освобождением, X, Y, доказанное отсутствие старта | 3 |
| Таймер T1, затем Busy, Resume и Unknown с освобождением | Согласие по Q1, Unknown и Success T1, Wake, Cancel, Stop, таймер T1, Pause, Resume. С выдачи T2 ещё Admit, Success и Unknown T2 | 5 |
| Stop вместо таймера, затем та же последовательность | Как во второй строке | 5 |

Таймер после завершения избыточен. Таймер до успеха даёт одну остановку даже с последующим Stop. Слот занят до освобождения. Слабая сверка сохраняет X, старт и эффект. Противоречащие Y и отсутствие старта отклоняются.

После отзыва и согласия нужна новая сверка T1. Её поздний успех остаётся в квитанции. На Wake возможна T2, старый таймер её не останавливает. Границу срока отдельно проверяет `attempt-timeout`.

```sh
autopilot simulate --scenario model-check-timeout --seed 42 --json
```

<a name="limits"></a>

## INV-021. Основания и лимиты повторов

**Ожидающий агент · 4 записи с шагом 1 с.** После invalidResponse у T1 разрешён один повтор через 2 с. Общий обход проверяет Wake, адресный Retry, Pause, Resume, Stop, Cancel и Admit(T2). По времени и действиям журнала проверяются INV-003, INV-014 и INV-021. Выдача возможна единожды с границы срока, допуск требует действующего резерва и разрешённого режима. Достигнуты отказ конкурирующему Retry, выдача на границе и последующий допуск.

**Агент · 4 записи после известного отказа T1.** Для INV-003, INV-014 и INV-021 перебираются подтверждения исходной версии, новое предложение при смене версии, Pause, Resume, Stop, Cancel, Wake и Admit(T2). Два клиента отправляют одно и то же решение. Повторное подтверждение после записи даёт конфликт. Одно согласие даёт не более одной выдачи. До явного продолжения выдача и допуск запрещены, после Cancel запрет окончательный. Достижимы Retry → Wake → Admit и Stop → Retry с продолжением → Wake → Admit.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

**Simulation**

При `retry = { limit = 1, on = ["unstarted"] }` второй временный отказ до старта исчерпывает бюджет даже через паузу и восстановление. Лимит 0, постоянный отказ, таймер и неизвестный эффект сами по себе автоповтора не дают.

Для unstarted → transient → transient при лимите 2 проверяются три выдачи. Срок начинается при освобождении группы. За 1 мс до срока и при занятом слоте выдача запрещена. Поздний успех, сведения о последствиях и отмена снимают ожидание. Проверены продолжение после срока и оставшийся лимит после ручного повтора.

Если ведущий потерян после выдачи T2 до допуска, Resume подтверждает отсутствие старта и выдаёт T3 с теми же входами. После Pause резерв T2 сохраняется до явного продолжения. После Stop он отозван. Поздний допуск закрытой или отозванной T2 запрещён. У восстановления T3 нет второй отметки ручного или автоматического повтора и второго списания. Этот случай выходит за границы INV-007.

```sh
autopilot simulate --scenario recovery --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
```

<a name="material"></a>

## INV-022. Пригодность материала

**Simulation**

Сверяются источник, значение, версия, ID попытки и файла. Литералы и входы плана сохраняют версию 0 без попытки.

- Пропуск допустим для `after`. Отсутствие обязательного входа, условия или выхода, несовместимая схема и отказ вложенной проверки блокируют зависимую работу.
- Оба порядка завершения ветвей должны дать правильные порты сборщика. Для `nested-join` seed 43 меняет имя автора.
- В `material` пропажа версии файла (42) и отказ программы (43) исключают экспорт. В `external-repair` после доработки передаётся новое резюме. Seed 1 добавляет проверку, 2 оставляет ложное условие, 4 даёт неполный ответ, 11 нарушает ограничение входа.

```sh
autopilot simulate --scenario conditions --seed 42 --json
autopilot simulate --scenario missing-input --seed 42 --json
autopilot simulate --scenario missing-condition --seed 42 --json
autopilot simulate --scenario missing-output --seed 42 --json
autopilot simulate --scenario parallel-failure --seed 42 --json
autopilot simulate --scenario enum --seed 42 --json
autopilot simulate --scenario nested-failure --seed 42 --json
autopilot simulate --scenario skip-call --seed 42 --json
autopilot simulate --scenario nested-join --seed 42 --json
autopilot simulate --scenario parallel-join --seed 42 --json
autopilot simulate --scenario bindings --seed 42 --json
autopilot simulate --scenario queue-jobs --seed 42 --json
autopilot simulate --scenario material --seed 42 --json
autopilot simulate --scenario external-repair --seed 42 --json
```

<a name="approval"></a>

## INV-023. Действующее согласие

**report · два слота.** Знак означает значение `accepted` успешной проверки. Для INV-023 и INV-024 используются три начала.

| Начало | Пробы по порядку | Глубина |
| --- | --- | --- |
| Допущены оба рецензента V1 | facts+, facts−, review+, review−, Pause, Resume, Wake, Cancel | 3 |
| После facts− и review+ проверяется доработанная V2 | Два прежних вердикта V1, затем те же восемь проб для V2 | 3 |
| После двух положительных вердиктов V2 открыт Q1 | Resume, Wake, Pause, Cancel, затем согласие, отказ и текст по каждому вопросу | 5 |

В `Reject(Q1) → Resume → Wake → Approve(Q2) → Wake` экспорт получает V2 ровно один раз. Ответ по Q1 не заменит согласие по Q2. Пауза удерживает выдачу, отмена отзывает вопрос.

```sh
autopilot simulate --scenario model-check-review --seed 42 --json
```

**Simulation**

После смены кандидата старое согласие не открывает аудит новой пары. Повторного запуска авторов нет.

```sh
autopilot simulate --scenario queue-delivery --seed 42 --json
```

<a name="review"></a>

## INV-024. Целостность раунда

В [трёх началах report](#approval) проверяются оба порядка каждой пары вердиктов. Текст намеренно противоречит `accepted`. До второго вердикта нет ни доработки, ни согласования.

Два отказа V1 дают один возврат автору с прежней сессией, входами, материалом и замечаниями в порядке путей. V2 по тому же пути получает новый ID файла и новые сессии проверяющих. Поздние ответы V1 отклоняются. Повторный отказ исчерпывает лимит.

Варианты [report-recheck](../examples/article/workflows/report-recheck.toml) используют два слота. В каждом начале обход до глубины 2 проверяет оба порядка завершения и дубли, подтверждает достижимость обеих перестановок и воспроизводит решения. A — `facts`, B — `review`, C — `recheck`. Сверка выбирает только отказы A.

| Начало | Пробы | Требуемый исход |
| --- | --- | --- |
| После A+ и B− на V1 допущены A и B на V2 | A+, B+ и два поздних ответа V1 | C пропущена, следующий отказ `final` возвращает V2 |
| После A− и B+ на V1 допущены A и B на V2 | Те же четыре пробы | C получает ровно отказ A с V1 и предмет V2. После C+ отказ `final` возвращает V2 |
| После A+ допущены B и независимый D (`delay`), C ждёт D через `after` в группе с B | B−, D завершён | C пропускается, ровно один возврат от B, без согласования и экспорта |

После двух успехов V2 дополнительно подаются оба поздних ответа V1. Они отклоняются. Продолжение до отказа `final` проверяется из каждого достигнутого порядка.

```sh
autopilot simulate --scenario model-check-review --seed 42 --json
```

**Simulation**

В двух сверках после разных возвратов сохраняются оба прежних отказа. Пропуск завершает ожидание через `after`, чтение отсутствующего выхода даёт ошибку. Ручное исправление снимка сохраняет замечание только в своём задании. Сценарии доводят экспорт до конца, проверяют прерывание и ручную доработку сверх лимита. Повтор одного раунда не удваивает расход. После исправлений автора и интеграции личный расход равен 1, общий — 2. Независимый сосед выполняется один раз.

```sh
autopilot simulate --scenario parallel-review --seed 42 --json
autopilot simulate --scenario review-interruption --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
autopilot simulate --scenario queue-review-budget --seed 42 --json
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-editions --seed 42 --json
```

<a name="commit"></a>

## INV-025. Запись предшествует действию

**Simulation**

Две сессии читают одну версию журнала в памяти. После конфликта состояние и следующие решения сверяются с полным восстановлением.

- Pause или Stop опережает Admit. При конфликте или ошибке хранения программа не получает работу.
- Дубликат ответа избыточен, другой ответ устарел. Из конкурирующих правок записывается одна. После добавления J2 старый Begin отклонён.
- В `documents` с seed 42 первым записано согласие на повтор, запрос отзыва получает `version_conflict`. С seed 43 первым записан отзыв, старый ответ получает `stale_request`.

```sh
autopilot simulate --scenario recovery --seed 42 --json
autopilot simulate --scenario operator --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
```

<a name="replacement"></a>

## INV-026. Повтор и замена назначения

**local · 3 записи от каждого начала.** У J1 документ first/A, T1 завершилась отказом и освободила слот. J2 успешна, J3 ждёт J1. Поколение 0, редакция очереди 2.

1. Открыт Q1 о повторе после Stop, Resume, Stop. Курсор 10.
2. Дополнительно открыт и одобрен отзыв Q2. Курсор 12, план прежний.

Пробы — запрос отзыва и запись замены на текущем и устаревшем курсоре до смены поколения, поздний необратимый эффект T1, Resume, Stop, Wake, согласие и отказ по каждому вопросу.

Согласие на повтор сохраняет прежний вход. Отзыв вытесняет Q1. В `Review → Approve(Q2) → Revise` только запись Revise меняет поколение на 1 и редакцию на 3. Resume без замены или подтверждённый эффект снимает разрешение.

```sh
autopilot simulate --scenario model-check-replacement --seed 42 --json
```

**Simulation**

Проверяются блокировка при неизвестном исходе, занятом ресурсе и выданном потребителе, новый бюджет J1, история и расход соседа. После успеха новой попытки открывается J3. Выданную Git-задачу нельзя заменить или повторно импортировать после снятия.

```sh
autopilot simulate --scenario documents --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
```

<a name="delivery"></a>

## INV-027. Допустимость приёмки

**Git · два слота.** J2 готова первой. У J1 проверены снимок, обе рецензии, кандидат B и его аудит. H — принятый коммит, сначала база A. Для INV-027 и INV-028 используются три начала.

| Начало | Пробы по порядку | Глубина |
| --- | --- | --- |
| Открыт вопрос графа G о H → B | Согласие и отказ по G, Wake, Cancel. После выдачи CheckCriteria ещё Admit и успешный Finished с документами B | 4 |
| G одобрен, открыт K по пунктам 3 и 7 | Согласие и отказ по G, согласие, отказ и текст по K, Wake, Pause, Resume, Cancel | 3 |
| Оба согласия записаны, допущена CheckTarget | Finished, сверка успеха, сверка Unknown с освобождением, Stop, Cancel, Wake | 3 |

Отказ по G блокирует проверку документов. Отказ по K удерживает сверку цели. В `Cancel → Finished` результат не принят. В обратном порядке сохраняются оба выхода. Успех уже освобождённой попытки после Unknown и Stop принимается без новой выдачи.

```sh
autopilot simulate --scenario model-check-delivery --seed 42 --json
```

**Simulation**

Конфликт и отрицательный аудит требуют проверки новой пары. Пересмотр отказа требует нового ID вопроса. Без согласования в графе и при пустых критериях возможна автоматическая приёмка после проверки кандидата.

```sh
autopilot simulate --scenario queue-candidate --seed 42 --json
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-owner-criteria --seed 42 --json
autopilot simulate --scenario queue-review --seed 42 --json
autopilot simulate --scenario queue-direct-delivery --seed 42 --json
```

<a name="order"></a>

## INV-028. Непрерывность результата

В [модели поставки](#delivery) проверяются те же глубины 4, 3 и 3. В `Unknown → Success → Wake` только вторая сверка принимает `base = A` и `commit = B` вместе. Интеграция J2 получает базу автора A и цель B. Повтор квитанции не дублирует приёмку или выдачу. Завершение J2 за пределами перебора.

```sh
autopilot simulate --scenario model-check-delivery --seed 42 --json
```

**Simulation**

Отказ экспорта сохраняет принятую пару, зависимая задача ждёт успешного повтора экспорта. После смены приоритета и пополнения группы следуют порядку J2, J3, J5, J6. Аудит получает крайние коммиты своей группы и удерживает следующую до успеха. Снятие отказавшей J1 сохраняет порядок J2 → J3.

```sh
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-audit --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario queue-control --seed 42 --json
```

## Как вести реестр

При рефакторинге сохраняйте ID. Новой гарантии назначьте новый ID. Меняйте границы, сценарии и реестр вместе. `tests/simulation.rs` сверяет уровни и команды с каталогом CLI.
