# 027. Комплект публичной альфы: лог

2026-12-19

Состояние — выполнена

## Что сделано

### Исходное состояние

- HEAD `ae23859df238f444cb0dcffe353d9d0c1b6b8a88`, macOS arm64. Изменений, новых файлов и правок индекса нет. Исходники и ведомость до изменений сохранены в `/Users/alexga/work/ap-027-q1n7LKPG/before.tar` и `start.sha256`. Сверены закрытие 026, проверка архитектуры в `tools/check` и подтверждения поставки. Для опыта 5 → 6 → 5 сохранилась сборка 8a1e717 из 017 с исходным SHA-256.

### Этап 1. Границы публичной альфы

- `AGENTS.md`, `README.md`, `docs/index.html`, `docs/guide.md`, `skills/autopilot/SKILL.md`, `src/cli.rs` (Args), `src/cli/guide.txt` (get) и `src/cli/help.rs` (update) согласованы по поддержке, обмену, доверию и границам локальной работы. Переход с git.autoMerge сверен с `examples/generate/workflows/review.toml`, правила очереди с 020–022 и карточками generate, developer, research и drawings. Порядок сравнения H → B и A → resultSha, сохранения и ручного fast-forward сохранён по 024.

### Этап 2. Форматы и обратимый переход

- `docs/guide.md` содержит таблицу форматов 2/1/2/1/6/1 и действия с проектом, внешними программами, документами и состоянием. Сверено с compiler, PLAN_VERSION, JSON_VERSION, protocol, FORMAT, specs::parse, 020 §4.2 и 023 §§1–2.
- `src/storage.rs` (check_format) называет путь БД. `src/installation.rs` (install) при первой установке создаёт ссылку только на свободном месте, при обновлении отклоняет тот же номер с другим SHA-256. Сохранены блокировка публикации, порядок версий и закрепление.
- `tests/update.py` (native) проверяет реальный чужой файл и побайтовую сохранность установки и SQLite при ошибках. Воспроизведено на исходной debug-сборке с Releases в пустом HOME. До исправления скрипт заменил обычный файл без БД с кодом 0, update на другом бинарнике с тем же номером вернул changed=false. После исправления `python3 -I tests/update.py target/debug/autopilot macos-arm64` — Update OK.
- Внешний `rollback.py` в каталоге доказательств 027 использует Releases, сохранённую сборку 017 и открытый Git-запуск. Протокол итогового архива приведён ниже. Две сборки 6 проверяет отдельно `tests/pinned.py`.

### Этап 3. Чистая локальная подготовка

- `docs/guide.md` (Локальная подготовка альфы) задаёт точную копию входов, отдельный каталог результатов, подготовку зависимостей и штатные команды без создания тега. Список включает права и SHA-256 и не зависит от записей лога.

### Этап 4. Состав

- В `src/cli/examples.rs` карточка report теперь включает и соседний workflows/article.toml. До правки один из 52 файлов examples был только в архиве. В `tests/examples.py` (unpack) для установленной сборки сверяются байты и права карточек с исходниками и архивом и полный состав examples. `tools/check-install` проверяет также лицензию, Cargo.lock, навык, документацию и статус CLI. Внешняя ведомость и повторное чтение сумм описаны в руководстве.

### Этап 5. Проверки до публикации

- `tests/examples.py` использует существующие проекты и заглушку Codex. Только реальные процессы видят биты исполнения архива, содержимое установленной сборки, Git-индекс и коллизии путей при экспорте. Полный Integration на debug и короткие developer, specs, research, drawings в `tools/check-install` работают с изолированным HOME и Git.
- `.github/workflows/release.yml`, `tools/check-install`, `tools/release-assets` (candidate) связывают архивы и общий установщик с ревизией и тегом вне dist. После stamp проверяется также Cargo.lock. Публикация сверяет первоначальный artifact ID и его содержимое, при повторе остаются прежние файлы. В `docs/guide.md` перечислены обязательные нативные проверки и граница короткого прогона.
- `tests/release.py` (prepare) на локальном gh проверяет отказ при пропуске подтверждения, смене SHA, тега или байтов без изменения версии. Сохранены проверки конфликтов и повторов, смены каналов, тегов и Latest.

### Исправления

