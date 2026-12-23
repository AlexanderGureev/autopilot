use std::fmt::Write;

use serde_json::{Value, json};

struct Example {
    name: &'static str,
    directory: &'static str,
    purpose: &'static str,
    preview: &'static str,
    instructions: &'static str,
    files: &'static [(&'static str, &'static str)],
}

macro_rules! example {
    ($name:literal, $dir:literal, $purpose:literal, $preview:literal, $instructions:literal, $($file:literal),+ $(,)?) => {
        Example {
            name: $name,
            directory: $dir,
            purpose: $purpose,
            preview: $preview,
            instructions: $instructions,
            files: &[$(($file, include_str!(concat!("../../", $dir, "/", $file)))),+],
        }
    };
}

const EXAMPLES: &[Example] = &[
    example!(
        "checks",
        "examples/checks",
        "Две команды по порядку без Git и моделей",
        "ap plan --workflow checks",
        "В пустой папке создайте каталог workflows и сохраните оба TOML. Проверьте план. Для запуска нужен /bin/echo. По поручению выполните ap run --workflow checks и проверьте ap status --workflow checks.",
        "autopilot.toml",
        "workflows/checks.toml",
    ),
    example!(
        "developer",
        "examples/developer",
        "Один граф для ручного prompt и текстов, ревью и сдача по спеке",
        "ap add --workflow developer --input prompt=Manual --dry-run",
        r#"Нужны Git с настроенными user.name и user.email, /bin/sh, /usr/bin/cmp, /usr/bin/env и Python 3. Сохраните файлы с их путями в пустой папке.
  chmod +x bin/check bin/describe bin/review
  git init -b main
  git add .
  git commit -m Example
  ap add --workflow developer --input prompt=Manual
  ap add --source prompts label.txt
  ap plan
  ap run
  ap inspect J1 --json
  ap inspect J2 --json
В result.outputs.title.value ожидаются Manual и Prepare a label. Пустой prompt отклоняется, проверьте ap get workflows developer. Для доставки скриптом без агента в отдельной папке пройдите ap get examples generate.
Дальше только по поручению с настроенным Codex CLI, каждый опыт начинайте на исходной ветке без применения результата предыдущего.
  ap add --workflow develop --input 'prompt=Create label.txt with one line Ready and LF'
  ap run
В reviewed тот же автор и доставка с отдельной проверкой перед verify. Попросите сначала черновик. Проверка возвращает замечание, затем принимает Ready после одной доработки.
  ap add --workflow reviewed --input 'prompt=First write Draft and LF to label.txt. On repair follow the reviewer.'
  ap plan --graph
  ap run
  ap inspect J1/review
Для implement проверьте перенос неизменённой постановки и лога completed в spec/archive. Вопрос касается пункта 1 и конкретной версии.
  ap add --source tasks 010
  ap run
  ap inbox
  ap show Q
После проверки выберите ap answer Q --approve или --reject, заменив Q идентификатором. При необходимости выполните ap resume. ap status покажет SHA. До clean сохраните нужные коммиты по инструкции generate."#,
        "autopilot.toml",
        "bin/check",
        "bin/describe",
        "bin/review",
        "prompts/label.txt",
        "spec/actual/010-label.md",
        "workflows/developer.toml",
        "workflows/reviewed.toml",
    ),
    example!(
        "research",
        "examples/research",
        "Два анализа одного документа, согласование версии и экспорт без Git",
        "ap add monday.txt --dry-run",
        r#"Для просмотра сохраните два TOML с их путями. Откройте ap get workflows research --json, затем по data.nodes.words запросите ap get operations words@1 --json.
  ap plan --workflow research --input text=Notes
  ap simulate --workflow research --input text=Notes --json
Симуляция ждёт ответ программы с кодом 3. При опечатке words.coutn смотрите error.diagnostic в plan --json, верните words.count и повторите план.
Для выполнения по поручению нужны /usr/bin/env и Python 3. Сохраните также bin и inbox.
  chmod +x bin/analyse
  ap available
  ap add monday.txt --dry-run
  ap add monday.txt
  ap plan --graph
  ap run
  ap inbox
  ap show Q
Q — requestId из inbox. Независимые words и lines читают один текст. combine ждёт оба числа. Сверьте редакцию отчёта с владельцем. Ожидаются Words: 6 и Lines: 2. Отказ через ap answer Q --reject удержит экспорт. Для пересмотра выполните ap resume и заново проверьте вопрос.
  ap answer Q --approve
  ap resume
  ap inspect J1
Скопируйте файл report по пути из inspect до clean. Экспорт читает только approve.subject. Повторите с tuesday.txt в новой очереди, ожидаются 3 слова и 1 строка. Для пустого файла add отклонит вход, исправьте текст и повторите предпросмотр."#,
        "autopilot.toml",
        "bin/analyse",
        "inbox/monday.txt",
        "inbox/tuesday.txt",
        "workflows/research.toml",
    ),
    example!(
        "drawings",
        "examples/drawings",
        "Реестр SVG и PDF с отдельными отчётами без Git",
        "ap add plan.svg --dry-run",
        r#"Нужны /usr/bin/env, Python 3 и cp. Сохраните файлы с их путями в пустой папке.
  chmod +x bin/inventory
  ap available
  ap add plan.svg
  ap add plan.pdf
  ap add section.pdf --after J1
  ap plan
  ap run
  ap inspect J1
  ap inspect J2
  ap inspect J3/inventory
В J1 и J2 программа пишет одно имя report.json в разные рабочие папки. Файлы содержат имя, тип, размер в байтах и SHA-256 оригинала. Сохраните каждый до clean через cp ПУТЬ ИЗБРАННОЕ_ИМЯ, например plan-svg.json и plan-pdf.json. Откройте копии текстовым редактором. --after задаёт порядок без передачи результата.
J3 отклонит повреждённый section.pdf даже при exit 0. Скрипт проверяет расширение и начальную и конечную метки. Полная валидация PDF и анализ чертежа не выполняются.
  ap stop --run ID
  ap status --run ID
  cp repair/section.pdf inbox/section.pdf
  ap add section.pdf --replace --dry-run
  ap add section.pdf --replace
  ap inbox --run ID
  ap show Q --run ID
Подставьте runId и requestId. Убедитесь, что исполнитель остановлен, проверьте последствия и прежнюю ревизию. При неизвестном исходе сначала нужна сверка. Для отзыва replace-assignment с согласия владельца выполните
  ap answer Q --run ID --approve
  ap add section.pdf --replace
  ap plan
  ap resume --run ID
  ap inspect J3 --run ID
Поколение J3 изменится, процесс и зависимость от J1 сохранятся. Скопируйте третий отчёт. Разрешение на повтор прежнего действия — другой вопрос. Вызов resume до записи замены отменит отзыв."#,
        "autopilot.toml",
        "bin/inventory",
        "inbox/plan.pdf",
        "inbox/plan.svg",
        "inbox/section.pdf",
        "repair/section.pdf",
        "workflows/drawings.toml",
    ),
    example!(
        "documents",
        "examples/documents",
        "Файлы из inbox и сохраняемый выход document без Git и моделей",
        "ap add --all --dry-run",
        "Сохраните файлы с их путями. Нужен /usr/bin/perl с JSON::PP и File::Copy. Проверьте ap available и предпросмотр, затем выполните ap add --all и ap run. Путь к принятому файлу и его SHA-256 покажет ap inspect J1. Скопируйте результат до clean.",
        "autopilot.toml",
        "workflows/copy.toml",
        "inbox/sample.txt",
    ),
    example!(
        "report",
        "examples/article",
        "Два исследования, вложенный автор, проверка и экспорт статьи",
        "ap plan --workflow report",
        r#"Сохраните все файлы в отдельной папке с каталогами workflows и bin. Даже для ap get operations нужен workflows/submission.toml из этого примера. План доступен без Git и моделей. В той же папке есть процесс article с одним автором без двух исследований.
Для запуска нужны настроенные CLI codex и claude, /usr/bin/perl с JSON::PP и Fcntl. Проверьте скрипт и настройте окружение в этой папке
  chmod +x bin/export-report
  export PATH="$PWD/bin:$PATH"
По поручению выполните ap run --workflow report. Ветви left и right передают notes вложенному автору. facts и review проверяют одну редакцию article/write.draft. После обеих проверок автор получает все замечания и предыдущий результат. Допускается один возврат. Новую редакцию оба рецензента проверяют независимо, без предыдущих сессий.
При двух положительных вердиктах проверьте ap inbox и ap show Q. Только согласие владельца на эту редакцию открывает выход approve.subject для экспорта. Передайте решение через ap answer и при needsResume продолжите через ap resume. При отказе в approval запуск остаётся в attention без экспорта. Для пересмотра потребуется resume. Скрипт создаёт report.md и отказывается перезаписывать его.
Сравните с ap plan --workflow report-recheck. Копия добавляет проверку recheck перед approve. После доработки она получит отказы review и facts через inputs.issues. Если отказов нет, when.nonEmpty пропустит вызов без вердикта и выходов. Новая сессия ограничивает переданный контекст. Доверенная программа сохраняет доступ к файлам."#,
        "autopilot.toml",
        "workflows/article.toml",
        "workflows/report-recheck.toml",
        "workflows/report.toml",
        "workflows/submission.toml",
        "bin/export-report",
    ),
    example!(
        "generate",
        "examples/generate",
        "Проверенный коммит запуска без моделей и навыков",
        "ap add --workflow generate --dry-run",
        r#"Нужны Git с настроенными user.name и user.email, /bin/sh и /usr/bin/cmp. В отдельной папке сохраните файлы с их путями.
  chmod +x tools/check tools/generate
  git init -b main
  git add .
  git commit -m Example
  ap add --workflow generate
  ap plan
  ap run
  ap status
  ap inspect J1
Ожидается новый result.txt со строкой Generated by the project. Если проверка отклонит текст, откройте ap inspect J1/ship/verify и проверьте права скриптов. В status сравните A с результатом, в inspect — вклад задания. Выполните показанную команду diff в каталоге проекта.
Второй вариант раскрывает git-delivery в явные шаги и добавляет approval. Сохраните первую версию отдельной веткой до clean. Вместо SHA используйте полный resultSha.
  git branch saved SHA
  ap add --workflow review
  ap plan --graph
  ap run
  ap inbox
  ap show Q
Сверьте baseSha, candidateSha и статистику. Владелец выбирает ap answer Q --approve или --reject. Подставьте requestId из inbox. При необходимости выполните ap resume. После принятия возьмите новый SHA из ap status.
  git branch --show-current
  git rev-parse HEAD
  git status --short
Только для чистой выбранной ветки после сверки выполните git merge --ff-only SHA. При расхождении сохраните коммит отдельной веткой и проверьте совмещение отдельно."#,
        "autopilot.toml",
        "workflows/generate.toml",
        "workflows/review.toml",
        "tools/check",
        "tools/generate",
    ),
    example!(
        "implement",
        "examples/implement",
        "Разработка по спеке со встроенным процессом implement",
        "ap add СПЕКА --workflow implement --dry-run",
        r#"В пустой папке с jq сохраните чистый TOML
  ap get examples implement --json | jq -erj '.data.files["autopilot.toml"]' > autopilot.toml
Работайте в корне Git на локальной ветке. По поручению зафиксируйте готовую спеку в spec/actual. Замените СПЕКА на ID из ap available. Предпросмотр обходится без агента. До добавления замените verify на команду полной проверки проекта. Для запуска нужен Codex CLI. Навыки необязательны. Задание автора и правила проекта определяете вы. Пример проверки качества — ap get examples page. Коммит остаётся в результате запуска. См. ap get add."#,
        "autopilot.toml",
    ),
    example!(
        "publish",
        "examples/specs",
        "Внешняя сдача спеки через программу и вложенный git-delivery без модели",
        "ap add 010 --dry-run",
        "Сохраните все файлы в отдельном проекте Git. Нужны /usr/bin/perl с JSON::PP и /usr/bin/grep. Зафиксируйте их по поручению владельца. Для чтения в рабочем дереве проверьте ap add 010 --workflow read --dry-run. Для поставки выполните ap add 010 и ap plan, по поручению запустите ap run. После переноса bin/label находит оригинал в archive по полному ID и имени из inputs.spec. Откройте ap inbox и ap show Q. Критерий 2 требует решения владельца по показанной паре коммитов. Передайте это решение через ap answer и продолжите через ap resume.",
        "autopilot.toml",
        "workflows/publish.toml",
        "workflows/read.toml",
        "bin/label",
        "spec/actual/010-label.md",
    ),
    example!(
        "page",
        "examples/page",
        "Разработка без навыков с локальной проверкой языка index.html",
        "ap add 010 --workflow page --dry-run",
        r#"Сохраните все четыре файла из data.files в корне пустого Git с их путями. Нужны Git на локальной ветке, /usr/bin/perl с JSON::PP и Cwd, /bin/test и для запуска доверенный codex в PATH. Скрипт запускается через Perl, chmod не нужен.
По поручению зафиксируйте файлы в Git. Сверьте ap available и предпросмотр. Для записи и проверки плана выполните ap add 010 --workflow page и ap plan. По отдельному поручению начните ap run. Проверка language читает копию snapshot.tree. После accepted = false автору доступна одна доработка. Только true открывает verify. Команда verify также проверит кандидата. Решение approve принимает владелец по паре SHA через ap inbox, ap show и ap answer. При needsResume выполните ap resume."#,
        "autopilot.toml",
        "workflows/page.toml",
        "bin/check-page",
        "spec/actual/010-page.md",
    ),
    example!(
        "implement-heavy",
        "examples/development",
        "Разработка с двумя дополнительными рецензиями и аудитом",
        "ap add 009a 010 --workflow implement-heavy --dry-run",
        "Для предпросмотра сохраните файлы на отдельной локальной ветке Git, по поручению зафиксируйте их и проверьте обе спеки через ap available. Модели для этого не нужны. Рецензенты проверяют snapshot.tree, один общий возврат предшествует git.verify. Аудит читает candidate.commit. git.deliver закрепляет результат в журнале. Для согласования добавьте approval по примеру page. До добавления настройте Codex CLI, Claude Code и команды проекта prepare (npm ci) и verify (vp run verify). Эти команды требуют своего проекта и зависимостей, замените их подходящими для вашего репозитория. См. ap get add.",
        "autopilot.toml",
        "workflows/implement-heavy.toml",
        "workflows/audit.toml",
        "workflows/report.toml",
        "modules.txt",
        "spec/actual/009a-equipment.md",
        "spec/actual/010-inventory.md",
    ),
    example!(
        "conditions",
        "scenarios",
        "Условие when, защищённое чтение выхода и порядок after",
        "ap plan --workflow conditions",
        "Сохраните файлы в отдельной папке. Для плана достаточно TOML. Для запуска нужны программы probe и join-findings с протоколом external (ap get run --json), а также check-project в PATH. Они не поставляются. Условие на gate.text защищает и A, и чтение A.text в B. Узел C ждёт B через after без передачи данных.",
        "autopilot.toml",
        "workflows/conditions.toml",
        "workflows/review.toml",
        "workflows/pair.toml",
    ),
];

