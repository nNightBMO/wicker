# wicker

Выборщик обоев для Hyprland на Wayland. Панель в нижней части экрана, три слота, мгновенный предпросмотр.

## Зависимости

**Системные:**
- `gtk4`
- `gtk4-layer-shell`
- `gdk-pixbuf2`
- `rust` / `cargo`
- `ffmpeg` _(для видео-тумбнейлов)_

**Менеджеры обоев (устанавливаются отдельно):**
- [`swww`](https://github.com/LGFae/swww) — статичные изображения (awww-режим)
- [`mpvpaper`](https://github.com/GhostNaN/mpvpaper) — видеообои

```bash
paru -S swww mpvpaper
```

## Установка

```bash
git clone https://github.com/you/wicker
cd wicker
chmod +x install.sh
./install.sh
```

Или вручную:
```bash
cargo build --release
sudo install -Dm755 target/release/wicker /usr/local/bin/wicker
```

## Использование

```bash
wicker
```

### Навигация
| Действие | Клавиша / жест |
|---|---|
| Следующий / предыдущий | `←` `→` |
| Прыжок на 3 | `↑` `↓` |
| Прокрутка | колёсико мыши |
| Клик по боковому тумбнейлу | переключить в ту сторону |

### Применение / отмена
| Действие | |
|---|---|
| Применить | двойной клик на центральный тумбнейл, или `↵↵` (два Enter < 500 мс) |
| Отмена | `Esc` или закрытие окна — восстанавливает предыдущие обои |

## Hyprland

Добавьте в `~/.config/hypr/hyprland.conf`:
```ini
bind = $mainMod, W, exec, wicker
```

## Конфигурация

Хранится в `~/.config/wicker/config.json`. Сохраняется автоматически.

## Поддерживаемые форматы

**awww:** `jpg`, `jpeg`, `png`, `webp`, `gif`, `bmp`, `avif`

**mpvpaper:** `mp4`, `mkv`, `avi`, `webm`, `mov`
