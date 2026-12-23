+++
format = 1
state = "completed"
+++

# 041. Симуляция своего графа с заданными ответами — лог

2026-12-23

## Что сделано

### Этап 1. Вызов

- В `src/cli.rs` и `src/cli/commands.rs` добавлен один `--answers FILE.json` только для прямого графа. После `Request::Plan` CLI читает UTF-8 и передаёт текст в `simulation::preview`. Проверка входов остаётся в `Operator::execute`.
- В `tests/simulation.rs` расширена проверка запросов. На копии checks проверены несовместимые ключи и отсутствие файла (код 2), при неверном имени графа первой показана ошибка выбора workflow.

### Этап 2. Файл

- В `src/simulation/answers.rs` разбор `parse` проверяет все пути и записи до начала исполнения. `protocol::response` проверяет оболочку ответа, значения выходов получает движок. Порядок обращений хранится отдельно для каждого пути.

### Этап 3. Исполнение

- В `src/simulation.rs` метод `Runtime::start` ставит события из файла в общую очередь по времени и ID попытки. `Simulation::begin` передаёт движку очередной `Event::Answer` после остановки исполнителей. Служебный повтор остаётся открытым.
- В `src/simulation/answers.rs` функции `program` и `next` используют назначение и открытый вопрос. Проверка на копии report-recheck показала две попытки вложенного автора в одной сессии, новые сессии обеих проверок и один экспорт после ответа на Q1-preview.

### Этап 4. Остановки и ошибки

- `src/core/ports.rs` возвращает путь к повтору ключа при разборе JSON. `src/core/mod.rs` и `src/app/protocol.rs` открывают доступ к этой диагностике. Остальные читатели сохраняют прежнюю ошибку. Для файла ответов видны только узел и индекс.
- В `src/simulation/answers.rs` проверены место ответа и первый остаток при успехе, в `src/simulation.rs` добавлена запись-пример в `waitingFor.expected` при передаче файла. В изоляции проверены граница 1000/1001 мс, переполнение и 60001 мс, ошибка выходного порта и отказ владельца.

### Этап 5. Отчёт и изоляция

- В `src/simulation.rs` сохранён `Session::report` с историей preview, для текста добавлены итог, место остановки и подсказка по текущему вопросу. Тип вопроса доступен через `src/app.rs`. После проверки статьи без провайдеров временный HOME остался пуст.

### Этап 6. Справка и проверка примеров

- `src/simulation/answers.rs` формирует схему записей с действующим `protocol::Response`. Через `src/main.rs` она доступна в `src/cli/help.rs` для `get simulate --json`. В `src/cli/guide.txt` и `docs/guide.md` уточнены порядок пробы, остановки и границы результата.
- В `tests/simulation.rs` проверка `workflow_answers` использует восстановленные из справки проекты и файлы, включая ответы после вопроса, ошибки и отсутствие побочных эффектов. Проверка встроенного checks сверяет успешные попытки обеих команд.

### Исправления

- В `src/simulation/answers.rs` общая подготовка диагностики для встроенных и пользовательских результатов выделена в `diagnostics`. Из `src/simulation.rs` передаётся только путь недостающего шага. Это устранило найденный при предпроверке цикл модулей.
- В `src/simulation.rs` текстовый отчёт показывает недоступный выход по материалу из проверенного плана. В `tests/simulation.rs` добавлена проба на conditions с обязательным выходом пропущенного A.

## Ревью

- Независимое ревью агентом Codex выявило недостаточную диагностику ошибки на выходе всего графа. До исправления в тексте было только `failed`. После исправления обе пробы, автора и рецензента, показали `Недоступен выход required из A.text` с кодом 1. Значение выхода gate из файла в тексте отсутствует. Других находок нет.
- При самопроверке подтверждены направление зависимостей, единый путь через `Session::execute` и отсутствие записи в хранилище. Проверка CLI использует обычный `plan`, версия артефакта создаётся только в синтетическом результате. При выдаче работы действует тот же планировщик, что и во встроенных сценариях.

