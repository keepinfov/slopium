//! Package component selection before dependency traversal (`D-204`).
//!
//! This layer only computes activation. It neither discovers source files nor
//! fetches dependencies, so an inactive optional edge cannot cause I/O here.

use crate::codes;
use crate::manifest::validate_package_name;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Features {
    #[serde(default)]
    pub default: BTreeSet<String>,
    #[serde(flatten)]
    pub named: BTreeMap<String, Feature>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Feature {
    #[serde(default)]
    pub modules: BTreeSet<String>,
    #[serde(default)]
    pub dependencies: BTreeSet<String>,
    #[serde(default)]
    pub requires: BTreeSet<String>,
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
}

fn defaults_are_enabled(value: &bool) -> bool {
    *value
}

fn defaults_enabled() -> bool {
    true
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct FeatureRequest {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<String>,
    #[serde(
        default = "defaults_enabled",
        rename = "default-features",
        skip_serializing_if = "defaults_are_enabled"
    )]
    pub default_features: bool,
}

impl Default for FeatureRequest {
    fn default() -> Self {
        Self {
            features: BTreeSet::new(),
            default_features: true,
        }
    }
}

impl FeatureRequest {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// A declining edge cannot undo another edge's default request.
    pub fn merge(&mut self, other: &Self) -> bool {
        let before = self.features.len();
        let defaults_changed = !self.default_features && other.default_features;
        self.features.extend(other.features.iter().cloned());
        self.default_features |= other.default_features;
        before != self.features.len() || defaults_changed
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Activation {
    pub features: BTreeSet<String>,
    /// Optional dependency names enabled by the effective feature closure.
    pub dependencies: BTreeSet<String>,
    pub modules: BTreeSet<String>,
    /// Disabled subtree root -> the feature that owns it, for diagnostic hints.
    pub disabled: BTreeMap<String, String>,
}

fn covers(root: &str, module: &str) -> bool {
    module == root
        || module
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with(':'))
}

fn invalid(message: impl std::fmt::Display) -> String {
    format!("{}: {message}", codes::MANIFEST_FIELD)
}

impl Activation {
    pub fn required_feature(&self, module: &str) -> Option<&str> {
        self.disabled
            .iter()
            .find(|(root, _)| covers(root, module))
            .map(|(_, feature)| feature.as_str())
    }
}

impl Features {
    pub fn is_empty(&self) -> bool {
        self.default.is_empty() && self.named.is_empty()
    }

    /// Validate inactive definitions too: selection must not hide a bad graph.
    pub fn validate(
        &self,
        optional_dependencies: &BTreeSet<String>,
        entry_module: Option<&str>,
    ) -> Result<(), String> {
        let mut owners: BTreeMap<&str, &str> = BTreeMap::new();
        let mut remaining = BTreeMap::new();
        let mut dependents: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (name, feature) in &self.named {
            if name == "default" || validate_package_name(name).is_err() {
                return Err(invalid(format!("invalid feature name `{name}`")));
            }
            for prerequisite in &feature.requires {
                if !self.named.contains_key(prerequisite) {
                    return Err(invalid(format!(
                        "feature `{name}` requires unknown feature `{prerequisite}`"
                    )));
                }
                dependents
                    .entry(prerequisite.as_str())
                    .or_default()
                    .insert(name.as_str());
            }
            remaining.insert(name.as_str(), feature.requires.len());
            for dependency in &feature.dependencies {
                if !optional_dependencies.contains(dependency) {
                    return Err(invalid(format!(
                        "feature `{name}` enables `{dependency}`, which is not an optional dependency"
                    )));
                }
            }
            for module in &feature.modules {
                if module.split(':').any(|part| {
                    part.is_empty()
                        || !part
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                }) {
                    return Err(invalid(format!(
                        "feature `{name}` names invalid module `{module}`"
                    )));
                }
                if entry_module.is_some_and(|entry| covers(module, entry)) {
                    return Err(invalid(format!(
                        "feature `{name}` cannot exclude entry module `{}`",
                        entry_module.unwrap()
                    )));
                }
                if let Some((other, owner)) = owners
                    .iter()
                    .find(|(other, _)| covers(other, module) || covers(module, other))
                {
                    return Err(invalid(format!(
                        "module `{module}` in feature `{name}` overlaps `{other}` in feature `{owner}`"
                    )));
                }
                owners.insert(module.as_str(), name.as_str());
            }
        }
        for name in &self.default {
            if !self.named.contains_key(name) {
                return Err(invalid(format!("default names unknown feature `{name}`")));
            }
        }
        // Iterative removal avoids a manifest-controlled recursive call stack.
        let mut ready: BTreeSet<&str> = remaining
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(name, _)| *name)
            .collect();
        let mut visited = 0;
        while let Some(name) = ready.pop_first() {
            visited += 1;
            if let Some(children) = dependents.get(name) {
                for child in children {
                    let count = remaining.get_mut(child).unwrap();
                    *count -= 1;
                    if *count == 0 {
                        ready.insert(child);
                    }
                }
            }
        }
        if visited != self.named.len() {
            let cycle: Vec<_> = remaining
                .iter()
                .filter(|(_, n)| **n != 0)
                .map(|(name, _)| *name)
                .collect();
            return Err(invalid(format!(
                "cyclic feature prerequisites: {}",
                cycle.join(", ")
            )));
        }
        Ok(())
    }