- `src/installation.rs` (prepare, save, pin и install) разделяет вычисление SHA-256 и размещение проверенной сборки. Проверка назначения и смена ссылки проходят под одной блокировкой публикации. В `tests/update.py` добавлена сверка состава versions.
- В `tools/check-install` и `tests/examples.py` для маршрутов передаётся HOME управляемой установки. Проекты, каталоги заглушек и копии отчётов у каждого примера свои. Режим ручного сравнения с архивом сохраняет полный набор проверок в изоляции.

## Ревью

Независимый рецензент review_027 сверил изменения от HEAD, правила 020–024, границы зависимостей, владение, состав и публикацию. Переусложнений и новых зависимостей простого запуска не обнаружил.

1. При отказе из-за занятого пути или несовпадения SHA-256 одноимённой версии сохранялась новая сборка в versions. В пробах рецензента получен лишний бинарник в обоих случаях. Исправлено. Подтверждена регрессия на новом утверждении tests/update.py, затем `python3 -I tests/update.py target/debug/autopilot macos-arm64` завершился с Update OK.
2. Маршруты вызывали путь установки с другим HOME и продолжали на новой локальной копии. Рецензент подтвердил, что при отсутствующем owner проверка маршрутов ошибочно проходила. Исправлено. `python3 -I "$W/owner.py"` в тестовой установке с убранным owner теперь даёт отказ build уже при чтении карточек. После возврата owner карточки доступны.

## Отступления и находки

- Установленная сборка должна видеть свой HOME. Одних совпадающих байтов исполняемого файла недостаточно. Внешняя проба с удалённым owner исключает незаметный переход к локальной копии.
- Первоначальная проба сайта на виртуальном домене отменила скачивание Markdown в Chrome. Проверка с реальной выдачей через `./tools/landing 0` на 127.0.0.1 прошла без внешних запросов. В готовой команде подготовки учтён Bash 3.2 macOS, где пустой массив при set -u даёт ошибку.

## Материалы и воспроизведение

Каталог доказательств `W=/Users/alexga/work/ap-027-q1n7LKPG`. Обёртка `"$W/env"` очищает окружение, назначает изолированные HOME и TMPDIR, локальные кеши Cargo, `CARGO_NET_OFFLINE=true`, `GIT_CONFIG_NOSYSTEM=1` и `GIT_ALLOW_PROTOCOL=''`. Нужны локальные Rust и внешние программы из руководства. Временные Git-репозитории и ответы программ синтетические.

- `"$W/env" bash "$W/precheck"` — до и после исправлений прошли fmt, check и Clippy для всех целей, архитектура (80 модулей), компиляция Python, синтаксис sh и Bash, разбор YAML, автономная выдача руководства и git diff --check. Итог в `precheck-fixed.log`.
- `"$W/site"` — Chrome с отдельным профилем, Playwright, 1440×950 и 390×844. Проверены переход «Начать», локальные якоря, скачивание актуального Autopilot.md, переключение глав и ширина страницы. В консоли нет предупреждений и ошибок. Осмотрены `1440-{home,install,sharing}.png` и `390-{home,install,sharing}.png`, вывод в site.log. Команды установки с сайта не исполнялись.
- `"$W/env" python3 -I "$W/ci.py"` — из YAML проверены четыре пары платформ и runner, последовательность stamp, check, сборки и проверки, разрешения, состав артефактов и зависимости publish. Шаг поиска прежнего кандидата запущен с локальным gh, выбор ID 7512, отказ при неверном и неоднозначном ID. Короткие маршруты и полная приёмка 028 учитываются отдельно.

### Передача в 028

`OUT=/Users/alexga/work/ap-027-q1n7LKPG/ap-result.sv7hQOI4`. Ведомость `$OUT/manifest.md` имеет SHA-256 `3c1308aad602d0495f972f8ddd21752296e515e41e9d087b7cc987dfb8254c5b`. Из этого каталога выполнить `shasum -a 256 -c inputs.sha256 files.sha256`, затем `(cd dist && shasum -a 256 -c SHA256SUMS)`. Ведомость содержит команды автономного первого запуска. Служебные материалы отдельно сверяются через `shasum -a 256 -c evidence.sha256`. Оператору передаются точные файлы в `$OUT/dist`. Версия **1.4.0**, платформа **macos-arm64**, формат SQLite 6. Идентификатор v1.4.0 использован только как RELEASE_TAG в локальной проверке.

