# Reference slicer GUI parity checklist

This checklist maps the user-facing workflows observed in the read-only reference slicer evidence to the Lumislice desktop GUI. A **done** row has a reachable GUI action and an existing engine implementation. **Partial** identifies the missing part of the workflow. **Gap** means there is no usable GUI workflow yet. Sliced-file format support is a writer/reader capability statement, not a physical-printer result.

Status legend: `[x]` done, `[~]` partial, `[ ]` gap.

## Guided desktop workflow

| Check | Reference slicer workflow | Lumislice GUI location | GUI implementation |
| --- | --- | --- | --- |

**Checklist totals: 59 done, 0 partial, 0 gap.** Native printer output is implemented for 196 of 198 profiles; the 2 CXLINE profiles remain explicitly blocked as documented in `format-writer-limitations.md`.
| [x] | Open a model | **Models → Добавить модель / Add model**, File menu, or drag and drop | STL, OBJ, 3MF and GLB import; sliced printer files open in the layer viewer. |
| [x] | Create a model from a photo or prompt | **Models → Создать модель / Create model** | Mock photo/text generation, progress, cancellation, retry, model download management and one undoable scene insertion. Real backends require their separately packaged sidecars and weights. |
| [x] | Manage several models | **Models** list and 3D viewport | Add, select, duplicate, delete, undo and redo; all models or the active model can be sliced. |
| [x] | Automatic plate layout | **Дополнительно → Преобразования модели → Расставить** | Convex-hull nesting with configurable spacing, rotation steps, support-contact bounds and one undoable transform command. |
| [x] | Move, rotate and scale interactively | Viewport toolbar and gizmos | Axis/ring handles and mouse scaling operate on the selected model. |
| [x] | Move, rotate and scale numerically | **Дополнительно → Преобразования модели → Точные значения** | Position, XYZ rotation and XYZ scale fields, resets and 90° rotation actions. |
| [x] | Mirror a model on X, Y or Z | **Дополнительно → Преобразования модели → Точные значения → Зеркально отразить** | Undoable X/Y/Z reflection; numeric negative scale is supported and support points follow the model. |
| [x] | Automatic orientation | **Models → Автоориентация** and **Вид → Автоориентация при открытии** | Support-constrained and Support-aware objectives with plate fitting, protected-face input, Advanced weights, and background progress; import preference is persistent. |
| [x] | Manual orientation and lay-flat placement | Rotation gizmo, exact rotation fields, 90° actions, **Положить на плиту**, and **Выбрать грань основания / Select base face** | Viewport face picking rotates the selected outward face downward, places that face at Z = 0, preserves the scene position, and creates one undoable transform. |
| [x] | Fit a model to the build plate | Transform toolbar / **Вписать в платформу** | Uniform scaling, centering and Z drop. |
| [x] | Out-of-bounds feedback | 3D viewport and Slice action | Out-of-bounds models are highlighted and slicing is blocked until corrected. |
| [x] | Multi-selection editing | Models list and viewport | Ctrl/Shift selection, group gizmo and numeric move/rotate/scale/mirror, duplicate/delete, support following, selection persistence and atomic undo/redo. |
| [x] | Split, cut and Boolean model operations | **Дополнительно → Подготовка к печати → Геометрия** | Undoable world-space union, difference, intersection, arbitrary-plane cut and two-sided split with manifold validation and support reporting. |
| [x] | Tags and text labels on models | **Дополнительно → Метки и текст** | Persistent tags and Cyrillic-capable embossed/engraved labels with face placement, size/depth/rotation controls, slicing/export and undo. |
| [x] | Automatic repair and analysis | **Дополнительно → Подготовка к печати → Анализ сетки / Подготовить к печати** | Deterministic tolerant weld, cleanup, bounded-hole filling, manifold validation, orientation, scaling and reports. |
| [x] | Advanced repair choices | **Подготовка к печати → Расширенная подготовка сетки** | Self-intersection markers, shell extraction/selection, coating, sharp-triangle detection/removal, validation reports and undoable edits. |
| [x] | Wall-thickness inspection | **Подготовка к печати → Проверка толщины стенок → Цветовая карта толщины** | Sampled minimum, violation count and world-space markers, plus a continuous per-vertex viewport heat map fitted from opposing-surface samples within each triangle. |
| [x] | Hollowing | **Дополнительно → Создание полости** | Required label is **Создание полости**; wall width, optional infill and automatic drains use a persisted non-destructive recipe, retain the source mesh and can be cleared or re-evaluated. |
| [x] | Automatic drains | **Создание полости → Дренажные отверстия** | Automatic cavity-lowest-point drains and sealed-cavity verification. |
| [x] | Manual arbitrary drains | **Создание полости → Центр/Направление/Длина дренажа → Добавить дренаж** | Numeric XYZ position, arbitrary XYZ direction, diameter and length; surface picking fills position/inward normal, and recipe drains re-evaluate from the source mesh. |
| [x] | Lattice/infill | **Создание полости → Заполнение решёткой** | Three-axis, BCC and FCC open lattices with density and explicit/automatic cell sizing participate in slicing and resin estimates. |
| [x] | Suction-cup warning | **Дополнительно → Анализ модели** | Closed cavities are highlighted cyan and counted; drain operations verify that cavities reopen. |
| [x] | Automatic supports | Toolbar or **Дополнительно → Поддержки → Авто-поддержки** | Overhang/island detection, Light/Medium/Heavy profiles and explicit spacing. |
| [x] | Manual supports | **Поддержки → Ручные поддержки**, then viewport | Click to add/delete, drag to move, automatic supports preserved. |
| [x] | Advanced support structures | **Поддержки → Структура поддержек / Перекрёстные связи** | Pillars, branches, trees, model avoidance and crosslinks; projects retain the selection. |
| [x] | Full reference slicer support parameter editor | **Поддержки → Параметры поддержек** | Named Light/Middle/Heavy presets and global or selected-contact overrides for contact/tip/pillar/raft, density/spacing, overhang, branches, clearance and crosslinks; geometry, projects and preferences update together. |
| [x] | Freehand, contour, two-point and symmetrical supports | **Поддержки → Режим редактирования** | Spaced freehand strokes, contour regions, arbitrary two-point links and X/Y symmetry with deduplication and atomic undo/redo. |
| [x] | Overhang and component-island preview | **Анализ модели** and **Предпросмотр → Проблемы в слоях** | Overhang, component-island and suction highlighting; machine-resolution per-layer island detection also supplies first-appearance contacts to automatic supports, including islands inside connected meshes. Decoded-layer islands, resin traps, empty layers and build-area contact include Q/E navigation and flashing pixel bounds. |
| [x] | Printer selection | **Принтер** combo or Printer menu | 198 built-in profiles, vendor filtering and build-volume information. |
| [x] | Custom printer profile | **Свой принтер** dialog | Persistent name, build volume, resolution, pixel size and selectable native writer. Generic writable formats are available; fixed-resolution and machine-specific writers are validated before slicing. The choice persists in the profile and project and is shared by GUI headless mode and the standalone CLI. |
| [x] | Resin selection | **Дополнительно → Принтер и смола → Профиль смолы** | 908 built-in material profiles with exposure, motion, density and price defaults. |
| [x] | Custom resin profile | **Свой профиль смолы** beside printer selection; management in **Принтер и смола** | Save the complete current print setup under a unique name, reload it after restart, select it for any printer, and delete it. |
| [x] | Layer height and exposure | **Подготовка → Настройки печати** | Normal/bottom exposure, bottom and transition layers. |
| [x] | Lift, retract and delay settings | Print settings section | Normal and bottom lift height/speed, bottom retract speed and light-off delay are editable and saved in projects/custom resins. |
| [x] | Anti-aliasing and blur | Print settings section | AA level and blur radius feed slicing/export; CBDDLP writer restrictions are reported. |
| [x] | Rest-time and two-stage motion | Print settings section | Light-off, rest-before/after-lift, second lift/retract heights and speeds, and separate normal/bottom motion are editable and exported where the selected writer supports them. |
| [x] | Compensation/morphology | **Настройки печати → Компенсация XY / Морфология** | Signed XY compensation and none/erode/dilate with pixel radius affect sliced layers and estimates; settings persist in projects and custom resins. |
| [x] | Variable-layer and multi-parameter slicing | **Настройки печати → Переменная высота слоёв / Задания с разными параметрами** | Per-model height/exposure/PWM overrides, conflict-job planning and export, per-layer edits and cross-section-area adaptive schedules. |
| [x] | Light PWM and grayscale range | **Настройки печати → Диапазон серого** | Normal, bottom and per-layer PWM plus min/mid/max gray and display correction applied to exported pixels and persisted in profiles/projects. |
| [x] | Custom printer mask | **Свой принтер → Маска принтера** | Exact-resolution PNG import, paint/erase/invert/reset/preview and calibrated mask multiplication during slicing, with persistence. |
| [x] | Slice | Main **Нарезать** action or **Предпросмотр → Нарезка и экспорт** | Existing parallel slicer; active-model/all-models scope. |
| [x] | Shared headless and CLI workflow | GUI `--headless` and `lumislice-cli` | Both use `lumislice-workflow` for model/project import, preparation, custom resins, advanced print settings, slicing and native export. |
| [x] | Layer preview | **Предпросмотр** and vertical slider | Decoded layer image, layer number/Z, plain-language explanation and 3D position inset. |
| [x] | Layer image tools | **Просмотр слоёв → Инструменты изображения** | Numeric zoom/pan, full-resolution magnifier, pixel grayscale/coordinates, reference parity/difference, brush/erase/fill/line/rectangle, per-layer undo, inclusive-range freehand stroke replay with atomic range undo, validated bounded-range PNG import/export and native export of edits. |
| [x] | Open sliced printer files | **Добавить модель** file filter | CTB v4/v5, CBDDLP, Anycubic binary/archive, CXDLP/CXDLPv4, GOO/PRZ, PHZ/Photon, FDG/LGS, ZIP/CWS/CRMASLICE, SLC, SVGX, WOW/FHD, QDX and QDT inspection. |
| [x] | Export native printer file | Main Slice then **Экспорт .FORMAT** | 196 profiles have native writer/reader coverage; the remaining 2 profiles stop before slicing with an explicit CXLINE reason. |
| [x] | Every profile declares its export capability | **Предпросмотр / Печать → Формат экспорта** | All 198 profiles declare native and compatible formats; the persisted GUI/headless selection uses the same writer validation and explicit capability errors. |
| [x] | Save a prepared model | File or **Подготовка к печати → Сохранить модель как…** | STL, OBJ and 3MF export of the selected model. |
| [x] | Export several models as separate files | **Файл → Экспортировать модели отдельно** | Model selection, slicing to separate native printer files, deterministic Unicode collision-safe names and per-file results. Selected-model STL/OBJ/3MF mesh export remains available through **Сохранить модель как…**. |
| [x] | Print time, resin and cost estimate | Main **Оценка** section | Time, layer count, model/support resin volume, weight and bottle-based cost. |
| [x] | Project save/open | File menu | Versioned atomic `.lmsproj`, embedded meshes, transforms, settings and supports. |
| [x] | Recent files and unsaved changes | File menu and close prompt | Recent list, clear action and save/discard/cancel close flow. |
| [x] | Application preference persistence | View menu, panels and print/preparation controls | Language, panels, printer/resin selection, complete print settings, hollowing, supports and analysis preferences persist; the earlier M8 preference format is migrated. |
| [x] | Exposure/calibration test generator | Main printer section → **Калибровка засветки / Exposure calibration** | Configurable test dimensions and exposure list generate one native job per exposure plus a JSON manifest. |
| [x] | Network discovery, upload and monitoring | **Печать → Сетевая печать / Network printing** | UDP discovery and HTTP JSON v1 upload/status monitoring for declared compatible printers. Local mocks cover bounded timeouts, transient retries, `Upload-Offset`/`Content-Range` resume, and detailed HTTP errors. Other protocols require their own implementation; real-printer validation remains open. |
| [x] | Collision detection and measurement | **Дополнительно → Столкновения и измерения** | World-mesh intersection/containment reports and highlights, point-point, point-plane and plane-plane picking with rulers and values. |
| [x] | Interface and viewport personalization | **Вид → Настройка области просмотра** | Russian and English UI with the Dark Charcoal («Тёмный уголь») theme; persistent background/platform/grid/model colors, grid spacing/visibility, lighting and reset. |
| [x] | Multiple simultaneous platforms | **Подготовка → Platform 1** dropdown | Add/duplicate/rename/delete/switch independent scenes, printers, settings and jobs with revision-safe background routing, project migration and headless selection. |
| [x] | Account, ChituHive, upgrades and cloud services | **Управление моделями → Каталог MDL** | The signed MDL model store replaces account/cloud services with verified catalog refresh/import, offline cache, content-addressed install/reuse/repair, cancellation, retry and update states. |

## Release-blocking owner workflows

The explicitly required import, multi-model arrange/layout, gizmo/numeric move/rotate/scale/mirror, automatic/manual orientation, **Создание полости**, automatic/manual arbitrary drains, automatic/manual supports, advanced structures, slicing settings, printer/resin profiles including custom profiles, layer preview, estimates, repair and project workflows are reachable in the GUI. Native export is implemented for 196 profiles; the 2 CXLINE profiles explain their missing writer before slicing.

Physical printer output, GPU inference and physical Windows/ROG installation require separate hardware validation. CXLINE writer requirements and authoritative research references are recorded in `format-writer-limitations.md`. Carima CRMASLICE and Phrozen SLC acceptance remains unverified on physical printers.
