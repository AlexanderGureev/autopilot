#!/bin/sh
# Заготовка проекта под навыки spec, impl и review. Существующие файлы не перезаписывает.
set -euC

skill_dir=$(cd "$(dirname "$0")" && pwd)
template="$skill_dir/AGENTS.template.md"
root=$(git rev-parse --show-toplevel 2>/dev/null || pwd)

cd "$root"
echo "Проект: $root"

if [ -f AGENTS.md ]; then
  missing=$(grep '^## ' "$template" | while IFS= read -r heading; do
    tr -d '\r' < AGENTS.md | grep -qxF "$heading" || printf '  %s\n' "$heading"
  done)

  if [ -n "$missing" ]; then
    printf 'AGENTS.md есть, не тронут. Нет разделов шаблона (могут называться иначе):\n%s\n' "$missing"
  else
    echo "AGENTS.md есть, не тронут: разделы шаблона на месте."
  fi

  if ! grep -q 'review/principles\.md' AGENTS.md; then
    echo "В AGENTS.md нет ссылки на review/principles.md: добавьте её по шаблону, если нужны общие принципы и вне навыков."
  fi
  echo "Сверьте раздел о спеках с AGENTS.template.md вручную. Сохраните правила проекта."
elif [ -e AGENTS.md ] || [ -L AGENTS.md ]; then
  echo "Путь AGENTS.md занят, оставлен без изменений." >&2
  exit 1
else
  cat "$template" > AGENTS.md
  echo "AGENTS.md создан из шаблона: заполните разделы."
fi

had_other_specs=""
if [ -d spec ]; then
  for entry in spec/*; do
    [ -e "$entry" ] || continue
    case "$entry" in
      spec/draft|spec/actual|spec/archive) ;;
      *) had_other_specs=1; break ;;
    esac
  done
fi

for dir in spec/draft spec/actual spec/archive docs; do
  if [ -d "$dir" ]; then
    echo "$dir есть."
  else
    mkdir -p "$dir"
    : > "$dir/.gitkeep"
    echo "$dir создан."
  fi
done

if [ -n "$had_other_specs" ]; then
  echo "В spec/ уже есть другие файлы или папки. Они оставлены без изменений."
fi

echo "Для работы нужен формат 1. Перед обновлением сверьте активную серию с владельцем по разделу «Обновление комплекта» в $skill_dir/../spec/files.md. Историю оставьте без изменений."

if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  for dir in spec/actual spec/archive; do
    if printf '%s\0' "$dir/a1b2c3d4-task.md" "$dir/a1b2c3d4-task-log.md" "$dir"/*.md |
      git check-ignore --stdin -z >/dev/null; then
      echo "Внимание! Git игнорирует спеки или логи в $dir/."
    fi
  done
fi
