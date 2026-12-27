# Printer and preset data

The TOML files under `crates/lumislice-core/data/` are derived from public manufacturer pages and reference slicer 1.4.1 machine presets. Printer files under `printers/` contain one `[[printer]]` table per machine. `output-formats.toml` records every output suffix offered by each machine and the default format used by Lumislice.

CTB entries use encrypted CTB v5 as the reference slicer 1.4.1 default. Other suffixes retain their format names. The preset has no separate version field; `format_note` records this mapping. Manufacturer values replace conflicting preset values and the affected entry contains a `note`.

## Global defaults

Files under `defaults/` use `[[setting]]` tables with these fields:

- `section`: source configuration group.
- `parameter`: setting name.
- `value`: boolean, number, or string value.

`application.toml` covers editing and layout defaults, `hollowing.toml` covers hollowing and drain holes, and `slicing.toml` covers slicing and rendering defaults.

## Deduplicated profiles

Files under `supports/`, `materials/`, and `anti-alias/` collapse identical parameter sets. Each table has a stable `id` derived from its values and a `machine_count` showing how many machines use it. The `values` array follows the column order below. An empty string marks a value absent from the source profile.

### `supports/profiles.toml`

Each `[[support_profile]]` also has a `name`, such as Light, Medium, or Heavy. Columns, in order:

```text
bottom_support.supportbottomdiameter
bottom_support.supportbottomshape
bottom_support.supportbottomthickness
bottom_support.supporttailtouchdepth
bottom_support.supporttouchtaildiameter
bottom_support.supporttouchtailpoint
bottom_support.supporttouchtailshape
middle_support.supportmiddlediameter
middle_support.supportmiddlediameter2
middle_support.supportmiddlemaxconnectangle
middle_support.supportmiddleshape
middle_support.supportmiddlesmallpillardiameter
middle_support.supportmiddlesmallpillarlowercontactdepth
middle_support.supportmiddlesmallpillarshape
middle_support.supportmiddlesmallpillartouchdiameter
middle_support.supportmiddlesmallpillaruppercontactdepth
raft_support.raft_distance_from_height_model
raft_support.raft_distance_wall_to_model
raft_support.raft_protect_case
raft_support.raftangle
raft_support.raftarearatio
raft_support.raftgridpolylen
raft_support.raftgridwidth
raft_support.raftheight
raft_support.raftshape
raft_support.raftthickness
support_general_para.autoSnapping
support_general_para.autoSupportAvoidHoles
support_general_para.autosupportangle
support_general_para.benablesupportmodelcenter
support_general_para.boundarySupportAdditionMode
support_general_para.bshowsupportguideline
support_general_para.diameterofbossbottom
support_general_para.directAdsorb
support_general_para.distforktohornend
support_general_para.doublePointAdsorb
support_general_para.enhancedAutoSupportMode
support_general_para.generateBidirectionalCrossStructure
support_general_para.heightofboss
support_general_para.littlePillarAdsorb
support_general_para.maxSnappingAngle
support_general_para.maximalsupportcrossspacingxy
support_general_para.mbrealtimeaddsup
support_general_para.middlesupportdistance
support_general_para.minimalsupportcrossspacingz
support_general_para.modelbottomsupportdensity
support_general_para.radiusofadsorption
support_general_para.supportEnhancedAutomaticEnable
support_general_para.supportSpacingDistributionPattern
support_general_para.supportconnminheight
support_general_para.supportcrossdiameter
support_general_para.supportcrossenable
support_general_para.supportcrosswidth
support_general_para.supportdensity
support_general_para.supporthiddenangle
support_general_para.supportinshellenable
support_general_para.supportlengthmin
support_general_para.supportmarginfromedge
support_general_para.supportmaxoffsetfromcontact
support_general_para.supportmaxsmallpillarlength
support_general_para.supportslimattachflag
support_general_para.supportspacingfrommodel
support_general_para.touchtipdistance
support_general_para.triggerheightofLowmidsupdiam
support_general_para.zliftheightinsupportmode
top_support.supporttipdowndiameter
top_support.supporttiplength
top_support.supporttipshape
top_support.supporttiptouchdepth
top_support.supporttipupdiameter
top_support.supporttouchtipdiameter
top_support.supporttouchtipshape
```

### `materials/resin-defaults.toml`

Each table is a `[[resin_profile]]` with these columns:

1. Bottom retract speed, mm/min.
2. Bottom exposure, seconds.
3. Bottom lift height, mm.
4. Bottom lift speed, mm/min.
5. Normal exposure, seconds.
6. Normal retract speed, mm/min.
7. Normal lift height, mm.
8. Normal lift speed, mm/min.
9. Resin price per kilogram.
10. Resin density, g/ml.

### `anti-alias/levels.toml`

Each table is an `[[anti_alias_profile]]` with these columns:

1. Anti-alias level.
2. Anti-alias enabled.
3. Image blur enabled.
4. Bottom light PWM.
5. Edge blur type.
6. Image blur pixels.
7. Maximum gray level.
8. Middle gray level.
9. Minimum gray level.
10. Normal light PWM.