## Отступления и находки

- Постановка сохранена без изменений. Известная из 040 проблема отзыва согласований при косвенной смене редакции относится к задаче 048. Правила движка в этой задаче не менялись.

## Готовность

1. **Файл управляет только ожидаемыми ответами.** `tests/simulation.rs`, проверки `requests`, `guide`, `examples` с `workflow_answers` и `scenarios`. Повтор отдельно через `cargo test --locked --offline --test simulation`. Проверены восстановленные из CLI проекты и файлы ответов, схема и подсказки, планы, ошибки CLI, остановка на format без файла и test с неполным файлом, отсутствие истории и файлов от touch. Сценарий `autopilot simulate --scenario checks --seed 42 --json` сохраняет код 0 и по одной попытке format и test.
2. **Результат зависит от фактов и редакции.** Прямые команды ниже прошли из временных каталогов с отдельным HOME и PATH без программ.
   - Для задержек (2, 5), (5, 2), (5, 5) мс порядок завершения A/B, B/A, A/B соответственно. C получает left и ok, запускается один раз. При повторе совпадает вся история. В conditions шаги A и B пропущены, лишняя запись A[0] обнаружена. Ошибки порта и failed различаются. Превышение 60 000 мс и переполнение времени дают `simulation`, код 1.
   - На графе из attempt-timeout результат за 1000 мс принят. При 1001 мс вопрос о повторе относится к отозванной попытке `1:a:1`. Нет ответа и выдачи c. На паре left и right графа report из blocked-and-resume правый вопрос открылся раньше. Ответ на Q2-preview получил left с сохранением сессии, Q1-preview остался открыт для right.
   - В report-recheck первый отказ review передан автору и в issues сверки. Автор сохраняет сессию, обе проверки получили новые. Для article.txt различаются `preview:1:article/write:1:draft` и `preview:1:article/write:2:draft`. Первый успех пропускает recheck, второй отказ исчерпывает maxRepairs=1 без экспорта.
   - После доработки Q1-preview ссылается на `1:article/write:2:article/write.draft:13`. И при отказе, и при одобрении ID ответа совпал с открытым вопросом первого прогона. Только при одобрении материал второй редакции прошёл через approve.subject на вход export. Файлы статьи и экспорта не созданы.
   - На drawings план, включая отпечаток входного файла, и ошибка при отсутствии входа совпали с plan. В изолированном реальном запуске с локальной программой-заглушкой остался открытый вопрос. Вывод events и inbox до и после симуляции совпал побайтно.

### Воспроизведение прямых проб

Из корня проекта. Код записывает JSON для каждого вызова и проверяет результат. Команда `run` выполняется только в последней временной копии drawings, где операция заменена локальной заглушкой.