pub(super) fn examples(name: Option<&str>, machine: bool) -> Result<Value, String> {
    let mut text = String::new();
    let Some(name) = name else {
        if machine {
            return Ok(EXAMPLES.iter().map(|e| json!(e.name)).collect());
        }

        for e in EXAMPLES {
            writeln!(text, "{}  ·  {}  ·  {}", e.name, e.purpose, e.directory).unwrap();
        }
        write!(text, "Карточка → ap get examples {}", EXAMPLES[0].name).unwrap();
        return Ok(json!(text));
    };

    if name == "article" {
        return Err("article — отдельный процесс из examples/article. Для двух исследований и вложенного автора откройте ap get examples report".into());
    }
    let e = EXAMPLES
        .iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("Неизвестный пример {name:?}. Откройте ap get examples"))?;

    if machine {
        let files: Value = e
            .files
            .iter()
            .map(|(path, body)| (*path, json!(body)))
            .collect();
        return Ok(
            json!({"name":name,"directory":e.directory,"purpose":e.purpose,
            "preview":e.preview,"instructions":e.instructions,"files":files}),
        );
    }

    writeln!(
        text,
        "{name}  ·  {}  ·  {}\n{}",
        e.purpose, e.directory, e.instructions
    )
    .unwrap();
    writeln!(text, "Предпросмотр  {}", e.preview).unwrap();
    for (path, content) in e.files {
        writeln!(text, "\n--- Файл {path} ---").unwrap();
        text.push_str(content);
        if !content.ends_with('\n') {
            text.push('\n');
        }
        writeln!(text, "--- Конец {path} ---").unwrap();
    }
    Ok(json!(text))
}
