# Сборка на Ubuntu: почему падает и что изменено

## TL;DR

* Собирать **не только на Debian 13** — теперь можно на Debian 12, Ubuntu 22.04 и 24.04.
* Причина ошибок не в «других версиях» как таковых, а в том, что **код был написан под API libheif
  из Debian 13 (1.23)**: в 1.19+ libheif переписал заголовки так, что появились `typedef`-алиасы
  типов, раздельные заголовки и новые функции. На Ubuntu 22.04/24.04 (1.12/1.17) этих `typedef`
  и функций просто нет, а на Debian 12 (1.15) нет ещё и `heif_properties.h`.
* Исправлено в коммите `1c18ee4`: `media_bridge.c` теперь компилируется без единого предупреждения
  с `-Wall -Wextra -Werror` против **1.12 / 1.15 / 1.17 / 1.23**, а собранный бинарник запускается
  и работает даже с другой версией libheif, чем та, под которую собирался.

---

## 1. Что именно происходило

### 1.1. `unknown type name 'heif_error'` и «expected `struct heif_context *` but argument is of type `int *`»

До libheif 1.19 (а это все версии в Debian 12 и Ubuntu 22.04/24.04) типы объявлены **только как
структуры**, без `typedef`:

```c
/* Ubuntu 24.04, /usr/include/x86_64-linux-gnu/libheif/heif.h, libheif 1.17.6 */
struct heif_context;                    /* <- нет typedef */
struct heif_image_handle;
struct heif_error { enum heif_error_code code; const char* message; };

LIBHEIF_API
void heif_context_free(struct heif_context*);
```

В libheif 1.23 (Debian 13) заголовки разрезали на 28 файлов и добавили алиасы
(`heif_context.h: typedef struct heif_context heif_context;`), поэтому код, написанный на Debian 13,
пишется как `heif_context* ctx` и `heif_error err`. На Ubuntu компилятор такого имени не знает и
начинает «угадывать»: `heif_context` превращается в необъявленную функцию → GCC считает её
возвращающей `int` → отсюда классика

```
expected 'struct heif_context *' but argument is of type 'int *'
expected 'const struct heif_decoding_options *' but argument is of type 'int *'
```

Именно поэтому в вашем логе фигурируют строки `heif.h:870` (`heif_context_free`) и
`heif.h:1487` (`heif_decode_image`): это первые места, где компилятор увидел расхождение.

> Воспроизведено: с исходным кодом и заголовками Ubuntu 24.04 получаются ровно эти ошибки
> (`unknown type name 'heif_context'; use 'struct' keyword`, `int *` в аргументах и т.д.).

### 1.2. Остальные различия libheif, на которые опирался код

| Что используется | 1.12 (Ubuntu 22.04) | 1.15 (Debian 12) | 1.17 (Ubuntu 24.04) | 1.23 (Debian 13) |
| :--- | :--- | :--- | :--- | :--- |
| `typedef` на `heif_context`/`heif_error`/… | нет | нет | нет | **есть** |
| раздельные заголовки (`heif_context.h`, …) | нет | нет | нет | **есть** |
| `heif_init()` (загрузка плагинов) | нет | нет | **есть** | есть |
| `heif_context_set_max_decoding_threads()` | нет (с 1.13) | есть | есть | есть |
| `heif_item_get_transformation_properties()` + `heif_properties.h` | нет | нет | **есть** | есть |
| `heif_image_get_plane_readonly2()` | нет | нет | нет | **есть** (с 1.20) |
| поля `heif_decoding_options` напрямую (нет сеттеров до 1.24) | есть | есть | есть | есть |

Плюс две «мины» на будущее, которые тоже закрыты:

* **ABI структуры `heif_decoding_options`.** Это не opaque-тип, а публичная структура, в которую
  между релизами вставляют новые поля. Смещения полей «запекаются» в бинарник из заголовков, а саму
  структуру заполняет *библиотека* в `heif_decoding_options_alloc()`. Бинарник, собранный на
  Debian 13 (1.23) и запущенный на хосте с 1.17, писал бы `convert_hdr_to_8bit` в чужое поле.
* **Прямые ссылки на новые символы.** Бинарник, собранный на Debian 13, вообще не стартовал на
  Debian 12: динамический линкер падал с
  `symbol lookup error: undefined symbol: heif_image_get_plane_readonly2`
  ещё до `main()`.

---

## 2. Что изменено в проекте

### `c_src/media_bridge.c`

1. **Свои `typedef` для типов libheif.** C11 разрешает повторное объявление одинаковых `typedef`,
   поэтому добавлены безусловно:

   ```c
   typedef struct heif_error heif_error;
   typedef struct heif_context heif_context;
   typedef struct heif_image_handle heif_image_handle;
   typedef struct heif_image heif_image;
   typedef struct heif_decoding_options heif_decoding_options;
   typedef enum heif_colorspace heif_colorspace;
   typedef enum heif_chroma heif_chroma;
   ```

   Один и тот же файл теперь валиден и на «старых» заголовках (без алиасов), и на новых (с алиасами).
   Дополнительно в объявлениях переменных используется явный `struct heif_context*` и т. п.
2. **Убран `#include <libheif/heif_properties.h>`** — до 1.17 такого файла нет. Единственная нужная
   из него функция теперь берётся через `dlsym` (см. п. 3).
