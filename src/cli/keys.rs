// The short labels also drive the footer. The expanded table is checked
// against the guide and used in both help and the interactive display.
#[derive(Clone, Copy)]
pub(super) struct Key(pub &'static str, pub &'static str, pub &'static str);

impl Key {
    pub fn hint(self) -> (&'static str, &'static str) {
        (self.0, self.1)
    }
}
pub(super) const SELECT: Key = Key(
    "↑↓",
    "Выбор",
    "↑ ↓ или j k выбирают задачу или шаг, на странице прокручивают текст",
);
pub(super) const TABS: Key = Key("←→", "Вкладки", "Перейти на соседнюю вкладку по кругу");
pub(super) const OPEN: Key = Key("Enter", "Граф задачи", "Открыть граф выбранной задачи");
pub(super) const SESSION: Key = Key("Enter", "Сессия", "Открыть сессию шага для чтения");
pub(super) const TOOLS: Key = Key(
    "Enter",
    "Развернуть",
    "В сессии агента переключить сводку и подробный журнал",
);
pub(super) const GROUP: Key = Key("Enter", "Группа", "Свернуть или раскрыть группу");
pub(super) const PLAN_DETAILS: Key = Key(
    "Enter",
    "Подробнее",
    "В плане показать или скрыть параметры, входы и связи шагов",
);
pub(super) const PREVIOUS: Key = Key(
    "[ ]",
    "Попытка",
    "Выбрать предыдущую или следующую попытку. Прокрутка вверх приостанавливает слежение",
);
pub(super) const FOLLOW: Key = Key(
    "G",
    "Слежение",
    "К концу ленты последнего процесса или операции",
);
pub(super) const GRAPH: Key = Key("g", "Граф", "Открыть граф и следить за активным шагом");
pub(super) const DETAILS: Key = Key("d", "Детали", "Открыть детали шага");
pub(super) const RETRY: Key = Key(
    "R",
    "Повторить",
    "На графе открыть вопрос шага или повтор агента. Enter подтверждает, Esc отменяет",
);
pub(super) const QUESTION: Key = Key("?", "Следующий", "Открыть следующий вопрос");
pub(super) const BACK: Key = Key("Esc", "Назад", "Вернуться или отменить ввод");
pub(super) const HELP: Key = Key("h", "Помощь", "Открыть справку");
pub(super) const CONFIRM: Key = Key(
    "y",
    "Подтвердить",
    "Записать добавление после предпросмотра",
);
pub(super) const SUBMIT: Key = Key("Enter", "Отправить", "Передать введённую команду или ответ");
pub(super) const COMMAND: Key = Key(
    ":",
    "Команда",
    "Ввести команду. Enter отправляет, Esc отменяет",
);
pub(super) const APPROVE: Key = Key(
    "a",
    "Одобрить",
    "Подготовить одобрение. Сверьте версию до Enter",
);
pub(super) const REJECT: Key = Key(
    "r",
    "Отклонить",
    "Подготовить отказ. Сверьте версию до Enter",
);
pub(super) const REPLY: Key = Key(
    "t",
    "Ответить",
    "Ввести ответ. Для файла используйте :answer ID --file ПУТЬ",
);
pub(super) const PAUSE: Key = Key("p", "Пауза", "Пауза или продолжение выдачи новых шагов");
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
    SELECT,
    TABS,
    Key("o", "Сводка", "Очередь задач или сводка прямого запуска"),
    OPEN,
    GROUP,
    SESSION,
    TOOLS,
    PREVIOUS,
    FOLLOW,
    GRAPH,
    Key("f", "План", "Полный план"),
    PLAN_DETAILS,
    DETAILS,
    QUESTION,
    BACK,
    HELP,
];
pub(super) const CONTROL: &[Key] = &[RETRY, COMMAND, SUBMIT, APPROVE, REJECT, REPLY, PAUSE];
pub(super) const QUEUE: &[Key] = &[
    CONFIRM,
    Key(
        ":add 010",
        "Добавить",
        "Предпросмотр добавления. y записывает, возможна немедленная выдача",
    ),
    Key(
        ":move J2 --first",
        "Поднять",
        "Повысить приоритет подготовки",
    ),
    Key(":remove J2", "Снять", "Снять задачу без потребителей"),
];
pub(super) const DRIVER: &[Key] = &[STOP, DETACH];
pub(super) const WATCH: &[Key] = &[CLOSE];

pub(super) fn table() -> String {
    let mut rows = Vec::new();
    for (mode, bindings) in [
        ("Просмотр", VIEW),
        ("Управление из проекта", CONTROL),
        ("Очередь", QUEUE),
        ("Ведущий", DRIVER),
        ("Наблюдатель", WATCH),
    ] {
        for k in bindings {
            rows.push(format!("| {mode} | `{}` | {} |", k.0, k.2));
        }
    }
    rows.join("\n")
}
