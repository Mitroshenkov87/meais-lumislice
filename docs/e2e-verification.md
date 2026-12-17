# Проверка сквозного сценария

Проверка выполнялась из корня репозитория. GUI-бинарь собран с `CARGO_TARGET_DIR=/workspace/open-chitubox/target-box`; файлы записаны в `/tmp/lumislice-e2e`. Во всех безголовых запусках окно не создавалось, код завершения был 0.

## Anycubic Photon Mono 4 Ultra, PM4U

```bash
/workspace/open-chitubox/target-box/debug/lumislice-gui \
  --open assets/cube.stl \
  --printer anycubic-photon-mono-4-ultra \
  --lay-flat --slice --export /tmp/lumislice-e2e/cube.pm4u
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-properties /tmp/lumislice-e2e/cube.pm4u
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-issues /tmp/lumislice-e2e/cube.pm4u
```

Ключевые поля UVtools: `MachineName: Anycubic Photon Mono 4 Ultra`, `LayerCount: 100`, разрешение `9024 × 5120`, `DisplayWidth: 153.408`, `DisplayHeight: 87.04`, `MachineZ: 165`, `PrintHeight: 10`, высота слоёв по данным слоёв `0.1 mm`, последний слой `PositionZ: 10mm`. Результат анализа: `Issues: 0`.

## Elegoo Mars 3 Pro, зашифрованный CTB v5

```bash
/workspace/open-chitubox/target-box/debug/lumislice-gui \
  --open assets/cube.stl \
  --printer elegoo-mars-3-pro \
  --lay-flat --slice --export /tmp/lumislice-e2e/cube.ctb
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-properties /tmp/lumislice-e2e/cube.ctb
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-issues /tmp/lumislice-e2e/cube.ctb
```

Ключевые поля UVtools: `Version: 5`, `MachineName: Elegoo Mars 3 Pro`, `LayerCount: 200`, `LayerHeight: 0.05`, разрешение `4098 × 2560`, `DisplayWidth: 143.43`, `DisplayHeight: 89.6`, `MachineZ: 175`, `PrintHeight: 10`. Результат анализа: `Issues: 0`.

## Полость, дренаж и поддержки на нависании

`assets/overhang.stl` содержит пирамиду 10 × 10 × 10 мм и отдельный куб 1 × 1 × 1 мм на Z = 12 мм. Для ускорения проверки задана высота слоя 0,2 мм; дренаж диаметром 10 мм исключает эффект присоски у этой полой модели.

```bash
/workspace/open-chitubox/target-box/debug/lumislice-gui \
  --open assets/overhang.stl \
  --printer elegoo-mars-3-pro \
  --lay-flat --hollow --drain-hole-diameter 10 \
  --supports medium --slice --layer-height 0.2 \
  --export /tmp/lumislice-e2e/overhang-hollow-supported.ctb
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-properties /tmp/lumislice-e2e/overhang-hollow-supported.ctb
/workspace/open-chitubox/uvtools/app/UVtoolsCmd --no-progress \
  print-issues /tmp/lumislice-e2e/overhang-hollow-supported.ctb
```

Вывод движка: `Support points: 1`, `Layers: 65`. Ключевые поля UVtools: `Version: 5`, разрешение `4098 × 2560`, дисплей `143.43 × 89.6 мм`, `LayerHeight: 0.2`, `LayerCount: 65`, `PrintHeight: 13`. Результат анализа: `Issues: 0`.

## Автоматические проверки

`cargo test -p lumislice-gui` дополнительно запускает GUI-бинарь без `DISPLAY` и `WAYLAND_DISPLAY`: успешная цепочка возвращает код 0 и создаёт CTB с нативным расширением, неизвестный принтер возвращает код 1. Модульные тесты покрывают разбор флагов и цепочки PM4U/CTB с полостью, дренажом и поддержками на уменьшенном профиле.

## Нависание в PM4U (слой 120), средний профиль поддержек

До исправления средний профиль ставил на `assets/overhang.stl` одну точку поддержки на одном из треугольников нижней грани висящего куба; UVtools для PM4U показывал `Overhang, 120`. Теперь нижняя грань острова сэмплируется сеткой с шагом, равным диаметру кончика поддержки, поэтому средний профиль ставит 4 точки, покрывающие всю грань 1 × 1 мм.

