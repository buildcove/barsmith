use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::info;

use crate::formula::parse_expression;

pub const RUN_POLICY_DIR: &str = "policies";
pub const RUN_POLICY_ACTIVE_FILE: &str = "active.json";
const ACTIVE_KIND: &str = "barsmith_run_policy_active_set";
const POLICY_KIND: &str = "barsmith_run_policy";
const RUN_POLICY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default)]
pub struct RunCatalogPolicy {
    pub excluded_features: BTreeSet<String>,
    pub enumeration_compat_features: BTreeSet<String>,
}

impl RunCatalogPolicy {
    pub fn is_empty(&self) -> bool {
        self.excluded_features.is_empty() && self.enumeration_compat_features.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct ActiveRunPolicySet {
    pub policy_ids: Vec<String>,
    pub excluded_features: Vec<String>,
    pub enumeration_compat_features: Vec<String>,
}

impl ActiveRunPolicySet {
    pub fn excluded_feature_set(&self) -> HashSet<String> {
        self.excluded_features.iter().cloned().collect()
    }
}

#[derive(Debug, Deserialize)]
struct ActiveRunPolicyFile {
    schema_version: u32,
    kind: String,
    active_policies: Vec<ActivePolicyRef>,
}

#[derive(Debug, Deserialize)]
struct ActivePolicyRef {
    id: String,
    file: PathBuf,
    sha256: String,
    #[serde(default = "default_required")]
    required: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RunPolicyFile {
    schema_version: u32,
    kind: String,
    policy_id: String,
    #[serde(default)]
    status: String,
    #[serde(rename = "type")]
    policy_type: String,
    run: RunPolicyBinding,
    search_space: SearchSpacePolicy,
    resume: ResumePolicy,
    #[serde(default)]
    audit: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct RunPolicyBinding {
    run_identity_hash: String,
    csv_hash: String,
    catalog_hash: String,
    target: String,
    direction: String,
    #[serde(default)]
    dataset_id: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
struct SearchSpacePolicy {
    #[serde(default)]
    excluded_features: Vec<ExcludedFeature>,
    #[serde(default)]
    enumeration_compat_features: Vec<EnumerationCompatFeature>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct ExcludedFeature {
    name: String,
    #[serde(default = "default_skip_mode")]
    mode: String,
    reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct EnumerationCompatFeature {
    name: String,
    reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct ResumePolicy {
    preserve_enumeration_offset: bool,
    #[serde(default)]
    allow_catalog_hash_mismatch: bool,
}

#[derive(Debug, Deserialize)]
struct ManifestProjection {
    run_identity_hash: String,
    csv_hash: String,
    identity: ManifestIdentityProjection,
}

#[derive(Debug, Deserialize)]
struct ManifestIdentityProjection {
    direction: String,
    target: String,
    catalog_hash: Option<String>,
}

fn default_required() -> bool {
    true
}

fn default_skip_mode() -> String {
    "skip_future_formulas_and_filter_reports".to_string()
}

pub fn load_catalog_policy(output_dir: &Path) -> Result<RunCatalogPolicy> {
    let policies = load_policy_files(output_dir)?;
    let mut catalog_policy = RunCatalogPolicy::default();

    for policy in policies {
        validate_policy_shape(&policy)?;
        for feature in policy.search_space.excluded_features {
            catalog_policy.excluded_features.insert(feature.name);
        }
        for feature in policy.search_space.enumeration_compat_features {
            catalog_policy
                .enumeration_compat_features
                .insert(feature.name);
        }
    }

    Ok(catalog_policy)
}

pub fn load_active_run_policies(output_dir: &Path) -> Result<Option<ActiveRunPolicySet>> {
    let policies = load_policy_files(output_dir)?;
    if policies.is_empty() {
        return Ok(None);
    }

    let manifest = load_manifest(output_dir)?;
    let mut policy_ids = Vec::new();
    let mut excluded = BTreeSet::new();
    let mut enumeration_compat = BTreeSet::new();

    for policy in policies {
        validate_policy_shape(&policy)?;
        validate_policy_binding(&policy, &manifest)?;
        policy_ids.push(policy.policy_id.clone());
        for feature in policy.search_space.excluded_features {
            excluded.insert(feature.name);
        }
        for feature in policy.search_space.enumeration_compat_features {
            enumeration_compat.insert(feature.name);
        }
    }

    let set = ActiveRunPolicySet {
        policy_ids,
        excluded_features: excluded.into_iter().collect(),
        enumeration_compat_features: enumeration_compat.into_iter().collect(),
    };

    if !set.excluded_features.is_empty() || !set.enumeration_compat_features.is_empty() {
        info!(
            policies = ?set.policy_ids,
            excluded_features = ?set.excluded_features,
            enumeration_compat_features = ?set.enumeration_compat_features,
            "Active Barsmith run policy loaded"
        );
    }

    Ok(Some(set))
}

pub fn formula_references_any_feature(expression: &str, features: &HashSet<String>) -> bool {
    if features.is_empty() {
        return false;
    }

    let Ok(clauses) = parse_expression(expression) else {
        return features.iter().any(|feature| expression.contains(feature));
    };

    clauses.iter().any(|clause| {
        features.contains(&clause.left)
            || clause
                .right
                .as_deref()
                .is_some_and(|right| features.contains(right))
    })
}

pub fn sql_exclusion_filter(output_dir: &Path) -> Result<Option<String>> {
    let Some(policies) = load_active_run_policies(output_dir)? else {
        return Ok(None);
    };
    if policies.excluded_features.is_empty() {
        return Ok(None);
    }

    let clauses = policies
        .excluded_features
        .iter()
        .map(|feature| {
            let escaped = feature.replace('\'', "''");
            format!("combination NOT LIKE '%{escaped}%'")
        })
        .collect::<Vec<_>>();
    Ok(Some(clauses.join(" AND ")))
}

fn load_policy_files(output_dir: &Path) -> Result<Vec<RunPolicyFile>> {
    let active_path = output_dir.join(RUN_POLICY_DIR).join(RUN_POLICY_ACTIVE_FILE);
    if !active_path.exists() {
        return Ok(Vec::new());
    }

    let raw = fs::read_to_string(&active_path)
        .with_context(|| format!("Unable to read {}", active_path.display()))?;
    let active: ActiveRunPolicyFile = serde_json::from_str(&raw)
        .with_context(|| format!("Unable to parse {}", active_path.display()))?;
    if active.schema_version != RUN_POLICY_SCHEMA_VERSION {
        bail!(
            "{} uses unsupported schema_version {}",
            active_path.display(),
            active.schema_version
        );
    }
    if active.kind != ACTIVE_KIND {
        bail!(
            "{} has kind '{}', expected '{}'",
            active_path.display(),
            active.kind,
            ACTIVE_KIND
        );
    }

    let policy_dir = active_path
        .parent()
        .ok_or_else(|| anyhow!("policy active file has no parent directory"))?;
    let mut policies = Vec::new();
    for policy_ref in active.active_policies {
        if !policy_ref.required {
            continue;
        }
        validate_relative_policy_path(&policy_ref.file, &policy_ref.id)?;
        let path = policy_dir.join(&policy_ref.file);
        let raw = fs::read(&path).with_context(|| format!("Unable to read {}", path.display()))?;
        let actual_hash = hex::encode(Sha256::digest(&raw));
        if actual_hash != policy_ref.sha256 {
            bail!(
                "Run policy '{}' hash mismatch: expected {}, got {}",
                policy_ref.id,
                policy_ref.sha256,
                actual_hash
            );
        }
        let policy: RunPolicyFile = serde_json::from_slice(&raw)
            .with_context(|| format!("Unable to parse {}", path.display()))?;
        if policy.policy_id != policy_ref.id {
            bail!(
                "Run policy file {} declares policy_id '{}' but active set references '{}'",
                path.display(),
                policy.policy_id,
                policy_ref.id
            );
        }
        policies.push(policy);
    }

    Ok(policies)
}

fn validate_relative_policy_path(path: &Path, id: &str) -> Result<()> {
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::RootDir))
    {
        bail!("Run policy '{id}' must reference a file inside the policies directory");
    }
    Ok(())
}

fn validate_policy_shape(policy: &RunPolicyFile) -> Result<()> {
    if policy.schema_version != RUN_POLICY_SCHEMA_VERSION {
        bail!(
            "Run policy '{}' uses unsupported schema_version {}",
            policy.policy_id,
            policy.schema_version
        );
    }
    if policy.kind != POLICY_KIND {
        bail!(
            "Run policy '{}' has kind '{}', expected '{}'",
            policy.policy_id,
            policy.kind,
            POLICY_KIND
        );
    }
    if policy.policy_type != "resume_safe_exclusion" {
        bail!(
            "Run policy '{}' uses unsupported type '{}'",
            policy.policy_id,
            policy.policy_type
        );
    }
    if policy.status != "active" {
        bail!(
            "Run policy '{}' has status '{}'; only active policies are executable",
            policy.policy_id,
            policy.status
        );
    }
    if !policy.resume.preserve_enumeration_offset {
        bail!(
            "Run policy '{}' must preserve enumeration offsets for resume-safe exclusions",
            policy.policy_id
        );
    }
    if policy.resume.allow_catalog_hash_mismatch {
        bail!(
            "Run policy '{}' cannot allow catalog hash mismatch while preserving resume offsets",
            policy.policy_id
        );
    }

    for feature in &policy.search_space.excluded_features {
        if feature.name.trim().is_empty() {
            bail!(
                "Run policy '{}' has an empty excluded feature",
                policy.policy_id
            );
        }
        if feature.mode != "skip_future_formulas_and_filter_reports" {
            bail!(
                "Run policy '{}' excludes feature '{}' with unsupported mode '{}'",
                policy.policy_id,
                feature.name,
                feature.mode
            );
        }
        if feature.reason.trim().is_empty() {
            bail!(
                "Run policy '{}' excluded feature '{}' needs a reason",
                policy.policy_id,
                feature.name
            );
        }
    }

    for feature in &policy.search_space.enumeration_compat_features {
        if feature.name.trim().is_empty() {
            bail!(
                "Run policy '{}' has an empty enumeration compatibility feature",
                policy.policy_id
            );
        }
        if feature.reason.trim().is_empty() {
            bail!(
                "Run policy '{}' enumeration compatibility feature '{}' needs a reason",
                policy.policy_id,
                feature.name
            );
        }
    }

    Ok(())
}

fn load_manifest(output_dir: &Path) -> Result<ManifestProjection> {
    let path = output_dir.join(crate::run_identity::RUN_MANIFEST_FILE);
    let raw =
        fs::read_to_string(&path).with_context(|| format!("Unable to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("Unable to parse {}", path.display()))
}

fn validate_policy_binding(policy: &RunPolicyFile, manifest: &ManifestProjection) -> Result<()> {
    let binding = &policy.run;
    if binding.run_identity_hash != manifest.run_identity_hash {
        bail!(
            "Run policy '{}' is bound to run_identity_hash {}, but manifest has {}",
            policy.policy_id,
            binding.run_identity_hash,
            manifest.run_identity_hash
        );
    }
    if binding.csv_hash != manifest.csv_hash {
        bail!(
            "Run policy '{}' is bound to csv_hash {}, but manifest has {}",
            policy.policy_id,
            binding.csv_hash,
            manifest.csv_hash
        );
    }
    if binding.catalog_hash != manifest.identity.catalog_hash.as_deref().unwrap_or("") {
        bail!(
            "Run policy '{}' is bound to catalog_hash {}, but manifest has {:?}",
            policy.policy_id,
            binding.catalog_hash,
            manifest.identity.catalog_hash
        );
    }
    if binding.target != manifest.identity.target {
        bail!(
            "Run policy '{}' is bound to target {}, but manifest has {}",
            policy.policy_id,
            binding.target,
            manifest.identity.target
        );
    }
    if binding.direction != manifest.identity.direction {
        bail!(
            "Run policy '{}' is bound to direction {}, but manifest has {}",
            policy.policy_id,
            binding.direction,
            manifest.identity.direction
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formula_feature_matching_uses_parsed_clause_names() {
        let mut features = HashSet::new();
        features.insert("momentum_score".to_string());

        assert!(formula_references_any_feature(
            "rsi_14>50 && momentum_score>=0.2",
            &features
        ));
        assert!(!formula_references_any_feature(
            "some_momentum_score_shadow && rsi_14>50",
            &features
        ));
    }
}