| Путь | Байт | SHA-256 |
| --- | ---: | --- |
| `dist/SHA256SUMS` | 95 | `db3fed03bd57ed7eb946c44e39bd8a1b3072f7b68ca6f7c39ae42d25e59ce0f7` |
| `dist/autopilot-macos-arm64.tar.gz` | 4938655 | `fb834cddc6c48c35e0392db827a273fb318570f7750d5cb5e3fb36a007e2dfd1` |
| `dist/install.sh` | 4930 | `871f0ae3d2d64b7d676f4c2bc7be126cc6cb43c97994aa466b4117a270ebbb84` |

- Бинарник `autopilot` в архиве — Mach-O arm64, режим 0755, 11710288 байт, SHA-256 `e4c1085b8eb486ab113827f7c7ced6d7d4b97dc79d2fed7044d542a078643a65`. Режим, размер, сумма и путь для каждого из 72 файлов сохранены в `$OUT/contents`, SHA-256 ведомости `578263bcbccc3fe409b330dee1333f113a8911c8a2f980567a47885bed1eb457`.
- `$OUT/inputs` — 222 файла с режимами и SHA-256. Хеш списка `05e2fab93d389ee51d4fd4108dd471b3e2f08c1d9e18177bfcffc19bee91af53`. В нём 17 изменений относительно указанного выше HEAD, сверены с diff. SHA-256 Cargo.lock `1564e278ccca24df441cc37f5e447fa425b229392b784a05b05cc8e14c7a31ef`. Точная копия входов для воспроизведения вне dist — `$W/source-ap-result.sv7hQOI4.tar.gz`, SHA-256 `b311afa6f0b257ff66d0ff4771d32ea5ee4713907a950336d3515eded9da4ee8`. Спеки, логи серии, приватные данные, истории запусков, исходное дерево .git и прежние сборки не включены. Дополнение лога и перенос пары 027 не затрагивают входы.
- Блок Bash из раздела «Локальная подготовка альфы» сохранён как `$W/local.sh` и выполнен без изменения через `"$W/env" env TMPDIR=/private/tmp RESULTS_ROOT="$W" bash "$W/local.sh"`. Рабочая копия `/private/tmp/ap-build.QSTg39mZ/src`, зависимости подготовлены локальным `cargo fetch --locked`. Затем `./tools/check`, `./tools/release`, `GITHUB_REPOSITORY=AlexanderGureev/autopilot`, `RELEASE_TAG=v1.4.0` из `target/release/autopilot --version`, `./tools/release-assets prepare macos-arm64`, `./tools/check-install macos-arm64`. Успех, код 0. Повторная сверка всех трёх файлов после копирования и после удаления временного дерева успешна. Вывод в `$W/candidate.log`, `$OUT/check.log`, `$OUT/install.log`.

| Платформа | Сборка и установка | Четыре коротких маршрута | Полная приёмка 028 |
| --- | --- | --- | --- |
| macOS arm64 | проверено | проверено | не проверено |
| macOS x86_64 | не проверено | не проверено | не проверено |
| Linux arm64 | не проверено | не проверено | не проверено |
| Linux x86_64 | не проверено | не проверено | не проверено |

Для внешнего комплекта обязательны четыре нативных stamp → check → release → prepare → check-install и проверка общего install.sh на Linux x86_64 с четырьмя архивами. Смена ревизии, тега или байтов требует повторного подтверждения затронутых проверок. Результаты относятся только к указанным файлам. В этом проходе нет вердикта 028 и разрешения на публикацию.

<details>
<summary>Состав autopilot-macos-arm64.tar.gz по данным из contents. Для каждого файла приведены права, размер в байтах, SHA-256 и путь.</summary>

