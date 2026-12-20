# Сайт Autopilot

Из корня репозитория выполните `make landing` и откройте [127.0.0.1:8000](http://127.0.0.1:8000/). Нужен Python 3. Другой порт задаётся через `make landing PORT=8001`.

| Что меняется | Файлы |
| --- | --- |
| Разделы, навигация, быстрый старт | [index.html](../docs/index.html), [style.css](../docs/style.css) |
| Переписка и терминал | [chat.js](../docs/chat.js), [run.js](../docs/run.js) |
| Камера, звук, переключатель питания | [site.js](../docs/site.js), координаты `rooms` |
| Песочница с частью правил TOML | [workbench.js](../docs/workbench.js) |
| Шахта, свет и механизмы | [Autopilot.blend](Autopilot.blend), [factory.js](../docs/factory.js). При смене силуэта обновите контур `workshop` |

## Проверка

- Включите уменьшение движения. В песочнице `checks` должен завершиться с `✓ Completed`. При замене первой строки на `version = 2` запуск блокируется.
- Сверьте примеры с CLI. В `examples/checks` выполните `autopilot plan --workflow checks`. Для `implement-heavy` в примере разработки с настроенным Git используйте `autopilot add 010 --workflow implement-heavy --dry-run`. Запуск очереди идёт без `--workflow`.
- Для статического хостинга скопируйте `docs/` и замените **в копии** `guide.md` выводом `./tools/landing --guide`. Локальный сервер и Pages делают это автоматически.
- Pages подставляет версию последней опубликованной nightly в `#quickstart`, вывод установщика и подвал. После [публикации](../docs/release.md) проверьте в чистом HOME, что установщик и пример скачиваются по одному тегу. Ожидайте `format → test` и `✓ Completed`.

## Графика

Рендер света из Blender 5.2 и упаковка фона из корня проекта требуют Blender и cwebp.

```sh
mkdir -p target
blender --background --factory-startup art/Autopilot.blend -o "$PWD/target/shaft-" -F PNG -f 1
cwebp -q 95 -m 6 -sharp_yuv target/shaft-0001.png -o docs/assets/shaft.webp
```

- `hero-bg.jpg` — статичный фон без JavaScript. `og.jpg` — снимок первого экрана 1200 × 630. Pages подставляет абсолютный URL.
- Для шапки README запустите `python3 -m http.server --bind 127.0.0.1 -d . 8001` из корня. Откройте [banner.html](http://127.0.0.1:8001/art/banner.html?t=3.1). Параметр `t` выбирает кадр в секундах. Снимите `.banner` размером 1280 × 480 с прозрачным фоном при `deviceScaleFactor: 2`. Сверьте заголовок с сайтом.

```sh
cwebp -q 90 -alpha_q 100 -m 6 -sharp_yuv banner.png -o docs/assets/banner.webp
```