3. **Опциональные функции libheif резолвятся в рантайме** (`dlsym(RTLD_DEFAULT, ...)`):
   `heif_init`, `heif_context_set_max_decoding_threads`, `heif_item_get_transformation_properties`,
   `heif_image_get_plane_readonly2` (с фолбэком на `…_readonly`). Если символа нет — используется
   разумный фолбэк, а не падение.
4. **Поля `heif_decoding_options` пишутся только при совпадении версии рантайма и заголовков**
   (`heif_get_version_number() == LIBHEIF_NUMERIC_VERSION`) — защита от ABI-расхождения. Если версии
   разные, остаются значения по умолчанию из `heif_decoding_options_alloc()` (безопасно).
5. **Чтение Exif без «deprecated» и без ложных деклараций**: `heif_image_handle_get_metadata()`
   (есть во всех версиях) на libheif < 1.19, `…_get_metadata_with_size()` на 1.19+ и **только если
   такой прототип реально есть в заголовках целевой системы** (иначе — `-Werror=implicit-function-declaration`).

### `build.rs`

Вместо предположений о версии — чтение реальных заголовков:

* `heif_version.h` → версия (`1.12`, `1.15`, `1.17`, `1.23`); при версии < 1.12 — внятная ошибка сборки;
* поиск по тексту всех `heif*.h` → какие функции реально объявлены (`heif_init`,
  `heif_context_set_max_decoding_threads`, `heif_item_get_transformation_properties`,
  `heif_image_handle_get_metadata_with_size`, сеттеры `heif_decoding_options_set_*`);
* результат передаётся в C как `-DRPS_LIBHEIF_HAVE_*` (любой флаг можно переопределить вручную,
  например `RPS_LIBHEIF_HAVE_THREAD_SETTING=2 cargo build` — «жёстко звать напрямую»);
* в лог сборки печатается одна строка диагностики, по которой видно, что именно найдено:

  ```
  warning: rust-photo-server@0.1.0: libheif 1.23.6 headers detected
           (threads-setting=true, transform-properties=true, metadata_with_size=false,
            decoding-options-setters=false)
  ```

* добавлен `cargo:rustc-link-lib=dl` (нужен для `dlsym`).

Сборка на прежних местах не меняется: `cargo build --release`, зависимости те же
(`libheif-dev`, `libwebp-dev`, `libturbojpeg0-dev`, `pkg-config`, `cc`).

---

## 3. Как проверено

Компиляция `media_bridge.c` с `-std=c11 -O3 -Wall -Wextra -Werror` против **настоящих** заголовков,
скачанных из репозиториев дистрибутивов:

| Заголовки | libheif | Результат |
| :--- | :--- | :--- |
| Ubuntu 22.04 (jammy) | 1.12.0 | **0 предупреждений** |
| Debian 12 (bookworm) | 1.15.1 | **0 предупреждений** |
| Ubuntu 24.04 (noble) | 1.17.6 | **0 предупреждений** |
| Debian 13 (trixie) | 1.23.6 | **0 предупреждений** |

Плюс проверены все «редкие» ветки препроцессора (сеттеры опций, `_with_size`, отключённые
опциональные функции) — тоже без предупреждений.

Рантайм-проверка «чужая библиотека»: бинарник, собранный под Debian 13 (1.23), запускался с реальной
**libheif 1.15.1** (пакеты Debian 12, подложены через `LD_LIBRARY_PATH`) — сервер поднялся, страница
галереи, миниатюры AVIF/JPEG и первый кадр mp4 отдались корректно, ошибок в логе нет. Прямой вызов
того же бинарника с системной 1.23.6 — те же байты на выходе.

`cargo test` — 20/20.

---

## 4. Таблица «что поддерживается после правки»

| Система | libheif | Сборка | Работа |
| :--- | :--- | :--- | :--- |
| Debian 13 (trixie) | 1.23.6 | ✅ | ✅ полный функционал (irot/imir, превью HEIC, HDR→8bit) |
| Debian 12 (bookworm) | 1.15.1 | ✅ | ✅ кроме `irot`-детекта: ориентация берётся из Exif, теоретически возможен двойной поворот на части файлов |
| Ubuntu 24.04 (noble) | 1.17.6 | ✅ | ✅ полный функционал |
| Ubuntu 22.04 (jammy) | 1.12.0 | ✅ | ✅ как Debian 12 (нет `heif_init` → плагины декодера не инициализируются явно, но декодирование HEIC работает) |

Важно: **runtime-пакеты** всё равно нужны на целевой машине (`libheif1` + плагины
`libheif-plugin-libde265`/`dav1d`, `libwebp7`, `libturbojpeg0`) — это не изменилось. Изменилось то,
что «собрал на Debian 13 → запустил на Ubuntu 24.04» больше не ломается.

## 5. Если хочется гарантированной воспроизводимости

* Держите версию libheif осознанно: `cargo build` печатает строку `libheif X.Y.Z headers detected`
  — её видно в CI-логах.
* Для полностью предсказуемой сборки — контейнер: `debian:13` (или `ubuntu:24.04`) + `apt install`
  из README; тогда `media_bridge.c` и libheif всегда «одной версии».
* Минимально поддерживаемая версия теперь **1.12** (Debian 12+, Ubuntu 22.04+); при более старой
  сборка падает с понятным сообщением, а не с потоком ошибок компилятора.