```text
0755 11710288 e4c1085b8eb486ab113827f7c7ced6d7d4b97dc79d2fed7044d542a078643a65 autopilot
0644 1072 aa682f8d7bb28ed707540cb9b56ca50019be5e9bd8d885cd8633d753d2c48292 LICENSE
0644 9704 653ee7d32d4626a80a41a7c3e1417069dc48faff5d6abdece317bd8999e76ebb README.md
0644 38897 1564e278ccca24df441cc37f5e447fa425b229392b784a05b05cc8e14c7a31ef Cargo.lock
0644 55065 4869c03c6e4aa51cf1a0209cc422ff181590d2a738b9e6cc0d32c30125f55347 docs/architecture.md
0644 167828 370cd95f7ead4ab2d2561a4c1a79ac6aec1adad2bc14a941e2a5e51b68d7f790 docs/guide.md
0644 60190 98969bfe640369142b7afae01247107d45c30ac04495e900c4d2115138758c25 docs/measurements/025-revised.jsonl
0644 59890 0eded312c356f1f2b7c80274ea25fcc71082d85d00860e27e513481b3f8bf17f docs/measurements/025-before.jsonl
0644 60439 5bd33f5661b6ca5fea6e8243a8955ea278e899b9770a792a09c3aa1861f1dc26 docs/measurements/025-after.jsonl
0644 9257 fd0a6774dabec6ccc453c562ab6251f06df01a5d52b101d8e8ebc582abd04234 docs/measurements/README.md
0644 10630 4548b7823a001284a1ada4ecc077ebce2992567b9056e47a8abdcdca1229de9c docs/measurements/025-control.jsonl
0644 187490 d9f10b56ca5ecf9c05ed94c6edf075bb2609f305f185fdd6c4132582bcf118ce docs/assets/banner.webp
0644 6669 00f2720e8fbb94fafef242d7db165d157349bf0203b302243760a927782655da skills/autopilot/SKILL.md
0644 1860 fbff5cc713c348b3822271fa0a374bc8ad55021135883e38f7161f860f88eb2f examples/article/autopilot.toml
0644 625 663adc9f30bc4e673ccbba88f770374d300bdb2af737e93d8a1bbce3659d71e6 examples/article/workflows/article.toml
0644 356 3abd5e38dcc0bfcaea8b6420b15a303e1a6c3f03d177dde75e6b408d42fe8c0b examples/article/workflows/submission.toml
0644 1044 bc3b06a777c902c04e1fc7665f60053e28efff4de18bcf58776c0e2009b11251 examples/article/workflows/report.toml
0755 635 00959340f705a5515fa96db3053806a19bf7b5cd4ea191733c3c753518037e2d examples/article/bin/export-report
0644 619 24a691bbbe3d1ddda3e66d4cbc4c275067e38ad3c557d55b580fc655eb157341 examples/documents/autopilot.toml
0644 213 a42e91cfd2cfbb4c0c6d4679c294eb9d6994d9d18d38081b9d16af6ada057f0c examples/documents/workflows/copy.toml
0644 42 c8a345f805469b7fb80936a86602c226794b21e59038c8133c03770ac2dfc294 examples/documents/inbox/sample.txt
0644 235 f70e70a9f5447e834b55ac06abfa3fc2c621a8a1f694441e5357b3bf04cd1fb4 examples/implement/autopilot.toml
0644 285 f9f67bbf2a743480f4f78d9034c07a29fd269973d5cfa32fb1e748dd348af2a1 examples/generate/autopilot.toml
0644 168 844ebcf251213cf7d0fd087ead3dbd3584e84409c061129d34cac6ccd6d52ef4 examples/generate/workflows/generate.toml
0644 680 a551977f7ac1154212a237b14fedde5a673f6aea9f6806bd71b0eb2f0a784a22 examples/generate/workflows/review.toml
0755 72 6ce8e53f13c86323cca77f1d4c3a201b84247b5104986138df473ca015d5594c examples/generate/tools/generate
0755 87 61d986f266960064ff4db4cbdc014e31405b1a8a6c28a2739229c6a9a2a6c343 examples/generate/tools/check
0644 411 79b2c620293d1e623abc8fd2e4e2c50a7b78b0d7612cba3ec4b2d8fc8b5ae5d9 examples/drawings/autopilot.toml
0644 587 686f3abcb99379421ede04fd8fb08b89ceac91f9a99caadb244cde9d820783c3 examples/drawings/repair/section.pdf
0644 222 880a94f86cfa6df214ec017268d27ffc4f6463133f3a2cf39701918061aa7d01 examples/drawings/workflows/drawings.toml
0755 830 ca9cb4588921209dd33fd3c48924bb6917f53d41f81f25dcb29724844a5b775d examples/drawings/bin/inventory
0644 10 a46a354eede5a8609255ae6e7d325663116f74b52dd6d3b75462d6f7604f3f52 examples/drawings/inbox/section.pdf
0644 246 a40a8c61756db9275b46900ce94b25facf13fed894c12b2ce507cd160b44bc4f examples/drawings/inbox/plan.svg
0644 584 c267019a302bfd3c2e6e641e57537059ae7b4049a3facdd33bbaf0e27c2022b5 examples/drawings/inbox/plan.pdf
0644 244 6ae7dda94cf8e4ec4584f32a7825fcd77dcc3ebf65c476faa0b2fdab520dab67 examples/checks/autopilot.toml
0644 167 afc0ea5dee9cb92c10fcd46046d98ea975aa89a6998ee4550f156ec71d0d157a examples/checks/workflows/checks.toml
0644 758 5067257fe45638be159dcb9dd4dfa045bbd042fd86c95d1003ab31facb85f86a examples/specs/autopilot.toml
0644 226 4c0258a43eb254656d956cd8aca3fce1a7cbe3a4e3f57f85f2236f7ac24a2fd4 examples/specs/workflows/publish.toml
0644 107 8c67ab70fb3e25a1c38a72614e6f9d3d1ea99e281eaecbda5e496838942b9c10 examples/specs/workflows/read.toml
0644 306 1fd4c828033722f4e8e3b047d01566258ceeb26e28a956cba94d295379f05d92 examples/specs/spec/actual/010-label.md
0644 1330 f7e6cf7e88690d0d45dc47762ff39299c3dbca8c3ffa4357502afd7b79c74b70 examples/specs/bin/label
0644 2193 0acc01a3a1281b94bcffcabfdaaf7017353c3b114a7c964bd64a6a3f474691e5 examples/development/autopilot.toml
0644 5 d1e6e9f24df974e4c75706d8dd4728911b230bb7162cdfe2689ef4b487263835 examples/development/modules.txt
0644 1048 2b242342913c09b5137179ef4ba3d1804761bbb7befa6633e47f30c3c75e465c examples/development/workflows/implement-heavy.toml
0644 248 7e46a01182217b74d5640a5148499ee242f01032a9a59ce454b9634bcda0ae9b examples/development/workflows/audit.toml
0644 135 797ce6e27cebc002556423947194b94aba2a059f10b22ce969670290e3a918fe examples/development/workflows/report.toml
0644 373 812cd45fc60cca3b26f15671b7d2401ef25064b373644d2d5b5f8122f367ac7c examples/development/spec/actual/010-inventory.md
0644 374 cbb2ca14897a7f2f6a04c1e656d75fca57ba23cfafc06f01adccc463cc6e37a5 examples/development/spec/actual/009a-equipment.md
0644 486 abafd359fa77c4333969b5482cd67f1547f7d57c60bf6d6792323dd786904a82 examples/page/autopilot.toml
0644 1026 08f3ba2a8ea50675d347e59b644d77c45c2f420ae622af8d0206823e5b1c2be9 examples/page/workflows/page.toml
0644 447 8118a57b6ab5d404f4601724b9ac6b4b84fab9be333f9ce972521d1db7ed4a48 examples/page/spec/actual/010-page.md
0644 727 0af2b79296df7c47f0019196634a0c5ae15494de59ce446f0730202a773930a4 examples/page/bin/check-page
0644 666 ad5de122d7c15fd3d72a23bc6f853d4e8a1610af5ad702e7718beb4c3396ab32 examples/developer/autopilot.toml
0644 30 4125163f380872c95945eff1caf362a3abc8751f5c598f2de1519cfc88a6cf4b examples/developer/prompts/label.txt
0644 168 6b0beb21afd786e998e412c3b89d841c041f82b12e8ef8fac03daaf21edc138a examples/developer/workflows/developer.toml
0644 657 b9f0234b9e9a4f13aeba1db73a5d7d1e8c6fd2c5e629a308295e25ae8cc89d43 examples/developer/workflows/reviewed.toml
0644 337 ea1a9a85bfe483ebe049e7b1ec89131199939a2a5c7e5e71d824dfae3004256d examples/developer/spec/actual/010-label.md
0755 206 7ea4e5765b2b064792068df9a78e5f2ed61835b471fa69e9e3cb1898cd69003f examples/developer/bin/describe
0755 326 51af0ad289cfee8fb79999591bac8d186dfb84e08f7dcba37c56d2281737b11c examples/developer/bin/review
0755 62 2a34276608ceb8c23c1d5626c4f3c04aec6490e95142257b2c167592b8d1ee67 examples/developer/bin/check
0644 874 1ea53f96c870ca2375d118191b55df7b3a877f364531de23c45377eeaa218dac examples/research/autopilot.toml
0644 632 4461340f6b5562f05b50f818f7635532407da80ae63a4ee464f5b5615d828842 examples/research/workflows/research.toml
0755 632 0f70f07f7ab97ae9f1db90c1e7ce424a22a451b4ffbd7e4838a32a1aa73aabd0 examples/research/bin/analyse
0644 27 aac7e6ef77eef3b4bc035f10e43925bff6ed67f8b4865bef68d3a412d4201f17 examples/research/inbox/monday.txt
0644 17 a4ce43b1b8a22ddc76c355e3f38e0a3b96c9075ea52cd0c715e0fd0a6b94cc4f examples/research/inbox/tuesday.txt
0644 2045 8003b558a25fb487094ffd7d80ccb855f35dd1fecfc83eb43d527ae038e5bf7b scenarios/answers.toml
0644 988 464d35661afccb73d4dc9e5c19b319e0e640e0aab184b868b1f2a9b22ea4253d scenarios/autopilot.toml
0644 189 18e16a9d87842ea9d6eb55419c46911d1a3dd8a58ec83679fa168cec0dd8c67d scenarios/workflows/pair.toml
0644 157 46f5121b1a1e4a49560d647834cea22ec8a08ee9618f0f53e7215f288ec83687 scenarios/workflows/review.toml
0644 280 8a4d005cf48318612ed05455a5b34d3905e2e839bac32065e4168a27beaf51a0 scenarios/workflows/bindings.toml
0644 326 f3b8a0a04a8adf692873b278535542fbe873d149bf2f08b4af54f5e6ad5ec9e1 scenarios/workflows/conditions.toml
0644 255 8cf786d3cc6efcd0d2ac9fa9589ab3d096e1f1a3798e8d2e04bb97ce139c3efc scenarios/workflows/nested-join.toml
```