    pub fn activate(
        &self,
        request: &FeatureRequest,
        optional_dependencies: &BTreeSet<String>,
        entry_module: Option<&str>,
    ) -> Result<Activation, String> {
        self.validate(optional_dependencies, entry_module)?;
        let mut pending = request.features.clone();
        if request.default_features {
            pending.extend(self.default.iter().cloned());
        }
        let mut result = Activation::default();
        while let Some(name) = pending.pop_first() {
            let feature = self
                .named
                .get(&name)
                .ok_or_else(|| invalid(format!("unknown feature `{name}`")))?;
            if result.features.insert(name) {
                pending.extend(feature.requires.iter().cloned());
                result
                    .dependencies
                    .extend(feature.dependencies.iter().cloned());
                result.modules.extend(feature.modules.iter().cloned());
            }
        }
        for (name, feature) in &self.named {
            if !result.features.contains(name) {
                for module in &feature.modules {
                    result.disabled.insert(module.clone(), name.clone());
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|name| (*name).into()).collect()
    }

    fn sample() -> Features {
        toml::from_str(
            r#"
            default = []
            [client]
            modules = ["client"]
            dependencies = ["transport"]
            requires = ["wire"]
            [wire]
            modules = ["wire"]
        "#,
        )
        .unwrap()
    }

    #[test]
    fn base_excludes_only_declared_subtrees_without_activating_edges() {
        let active = sample()
            .activate(
                &FeatureRequest::default(),
                &names(&["transport"]),
                Some("lib"),
            )
            .unwrap();
        assert!(active.features.is_empty() && active.dependencies.is_empty());
        assert_eq!(active.required_feature("client"), Some("client"));
        assert_eq!(active.required_feature("client:tests"), Some("client"));
        assert_eq!(active.required_feature("client2"), None);
        assert_eq!(active.required_feature("read"), None);
    }

    #[test]
    fn explicit_features_close_prerequisites_and_optional_edges() {
        let request = FeatureRequest {
            features: names(&["client"]),
            default_features: false,
        };
        let active = sample()
            .activate(&request, &names(&["transport"]), Some("lib"))
            .unwrap();
        assert_eq!(active.features, names(&["client", "wire"]));
        assert_eq!(active.dependencies, names(&["transport"]));
        assert_eq!(active.modules, names(&["client", "wire"]));
        assert!(active.disabled.is_empty());
    }

    #[test]
    fn defaults_can_be_declined_without_disabling_explicit_requests() {
        let mut features = sample();
        features.default = names(&["wire"]);
        let mut request = FeatureRequest::default();
        assert_eq!(
            features
                .activate(&request, &names(&["transport"]), None)
                .unwrap()
                .features,
            names(&["wire"])
        );
        request.default_features = false;
        assert!(features
            .activate(&request, &names(&["transport"]), None)
            .unwrap()
            .features
            .is_empty());
        request.features.insert("client".into());
        assert_eq!(
            features
                .activate(&request, &names(&["transport"]), None)
                .unwrap()
                .features,
            names(&["client", "wire"])
        );
    }

    #[test]
    fn diamond_requests_only_add_features_and_defaults() {
        let mut request = FeatureRequest {
            features: names(&["wire"]),
            default_features: false,
        };
        let client = FeatureRequest {
            features: names(&["client"]),
            default_features: false,
        };
        assert!(request.merge(&client));
        assert!(!request.merge(&client));
        assert!(request.merge(&FeatureRequest::default()));
        assert!(!request.merge(&client));
        assert!(request.default_features);
        assert_eq!(request.features, names(&["client", "wire"]));
    }

    #[test]
    fn unknown_requests_and_defaults_are_stable_manifest_errors() {
        let mut features = sample();
        let request = FeatureRequest {
            features: names(&["missing"]),
            default_features: false,
        };
        assert!(features
            .activate(&request, &names(&["transport"]), None)
            .unwrap_err()
            .contains("SL1053: unknown feature `missing`"));
        features.default.insert("missing".into());
        assert!(features
            .validate(&names(&["transport"]), None)
            .unwrap_err()
            .contains("default names unknown feature"));
    }

    #[test]
    fn inactive_unknown_prerequisites_cycles_and_edges_are_not_hidden() {
        let mut features = sample();
        features
            .named
            .get_mut("wire")
            .unwrap()
            .requires
            .insert("missing".into());
        assert!(features
            .validate(&names(&["transport"]), None)
            .unwrap_err()
            .contains("requires unknown feature"));
        features.named.get_mut("wire").unwrap().requires = names(&["client"]);
        assert!(features
            .validate(&names(&["transport"]), None)
            .unwrap_err()
            .contains("cyclic feature prerequisites"));
        assert!(sample()
            .validate(&BTreeSet::new(), None)
            .unwrap_err()
            .contains("not an optional dependency"));
    }

    #[test]
    fn module_ownership_cannot_overlap_or_exclude_the_entry() {
        let mut features = sample();
        features.named.get_mut("wire").unwrap().modules = names(&["client:wire"]);
        assert!(features
            .validate(&names(&["transport"]), None)
            .unwrap_err()
            .contains("overlaps"));
        assert!(sample()
            .validate(&names(&["transport"]), Some("client:main"))
            .unwrap_err()
            .contains("cannot exclude entry"));
    }

    #[test]
    fn malformed_names_and_module_paths_are_refused() {
        for module in [
            "",
            "client::wire",
            "../client",
            "client/wire",
            "client:*",
            ":client",
        ] {
            let mut features = sample();
            features.named.get_mut("wire").unwrap().modules = names(&[module]);
            assert!(
                features
                    .validate(&names(&["transport"]), None)
                    .unwrap_err()
                    .contains("invalid module"),
                "{module}"
            );
        }
        for name in ["", "has space", "default"] {
            let mut features = Features::default();
            features.named.insert(name.into(), Feature::default());
            assert!(features
                .validate(&BTreeSet::new(), None)
                .unwrap_err()
                .contains("invalid feature name"));
        }
    }

    #[test]
    fn request_deserialization_matches_explicit_default_opt_out() {
        let ordinary: FeatureRequest =
            toml::from_str("features = [\"client\", \"client\"]").unwrap();
        assert!(ordinary.default_features);
        assert_eq!(ordinary.features, names(&["client"]));
        let declined: FeatureRequest = toml::from_str("default-features = false").unwrap();
        assert!(!declined.default_features && declined.features.is_empty());
    }
}
