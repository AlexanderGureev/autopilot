// The short labels also drive the footer. The expanded table is checked
// against the guide and used in both help and the interactive display.
#[derive(Clone, Copy)]
pub(super) struct Key(pub &'static str, pub &'static str, pub &'static str);

pub(super) const SELECT: Key = Key("↑↓", "Выбор", "Выбрать задачу или шаг, прокрутить текст");
pub(super) const OPEN: Key = Key(
    "Enter",
    "Открыть",
    "Открыть граф задачи, затем сессию шага. На группе — свернуть или раскрыть. Также →",
);
pub(super) const BACK: Key = Key(
    "Esc",
    "Назад",
    "Вернуться на уровень выше, отменить ввод. Также ←",
);
pub(super) const LOCATE: Key = Key("g", "Сейчас", "Перейти к активному шагу и следить за ним");
pub(super) const QUESTION: Key = Key("?", "Ответить", "Открыть вопрос, повторно — следующий");
pub(super) const TOOLS: Key = Key(
    "Enter",
    "Подробно",
    "В сессии агента показать или скрыть отдельные вызовы",
);
pub(super) const PREVIOUS: Key = Key("[ ]", "Попытка", "В сессии выбрать соседнюю попытку");
pub(super) const FOLLOW: Key = Key(
    "G",
    "В конец",
    "В сессии вернуться к концу последней попытки",
);
pub(super) const HELP: Key = Key("h", "Помощь", "Открыть справку");
pub(super) const REPLY: Key = Key(
    "Enter",
    "Ответить",
    "На вопросе ввести ответ и отправить его",
);
pub(super) const APPROVE: Key = Key(
    "a",
    "Одобрить",
    "Одобрить показанную версию. Enter подтверждает",
);
pub(super) const REJECT: Key = Key(
    "r",
    "Отклонить",
    "Отклонить показанную версию. Enter подтверждает",
);
pub(super) const PAUSE: Key = Key(
    "p",
    "Пауза",
    "Приостановить или продолжить выдачу новых шагов",
);
pub(super) const RETRY: Key = Key(
    "R",
    "Повторить",
    "На графе повторить упавшего агента. Enter подтверждает",
);
pub(super) const COMMAND: Key = Key(":", "Команда", "Ввести команду очереди или ответ из файла");
pub(super) const CONFIRM: Key = Key(
    "y",
    "Подтвердить",
    "Записать добавление после предпросмотра",
);
pub(super) const SUBMIT: Key = Key("Enter", "Отправить", "");
pub(super) const STOP: Key = Key("Ctrl+C", "Стоп", "Остановить с возможностью resume");
pub(super) const DETACH: Key = Key(
    "q",
    "В фон",
    "Продолжить в фоне и освободить терминал. Вернуться к просмотру через ap watch",
);
pub(super) const CLOSE: Key = Key(
    "q",
    "Выход",
    "Закрыть просмотр. Ctrl+C у наблюдателя также оставляет работу активной",
);

pub(super) const VIEW: &[Key] = &[
    SELECT, OPEN, BACK, LOCATE, QUESTION, TOOLS, PREVIOUS, FOLLOW, HELP,
];
pub(super) const CONTROL: &[Key] = &[REPLY, APPROVE, REJECT, PAUSE, RETRY, COMMAND];
pub(super) const QUEUE: &[Key] = &[
    Key(
        ":add 010",
        "Добавить",
        "Предпросмотр добавления, возможна немедленная выдача",
    ),
    CONFIRM,
    Key(
        ":move J2 --first",
        "Поднять",
        "Повысить приоритет подготовки",
    ),
    Key(":remove J2", "Снять", "Снять задачу без потребителей"),
    Key(
        ":answer ID --file ПУТЬ",
        "Ответить",
        "Ответить на открытый вопрос из файла",
    ),
];
pub(super) const DRIVER: &[Key] = &[STOP, DETACH];
pub(super) const WATCH: &[Key] = &[CLOSE];

pub(super) fn table() -> String {
    let mut rows = Vec::new();
    for (mode, bindings) in [
        ("Просмотр", VIEW),
        ("Управление из проекта", CONTROL),
        ("Команды", QUEUE),
        ("Ведущий", DRIVER),
        ("Наблюдатель", WATCH),
    ] {
        for k in bindings {
            rows.push(format!("| {mode} | `{}` | {} |", k.0, k.2));
        }
    }
    rows.join("\n")
}
