use crate::util::{normalized_sha256, safe_relative_path, valid_app_id, valid_id};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Schema name written for app manifests.
pub const APP_MODELS_SCHEMA: &str = "meais-app-models/1";
/// Schema name written for model descriptors.
pub const MODEL_SCHEMA: &str = "meais-model/1";

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VramTier {
    Any,
    #[default]
    #[serde(rename = "8gb")]
    Gb8,
    #[serde(rename = "16gb")]
    Gb16,
    #[serde(rename = "24gb")]
    Gb24,
}

impl VramTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Gb8 => "8gb",
            Self::Gb16 => "16gb",
            Self::Gb24 => "24gb",
        }
    }

    pub fn minimum_gib(self) -> f64 {
        match self {
            Self::Any | Self::Gb8 => 0.0,
            Self::Gb16 => 15.5,
            Self::Gb24 => 23.5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LegacyMirror {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub dataset: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl LegacyMirror {
    pub fn url_for(&self, path: &str) -> Result<String> {
        if let Some(url) = self.url.as_deref().filter(|v| !v.is_empty()) {
            return Ok(url.into());
        }
        match self.source.as_deref().unwrap_or("url") {
            "huggingface" | "hf" => {
                let repo = required(&self.repo, "huggingface repo")?;
                let revision = required(&self.revision, "huggingface revision")?;
                let filename = self.filename.as_deref().unwrap_or(path);
                Ok(format!(
                    "https://huggingface.co/{repo}/resolve/{revision}/{filename}"
                ))
            }
            "kaggle" => {
                let owner = required(&self.owner, "kaggle owner")?;
                let dataset = required(&self.dataset, "kaggle dataset")?;
                let filename = self.filename.as_deref().unwrap_or(path);
                Ok(format!(
                    "https://www.kaggle.com/api/v1/datasets/download/{owner}/{dataset}/{filename}"
                ))
            }
            "modelscope" => {
                let repo = required(&self.repo, "modelscope repo")?;
                let revision = self.revision.as_deref().unwrap_or("master");
                let filename = self.filename.as_deref().unwrap_or(path);
                Ok(format!(
                    "https://modelscope.cn/models/{repo}/resolve/{revision}/{filename}"
                ))
            }
            "url" => Err(Error::Manifest("url mirror needs a url".into())),
            other => Err(Error::Manifest(format!(
                "unsupported mirror source {other}"
            ))),
        }
    }
}

fn required<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str> {
    value
        .as_deref()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::Manifest(format!("{name} is required")))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub mirrors: Vec<LegacyMirror>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub on_demand: bool,
    #[serde(default)]
    pub file_groups: Vec<String>,
}

impl ModelFile {
    pub fn urls(&self) -> Result<Vec<String>> {
        self.mirrors
            .iter()
            .map(|mirror| mirror.url_for(&self.path))
            .collect()
    }

    fn validate(&mut self) -> Result<()> {
        safe_relative_path(&self.path)?;
        self.sha256 = normalized_sha256(&self.sha256)?;
        if self.mirrors.is_empty() {
            return Err(Error::Manifest(format!("{} has no mirrors", self.path)));
        }
        for url in self.urls()? {
            if url.trim().is_empty() {
                return Err(Error::Manifest(format!(
                    "{} has an empty mirror URL",
                    self.path
                )));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default, alias = "tier")]
    pub vram_tier: VramTier,
    #[serde(default)]
    pub files: Vec<ModelFile>,
    #[serde(default)]
    pub on_demand: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub min_vram_gib: Option<f64>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub name: BTreeMap<String, String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub share_key: String,
    #[serde(default)]
    pub post_install: Option<Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn default_version() -> String {
    "1".into()
}

impl Model {
    fn validate(&mut self, app: &str) -> Result<()> {
        self.id = self.id.trim().into();
        if !valid_id(&self.id) {
            return Err(Error::Manifest(format!("invalid model id {}", self.id)));
        }
        if !valid_app_id(app) {
            return Err(Error::Manifest(format!("invalid app id {app}")));
        }
        for file in &mut self.files {
            file.validate()?;
        }
        if self.status != "unavailable" && self.files.is_empty() {
            return Err(Error::Manifest(format!("model {} has no files", self.id)));
        }
        if self.min_vram_gib.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return Err(Error::Manifest("min_vram_gib must be non-negative".into()));
        }
        Ok(())
    }

    pub fn available(&self) -> bool {
        self.status != "unavailable"
    }
}

#[derive(Clone, Debug)]
pub struct AppManifest {
    pub app: String,
    pub models: Vec<Model>,
    pub runtimes: Vec<String>,
}

impl AppManifest {
    pub fn from_path(path: &Path, descriptors: &BTreeMap<String, Descriptor>) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        Self::from_slice(&bytes, descriptors).map_err(|error| match error {
            Error::Manifest(message) => Error::Manifest(format!("{}: {message}", path.display())),
            other => other,
        })
    }

    pub fn from_slice(bytes: &[u8], descriptors: &BTreeMap<String, Descriptor>) -> Result<Self> {
        let value: Value =
            serde_json::from_slice(bytes).map_err(|e| Error::Manifest(e.to_string()))?;
        match value.get("schema") {
            Some(Value::Number(number)) if number.as_u64() == Some(1) => parse_schema1(value),
            // Read-compat: old schema name is still accepted.
            Some(Value::String(schema))
                if schema == APP_MODELS_SCHEMA || schema == "voxprint-app-models/1" =>
            {
                parse_app_models(value, descriptors)
            }
            _ => Err(Error::Manifest(
                "schema must be 1 or meais-app-models/1".into(),
            )),
        }
    }

    pub fn models_for_tier(&self, tier: VramTier, requested: Option<&[String]>) -> Vec<&Model> {
        self.models
            .iter()
            .filter(|model| {
                let named = requested.is_some_and(|ids| ids.iter().any(|id| id == &model.id));
                if requested.is_some() && !named {
                    return false;
                }
                if !named && (model.optional || model.on_demand || !model.available()) {
                    return false;
                }
                named || model.vram_tier == VramTier::Any || model.vram_tier == tier
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct Schema1 {
    schema: u8,
    app: String,
    models: Vec<Model>,
    #[serde(default)]
    runtimes: Vec<String>,
}

fn parse_schema1(value: Value) -> Result<AppManifest> {
    let raw: Schema1 = serde_json::from_value(value).map_err(|e| Error::Manifest(e.to_string()))?;
    if raw.schema != 1 {
        return Err(Error::Manifest("schema must be 1".into()));
    }
    let mut manifest = AppManifest {
        app: raw.app,
        models: raw.models,
        runtimes: raw.runtimes,
    };
    let mut seen = BTreeSet::new();
    for model in &mut manifest.models {
        model.validate(&manifest.app)?;
        if !seen.insert((model.id.clone(), model.vram_tier, model.share_key.clone())) {
            return Err(Error::Manifest(format!(
                "duplicate model {} for tier {}",
                model.id,
                model.vram_tier.as_str()
            )));
        }
    }
    Ok(manifest)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictApp {
    schema: String,
    app_id: String,
    tiers: BTreeMap<String, Vec<TierEntry>>,
    runtimes: Vec<String>,
    optional: Vec<OptionalEntry>,
    #[serde(default)]
    post_install: Option<Hook>,
    #[serde(default)]
    hooks: Vec<ModelHook>,
    #[serde(default)]
    unavailable: Vec<UnavailableEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelHook {
    id: String,
    post_install: Hook,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnavailableEntry {
    id: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TierEntry {
    Id(String),
    Selection(Selection),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    id: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    file_groups: Vec<String>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    group: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionalEntry {
    id: String,
    min_vram_gib: Option<f64>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    group: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Hook {
    Argv(ArgvHook),
    Cli(CliHook),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArgvHook {
    argv: Vec<String>,
    timeout_s: f64,
    produces: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliHook {
    cli: String,
    args: Vec<String>,
    #[serde(default)]
    timeout_s: Option<f64>,
    #[serde(default)]
    outputs: Vec<HookOutput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookOutput {
    path: String,
    #[serde(default)]
    sha256: Option<String>,
}

fn parse_app_models(
    value: Value,
    descriptors: &BTreeMap<String, Descriptor>,
) -> Result<AppManifest> {
    let raw: StrictApp = serde_json::from_value(value)
        .map_err(|e| Error::Manifest(format!("strict meais-app-models/1: {e}")))?;
    // Read-compat: old schema name is still accepted.
    if (raw.schema != APP_MODELS_SCHEMA && raw.schema != "voxprint-app-models/1")
        || !valid_app_id(&raw.app_id)
        || raw.tiers.is_empty()
    {
        return Err(Error::Manifest(
            "invalid strict app id, schema, or empty tiers".into(),
        ));
    }
    if let Some(hook) = &raw.post_install {
        validate_hook(hook)?;
    }
    for hook in &raw.hooks {
        if !valid_id(&hook.id) {
            return Err(Error::Manifest("invalid hook model id".into()));
        }
        validate_hook(&hook.post_install)?;
    }
    let mut models = Vec::new();
    for (tier, entries) in raw.tiers {
        let tier = match tier.as_str() {
            "8gb" => VramTier::Gb8,
            "16gb" => VramTier::Gb16,
            "24gb" => VramTier::Gb24,
            _ => return Err(Error::Manifest(format!("unknown VRAM tier {tier}"))),
        };
        for entry in entries {
            let selection = match entry {
                TierEntry::Id(id) => Selection {
                    id,
                    files: vec![],
                    file_groups: vec![],
                    label: String::new(),
                    purpose: String::new(),
                    group: String::new(),
                },
                TierEntry::Selection(selection) => selection,
            };
            models.push(model_from_descriptor(
                &selection,
                tier,
                false,
                None,
                descriptors,
                &raw.app_id,
            )?);
        }
    }
    for optional in raw.optional {
        if optional
            .min_vram_gib
            .is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            return Err(Error::Manifest(
                "optional min_vram_gib must be non-negative".into(),
            ));
        }
        let selection = Selection {
            id: optional.id,
            files: vec![],
            file_groups: vec![],
            label: optional.label,
            purpose: optional.purpose,
            group: optional.group,
        };
        models.push(model_from_descriptor(
            &selection,
            VramTier::Any,
            true,
            optional.min_vram_gib,
            descriptors,
            &raw.app_id,
        )?);
    }
    for row in raw.unavailable {
        if !valid_id(&row.id) || row.reason.is_empty() {
            return Err(Error::Manifest("invalid unavailable model entry".into()));
        }
        if !models.iter().any(|m| m.id == row.id) {
            models.push(Model {
                id: row.id,
                version: default_version(),
                vram_tier: VramTier::Any,
                files: vec![],
                on_demand: false,
                optional: false,
                min_vram_gib: None,
                label: String::new(),
                purpose: String::new(),
                group: String::new(),
                display_name: String::new(),
                name: BTreeMap::new(),
                status: "unavailable".into(),
                reason: row.reason,
                share_key: String::new(),
                post_install: None,
                extra: BTreeMap::new(),
            });
        }
    }
    Ok(AppManifest {
        app: raw.app_id,
        models,
        runtimes: raw.runtimes,
    })
}

fn validate_hook(hook: &Hook) -> Result<()> {
    match hook {
        Hook::Argv(hook) => {
            if hook.argv.is_empty() || hook.timeout_s <= 0.0 || !hook.timeout_s.is_finite() {
                return Err(Error::Manifest(
                    "post_install argv and positive timeout_s are required".into(),
                ));
            }
            for path in &hook.produces {
                safe_relative_path(path)?;
            }
        }
        Hook::Cli(hook) => {
            if hook.cli.is_empty()
                || hook.args.iter().any(|arg| arg.contains('\0'))
                || hook.timeout_s.is_some_and(|v| v <= 0.0 || !v.is_finite())
            {
                return Err(Error::Manifest(
                    "post_install cli and positive timeout are required".into(),
                ));
            }
            for output in &hook.outputs {
                safe_relative_path(&output.path)?;
                if let Some(sha) = &output.sha256 {
                    normalized_sha256(sha)?;
                }
            }
        }
    }
    Ok(())
}

fn model_from_descriptor(
    selection: &Selection,
    tier: VramTier,
    optional: bool,
    min_vram_gib: Option<f64>,
    descriptors: &BTreeMap<String, Descriptor>,
    app: &str,
) -> Result<Model> {
    if !valid_id(&selection.id) {
        return Err(Error::Manifest(format!(
            "invalid model id {}",
            selection.id
        )));
    }
    let descriptor = descriptors.get(&selection.id).ok_or_else(|| {
        Error::Manifest(format!(
            "model {} is not available in the verified index",
            selection.id
        ))
    })?;
    let selected_groups: BTreeSet<&str> =
        selection.file_groups.iter().map(String::as_str).collect();
    for group in &selected_groups {
        if !descriptor
            .file_groups
            .iter()
            .any(|g| g.name.as_deref() == Some(*group))
        {
            return Err(Error::Manifest(format!(
                "model {} has no file group {group}",
                descriptor.id
            )));
        }
    }
    let mut files = Vec::new();
    for file in &descriptor.files {
        let glob_match = selection.files.is_empty()
            || selection
                .files
                .iter()
                .any(|pattern| wildcard_match(pattern, &file.path));
        let group_match = descriptor.file_groups.iter().any(|group| {
            group
                .name
                .as_deref()
                .is_some_and(|name| selected_groups.contains(name))
                && group.paths.contains(&file.path)
        });
        if glob_match || group_match {
            files.push(file.as_model_file(&descriptor.mirrors)?);
        }
    }
    if files.is_empty() {
        return Err(Error::Manifest(format!(
            "file selection for {} matched nothing",
            descriptor.id
        )));
    }
    let mut model = Model {
        id: descriptor.id.clone(),
        version: descriptor.build.tag.clone(),
        vram_tier: tier,
        files,
        on_demand: descriptor.on_demand,
        optional,
        min_vram_gib: min_vram_gib.or(Some(descriptor.tier.min_vram_gib)),
        label: selection.label.clone(),
        purpose: selection.purpose.clone(),
        group: selection.group.clone(),
        display_name: descriptor.display_name.clone(),
        name: BTreeMap::new(),
        status: String::new(),
        reason: String::new(),
        share_key: descriptor
            .mirrors
            .first()
            .map(|m| format!("{}@{}", m.reference, m.revision))
            .unwrap_or_default(),
        post_install: descriptor.post_install.clone(),
        extra: BTreeMap::new(),
    };
    model.validate(app)?;
    Ok(model)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti, mut star, mut retry) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            retry = ti;
        } else if let Some(position) = star {
            pi = position + 1;
            retry += 1;
            ti = retry;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub schema: String,
    pub id: String,
    pub display_name: String,
    pub app_ids: Vec<String>,
    pub task: String,
    pub license: String,
    pub files: Vec<DescriptorFile>,
    pub mirrors: Vec<Source>,
    #[serde(default)]
    pub mirror_policy: Option<MirrorPolicy>,
    #[serde(default)]
    pub file_groups: Vec<FileGroup>,
    #[serde(default)]
    pub prebuilt: Vec<Value>,
    #[serde(default)]
    pub onnx_prebuilt: Option<Value>,
    #[serde(default)]
    pub post_install: Option<Value>,
    pub tier: DescriptorTier,
    pub runtime: DescriptorRuntime,
    pub base_model: String,
    pub card_url: String,
    pub flags: Vec<String>,
    pub on_demand: bool,
    pub build: BuildInfo,
}

impl Descriptor {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let mut descriptor: Self =
            serde_json::from_slice(bytes).map_err(|e| Error::Descriptor(e.to_string()))?;
        descriptor.validate()?;
        Ok(descriptor)
    }

    fn validate(&mut self) -> Result<()> {
        // Read-compat: old schema name is still accepted.
        if (self.schema != MODEL_SCHEMA && self.schema != "voxprint-model/1")
            || !valid_id(&self.id)
            || self.display_name.is_empty()
            || self.app_ids.is_empty()
            || self.files.is_empty()
            || self.mirrors.is_empty()
        {
            return Err(Error::Descriptor(
                "required descriptor fields are missing or invalid".into(),
            ));
        }
        let mut paths = BTreeSet::new();
        for file in &mut self.files {
            safe_relative_path(&file.path).map_err(|e| Error::Descriptor(e.to_string()))?;
            file.sha256 =
                normalized_sha256(&file.sha256).map_err(|e| Error::Descriptor(e.to_string()))?;
            if !paths.insert(file.path.clone()) {
                return Err(Error::Descriptor(format!(
                    "duplicate file path {}",
                    file.path
                )));
            }
            if file.sources.is_empty() {
                file.sources = self.mirrors.clone();
            }
        }
        let mut groups = BTreeSet::new();
        for group in &self.file_groups {
            if group.paths.is_empty() || group.paths.iter().any(|path| !paths.contains(path)) {
                return Err(Error::Descriptor(
                    "file group paths must name descriptor files".into(),
                ));
            }
            if let Some(name) = &group.name {
                if !valid_id(name) || !groups.insert(name.clone()) {
                    return Err(Error::Descriptor(format!(
                        "invalid or duplicate file group {name}"
                    )));
                }
            }
            for path in &group.paths {
                safe_relative_path(path).map_err(|e| Error::Descriptor(e.to_string()))?;
            }
        }
        if self.tier.min_vram_gib < 0.0
            || self.tier.recommended_vram_gib < 0.0
            || self.tier.gpu_min_cc < 0.0
        {
            return Err(Error::Descriptor(
                "VRAM and compute requirements must be non-negative".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub mirror_policy: Option<MirrorPolicy>,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub onnx_prebuilt: Option<Value>,
}

impl DescriptorFile {
    fn as_model_file(&self, mirrors: &[Source]) -> Result<ModelFile> {
        let sources = if self.sources.is_empty() {
            mirrors
        } else {
            &self.sources
        };
        Ok(ModelFile {
            path: self.path.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
            mirrors: sources.iter().map(Source::as_legacy).collect(),
            optional: false,
            on_demand: false,
            file_groups: vec![],
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MirrorPolicy {
    Race,
    StrictPriority,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileGroup {
    #[serde(default)]
    pub name: Option<String>,
    pub paths: Vec<String>,
    #[serde(default)]
    pub mirror_policy: Option<MirrorPolicy>,
    #[serde(default)]
    pub sources: Vec<Source>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: SourceKind,
    #[serde(rename = "ref")]
    pub reference: String,
    pub revision: String,
    #[serde(default)]
    pub ours: bool,
}

impl Source {
    fn as_legacy(&self) -> LegacyMirror {
        LegacyMirror {
            source: Some(
                match self.kind {
                    SourceKind::Hf => "huggingface",
                    SourceKind::Kaggle => "kaggle",
                    SourceKind::Gdrive => "url",
                    SourceKind::Modelscope => "modelscope",
                    SourceKind::Url => "url",
                }
                .into(),
            ),
            url: (self.kind == SourceKind::Url).then(|| self.reference.clone()),
            repo: (self.kind != SourceKind::Url).then(|| self.reference.clone()),
            filename: None,
            revision: Some(self.revision.clone()),
            owner: None,
            dataset: None,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Hf,
    Kaggle,
    Gdrive,
    Modelscope,
    Url,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorTier {
    pub min_vram_gib: f64,
    pub recommended_vram_gib: f64,
    pub gpu_min_cc: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorRuntime {
    pub engine: String,
    pub version_req: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildInfo {
    pub forge_version: String,
    pub tag: String,
    pub date: String,
}
