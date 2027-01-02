//! `Slopium.lock` — the resolved graph, written down.
//!
//! The file is rendered by hand rather than serialized, because its whole value
//! is that it diffs cleanly: a fixed field order, packages sorted by name, and
//! no table reordering when a dependency is added. It records paths relative to
//! itself, so a checkout at a different absolute path locks identically.
//!
//! A package whose bytes cannot change under the lock records a `checksum` —
//! the digest of its archive (`D-039`), which is what a vendored or stored copy
//! is checked against before anything reads it. A path dependency records none:
//! it is a working tree, and hashing one would rewrite the lock on every
//! keystroke.

use crate::codes;
use crate::features::FeatureRequest;
use crate::resolve::ResolvedPackage;
use crate::sha256::Digest;
use crate::source::SourceId;
use crate::version::Version;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

/// The name of the lockfile, everywhere it is looked for.
pub const LOCK_FILE: &str = "Slopium.lock";

/// The lockfile format version, bumped when the shape of the file changes.
/// Version 2 added `checksum`; version 3 records effective package features.
pub const LOCK_FORMAT: u32 = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LockedPackage {
    pub name: String,
    pub version: Version,
    pub source: String,
    pub dependencies: Vec<String>,
    pub features: Vec<String>,
    /// Absent for a working tree, which has no bytes to pin.
    pub checksum: Option<Digest>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Lockfile {
    pub format: u32,
    /// Root intent is distinct from features enabled by incoming edges.
    pub root_features: BTreeMap<String, FeatureRequest>,
    /// Sorted by name; a name is unique in a resolved graph (`D-036`).
    pub packages: Vec<LockedPackage>,
}

impl Lockfile {
    /// Describe a resolved graph, with path sources written relative to `base`.
    ///
    /// The graph is the whole workspace's, not one package's: members share a
    /// lock, so building one member must not rewrite what another recorded.
    pub fn from_packages(
        packages: &std::collections::BTreeMap<String, ResolvedPackage>,
        base: &Path,
    ) -> Self {
        let mut packages = packages
            .values()
            .map(|package| LockedPackage {
                name: package.id.name.clone(),
                version: package.id.version.clone(),
                source: match &package.id.source {
                    SourceId::Path(path) => {
                        format!("path+{}", render_path(&relative_to(base, path)))
                    }
                    other => other.to_lock_field(),
                },
                dependencies: {
                    let mut names = package.dependencies.clone();
                    names.sort();
                    names.dedup();
                    names
                },
                features: package.activation.features.iter().cloned().collect(),
                checksum: package.checksum,
            })
            .collect::<Vec<_>>();
        packages.sort_by(|left, right| left.name.cmp(&right.name));
        Self {
            format: LOCK_FORMAT,
            root_features: BTreeMap::new(),
            packages,
        }
    }

    pub fn render(&self) -> String {
        let mut output = String::new();
        let _ = writeln!(
            output,
            "# Written by slopium. Do not edit by hand.\nversion = {}",
            self.format
        );
        for (name, request) in &self.root_features {
            let features = request
                .features
                .iter()
                .map(|name| quote(name))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                output,
                "\n[root-features.{}]\nfeatures = [{features}]\ndefault-features = {}",
                quote(name),
                request.default_features
            );
        }
        for package in &self.packages {
            let _ = write!(
                output,
                "\n[[package]]\nname = {}\nversion = {}\nsource = {}\n",
                quote(&package.name),
                quote(&package.version.to_string()),
                quote(&package.source),
            );
            if let Some(checksum) = &package.checksum {
                let _ = writeln!(output, "checksum = {}", quote(&checksum.to_string()));
            }
            if self.format >= 3 {
                let features = package
                    .features
                    .iter()
                    .map(|name| quote(name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(output, "features = [{features}]");
            }
            if package.dependencies.is_empty() {
                let _ = writeln!(output, "dependencies = []");
            } else {
                let _ = writeln!(output, "dependencies = [");
                for dependency in &package.dependencies {
                    let _ = writeln!(output, "    {},", quote(dependency));
                }
                let _ = writeln!(output, "]");
            }
        }
        output
    }

    /// Parse a lockfile. Anything the current format does not understand is an
    /// error rather than something to guess at — a lock that is half believed
    /// is worse than no lock.
    pub fn parse(text: &str) -> Result<Self, String> {
        let document: toml::Value = toml::from_str(text).map_err(|error| {
            format!(
                "{}: cannot parse `{LOCK_FILE}`: {error}",
                codes::LOCK_MALFORMED
            )
        })?;
        let format = document
            .get("version")
            .and_then(toml::Value::as_integer)
            .ok_or_else(|| {
                format!(
                    "{}: `{LOCK_FILE}` has no `version` field",
                    codes::LOCK_MALFORMED
                )
            })?;
        if format != 2 && format != i64::from(LOCK_FORMAT) {
            return Err(format!(
                "{}: `{LOCK_FILE}` is version {format} and this slopium writes version {LOCK_FORMAT}",
                codes::LOCK_FORMAT
            ));
        }

        let mut root_features = BTreeMap::new();
        if let Some(value) = document.get("root-features") {
            if format < 3 {
                return Err(format!(
                    "{}: `{LOCK_FILE}` version 2 cannot describe root features",
                    codes::LOCK_MALFORMED
                ));
            }
            let table = value.as_table().ok_or_else(|| {
                format!(
                    "{}: `{LOCK_FILE}` root-features must be a table",
                    codes::LOCK_MALFORMED
                )
            })?;
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct RootRequest {
                features: Vec<String>,
                #[serde(rename = "default-features")]
                default_features: bool,
            }
            for (name, value) in table {
                crate::manifest::validate_package_name(name).map_err(|error| {
                    format!("{}: `{LOCK_FILE}`: {error}", codes::LOCK_MALFORMED)
                })?;
                let request: RootRequest = value.clone().try_into().map_err(|error| {
                    format!(
                        "{}: `{LOCK_FILE}` root request `{name}`: {error}",
                        codes::LOCK_MALFORMED
                    )
                })?;
                for feature in &request.features {
                    crate::manifest::validate_package_name(feature).map_err(|error| {
                        format!("{}: `{LOCK_FILE}`: {error}", codes::LOCK_MALFORMED)
                    })?;
                }
                if request.features.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return Err(format!(
                        "{}: `{LOCK_FILE}` root features must be sorted and unique",
                        codes::LOCK_MALFORMED
                    ));
                }
                root_features.insert(
                    name.clone(),
                    FeatureRequest {
                        features: request.features.into_iter().collect(),
                        default_features: request.default_features,
                    },
                );
            }
        }
        let mut packages = Vec::new();
        for entry in document
            .get("package")
            .and_then(toml::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let field = |name: &str| -> Result<String, String> {
                entry
                    .get(name)
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        format!(
                            "{}: `{LOCK_FILE}` has a package without `{name}`",
                            codes::LOCK_MALFORMED
                        )
                    })
            };
            let name = field("name")?;
            let version = Version::parse(&field("version")?)?;
            let source = field("source")?;
            SourceId::from_lock_field(&source).map_err(|error| {
                format!(
                    "{}: `{LOCK_FILE}`: package `{name}`: {error}",
                    codes::LOCK_MALFORMED
                )
            })?;
            let features = if format >= 3 {
                let values = entry
                    .get("features")
                    .and_then(toml::Value::as_array)
                    .ok_or_else(|| {
                        format!(
                            "{}: `{LOCK_FILE}`: package `{name}` has no `features` array",
                            codes::LOCK_MALFORMED
                        )
                    })?;
                let mut features = Vec::new();
                for value in values {
                    let feature = value.as_str().ok_or_else(|| {
                        format!(
                            "{}: `{LOCK_FILE}`: package `{name}` has a non-string feature",
                            codes::LOCK_MALFORMED
                        )
                    })?;
                    crate::manifest::validate_package_name(feature).map_err(|error| {
                        format!("{}: `{LOCK_FILE}`: {error}", codes::LOCK_MALFORMED)
                    })?;
                    if features
                        .last()
                        .is_some_and(|last: &String| last.as_str() >= feature)
                    {
                        return Err(format!("{}: `{LOCK_FILE}`: package `{name}` features must be sorted and unique", codes::LOCK_MALFORMED));
                    }
                    features.push(feature.to_owned());
                }
                features
            } else {
                if entry.get("features").is_some() {
                    return Err(format!(
                        "{}: `{LOCK_FILE}` version 2 cannot describe features",
                        codes::LOCK_MALFORMED
                    ));
                }
                Vec::new()
            };
            let dependencies = entry
                .get("dependencies")
                .and_then(toml::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let checksum = match entry.get("checksum") {
                Some(value) => Some(
                    value
                        .as_str()
                        .ok_or_else(|| {
                            format!(
                                "{}: `{LOCK_FILE}`: package `{name}` has a non-string `checksum`",
                                codes::LOCK_MALFORMED
                            )
                        })
                        .and_then(|text| {
                            Digest::parse(text).map_err(|error| {
                                format!(
                                    "{}: `{LOCK_FILE}`: package `{name}`: {error}",
                                    codes::LOCK_MALFORMED
                                )
                            })
                        })?,
                ),
                None => None,
            };
            packages.push(LockedPackage {
                name,
                version,
                source,
                dependencies,
                features,
                checksum,
            });
        }
        packages.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(Self {
            format: format as u32,
            root_features,
            packages,
        })
    }
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Render a path with forward slashes, so a lock is the same text everywhere.
fn render_path(path: &Path) -> String {
    let rendered = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if rendered.is_empty() {
        ".".to_owned()
    } else {
        rendered
    }
}

/// `path` expressed relative to `base`, falling back to the absolute path when
/// the two share no prefix — a dependency on another filesystem is unusual but
/// not an error.
fn relative_to(base: &Path, path: &Path) -> PathBuf {
    let normalize = |value: &Path| -> Vec<String> {
        value
            .components()
            .filter(|component| !matches!(component, Component::CurDir))
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect()
    };
    let base_parts = normalize(base);
    let path_parts = normalize(path);
    if base.is_absolute() != path.is_absolute() {
        return path.to_path_buf();
    }
    let shared = base_parts
        .iter()
        .zip(path_parts.iter())
        .take_while(|(left, right)| left == right)
        .count();
    if shared == 0 && path.is_absolute() {
        return path.to_path_buf();
    }
    let mut relative = PathBuf::new();
    for _ in shared..base_parts.len() {
        relative.push("..");
    }
    for part in &path_parts[shared..] {
        relative.push(part);
    }
    relative
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, version: &str, source: &str, dependencies: &[&str]) -> LockedPackage {
        LockedPackage {
            features: Vec::new(),
            name: name.to_owned(),
            version: Version::parse(version).unwrap(),
            source: source.to_owned(),
            dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
            checksum: (source == "toolchain").then(|| crate::sha256::sha256(name.as_bytes())),
        }
    }

    fn sample() -> Lockfile {
        Lockfile {
            format: LOCK_FORMAT,
            root_features: BTreeMap::new(),
            packages: vec![
                package("application", "1.0.0", "path+.", &["mathlib", "std"]),
                package("foundation", "1.2.0", "path+../foundation", &[]),
                package("mathlib", "1.0.0", "path+../mathlib", &["foundation"]),
                package("std", "0.3.7", "toolchain", &[]),
            ],
        }
    }

    #[test]
    fn rendering_round_trips() {
        let lock = sample();
        assert_eq!(Lockfile::parse(&lock.render()).unwrap(), lock);
    }

    #[test]
    fn rendering_is_stable() {
        let lock = sample();
        assert_eq!(lock.render(), lock.render());
        assert!(lock.render().starts_with("# Written by slopium."));
    }

    /// The point of the file is that it diffs cleanly, so the exact bytes are
    /// part of the contract.
    #[test]
    fn the_rendered_shape_is_the_documented_one() {
        let lock = Lockfile {
            format: LOCK_FORMAT,
            root_features: BTreeMap::new(),
            packages: vec![package("std", "0.3.7", "toolchain", &[])],
        };
        assert_eq!(
            lock.render(),
            "# Written by slopium. Do not edit by hand.\nversion = 3\n\n[[package]]\nname = \"std\"\nversion = \"0.3.7\"\nsource = \"toolchain\"\nchecksum = \"a7f5397443359ea76c50be82c77f1f893a060925b51a332cc5da906f83d3344e\"\nfeatures = []\ndependencies = []\n"
        );
    }

    #[test]
    fn packages_are_sorted_however_they_arrive() {
        let text = sample().render();
        let reversed = Lockfile {
            format: LOCK_FORMAT,
            root_features: BTreeMap::new(),
            packages: sample().packages.into_iter().rev().collect(),
        };
        assert_eq!(Lockfile::parse(&reversed.render()).unwrap().render(), text);
    }

    #[test]
    fn a_future_format_is_refused_rather_than_guessed_at() {
        let error = Lockfile::parse("version = 99\n").unwrap_err();
        assert!(error.contains("SL1081"), "{error}");
        assert!(error.contains("version 99"), "{error}");
    }

    #[test]
    fn an_unknown_source_is_refused() {
        let error = Lockfile::parse(
            "version = 2\n\n[[package]]\nname = \"x\"\nversion = \"1.0.0\"\nsource = \"packages+https://example\"\ndependencies = []\n",
        )
        .unwrap_err();
        assert!(error.contains("SL1080"), "{error}");
        assert!(error.contains("unknown package source"), "{error}");
    }

    #[test]
    fn paths_are_written_relative_to_the_lock() {
        assert_eq!(
            render_path(&relative_to(
                Path::new("/home/x/dev/app"),
                Path::new("/home/x/dev/mathlib")
            )),
            "../mathlib"
        );
        assert_eq!(
            render_path(&relative_to(
                Path::new("/home/x/dev/app"),
                Path::new("/home/x/dev/app")
            )),
            "."
        );
        assert_eq!(
            render_path(&relative_to(
                Path::new("/home/x/dev/app"),
                Path::new("/home/x/dev/app/vendor/thing")
            )),
            "vendor/thing"
        );
    }

    #[test]
    fn format_two_retains_pins_but_requires_explicit_migration() {
        let mut old = sample();
        old.format = 2;
        let parsed = Lockfile::parse(&old.render()).unwrap();
        assert_eq!(parsed, old);
        assert_ne!(parsed, sample());
        assert!(parsed
            .packages
            .iter()
            .all(|package| package.features.is_empty()));
    }

    #[test]
    fn feature_selection_round_trips_and_changes_lock_identity() {
        let mut active = sample();
        active.packages[0].features = vec!["client".into(), "wire".into()];
        assert_ne!(active, sample());
        assert_eq!(Lockfile::parse(&active.render()).unwrap(), active);
    }

    #[test]
    fn malformed_feature_lists_cannot_be_silently_discarded() {
        let lock = sample();
        let text = lock.render();
        for replacement in [
            "features = [false]",
            "features = [\"wire\", \"client\"]",
            "features = [\"client\", \"client\"]",
            "features = \"client\"",
        ] {
            let error =
                Lockfile::parse(&text.replacen("features = []", replacement, 1)).unwrap_err();
            assert!(error.starts_with("SL1080"), "{error}");
        }
        assert!(Lockfile::parse(&text.replacen("features = []\n", "", 1)).is_err());
    }
    #[test]
    fn root_intent_round_trips_separately_from_effective_features() {
        let mut active = sample();
        active.root_features.insert(
            "application".into(),
            FeatureRequest {
                features: ["client".into(), "wire".into()].into_iter().collect(),
                default_features: false,
            },
        );
        assert_eq!(Lockfile::parse(&active.render()).unwrap(), active);
        assert_ne!(active, sample());
        assert_eq!(active.packages, sample().packages);
        assert!(active.render().contains("[root-features.\"application\"]"));
    }

    #[test]
    fn malformed_root_intent_cannot_be_silently_discarded() {
        for table in [
            "root-features = false",
            "[root-features.app]\nfeatures = [false]\ndefault-features = false",
            "[root-features.app]\nfeatures = [\"wire\", \"client\"]\ndefault-features = false",
            "[root-features.app]\nfeatures = [\"client\", \"client\"]\ndefault-features = false",
            "[root-features.app]\nfeatures = [\"not/a/feature\"]\ndefault-features = false",
            "[root-features.app]\nfeatures = []",
            "[root-features.app]\nfeatures = []\ndefault-features = false\nfuture = true",
            "[root-features.\"not/a/member\"]\nfeatures = []\ndefault-features = false",
        ] {
            let error = Lockfile::parse(&format!("version = 3\n{table}\n")).unwrap_err();
            assert!(error.starts_with("SL1080"), "{error}");
        }
        assert!(Lockfile::parse(
            "version = 2\n[root-features.app]\nfeatures = []\ndefault-features = false\n"
        )
        .unwrap_err()
        .starts_with("SL1080"));
    }
}