```bash
lumislice-gui --open assets/overhang.stl --printer anycubic-photon-mono-4-ultra --lay-flat --supports medium --slice --export overhang.pm4u
UVtoolsCmd --no-progress print-issues overhang.pm4u   # Issues: 0
lumislice-gui --open assets/overhang.stl --printer elegoo-mars-3-pro --lay-flat --supports medium --slice --export overhang.ctb
UVtoolsCmd --no-progress print-issues overhang.ctb    # Issues: 0
```

## Wave 8: Windows GNU, packaging и повторный аудит parity

На Linux с `CARGO_TARGET_DIR=/workspace/bots/lumislice/target-w8-parity` и `-j2` успешно выполнены:

```bash
cargo check --workspace --all-targets --target x86_64-pc-windows-gnu -j2
cargo build --target x86_64-pc-windows-gnu -p lumislice-gui -p lumislice-cli -j2
bash packaging/tests/run-static.sh
cargo test -p lumislice-fileformats -j2
cargo test -p lumislice-supports -j2
```

Windows check завершился без предупреждений; GUI и CLI успешно слинкованы как PE32+ для x86-64. В GUI присутствуют `.rsrc`, MEAIS product/description, версия `10.11.0` и staged filename. Packaging suite включает 12 тестов, fileformats — 175, supports — 30. Проверенный registry по-прежнему даёт 196 реализованных native defaults и ровно 2 блокировки CXLINE. В parity checklist нет строк partial/gap; физическая приёмка Carima CRMASLICE, Phrozen SLC и реальных принтеров остаётся отдельным gate.

Inno Setup, PowerShell и Wine на Linux-машине отсутствуют, поэтому компиляция установщика и запуск Windows smoke scripts здесь не выполнялись. Физические fresh/upgrade install, per-user/all-users scopes, shortcuts, `.lmsproj` association, Vulkan startup, sidecars и clean uninstall остаются обязательными проверками по `packaging/windows/ROG-CHECKLIST.md` и `docs/m7-rog-validation.md`.

## M5/M7: реальный текстовый запрос на ROG (не выполнялось на Linux)

Проверка выполняется на Windows 11 / RTX 4090 Laptop 16 GB после интеграции M3 и сборки реальных M4-sidecar. Все пути моделей должны быть MDL-проверенными blob-файлами из закреплённого runtime-манифеста. Сначала отдельно проверяется тот же запрос, который передаёт адаптер:

```powershell
$env:HF_HUB_OFFLINE = '1'
$env:TRANSFORMERS_OFFLINE = '1'
$env:HF_DATASETS_OFFLINE = '1'
$ZOut = 'C:\Lumislice\work\output\m5-real-prompt.partial.png'
& $SdCli --diffusion-model $ZImage --vae $Vae --llm $Qwen `
  -p 'single object, full body, plain white background, studio light, 3D figurine, a small dragon' `
  --cfg-scale 1.0 --steps 8 -W 1024 -H 1024 -s 42 `
  --offload-to-cpu -v -o $ZOut
if ($LASTEXITCODE -ne 0) { throw "Z-Image failed: $LASTEXITCODE" }
```

Далее в Lumislice выполняется полный маршрут «По описанию» с запросом `a small dragon`, высотой 100 мм и подготовкой к печати. Приёмочные условия:

- `source.png` декодируется как PNG 1024 × 1024; `matte.png`, `model.stl` и `prepared.stl` существуют, а `resume.json` содержит их хеши и не содержит текст запроса.
- Трассировка этапов имеет порядок `sd start/exit`, `segment start/exit`, `reconstruct start/exit`, native prep. Между этапами `Get-Process sd-cli,lumislice-gen -ErrorAction SilentlyContinue` не возвращает процессов; пик VRAM каждого этапа ниже 15 GiB, а между этапами виден интервал освобождения.
- Повторный запуск с теми же входными хешами не запускает процессы. Изменение запроса, seed, любой ревизии модели, параметров реконструкции или подготовки делает соответствующие cache keys недействительными.
- Отмена по очереди во время `sd`, `segment` и `reconstruct` завершается состоянием «Отменено»; после grace period не остаётся процессов и не появляется модель в сцене. Повтор после отмены использует только целые проверенные intermediates.
- Итоговая модель имеет высоту 100 мм, проходит repair/manifold/thickness checks и добавляется в сцену одной undoable-операцией. CTB v5 и PM4U экспортируются из неё; `UVtoolsCmd --no-progress print-issues` возвращает `Issues: 0` для обоих файлов.

В документируемый результат заносятся реальные prompt/output hashes, тайминги, VRAM trace, логи отмены и снимки GUI. Этот раздел является ручным ROG gate и не подтверждает GPU-выполнение на машине разработки.