</details>

## Готовность

| Критерий / проверка | Доказательство |
| --- | --- |
| 1. Чистая подготовка, комплект и первый запуск | Указанная выше инструкция завершилась с кодом 0. `"$W/env" python3 -I "$W/audit.py" "$OUT"` — совпали 222 входа, версия 1.4.0, режимы и все 71 сопроводительный файл. В архиве 52 файла примеров, включая 8 исполняемых программ, 7 файлов scenarios, 8 файлов docs, навык, README, LICENSE, Cargo.lock и бинарник. Сверены 119 локальных адресов и якорей в исходниках и 115 в распакованной копии. Статус альфы проверен в материалах, get и --help. Установщик совпал с шаблоном, адресом и суммой. Установка и повтор через заглушку curl сохранили обе ссылки и бинарник. Карточки get совпали с архивом по содержимому и правам. Команды из manifest.md в отдельном HOME без репозитория дали ✓ Completed для двух шагов checks, запуск 1797713137070449000-50816. См. audit.log, install.log и first-run.log в OUT. |
| 2. Отказы установки и обновления | `tools/check-install macos-arm64`, `tests/update.py` и `tests/pinned.py` на реальных файлах. Отказы по SHA-256, повреждённому tar с правильной суммой, неверной версии, другой сборке той же версии, несовместимому формату, обрыву, таймауту, смене адреса и занятому пути. Прежний выбор, бинарник и байты БД сохранены. Чужой ap и обычный файл autopilot не заменены. Отказ старых форматов проекта, workflow и шапки назвал соответствующие файлы до запуска. Старый git.autoMerge отклонён с указанием approval. Отдельно подтверждены история, очистка и работа закреплённых 0.0.1-nightly.1 и 1.4.0 в общей SQLite 6. |
| 2. Откат с открытой очередью 5 | `"$W/env" python3 -I "$W/rollback.py" /Users/alexga/work/ap-017-sivK6brh/autopilot "$OUT/dist"` — OK. В `$OUT/rollback.log` сохранены пути и git worktree list. Детали ниже. |
| 3. Проверяемые байты и четыре маршрута | Установленный из dist CLI получил проверенный коммит с Ready при прежних HEAD, ветке main, байтах индекса и чистых файлах. По спеке 010 обязательный accept-criteria для пункта 1 остановил работу до согласия. После ответа принят показанный candidateSha с архивной спекой. В research экспорт после одобрения дал Words 6 и Lines 2. В drawings одновременно доступны разные отчёты для plan.svg и plan.pdf, проверены тип, размер и SHA-256. См. `$OUT/install.log`, строка Installed routes OK. |
| 3. Отказы до публикации и повторы | `"$W/env" python3 -I "$W/refusals.py" "$OUT"` — OK. В изолированной копии дописанные байты и отдельно изменённый ответ заглушки автора Unexpected вместо Ready дали код 1 без подтверждения, при возврате штатных ответов код 0. Изменение архива при том же теге с прежним подтверждением блокирует prepare. Проверены выбор URL и суммы общего установщика на macOS с имитацией остальных имён. Ни одного вызова gh на пути проверки. `tests/release.py` в Integration на локальном gh подтвердил отказы до записи при недокомплекте, чужих SHA и теге, отсутствии подтверждения общего установщика и подмене байтов. Проверены частичный черновик, обрыв ответа, повтор, несоответствие удалённого файла, контроль тега и Latest. См. refusals.log, ci.log и check.log. |
| Общая проверка в чистой копии | `./tools/check` завершился с кодом 0. Пройдены fmt, check, Clippy с -D warnings, архитектура 80 модулей, Integration и Simulation, 55 сценариев, seeds 0..11 и 42..45. Предупреждение Git LF → CRLF относится к намеренной подмене окончаний строк. Затем собран нативный release с Cargo.lock. |
| Общая проверка проекта | 2026-12-19, `"$W/env" ./tools/check` в рабочем дереве, код 0. fmt, check, Clippy всех целей с -D warnings, Architecture OK (80 modules), Document lifecycle, Specs delivery, Examples, History and cleanup, Pinned runs, Workspaces, Notification receivers, Integration OK и Simulation OK (55 сценариев, seeds 0..11, 42..45). Предупреждение Git о LF → CRLF ожидаемо в опыте с преобразованием checkout. Вывод в `$OUT/project-check.log`, SHA-256 `1823c0b478189f5bb864aebf48fa021e637ad9daeab3e76c3f9425d156823bac`. |

