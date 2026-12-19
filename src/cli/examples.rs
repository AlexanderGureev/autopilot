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
        r#"Сохраните все файлы в отдельной папке с каталогами workflows и bin. Даже для ap get operations нужен workflows/submission.toml из этого примера. План доступен без Git и моделей. В поставке рядом есть другой процесс article с одним автором без двух исследований.
Для запуска нужны настроенные CLI codex и claude, /usr/bin/perl с JSON::PP и Fcntl. Проверьте скрипт и настройте окружение в этой папке
  chmod +x bin/export-report
  export PATH="$PWD/bin:$PATH"
По поручению выполните ap run --workflow report. Ветви left и right передают notes вложенному автору. facts и review проверяют одну редакцию article/write.draft. После обеих проверок автор получает все замечания и предыдущий результат. Допускается один возврат. Новую редакцию оба рецензента проверяют независимо, без предыдущих сессий.
При двух положительных вердиктах проверьте ap inbox и ap show Q. Только согласие владельца на эту редакцию открывает выход approve.subject для экспорта. Передайте решение через ap answer и при needsResume продолжите через ap resume. При отказе в approval запуск остаётся в attention без экспорта. Для пересмотра потребуется resume. Скрипт создаёт report.md и отказывается перезаписывать его."#,
        "autopilot.toml",
        "workflows/report.toml",
        "workflows/submission.toml",
        "bin/export-report",
    ),
    example!(
        "generate",
        "examples/generate",
        "Проверенный коммит запуска без моделей и навыков",
        "ap add --workflow generate --dry-run",
        r#"Сохраните файлы в пустом репозитории Git. Выполните chmod +x tools/check tools/generate и зафиксируйте файлы. Для создания результата выполните ap add --workflow generate, ap plan и ap run. Вариант review вместо generate запрашивает решение по кандидату. Проверьте ap inbox и ap show Q, передайте решение через ap answer Q и при необходимости ap resume.
В ap status видны SHA и git diff. До clean сохраните результат через git branch ИМЯ ИТОГОВЫЙ_SHA. Для просмотра используйте git switch --detach ИТОГОВЫЙ_SHA. Вернитесь на свою ветку, проверьте git status и HEAD. На чистой ветке примените git merge --ff-only ИТОГОВЫЙ_SHA. При расхождении историй объедините и проверьте новую версию самостоятельно."#,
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
