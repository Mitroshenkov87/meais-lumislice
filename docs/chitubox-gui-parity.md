# CHITUBOX GUI parity checklist

This checklist maps the user-facing workflows observed in the read-only CHITUBOX evidence to the Lumislice desktop GUI. A **done** row has a reachable GUI action and an existing engine implementation. **Partial** identifies the missing part of the workflow. **Gap** means there is no usable GUI workflow yet. Sliced-file format support is a writer/reader capability statement, not a physical-printer result.

Status legend: `[x]` done, `[~]` partial, `[ ]` gap.

## Guided desktop workflow

| Check | CHITUBOX workflow | Lumislice GUI location | Status and concrete gap |
| --- | --- | --- | --- |
| [x] | Open a model | **Models → Добавить модель / Add model**, File menu, or drag and drop | STL, OBJ, 3MF and GLB import; sliced printer files open in the layer viewer. |
| [x] | Create a model from a photo or prompt | **Models → Создать модель / Create model** | Mock photo/text generation, progress, cancellation, retry, model download management and one undoable scene insertion. Real backends require their separately packaged sidecars and weights. |
| [x] | Manage several models | **Models** list and 3D viewport | Add, select, duplicate, delete, undo and redo; all models or the active model can be sliced. |
| [x] | Automatic plate layout | **Дополнительно → Преобразования модели → Расставить** | Multi-model row layout with plate limits and a 2 mm gap. |
| [x] | Move, rotate and scale interactively | Viewport toolbar and gizmos | Axis/ring handles and mouse scaling operate on the selected model. |
| [x] | Move, rotate and scale numerically | **Дополнительно → Преобразования модели → Точные значения** | Position, XYZ rotation and XYZ scale fields, resets and 90° rotation actions. |
| [x] | Mirror a model on X, Y or Z | **Дополнительно → Преобразования модели → Точные значения → Зеркально отразить** | Undoable X/Y/Z reflection; numeric negative scale is supported and support points follow the model. |
| [x] | Automatic orientation | **Models → Автоориентация** and **Вид → Автоориентация при открытии** | Support-constrained orientation with plate fitting; import preference is persistent. |
| [x] | Manual orientation and lay-flat placement | Rotation gizmo, exact rotation fields, 90° actions and **Положить на плиту** | Direct selection of a model face as the base plane is a remaining refinement. |
| [x] | Fit a model to the build plate | Transform toolbar / **Вписать в платформу** | Uniform scaling, centering and Z drop. |
| [x] | Out-of-bounds feedback | 3D viewport and Slice action | Out-of-bounds models are highlighted and slicing is blocked until corrected. |
| [x] | Multi-selection editing | Models list, exact transforms and 3D viewport | Ctrl toggles and Shift selects a range; move, rotate, scale, mirror, duplicate and delete apply to the selection with one undo/redo action. Supports follow, the active model supplies detail values, and the full selection is saved in projects. |
| [ ] | Split, cut and Boolean model operations | No corresponding GUI control | Geometry operations are absent. |
| [x] | Tags and text labels on models | **Дополнительно → Метки и текст / Tags and text** | Russian and English authoring, Cyrillic outlines, six face placements with offset/rotation, embossed or engraved solid mesh geometry, label removal, undo/redo and editable project persistence. |
| [x] | Automatic repair and analysis | **Дополнительно → Подготовка к печати → Анализ сетки / Подготовить к печати** | Deterministic tolerant weld, cleanup, bounded-hole filling, manifold validation, orientation, scaling and reports. |
| [~] | Advanced repair choices | Preparation section | One deterministic repair route is exposed; separate intersection, shell, coating and sharp-triangle tools are absent. |
| [x] | Wall-thickness inspection | **Подготовка к печати → Проверка толщины стенок** | Sampled minimum, violation count and world-space markers. A continuous viewport heat map is a remaining refinement. |
| [x] | Hollowing | **Дополнительно → Создание полости** | Required label is **Создание полости**; wall width, optional infill and automatic drains are applied through the mesh engine. |
| [x] | Automatic drains | **Создание полости → Дренажные отверстия** | Automatic cavity-lowest-point drains and sealed-cavity verification. |
| [x] | Manual arbitrary drains | **Создание полости → Центр/Направление/Длина дренажа → Добавить дренаж** | Numeric XYZ position, arbitrary XYZ direction, diameter and length. Viewport click placement is a remaining refinement. |
| [x] | Lattice/infill | **Создание полости → Заполнение решёткой** | Three-axis lattice density participates in slicing and resin estimates. Cell-size and multiple lattice-pattern editors are absent. |
| [x] | Suction-cup warning | **Дополнительно → Анализ модели** | Closed cavities are highlighted cyan and counted; drain operations verify that cavities reopen. |
| [x] | Automatic supports | Toolbar or **Дополнительно → Поддержки → Авто-поддержки** | Overhang/island detection, Light/Medium/Heavy profiles and explicit spacing. |
| [x] | Manual supports | **Поддержки → Ручные поддержки**, then viewport | Click to add/delete, drag to move, automatic supports preserved. |
| [x] | Advanced support structures | **Поддержки → Структура поддержек / Перекрёстные связи** | Pillars, branches, trees, model avoidance and crosslinks; projects retain the selection. |
| [~] | Full CHITUBOX support parameter editor | Supports section | Contact/pillar diameters, tip geometry, raft, density and per-contact advanced values are not all editable in the GUI. |
| [~] | Freehand, contour, two-point and symmetrical supports | Supports section | Contact-point editing and generated branches exist; region painting and symmetry are absent. |
| [x] | Overhang and component-island preview | **Анализ модели** | Overhang, component-island and suction highlighting. General per-layer island/pixel editing is absent. |
| [x] | Printer selection | **Принтер** combo or Printer menu | 198 built-in profiles, vendor filtering and build-volume information. |
| [x] | Custom printer profile | **Свой принтер** dialog | Persistent name, build volume, resolution and pixel size; output is CBDDLP. |
| [x] | Resin selection | **Дополнительно → Принтер и смола → Профиль смолы** | 908 built-in material profiles with exposure, motion, density and price defaults. |
| [x] | Custom resin profile | **Свой профиль смолы** beside printer selection; management in **Принтер и смола** | Save the complete current print setup under a unique name, reload it after restart, select it for any printer, and delete it. |
| [x] | Layer height and exposure | **Дополнительно → Настройки печати** | Normal/bottom exposure, bottom and transition layers. |
| [x] | Lift, retract and delay settings | Print settings section | Normal and bottom lift height/speed, bottom retract speed and light-off delay are editable and saved in projects/custom resins. |
| [x] | Anti-aliasing and blur | Print settings section | AA level and blur radius feed slicing/export; CBDDLP writer restrictions are reported. |
| [x] | Rest-time and two-stage motion | Print settings section | Light-off, rest-before/after-lift, second lift/retract heights and speeds, and separate normal/bottom motion are editable and exported where the selected writer supports them. |
| [x] | Compensation/morphology | **Настройки печати → Компенсация XY / Морфология** | Signed XY compensation and none/erode/dilate with pixel radius affect sliced layers and estimates; settings persist in projects and custom resins. |
| [~] | Variable-layer and multi-parameter slicing | **Настройки печати → Переменная высота слоёв / Изменения слоёв** | Height changes from a chosen layer and per-layer exposure/PWM edits are available. Per-model and cross-section-area parameter jobs remain absent. |
| [~] | Light PWM and grayscale range | Print settings section and per-layer editor | Normal, bottom and per-layer PWM are implemented; min/mid/max gray and display correction are absent. |
| [ ] | Custom printer mask | No corresponding GUI control | Mask authoring is absent. |
| [x] | Slice | Main **Нарезать** action or Slice/export section | Existing parallel slicer; active-model/all-models scope. |
| [x] | Shared headless and CLI workflow | GUI `--headless` and `lumislice-cli` | Both use `lumislice-workflow` for model/project import, preparation, custom resins, advanced print settings, slicing and native export. |
| [x] | Layer preview | **Просмотр слоёв**, viewport mode and vertical slider | Decoded layer image, layer number/Z, plain-language explanation and 3D position inset. |
| [~] | Layer image tools | Layer preview | Magnifier, numeric zoom, grayscale inspection, parity difference and pixel editing are absent. |
| [x] | Open sliced printer files | **Добавить модель** file filter | CTB v4/v5, CBDDLP, PM4U/PM7/PM7M/PWSZ/PP1/PP1M inspection. |
| [x] | Export native printer file | Main Slice then **Экспорт .FORMAT** | CTB v4/v5, CBDDLP, PM4U, PM7, PM7M, PWSZ, PP1 and PP1M writers. |
| [~] | Every profile declares its export capability | Printer selection, Slice and Export hover text | Supported native writers are listed above. Other profile formats are blocked before slicing with the required extension in the message; alternate-format selection is absent. |
| [x] | Save a prepared model | File or **Подготовка к печати → Сохранить модель как…** | STL, OBJ and 3MF export of the selected model. |
| [~] | Export several models as separate files | Save Model As | The selected model exports individually; a batch multi-file dialog is absent. |
| [x] | Print time, resin and cost estimate | Main **Оценка** section | Time, layer count, model/support resin volume, weight and bottle-based cost. |
| [x] | Project save/open | File menu | Versioned atomic `.lmsproj`, embedded meshes, transforms, settings and supports. |
| [x] | Recent files and unsaved changes | File menu and close prompt | Recent list, clear action and save/discard/cancel close flow. |
| [x] | Application preference persistence | View menu, panels and print/preparation controls | Language, panels, printer/resin selection, complete print settings, hollowing, supports and analysis preferences persist; the earlier M8 preference format is migrated. |
| [x] | Exposure/calibration test generator | Main printer section → **Калибровка засветки / Exposure calibration** | Configurable test dimensions and exposure list generate one native job per exposure plus a JSON manifest. |
| [x] | Network discovery, upload and monitoring | Main printer section → **Сетевая печать / Network printing** | UDP discovery and HTTP JSON v1 upload/status monitoring for declared compatible printers. Other protocols require their own implementation and validation. |
| [~] | Collision detection and measurement | Viewport bounds and model dimensions | Build-volume bounds are checked; model-to-model collision, point/plane measurement and ruler tools are absent. |
| [~] | Interface and viewport personalization | **Вид → Язык интерфейса** and **Маракуя** theme | Russian and English UI with the Маракуя theme; platform/grid/color/lighting editors are absent. |
| [~] | Multiple simultaneous platforms | Single build plate | One scene/build plate per project. |
| [ ] | Account, ChituHive, upgrades and cloud services | No corresponding GUI control | Lumislice has no account/cloud/model-store workflow; local preparation and slicing remain available offline. |

## Release-blocking owner workflows

The explicitly required import, multi-model arrange/layout, gizmo/numeric move/rotate/scale/mirror, automatic/manual orientation, **Создание полости**, automatic/manual arbitrary drains, automatic/manual supports, advanced structures, slicing settings, printer/resin profiles including custom profiles, layer preview, estimates, repair and project workflows are reachable in the GUI. Export is complete for the implemented native writers; every other selected profile explains its blocked extension before slicing.

Remaining gaps above are intentionally precise: they are not represented as completed parity. Hardware discovery/printing, physical printer output, GPU inference and physical Windows/ROG installation require separate hardware validation.