### Разделение установок 5 и 6

- Старая сборка `8a1e717` из 017 имеет версию 1.4.0 и SHA-256 `107a539d0959b15f74117b88c4eee78f75b12da68acb039ab613f869866f624c`. Совпадение версии с кандидатом не помешало различить их по сумме и формату. Она установлена в отдельном HOME, создала очередь `1797713052275703000-41853`, дошла до вопроса `Q1-1797713052275703000-41853`. В status подтверждены active и storageVersion 5. Зарегистрированы исходное дерево и живой worktree J1.
- На старой БД status, clean, run и update кандидата вернули код 1 и storage с путём к runs.sqlite3, номером 5 и ожидаемым 6. Установка через проверенный install.sh тоже отклонена. SHA-256 БД `a95055a0e5e5f723f139ec66c8997b2d855f60e738dc02aa08729fbf29121838`, выбор CLI и регистрации worktree остались прежними.
- После переименования на том же томе всего состояния и хранилища сборок вместе с обеими ссылками установлен именно комплект из dist. Подтверждены пустая история, storageVersion 6 и успешный checks. Новый комплект отложен отдельно, каталоги и ссылки 5 возвращены на исходные пути. До продолжения совпали SHA-256 БД и CLI, обе регистрации и файл автора. После answer и resume по исходному ID прежняя сборка завершила очередь со статусом succeeded, active=false. Дерево задания освобождено.