```sh
cargo build --locked --offline
python3 - <<'PY'
import json, shutil, subprocess, tempfile
from pathlib import Path
from copy import deepcopy

binary = Path("target/debug/autopilot").resolve()
tmp = tempfile.TemporaryDirectory()
root = Path(tmp.name)
home = root / "home"
home.mkdir()
env = dict(HOME=str(home), PATH="/no-tools", TMPDIR=str(root))

def project(src):
    dst = root / Path(src).name
    shutil.copytree(Path(src)/"workflows", dst/"workflows")
    shutil.copy(Path(src)/"autopilot.toml", dst)
    return dst

def cli(cwd, *args, code=0):
    r = subprocess.run([binary, *args, "--json"], cwd=cwd, env=env, capture_output=True)
    assert r.returncode == code, (args, r.returncode, r.stdout[:500], r.stderr)
    return json.loads(r.stdout)

def simulate(cwd, workflow, nodes, code=0, *inputs):
    (cwd/"answers.json").write_text(json.dumps(dict(format=1, nodes=nodes)))
    r = cli(cwd, "simulate", "--workflow", workflow, "--answers", "answers.json", *inputs, code=code)
    if "data" in r:
        assert r["runId"] == "preview"
    return r.get("data") or r["error"]

def done(**outputs):
    return dict(response=dict(status="completed", message="OK", outputs=outputs))

def actions(data, node):
    return [a for r in data["history"] for a in r["actions"] if a.get("nodeId") == node]

def events(data, kind):
    return [r["event"] for r in data["history"] if r["event"]["type"] == kind]

sc = project("scenarios")
for a, b, order in [(2,5,"AB"), (5,2,"BA"), (5,5,"AB")]:
    nodes = dict(A=[dict(done(text="left"), delayMs=a)], B=[dict(done(text="ok"), delayMs=b)],
                 C=[done(report="joined")])
    p = simulate(sc, "parallel-join", nodes)
    assert p["history"] == simulate(sc, "parallel-join", nodes)["history"]
    assert [e["attemptId"] for e in events(p,"finished")] == ["1:"+k+":1" for k in order+"C"]
    join, = actions(p,"C")
    assert [join["inputs"][k]["value"] for k in ("left","right")] == ["left","ok"]
    assert p["history"][-1]["time"] == 5
    print(a, b, order, "join OK")
cond = dict(gate=[done(text="no")], C=[dict(exit=0)])
p = simulate(sc, "conditions", cond)
assert all(p["state"]["nodes"][n]["status"] == "skipped" for n in "AB")
assert "A[0]" in simulate(sc, "conditions", dict(cond,A=[done(text="x")]),2)["message"]
bad = simulate(sc, "conditions", dict(gate=[done(text=7)]), 1)
assert "outputs.text" in bad["state"]["result"]["reason"]
failed = simulate(sc, "conditions", dict(gate=[dict(response=dict(status="failed",message="STOP"))]), 1)
assert "STOP" in failed["state"]["result"]["reason"]
for nodes in [dict(gate=[dict(done(text="no"),delayMs=60001)]),
              dict(gate=[dict(done(text="no"),delayMs=1)], C=[dict(exit=0,delayMs=2**64-1)])]:
    assert simulate(sc, "conditions", nodes, 1)["code"] == "simulation"
print("conditions, failures, clock OK")

src = Path("src/simulation/agents.rs").read_text().split("pub(super) fn attempt_timeout()",1)[1]
work = root / "timeout"
(work/"workflows").mkdir(parents=True)
for key, name in [("project","autopilot.toml"), ("graph","workflows/work.toml")]:
    body = src.split('let '+key+' = r#"',1)[1].split('"#;',1)[0]
    (work/name).write_text(body)
for delay in [1000,1001]:
    nodes = {k:[dict(exit=0,delayMs=v)] for k,v in zip("abcd",[delay,1500,10,999])}
    p = simulate(work, "work", nodes, 0 if delay == 1000 else 3)
    if delay == 1000:
        assert p["state"]["nodes"]["a"]["status"] == "succeeded"
    else:
        q, = p["state"]["requests"].values()
        assert q["retry"] and q["attemptId"] == events(p,"attempt_timeout")[0]["attemptId"] == "1:a:1"
        assert p["waitingFor"] is None and not actions(p,"c") and not events(p,"answer")
    print(delay, p["state"]["result"]["status"])

art = project("examples/article")
blocked = dict(response=dict(status="blocked",message="Какие данные?"))
both = dict(left=[dict(blocked,delayMs=5)], right=[blocked])
first = simulate(art, "report", both, 3)
assert len(first["state"]["requests"]) == 2
both["left"] += [dict(answer=dict(text="Б")), done(notes="История")]
p = simulate(art, "report", both, 3)
q, = p["state"]["requests"].values()
assert q["nodeId"] == "right"
e, = events(p,"answer")
assert first["state"]["requests"][e["requestId"]]["nodeId"] == "left"
retry = actions(p,"left")[1]
assert retry["turn"]["answer"] == "Б" and retry["session"] == first["state"]["requests"][e["requestId"]]["session"]
print("two questions OK", e)

sample = cli(art,"get","simulate")["data"]["examples"]["report-recheck"]["nodes"]
def article(nodes, code):
    p = simulate(art, "report-recheck", nodes, code)
    assert not (art/"article.txt").exists() and not (art/"report.md").exists()
    if code:
        assert not actions(p,"export")
    return p

opened = article(dict(sample,approve=[]), 3)
q, = opened["state"]["requests"].values()
draft = opened["state"]["nodes"]["article"]["outputs"]["draft"]
assert q["inputs"]["subject"] == draft and q["subject"] == "approve article/write.draft"
assert q["revision"] == f'{draft["attemptId"]}:{draft["source"]}:{draft["version"]}'
refused = article(dict(sample,approve=[dict(answer="reject")]), 3)
assert not refused["state"]["requests"] and not events(refused,"resume")
ok = article(sample, 0)
assert events(ok,"answer")[0]["requestId"] == events(refused,"answer")[0]["requestId"] == q["requestId"]
assert actions(ok,"export")[0]["inputs"]["document"] == ok["state"]["nodes"]["approve"]["outputs"]["subject"] == draft
repair = actions(ok,"article/write")[1]["turn"]
old = repair["previousOutputs"]["draft"]
assert old["value"] == draft["value"] and old["artifact"] != draft["artifact"]
assert actions(ok,"recheck")[0]["inputs"]["issues"]["value"] == repair["repair"]
assert [x["nodeId"] for x in repair["repair"]] == ["review"]
sessions = {e["attemptId"]:e["diagnostics"]["session"] for e in events(ok,"finished")}
for k in ["facts","review","article/write"]:
    assert len(actions(ok,k)) == 2
    assert (sessions["1:"+k+":1"] == sessions["1:"+k+":2"]) == (k=="article/write")
print(q["requestId"], q["revision"], old["artifact"], draft["artifact"])
quick = deepcopy(sample)
for k in ["article/write","facts","review"]:
    quick[k] = quick[k][-1:]
del quick["recheck"]
assert article(quick,0)["state"]["nodes"]["recheck"]["status"] == "skipped"
exhausted = deepcopy(sample)
exhausted["review"][1] = exhausted["review"][0]
assert "maxRepairs=1 exhausted" in article(exhausted,1)["state"]["result"]["reason"]
assert not list(home.iterdir())
print("approval, rejection, skip and repair budget OK")

draw = project("examples/drawings")
cfg = draw/"autopilot.toml"
argv = ["/bin/sh","-c","/bin/cat >/dev/null && echo '{\"status\":\"blocked\",\"message\":\"Q?\"}'"]
cfg.write_text(cfg.read_text().replace('["./bin/inventory"]',json.dumps(argv)))
args = ["--input","drawing=input.svg","--input","name=input.svg"]
nodes = dict(inventory=[done(report="missing.json")])
assert simulate(draw,"drawings",nodes,2,*args) == cli(draw,"plan","--workflow","drawings",*args,code=2)["error"]
(draw/"input.svg").write_text("data")
run = cli(draw,"run","--workflow","drawings",*args,code=3)["runId"]
def snapshot():
    return [subprocess.check_output([binary,cmd,"--run",run,"--json"],cwd=draw,env=env)
            for cmd in ["events","inbox"]]
before = snapshot()
d = simulate(draw,"drawings",nodes,0,*args)
assert d["plan"] == cli(draw,"plan","--workflow","drawings",*args)["data"]
assert d["plan"]["inputArtifacts"]["drawing"] and not (draw/"missing.json").exists()
assert snapshot() == before
print("inputs and real run isolation OK")
tmp.cleanup()
PY
```

## Общая проверка проекта

`./tools/check` завершилась с кодом 0. Форматирование, проверка типов, Clippy и архитектура прошли (101 модуль). Integration OK (дочерние процессы, восстановление SQLite, Git worktree). Simulation OK (63 сценария, seed 0–11 и 42–45). Предупреждение Git о LF → CRLF для 010-label.md относится к временному проекту из `tests/specs.py`.

Оба критерия подтверждены. В `ownerCriteria` нет проверок владельца. Обычная сдача завершена 2026-12-23.
