//! `Slopium.toml`, parsed in one place (`D-034`).
//!
//! This used to be two structs: `Manifest` in the project manager and a smaller
//! `WorkspaceManifest` in the language server, which parsed a subset of the same
//! file and walked the dependency graph a second time. Anything both of them
//! must agree about belongs outside both (`D-025`).

use crate::codes;
use crate::features::{Activation, FeatureRequest, Features};
use crate::source::{GitReference, SourceSpec, DEFAULT_REGISTRY};
use crate::version::{Version, VersionReq};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};

/// The name of a manifest file, everywhere it is looked for.
pub const MANIFEST_FILE: &str = "Slopium.toml";

/// What a package with no `entry` is entered through, relative to its source
/// root (`D-072`). It is also the name that makes a package with an `entry` a
/// library (`D-015`), which is why there is one constant and not two.
pub const LIBRARY_ENTRY: &str = "lib.slp";

/// The editions of the language this toolchain has, oldest first (`D-158`).
///
/// A manifest naming none is read as the first, so a manifest written before
/// the key existed keeps meaning what it meant; `slopium new` writes the last.
/// Exactly one exists, and nothing branches on it yet — the mechanism is what
/// a program written today needs from a second edition.
pub const EDITIONS: &[&str] = &["2026"];

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    /// Absent in a virtual manifest — one that defines a workspace and no
    /// package of its own.
    pub package: Option<Package>,
    pub workspace: Option<WorkspaceSection>,
    /// Ordered so that resolution, the lockfile, and cache keys do not depend
    /// on hash iteration order.
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencySpec>,
    #[serde(default)]
    pub features: Features,
    #[serde(default, rename = "language-items")]
    pub language_items: LanguageItemSection,
    #[serde(default)]
    pub build: BuildSection,
    /// Modules that belong to one target, keyed by triple (`D-135`).
    ///
    /// Ordered rather than hashed, because the exclusions it produces become
    /// command-line arguments and a build's arguments may not depend on hash
    /// iteration order. The same table name `.slopium/config.toml` uses for a
    /// per-target `cc`, deliberately: one spelling for "this is about one
    /// target" across both files.
    #[serde(default)]
    pub target: BTreeMap<String, TargetSection>,
    #[serde(default)]
    pub profile: BTreeMap<String, Profile>,
}

impl Manifest {
    /// Every key this toolchain does not know, as a dotted path (`D-128`).
    ///
    /// A manifest is read by every toolchain that ever sees the package, so an
    /// unknown key is a message from a later version rather than a mistake to
    /// refuse. It is still named, because the other thing it can be is a typo,
    /// and a key that is quietly dropped is a setting that silently does
    /// nothing.
    pub fn unknown_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        collect(&mut keys, "", &self.unknown);
        if let Some(package) = &self.package {
            collect(&mut keys, "package", &package.unknown);
        }
        for (name, feature) in &self.features.named {
            collect(&mut keys, &format!("features.{name}"), &feature.unknown);
        }
        collect(&mut keys, "language-items", &self.language_items.unknown);
        collect(&mut keys, "build", &self.build.unknown);
        for (triple, section) in &self.target {
            collect(&mut keys, &format!("target.{triple}"), &section.unknown);
        }
        for (name, spec) in &self.dependencies {
            collect(&mut keys, &format!("dependencies.{name}"), &spec.unknown);
        }
        for (name, profile) in &self.profile {
            collect(&mut keys, &format!("profile.{name}"), &profile.unknown);
        }
        if let Some(workspace) = &self.workspace {
            collect(&mut keys, "workspace", &workspace.unknown);
            collect(&mut keys, "workspace.package", &workspace.package.unknown);
            for (name, spec) in &workspace.dependencies {
                collect(
                    &mut keys,
                    &format!("workspace.dependencies.{name}"),
                    &spec.unknown,
                );
            }
        }
        keys
    }
}

/// One table's unknown keys, prefixed by where the table is.
fn collect(keys: &mut Vec<String>, table: &str, unknown: &BTreeMap<String, toml::Value>) {
    for key in unknown.keys() {
        if table.is_empty() {
            keys.push(key.clone());
        } else {
            keys.push(format!("{table}.{key}"));
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Package {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    pub name: String,
    pub version: Inheritable<Version>,
    /// Which edition of the language the package is written in (`D-158`).
    ///
    /// Absent means the first entry of [`EDITIONS`]. A value that is not in
    /// the list is refused as `SL1055` rather than ignored the way an unknown
    /// key is (`D-128`): a key nobody knows is a message from a later
    /// toolchain, while an edition nobody knows is a program this toolchain
    /// cannot promise to compile.
    pub edition: Option<String>,
    /// The module a build starts from. A library has no such module — it is
    /// entered through whichever of its modules a dependent takes from — so the
    /// key may be omitted, and omitting it is how a package says it is one.
    pub entry: Option<PathBuf>,
    pub source: Option<PathBuf>,
    /// Everything the package archive holds, when the default is wrong.
    /// Present, it is the whole answer; the manifest is always packaged.
    #[serde(default)]
    pub include: Vec<String>,
    /// What the archive leaves out, on top of what it never carries.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// C files compiled and linked with this package, for the `extern`
    /// declarations its modules make. Paths are relative to the package root
    /// and must stay inside it (`D-075`). Not inheritable: they are the
    /// package's own files, and a workspace has no root to resolve them
    /// against.
    #[serde(default, rename = "c-sources")]
    pub c_sources: Vec<PathBuf>,
}

/// `[workspace]`: the packages that share one lock, one `target/`, and one
/// resolution.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct WorkspaceSection {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    /// Member directories relative to the workspace root. A final `*`
    /// component stands for every subdirectory holding a manifest.
    #[serde(default)]
    pub members: Vec<String>,
    /// Directories a `members` pattern would otherwise have matched.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// What a member may take with `workspace = true`.
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencySpec>,
    /// What a member may take with `<field>.workspace = true`.
    #[serde(default)]
    pub package: WorkspacePackageSection,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WorkspacePackageSection {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    pub version: Option<Version>,
}

/// A `[package]` field that may name the workspace instead of a value.
///
/// Written as the value itself — `version = "1.2.0"` — or as
/// `version.workspace = true`, which takes it from `[workspace.package]`.
#[derive(Clone, Debug)]
pub enum Inheritable<T> {
    Set(T),
    FromWorkspace,
}

impl<T> Inheritable<T> {
    /// The value written here, or the workspace's.
    pub fn resolve<'a>(
        &'a self,
        field: &str,
        from_workspace: Option<&'a T>,
    ) -> Result<&'a T, String> {
        match self {
            Self::Set(value) => Ok(value),
            Self::FromWorkspace => from_workspace.ok_or_else(|| {
                format!(
                    "{}: `{field}.workspace = true`, but the workspace sets no `{field}` in `[workspace.package]`",
                    codes::WORKSPACE_INHERITANCE
                )
            }),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Inheritable<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for FieldVisitor<T> {
            type Value = Inheritable<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a value or `{ workspace = true }`")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                T::deserialize(de::value::StrDeserializer::new(value)).map(Inheritable::Set)
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut inherited = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key != "workspace" {
                        return Err(de::Error::custom(format!(
                            "{}: unknown key `{key}`; a field taken from the workspace is written `{}`",
                            codes::MANIFEST_FIELD,
                            "<field>.workspace = true"
                        )));
                    }
                    inherited = Some(map.next_value::<bool>()?);
                }
                match inherited {
                    Some(true) => Ok(Inheritable::FromWorkspace),
                    Some(false) => Err(de::Error::custom(
                        "`workspace = false` says nothing; write the value itself",
                    )),
                    None => Err(de::Error::custom("expected `workspace = true`")),
                }
            }
        }

        deserializer.deserialize_any(FieldVisitor(PhantomData))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct LanguageItemSection {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    pub option: Option<String>,
    pub result: Option<String>,
    #[serde(rename = "result-ok")]
    pub result_ok: Option<String>,
    #[serde(rename = "result-err")]
    pub result_err: Option<String>,
}

impl LanguageItemSection {
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    pub fn entries(&self) -> Vec<(String, String)> {
        [
            ("option", self.option.as_ref()),
            ("result", self.result.as_ref()),
            ("result-ok", self.result_ok.as_ref()),
            ("result-err", self.result_err.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, value)| value.map(|value| (name.to_owned(), value.clone())))
        .collect()
    }
}

/// One `[dependencies]` entry.
///
/// A struct rather than the untagged enum this used to be: an untagged enum
/// cannot say which field it disliked, so `{ pth = "../x" }` reported that the
/// table matched no variant instead of naming the typo. The bare string form
/// `dep = "^1.2"` is handled by the `Deserialize` impl below rather than by an
/// untagged enum, for exactly that reason.
#[derive(Clone, Debug, Default)]
pub struct DependencySpec {
    pub path: Option<PathBuf>,
    pub toolchain: Option<bool>,
    /// A repository URL, in any form `git` itself accepts.
    pub git: Option<String>,
    /// Which commit of `git` to take. At most one of these, and none of them
    /// without `git`; absent altogether means the repository's default branch.
    pub branch: Option<String>,
    pub tag: Option<String>,
    pub rev: Option<String>,
    /// Which configured registry to take this from. Absent alongside a
    /// `version` means `default`, which has no built-in URL either (`D-053`).
    pub registry: Option<String>,
    pub version: Option<VersionReq>,
    /// `workspace = true`: take this entry from `[workspace.dependencies]`.
    pub workspace: Option<bool>,
    pub optional: bool,
    pub features: std::collections::BTreeSet<String>,
    pub default_features: Option<bool>,
    /// What this entry held that the toolchain does not know (`D-128`).
    pub unknown: BTreeMap<String, toml::Value>,
}

/// The table form, kept separate only so the derived reader stays available:
/// the visitor below needs it for `visit_map` while `DependencySpec` itself
/// answers to a string as well.
#[derive(Deserialize)]
struct DependencyTable {
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
    path: Option<PathBuf>,
    toolchain: Option<bool>,
    git: Option<String>,
    branch: Option<String>,
    tag: Option<String>,
    rev: Option<String>,
    registry: Option<String>,
    version: Option<VersionReq>,
    workspace: Option<bool>,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    features: std::collections::BTreeSet<String>,
    #[serde(rename = "default-features")]
    default_features: Option<bool>,
}

impl<'de> Deserialize<'de> for DependencySpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;

        impl<'de> Visitor<'de> for Entry {
            type Value = DependencySpec;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a version requirement or a dependency table")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(DependencySpec {
                    version: Some(VersionReq::parse(text).map_err(E::custom)?),
                    ..DependencySpec::default()
                })
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                let table =
                    DependencyTable::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(DependencySpec {
                    path: table.path,
                    toolchain: table.toolchain,
                    git: table.git,
                    branch: table.branch,
                    tag: table.tag,
                    rev: table.rev,
                    registry: table.registry,
                    version: table.version,
                    workspace: table.workspace,
                    optional: table.optional,
                    features: table.features,
                    default_features: table.default_features,
                    unknown: table.unknown,
                })
            }
        }

        deserializer.deserialize_any(Entry)
    }
}

impl DependencySpec {
    pub fn request(&self) -> FeatureRequest {
        FeatureRequest {
            features: self.features.clone(),
            default_features: self.default_features.unwrap_or(true),
        }
    }

    /// What a refusal adds when the entry also carried keys nobody knows.
    ///
    /// An entry that names no source and sets `pth` is a typo rather than a
    /// manifest from the future, and saying both at once is how the message
    /// stays as useful as the refusal it replaced (`D-128`).
    fn unknown_note(&self) -> String {
        if self.unknown.is_empty() {
            return String::new();
        }
        format!(
            "; it sets {}, which this toolchain does not know",
            self.unknown
                .keys()
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        )
    }

    /// Every key that names where a dependency comes from, for the checks that
    /// have to talk about "a source" without caring which one.
    fn named_sources(&self) -> Vec<&'static str> {
        [
            ("path", self.path.is_some()),
            ("toolchain", self.toolchain.is_some()),
            ("git", self.git.is_some()),
            ("branch", self.branch.is_some()),
            ("tag", self.tag.is_some()),
            ("rev", self.rev.is_some()),
            ("registry", self.registry.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, given)| given.then_some(name))
        .collect()
    }

    /// Which commit of a repository this entry names.
    fn reference(&self, name: &str) -> Result<GitReference, String> {
        let given: Vec<(&str, &String)> = [
            ("branch", self.branch.as_ref()),
            ("tag", self.tag.as_ref()),
            ("rev", self.rev.as_ref()),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
        .collect();
        match given.as_slice() {
            [] => Ok(GitReference::DefaultBranch),
            [("branch", branch)] => Ok(GitReference::Branch((*branch).clone())),
            [("tag", tag)] => Ok(GitReference::Tag((*tag).clone())),
            [("rev", rev)] => Ok(GitReference::Rev((*rev).clone())),
            _ => Err(format!(
                "{}: dependency `{name}` names {}; a git dependency takes one commit",
                codes::GIT_DEPENDENCY,
                given
                    .iter()
                    .map(|(key, _)| format!("`{key}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            )),
        }
    }
    /// This entry with `workspace = true` replaced by what the workspace says.
    ///
    /// One member and one workspace must not each hold half an entry, so the
    /// inherited form carries nothing of its own. An inherited `path` is
    /// rebased onto the workspace root, because that is what it was written
    /// relative to — every member would otherwise read it as its own neighbour.
    pub fn inherit(
        &self,
        name: &str,
        inheritance: Option<Inheritance<'_>>,
    ) -> Result<Self, String> {
        match self.workspace {
            None => Ok(self.clone()),
            Some(false) => Err(format!(
                "{}: dependency `{name}` has `workspace = false`; drop the key or name a source",
                codes::WORKSPACE_INHERITANCE
            )),
            Some(true) => {
                if !self.named_sources().is_empty() || self.version.is_some() {
                    return Err(format!(
                        "{}: dependency `{name}` says `workspace = true` and also names a source; the workspace entry is taken whole",
                        codes::WORKSPACE_INHERITANCE
                    ));
                }
                let inheritance = inheritance.ok_or_else(|| {
                    format!(
                        "{}: dependency `{name}` says `workspace = true`, but this package is not in a workspace",
                        codes::WORKSPACE_INHERITANCE
                    )
                })?;
                let mut spec = inheritance
                    .section
                    .dependencies
                    .get(name)
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "{}: dependency `{name}` says `workspace = true`, but `[workspace.dependencies]` has no `{name}`",
                            codes::WORKSPACE_INHERITANCE
                        )
                    })?;
                if spec.optional {
                    return Err(format!(
                        "{}: `[workspace.dependencies.{name}]` cannot be optional; put `optional = true` on the member's dependency",
                        codes::WORKSPACE_INHERITANCE
                    ));
                }
                if self.default_features == Some(false) && spec.default_features != Some(false) {
                    return Err(format!("{}: dependency `{name}` cannot disable workspace defaults; set `default-features = false` in `[workspace.dependencies.{name}]`", codes::WORKSPACE_INHERITANCE));
                }
                spec.features.extend(self.features.iter().cloned());
                if self.default_features == Some(true) {
                    spec.default_features = Some(true);
                }
                spec.optional = self.optional;
                spec.path = spec.path.map(|path| inheritance.root.join(path));
                Ok(spec)
            }
        }
    }

    /// Which source this entry names, rejecting the combinations that have no
    /// meaning.
    pub fn source(&self, name: &str) -> Result<SourceSpec, String> {
        if self.workspace.is_some() {
            return Err(format!(
                "{}: dependency `{name}` still says `workspace = true` after inheritance",
                codes::WORKSPACE_INHERITANCE
            ));
        }
        // `branch`, `tag` and `rev` refine `git` rather than naming a source of
        // their own, so they are reported as the mistake they are: a commit of
        // no repository.
        if self.git.is_none() {
            if let Some(dangling) = ["branch", "tag", "rev"]
                .into_iter()
                .find(|key| self.named_sources().contains(key))
            {
                return Err(format!(
                    "{}: dependency `{name}` names `{dangling}` without `git`; there is no repository to take it from",
                    codes::GIT_DEPENDENCY
                ));
            }
        }
        match (&self.path, self.toolchain, &self.git, &self.registry) {
            // A requirement and nothing else is the default registry (`D-053`),
            // which is configuration rather than a URL this toolchain knows.
            (None, None, None, None) => match self.version {
                Some(_) => Ok(SourceSpec::Registry {
                    registry: DEFAULT_REGISTRY.to_owned(),
                }),
                None => Err(format!(
                    "{}: dependency `{name}` names no source; give a version requirement, `path`, `git`, or `toolchain = true`{}",
                    codes::DEPENDENCY_SOURCE,
                    self.unknown_note()
                )),
            },
            (None, Some(false), None, None) => Err(format!(
                "{}: dependency `{name}` has `toolchain = false`; name a `path` or a `git` repository instead",
                codes::DEPENDENCY_SOURCE
            )),
            (Some(path), None, None, None) => Ok(SourceSpec::Path(path.clone())),
            (None, Some(true), None, None) => Ok(SourceSpec::Toolchain),
            (None, None, Some(url), None) => Ok(SourceSpec::Git {
                url: url.clone(),
                reference: self.reference(name)?,
            }),
            (None, None, None, Some(registry)) => Ok(SourceSpec::Registry {
                registry: registry.clone(),
            }),
            _ => Err(format!(
                "{}: dependency `{name}` names {}; pick one",
                codes::DEPENDENCY_SOURCE,
                self.named_sources()
                    .iter()
                    .filter(|key| matches!(**key, "path" | "toolchain" | "git" | "registry"))
                    .map(|key| format!("`{key}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            )),
        }
    }

    pub fn requirement(&self) -> VersionReq {
        self.version.clone().unwrap_or_else(VersionReq::any)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BuildSection {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    pub target: Option<String>,
    /// The linker script the final image is laid out by, relative to the
    /// package root and unable to leave it (`SL1101`).
    ///
    /// It lives here rather than beside `c-sources` in `[package]`, and the
    /// difference is the point (`D-117`). A package's C is additive: every
    /// dependency's is compiled and linked, and a longer list is a correct
    /// answer. A linker script describes one whole image, so a list of them is
    /// a conflict rather than an answer — and `[build]` is already the table
    /// read from the root package alone, which is what makes a dependency's
    /// script ignored by construction instead of by a rule.
    #[serde(rename = "linker-script")]
    pub linker_script: Option<PathBuf>,
}

/// `[target."<triple>"]`: what belongs to one target and to no other
/// (`D-135`).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TargetSection {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    /// What each module *is* for this target: a module name, and the file it is
    /// written in, relative to the package root as `entry` and `c-sources` are.
    ///
    /// A name rather than a bare list, because selecting files alone leaves them
    /// named after their paths — `arch:x86-64` and `arch:aarch64` — and a
    /// program would still have to name the one it wanted, which is the problem
    /// this exists to remove. Written this way the rest of the program says
    /// `(take arch ...)` and never learns which file answered.
    ///
    /// A file named under any target's table is out of every build but that
    /// one. A triple this toolchain cannot build for needs no special case —
    /// its file is simply never the selected one — which is what makes the
    /// table forward-compatible with no version to check.
    #[serde(default)]
    pub modules: BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Profile {
    #[serde(flatten)]
    pub unknown: BTreeMap<String, toml::Value>,
    #[serde(rename = "opt-level")]
    pub opt_level: Option<u8>,
    pub debug: Option<bool>,
    /// Whether to strip the linked binary. Absent means the conventional
    /// default: off for a debug build, on otherwise — a stripped binary and a
    /// debuggable one are opposite intents.
    pub strip: Option<bool>,
    /// `"message"` (default) prints the reason a trap aborted; `"abort"` exits
    /// silently and leaves no error strings in the binary.
    pub panic: Option<String>,
}

/// `.slopium/config.toml`, which is per checkout rather than per package.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    #[serde(default)]
    pub toolchain: Toolchain,
    #[serde(default)]
    pub target: BTreeMap<String, Toolchain>,
    /// Where a source's packages are taken from instead, keyed by the source's
    /// name in the lockfile. Written by `slopium vendor`, and read by nobody
    /// else — replacement is invisible to resolution on purpose (`D-047`).
    #[serde(default)]
    pub source: BTreeMap<String, SourceConfig>,
    /// The registries this checkout has been told about, by the name manifests
    /// use for them. `default` is the one a bare requirement means, and it has
    /// no built-in URL either (`D-053`).
    #[serde(default)]
    pub registry: BTreeMap<String, RegistryConfig>,
}

/// One `[registry.<name>]` table.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryConfig {
    /// Where the index tree is: an `https://` URL, a `file://` one, or a path
    /// relative to the workspace root.
    pub index: Option<String>,
    /// Who may sign packages taken from here, as `ed25519:<hex>`. An empty list
    /// means signatures are not checked at all; there is no third state, and in
    /// particular nothing is remembered from a first download (`D-057`).
    #[serde(default, rename = "trusted-keys")]
    pub trusted_keys: Vec<String>,
}

/// One `[source.<name>]` table: either a redirection or a place to redirect to.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    #[serde(rename = "replace-with")]
    pub replace_with: Option<String>,
    /// A directory of vendored packages, one per subdirectory, named by package.
    pub directory: Option<PathBuf>,
}

impl LocalConfig {
    /// The directory a source's packages are vendored in, if it is replaced.
    ///
    /// `root` is what a relative `directory` is written against — the workspace
    /// root, since the configuration belongs to the checkout rather than to any
    /// one package in it.
    pub fn replacement(&self, source: &str, root: &Path) -> Result<Option<PathBuf>, String> {
        let Some(replacement) = self
            .source
            .get(source)
            .and_then(|entry| entry.replace_with.as_deref())
        else {
            return Ok(None);
        };
        let target = self.source.get(replacement).ok_or_else(|| {
            format!(
                "{}: `[source.{source}]` is replaced with `{replacement}`, which is not configured",
                codes::SOURCE_TABLE
            )
        })?;
        let directory = target.directory.as_ref().ok_or_else(|| {
            format!(
                "{}: `[source.{replacement}]` names no `directory` to take packages from",
                codes::SOURCE_TABLE
            )
        })?;
        Ok(Some(root.join(directory)))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toolchain {
    pub cc: Option<String>,
}

/// A manifest as written, before any workspace inheritance is applied.
#[derive(Clone, Debug)]
pub struct RawManifest {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest_source: String,
    pub manifest: Manifest,
}

/// What a member may inherit, and where the workspace offering it lives.
#[derive(Clone, Copy)]
pub struct Inheritance<'a> {
    pub section: &'a WorkspaceSection,
    /// The workspace root, which inherited relative paths are written against.
    pub root: &'a Path,
}

impl RawManifest {
    /// The package this manifest defines, with `[workspace]` inheritance
    /// applied — so nothing downstream of here has to know a workspace exists.
    pub fn into_project(self, inheritance: Option<Inheritance<'_>>) -> Result<Project, String> {
        let package = self.manifest.package.clone().ok_or_else(|| {
            format!(
                "{}: `{}` defines a workspace and no package of its own",
                codes::MANIFEST_FIELD,
                self.manifest_path.display()
            )
        })?;
        validate_package_name(&package.name)?;
        let edition = match package.edition.as_deref() {
            None => EDITIONS[0].to_owned(),
            Some(edition) if EDITIONS.contains(&edition) => edition.to_owned(),
            Some(edition) => {
                return Err(format!(
                "{}: `{}` names edition `{edition}`, which this toolchain does not have; it has {}",
                codes::EDITION,
                edition_location(&self.manifest_source, &self.manifest_path),
                list_editions(),
            ))
            }
        };
        let version = package
            .version
            .resolve(
                "version",
                inheritance.and_then(|inherited| inherited.section.package.version.as_ref()),
            )
            .map_err(|error| format!("`{}`: {error}", self.manifest_path.display()))?
            .clone();
        let mut dependencies = BTreeMap::new();
        for (name, spec) in &self.manifest.dependencies {
            validate_package_name(name)?;
            dependencies.insert(
                name.clone(),
                spec.inherit(name, inheritance)
                    .map_err(|error| format!("`{}`: {error}", self.manifest_path.display()))?,
            );
        }
        for (name, spec) in &dependencies {
            spec.source(name)?;
        }
        let features = self.manifest.features.clone();
        let entry_module =
            feature_entry_module(package.entry.as_deref(), package.source.as_deref());
        let optional = dependencies
            .iter()
            .filter(|(_, spec)| spec.optional)
            .map(|(name, _)| name.clone())
            .collect();
        features
            .validate(&optional, Some(&entry_module))
            .map_err(|error| {
                format!(
                    "{}: {error}",
                    feature_location(&self.manifest_source, &self.manifest_path)
                )
            })?;
        let config = load_local_config(&self.root)?;
        let c_sources = validate_c_sources(&package.c_sources)
            .map_err(|error| format!("`{}`: {error}", self.manifest_path.display()))?;
        let linker_script = validate_linker_script(self.manifest.build.linker_script.as_deref())
            .map_err(|error| format!("`{}`: {error}", self.manifest_path.display()))?;
        let mut target_modules = BTreeMap::new();
        for (triple, section) in &self.manifest.target {
            let modules = validate_target_modules(triple, &section.modules)
                .map_err(|error| format!("`{}`: {error}", self.manifest_path.display()))?;
            target_modules.insert(triple.clone(), modules);
        }
        let implicit_entry = package
            .source
            .as_deref()
            .unwrap_or_else(|| Path::new("src"))
            .join(LIBRARY_ENTRY);
        let entry = package.entry.as_ref().unwrap_or(&implicit_entry);
        for modules in target_modules.values() {
            for (module, path) in modules {
                // The compiler retains its entry even when other inputs exclude it.
                // Reject gating its logical alias before editor/build selection diverges.
                if path == entry {
                    features
                        .validate(&optional, Some(module))
                        .map_err(|error| {
                            format!(
                                "{}: {error}",
                                feature_location(&self.manifest_source, &self.manifest_path)
                            )
                        })?;
                }
            }
        }
        Ok(Project {
            root: self.root,
            manifest_path: self.manifest_path,
            manifest_source: self.manifest_source,
            manifest: self.manifest,
            config,
            name: package.name,
            version,
            edition,
            entry: package.entry,
            source: package.source,
            c_sources,
            linker_script,
            target_modules,
            features,
            dependencies,
        })
    }
}

fn feature_entry_module(entry: Option<&Path>, source: Option<&Path>) -> String {
    let Some(entry) = entry else {
        return "lib".into();
    };
    let root = source
        .or_else(|| entry.parent())
        .unwrap_or_else(|| Path::new("src"));
    entry
        .strip_prefix(root)
        .unwrap_or(entry)
        .with_extension("")
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join(":")
}

fn feature_location(source: &str, path: &Path) -> String {
    #[derive(Deserialize)]
    struct Shell {
        #[serde(default)]
        features: BTreeMap<String, toml::Spanned<toml::Value>>,
    }
    let start = toml::from_str::<Shell>(source).ok().and_then(|shell| {
        shell
            .features
            .values()
            .map(|value| value.span().start)
            .min()
    });
    match start {
        Some(start) => {
            let line = source[..start].matches('\n').count() + 1;
            let column = source[..start]
                .rfind('\n')
                .map_or(start + 1, |newline| start - newline);
            format!("{}:{line}:{column}", path.display())
        }
        None => path.display().to_string(),
    }
}

/// The editions this toolchain has, as the refusal that names them writes
/// them.
fn list_editions() -> String {
    EDITIONS
        .iter()
        .map(|edition| format!("`{edition}`"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Where a manifest's `edition` value sits, as `path:line:column`, so the
/// refusal points at the value rather than at the file.
///
/// A second, targeted parse rather than a `Spanned` field on [`Package`]: the
/// manifest structs carry a `#[serde(flatten)]` table for the keys nobody
/// knows (`D-128`), and everything beside a flattened field is deserialized
/// through a buffer that loses the span a value was read with.
fn edition_location(source: &str, path: &Path) -> String {
    #[derive(Deserialize)]
    struct Shell {
        package: Option<ShellPackage>,
    }
    #[derive(Deserialize)]
    struct ShellPackage {
        edition: Option<toml::Spanned<String>>,
    }
    let start = toml::from_str::<Shell>(source)
        .ok()
        .and_then(|shell| shell.package)
        .and_then(|package| package.edition)
        .map(|edition| edition.span().start);
    match start {
        None => path.display().to_string(),
        Some(start) => {
            let line = source[..start].matches('\n').count() + 1;
            let column = match source[..start].rfind('\n') {
                None => start + 1,
                Some(newline) => start - newline,
            };
            format!("{}:{line}:{column}", path.display())
        }
    }
}

/// Checks that every `c-sources` path names a file inside the package.
///
/// The check is lexical and happens at parse time rather than at build time,
/// because a path that leaves the package is a packaging bug — the archive
/// walks the package root and would ship a manifest naming a file it does not
/// carry, which is a build that works for its author and nobody else
/// (`D-075`).
fn validate_c_sources(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    for path in paths {
        let display = path.display();
        if path.is_absolute() {
            return Err(format!(
                "{}: `c-sources` entry `{display}` is absolute; \
                 it must be relative to the package root",
                codes::C_SOURCES
            ));
        }
        if path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!(
                "{}: `c-sources` entry `{display}` leaves the package; \
                 a package may only compile its own files",
                codes::C_SOURCES
            ));
        }
        if path.as_os_str().is_empty() {
            return Err(format!(
                "{}: `c-sources` holds an empty path",
                codes::C_SOURCES
            ));
        }
    }
    Ok(paths.to_vec())
}

/// Checks that every `[target."<triple>"] modules` path names a file inside the
/// package (`D-135`).
///
/// The same three lexical checks `c-sources` gets and at the same time, because
/// the reason is the same: the archive walks the package root, so a path that
/// leaves it names a file the package cannot carry. The code differs because
/// the key does — a diagnostic naming `c-sources` would send the author to the
/// wrong line.
fn validate_target_modules(
    triple: &str,
    modules: &BTreeMap<String, PathBuf>,
) -> Result<BTreeMap<String, PathBuf>, String> {
    for (module, path) in modules {
        let display = path.display();
        if module.is_empty() {
            return Err(format!(
                "{}: `target.{triple}` names an empty module",
                codes::TARGET_MODULE
            ));
        }
        if path.is_absolute() {
            return Err(format!(
                "{}: `target.{triple}` module `{display}` is absolute; \
                 it must be relative to the package root",
                codes::TARGET_MODULE
            ));
        }
        if path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!(
                "{}: `target.{triple}` module `{display}` leaves the package; \
                 a package may only select its own files",
                codes::TARGET_MODULE
            ));
        }
        if path.as_os_str().is_empty() {
            return Err(format!(
                "{}: `target.{triple}` module `{module}` names an empty path",
                codes::TARGET_MODULE
            ));
        }
    }
    Ok(modules.clone())
}

/// Checks that `[build] linker-script` names a file inside the package.
///
/// The same three lexical checks as `validate_c_sources`, at the same time and
/// for the same reason: a script the archive cannot carry is a package that
/// links for its author alone. The code differs because the key does — a
/// diagnostic that named `c-sources` while the author wrote `linker-script`
/// would send them to the wrong line.
fn validate_linker_script(path: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    let display = path.display();
    if path.is_absolute() {
        return Err(format!(
            "{}: `linker-script` `{display}` is absolute; \
             it must be relative to the package root",
            codes::LINKER_SCRIPT
        ));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!(
            "{}: `linker-script` `{display}` leaves the package; \
             a package may only link with its own files",
            codes::LINKER_SCRIPT
        ));
    }
    if path.as_os_str().is_empty() {
        return Err(format!(
            "{}: `linker-script` is an empty path",
            codes::LINKER_SCRIPT
        ));
    }
    Ok(Some(path.to_owned()))
}

/// A package: its manifest, where it was read from, and `[package]` normalized.
#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    /// Kept verbatim because the build cache hashes the text, not the parse.
    pub manifest_source: String,
    pub manifest: Manifest,
    pub config: LocalConfig,
    pub name: String,
    pub version: Version,
    /// The edition the package is written in, the missing key already resolved
    /// to the first entry of [`EDITIONS`] (`D-158`). Nothing branches on it
    /// yet.
    pub edition: String,
    pub entry: Option<PathBuf>,
    pub source: Option<PathBuf>,
    /// C files this package compiles and links, relative to [`Self::root`].
    pub c_sources: Vec<PathBuf>,
    /// The linker script this package lays its image out with, relative to
    /// [`Self::root`]. Read from the root package only, like `[build] target`.
    pub linker_script: Option<PathBuf>,
    /// `[target."<triple>"] modules`, by triple then by module name, each path
    /// relative to [`Self::root`] (`D-135`).
    ///
    /// Read from every package rather than the root alone, unlike `target` and
    /// `linker-script` beside it, and the difference is the same one `D-117`
    /// draws: those describe the one image being built, and this describes
    /// which of a package's own files it is made of. A library with a module
    /// per target is the case this exists for.
    pub target_modules: BTreeMap<String, BTreeMap<String, PathBuf>>,
    pub features: Features,
    /// `[dependencies]` with workspace inheritance applied.
    pub dependencies: BTreeMap<String, DependencySpec>,
}

impl Project {
    pub fn activation(&self, request: &FeatureRequest) -> Result<Activation, String> {
        let optional = self
            .dependencies
            .iter()
            .filter(|(_, spec)| spec.optional)
            .map(|(name, _)| name.clone())
            .collect();
        let entry = feature_entry_module(self.entry.as_deref(), self.source.as_deref());
        self.features
            .activate(request, &optional, Some(&entry))
            .map_err(|error| {
                format!(
                    "{}: {error}",
                    feature_location(&self.manifest_source, &self.manifest_path)
                )
            })
    }

    /// Root of the path-derived module tree.
    pub fn source_root(&self) -> Result<PathBuf, String> {
        let relative = self
            .source
            .clone()
            .or_else(|| {
                self.entry
                    .as_deref()
                    .and_then(Path::parent)
                    .map(std::path::Path::to_path_buf)
            })
            .unwrap_or_else(|| PathBuf::from("src"));
        let root = self.root.join(relative);
        root.canonicalize()
            .map_err(|error| format!("cannot read source root `{}`: {error}", root.display()))
    }

    /// The module a build of this package starts from.
    ///
    /// A package that declares no `entry` is entered through
    /// `<source>/lib.slp` (`D-072`). `D-046` always allowed omitting `entry`,
    /// but only resolution ever exercised it: `check` and `build` asked for an
    /// entry unconditionally and refused, so the shortest way to write a
    /// library was a package nothing could build.
    pub fn entry_path(&self) -> Result<PathBuf, String> {
        if let Some(entry) = &self.entry {
            return Ok(self.root.join(entry));
        }
        let implied = self.source_root()?.join(LIBRARY_ENTRY);
        if !implied.is_file() {
            return Err(format!(
                "{}: `{}` declares no `entry`, so it is entered through `{}`, and there is no such file. Write one, or name an `entry`",
                codes::MANIFEST_FIELD,
                self.name,
                implied.display()
            ));
        }
        Ok(implied)
    }

    /// `D-015`: a package entered through `lib.slp` is a library, and a library
    /// has no `main` to validate and no executable to link. A package that
    /// declares no `entry` at all is the same thing said more directly — and
    /// since `D-072` it is entered through the same file, so the two spellings
    /// now differ only in whether it is written down.
    pub fn is_library(&self) -> bool {
        match &self.entry {
            None => true,
            Some(entry) => entry.file_name().and_then(|name| name.to_str()) == Some(LIBRARY_ENTRY),
        }
    }
}

/// Package and dependency-alias names: ASCII letters, digits, `-`, `_`.
pub fn validate_package_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "invalid package name `{name}`; use ASCII letters, digits, `-`, or `_`"
        ))
    }
}

/// Walk upwards from `start` looking for a manifest.
pub fn find_manifest(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|directory| directory.join(MANIFEST_FILE))
        .find(|candidate| candidate.is_file())
}

/// The manifest a command starts from: the one named, or the nearest above the
/// working directory.
pub fn starting_manifest(manifest_path: Option<PathBuf>) -> Result<PathBuf, String> {
    match manifest_path {
        Some(path) => Ok(path),
        None => {
            let current = std::env::current_dir()
                .map_err(|error| format!("cannot read the working directory: {error}"))?;
            find_manifest(&current).ok_or_else(|| {
                format!(
                    "no `{MANIFEST_FILE}` in `{}` or its parents",
                    current.display()
                )
            })
        }
    }
}

/// Read and parse one manifest, without looking at anything it references.
pub fn read_manifest(manifest_path: &Path) -> Result<RawManifest, String> {
    let manifest_path = manifest_path
        .canonicalize()
        .map_err(|error| format!("cannot read `{}`: {error}", manifest_path.display()))?;
    let root = manifest_path
        .parent()
        .ok_or_else(|| format!("`{}` has no parent directory", manifest_path.display()))?
        .to_path_buf();
    let manifest_source = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("cannot read `{}`: {error}", manifest_path.display()))?;
    let manifest: Manifest = toml::from_str(&manifest_source)
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    if manifest.package.is_none() && manifest.workspace.is_none() {
        return Err(format!(
            "`{}` defines neither `[package]` nor `[workspace]`",
            manifest_path.display()
        ));
    }
    Ok(RawManifest {
        root,
        manifest_path,
        manifest_source,
        manifest,
    })
}

/// Read `.slopium/config.toml` from a directory, or the defaults.
pub fn load_local_config(root: &Path) -> Result<LocalConfig, String> {
    let config_path = root.join(".slopium/config.toml");
    if !config_path.is_file() {
        return Ok(LocalConfig::default());
    }
    let source = fs::read_to_string(&config_path)
        .map_err(|error| format!("cannot read `{}`: {error}", config_path.display()))?;
    toml::from_str(&source)
        .map_err(|error| format!("cannot parse `{}`: {error}", config_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> Result<Manifest, String> {
        toml::from_str(text).map_err(|error| error.to_string())
    }

    /// A project from manifest text alone, for the checks that need
    /// `into_project` without a tree on disk. The root does not exist, which
    /// `load_local_config` answers with the defaults.
    fn project_from(text: &str) -> Result<Project, String> {
        let manifest: Manifest = toml::from_str(text).unwrap();
        RawManifest {
            root: PathBuf::from("/no-such-package"),
            manifest_path: PathBuf::from("/no-such-package/Slopium.toml"),
            manifest_source: text.to_owned(),
            manifest,
        }
        .into_project(None)
    }

    #[test]
    fn parses_a_minimal_manifest() {
        let parsed = manifest(
            r#"
                [package]
                name = "hello"
                version = "0.1.0"
                entry = "src/main.slp"
            "#,
        )
        .unwrap();
        let package = parsed.package.unwrap();
        assert_eq!(package.name, "hello");
        assert_eq!(
            package.version.resolve("version", None).unwrap(),
            &Version::new(0, 1, 0)
        );
    }

    #[test]
    fn the_current_edition_is_read_and_a_missing_key_means_the_first() {
        let named = project_from(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\nentry = \"src/main.slp\"\n",
        )
        .unwrap();
        assert_eq!(named.edition, "2026");

        // A manifest written before the key existed keeps meaning what it
        // meant, so absent is the first edition rather than an error.
        let silent = project_from(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\n",
        )
        .unwrap();
        assert_eq!(silent.edition, EDITIONS[0]);
    }

    #[test]
    fn an_edition_this_toolchain_does_not_have_is_refused() {
        let error = project_from(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2030\"\nentry = \"src/main.slp\"\n",
        )
        .unwrap_err();
        assert!(error.starts_with("SL1055"), "{error}");
        assert!(error.contains("`2030`"), "{error}");
        // The refusal names the editions the toolchain has, because the fix is
        // to pick one of them.
        assert!(error.contains("`2026`"), "{error}");
        // And it points at the value: line 4, at the opening quote.
        assert!(error.contains("Slopium.toml:4:11"), "{error}");
    }

    #[test]
    fn c_sources_are_read_and_kept_inside_the_package() {
        let parsed = manifest(
            r#"
                [package]
                name = "hello"
                version = "0.1.0"
                entry = "src/main.slp"
                c-sources = ["c/hal.c"]
            "#,
        )
        .unwrap();
        assert_eq!(
            parsed.package.unwrap().c_sources,
            [PathBuf::from("c/hal.c")]
        );

        // A path that leaves the package would name a file the archive does not
        // carry, so the build would work for its author and nobody else
        // (`D-075`).
        for escape in ["../elsewhere/hal.c", "/etc/hal.c"] {
            let error = validate_c_sources(&[PathBuf::from(escape)]).unwrap_err();
            assert!(error.starts_with("SL1100"), "{escape}: {error}");
        }
    }

    #[test]
    fn linker_script_is_read_and_kept_inside_the_package() {
        let parsed = manifest(
            r#"
                [package]
                name = "kernel"
                version = "0.1.0"
                entry = "src/main.slp"

                [build]
                target = "x86_64-unknown-none"
                linker-script = "link/kernel.ld"
            "#,
        )
        .unwrap();
        assert_eq!(
            parsed.build.linker_script,
            Some(PathBuf::from("link/kernel.ld"))
        );

        // Absent is the ordinary case: a freestanding link without a script uses
        // the default layout, so the key is a choice rather than a requirement.
        let bare = manifest(
            r#"
                [package]
                name = "kernel"
                version = "0.1.0"
                entry = "src/main.slp"
            "#,
        )
        .unwrap();
        assert_eq!(bare.build.linker_script, None);

        for escape in ["../elsewhere/kernel.ld", "/etc/kernel.ld"] {
            let error = validate_linker_script(Some(Path::new(escape))).unwrap_err();
            assert!(error.starts_with("SL1101"), "{escape}: {error}");
        }
    }

    #[test]
    fn a_manifest_may_define_a_workspace_and_no_package() {
        let parsed = manifest(
            r#"
                [workspace]
                members = ["app", "helper"]
            "#,
        )
        .unwrap();
        assert!(parsed.package.is_none());
        assert_eq!(parsed.workspace.unwrap().members, ["app", "helper"]);
    }

    #[test]
    fn an_inherited_field_is_written_as_a_table() {
        let parsed = manifest(
            r#"
                [package]
                name = "hello"
                version.workspace = true
                entry = "src/main.slp"
            "#,
        )
        .unwrap();
        let version = Version::new(9, 9, 9);
        assert_eq!(
            parsed
                .package
                .unwrap()
                .version
                .resolve("version", Some(&version))
                .unwrap(),
            &version
        );
    }

    #[test]
    fn an_inherited_field_that_is_not_workspace_true_is_refused() {
        let error = manifest(
            r#"
                [package]
                name = "hello"
                version = { workspace = false }
                entry = "src/main.slp"
            "#,
        )
        .unwrap_err();
        assert!(error.contains("workspace = false"), "{error}");
    }

    #[test]
    fn rejects_a_version_that_is_not_a_version() {
        let error = manifest(
            r#"
                [package]
                name = "hello"
                version = "not-a-version"
                entry = "src/main.slp"
            "#,
        )
        .unwrap_err();
        assert!(error.contains("invalid version"), "{error}");
    }

    /// The old untagged enum answered "data did not match any variant"; a typo
    /// should name itself.
    #[test]
    fn a_misspelled_dependency_key_names_itself() {
        // The manifest parses, because a key nobody knows may be a message
        // from a later toolchain (`D-128`). What makes this one a typo is that
        // the entry then names no source, and the refusal says both.
        let parsed = manifest(
            r#"
                [package]
                name = "hello"
                version = "0.1.0"
                entry = "src/main.slp"

                [dependencies]
                geometry = { pth = "../geometry" }
            "#,
        )
        .unwrap();
        assert_eq!(
            parsed.unknown_keys(),
            vec!["dependencies.geometry.pth".to_owned()]
        );
        let error = parsed.dependencies["geometry"]
            .source("geometry")
            .unwrap_err();
        assert!(error.contains("names no source"), "{error}");
        assert!(error.contains("pth"), "{error}");
    }

    #[test]
    fn dependency_sources_reject_meaningless_combinations() {
        let spec = DependencySpec {
            path: Some(PathBuf::from("../x")),
            toolchain: Some(true),
            ..DependencySpec::default()
        };
        assert!(spec.source("x").unwrap_err().contains("pick one"));

        let neither = DependencySpec::default();
        assert!(neither.source("x").unwrap_err().contains("names no source"));

        let disabled = DependencySpec {
            toolchain: Some(false),
            ..DependencySpec::default()
        };
        assert!(disabled
            .source("x")
            .unwrap_err()
            .contains("toolchain = false"));
    }

    #[test]
    fn a_git_dependency_names_one_commit() {
        let url = "https://example.invalid/geometry.git";
        let plain = DependencySpec {
            git: Some(url.to_owned()),
            ..DependencySpec::default()
        };
        assert_eq!(
            plain.source("geometry").unwrap(),
            SourceSpec::Git {
                url: url.to_owned(),
                reference: GitReference::DefaultBranch,
            }
        );

        let tagged = DependencySpec {
            git: Some(url.to_owned()),
            tag: Some("v1.4.0".to_owned()),
            ..DependencySpec::default()
        };
        assert_eq!(
            tagged.source("geometry").unwrap(),
            SourceSpec::Git {
                url: url.to_owned(),
                reference: GitReference::Tag("v1.4.0".to_owned()),
            }
        );

        let two = DependencySpec {
            git: Some(url.to_owned()),
            branch: Some("main".to_owned()),
            rev: Some("0123456".to_owned()),
            ..DependencySpec::default()
        };
        let error = two.source("geometry").unwrap_err();
        assert!(error.contains("one commit"), "{error}");
        assert!(error.contains("`branch`"), "{error}");
    }

    /// A commit of no repository is a typo with a plausible-looking key, so it
    /// says what is missing rather than "names no source".
    #[test]
    fn a_reference_without_a_repository_says_so() {
        let error = DependencySpec {
            branch: Some("main".to_owned()),
            ..DependencySpec::default()
        }
        .source("geometry")
        .unwrap_err();
        assert!(error.contains("without `git`"), "{error}");
    }

    #[test]
    fn a_git_dependency_that_is_also_a_path_is_refused() {
        let error = DependencySpec {
            git: Some("https://example.invalid/x.git".to_owned()),
            path: Some(PathBuf::from("../x")),
            ..DependencySpec::default()
        }
        .source("x")
        .unwrap_err();
        assert!(error.contains("pick one"), "{error}");
        assert!(error.contains("`git`"), "{error}");
    }

    #[test]
    fn an_absent_version_requirement_matches_anything() {
        assert_eq!(DependencySpec::default().requirement().to_string(), "*");
    }

    /// `D-053`: a bare requirement is the registry named `default`, which is
    /// still a name somebody has to configure.
    #[test]
    fn a_bare_requirement_is_the_default_registry() {
        let manifest: Manifest = toml::from_str(
            r#"
            [package]
            name = "demo"
            version = "0.1.0"

            [dependencies]
            geometry = "^1.2"
            physics = { version = "=2.0.0", registry = "internal" }
            "#,
        )
        .unwrap();

        let geometry = &manifest.dependencies["geometry"];
        assert_eq!(geometry.requirement().to_string(), "^1.2");
        assert_eq!(
            geometry.source("geometry").unwrap(),
            SourceSpec::Registry {
                registry: "default".to_owned(),
            }
        );
        assert_eq!(
            manifest.dependencies["physics"].source("physics").unwrap(),
            SourceSpec::Registry {
                registry: "internal".to_owned(),
            }
        );
    }

    /// The string form is read by a visitor rather than an untagged enum, so a
    /// mistyped key in the table form still names itself.
    #[test]
    fn a_manifest_survives_a_key_it_does_not_know() {
        // One unknown key in every table a package can write, so that the walk
        // is held against the structs rather than against one example.
        let parsed = toml::from_str::<Manifest>(
            r#"
            edition = "2030"

            [package]
            name = "demo"
            version = "0.1.0"
            licence = "MIT"

            [dependencies]
            geometry = { path = "../geometry", features = ["fast"], future = true }

            [language-items]
            future = "core:future:Future"

            [build]
            emit = "wasm"

            [profile.dev]
            lto = "thin"
            "#,
        )
        .unwrap();
        assert_eq!(
            parsed.unknown_keys(),
            vec![
                "edition".to_owned(),
                "package.licence".to_owned(),
                "language-items.future".to_owned(),
                "build.emit".to_owned(),
                "dependencies.geometry.future".to_owned(),
                "profile.dev.lto".to_owned(),
            ]
        );
        // Everything the toolchain does know is still read.
        assert_eq!(parsed.package.as_ref().unwrap().name, "demo");
        assert_eq!(
            parsed.dependencies["geometry"].path.as_deref(),
            Some(Path::new("../geometry"))
        );
    }

    #[test]
    fn a_workspace_manifest_survives_one_too() {
        let parsed = toml::from_str::<Manifest>(
            r#"
            [workspace]
            members = ["a"]
            resolver = "3"

            [workspace.package]
            version = "0.1.0"
            licence = "MIT"

            [workspace.dependencies]
            geometry = { path = "../geometry", optional = true, future = true }
            "#,
        )
        .unwrap();
        assert_eq!(
            parsed.unknown_keys(),
            vec![
                "workspace.resolver".to_owned(),
                "workspace.package.licence".to_owned(),
                "workspace.dependencies.geometry.future".to_owned(),
            ]
        );
    }

    #[test]
    fn a_local_config_still_refuses_a_key_it_does_not_know() {
        // `.slopium/config.toml` is this checkout's own file and travels
        // nowhere, so a key nobody knows there is a mistake rather than a
        // message from a later toolchain (`D-128`).
        let error = toml::from_str::<LocalConfig>(
            "[toolchain]
linker = \"lld\"
",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("linker"), "{error}");
    }

    #[test]
    fn a_registry_dependency_that_is_also_a_repository_is_refused() {
        let error = DependencySpec {
            git: Some("https://example.invalid/x.git".to_owned()),
            registry: Some("internal".to_owned()),
            ..DependencySpec::default()
        }
        .source("x")
        .unwrap_err();
        assert!(error.contains("pick one"), "{error}");
        assert!(error.contains("`registry`"), "{error}");
    }

    #[test]
    fn an_inherited_dependency_is_taken_whole_or_not_at_all() {
        let mut section = WorkspaceSection::default();
        section.dependencies.insert(
            "foundation".to_owned(),
            DependencySpec {
                path: Some(PathBuf::from("../foundation")),
                ..DependencySpec::default()
            },
        );
        let inheritance = Inheritance {
            section: &section,
            root: Path::new("/workspace"),
        };
        let inherited = DependencySpec {
            workspace: Some(true),
            ..DependencySpec::default()
        };
        // Rebased onto the workspace root, not the member's directory.
        assert_eq!(
            inherited
                .inherit("foundation", Some(inheritance))
                .unwrap()
                .path
                .as_deref(),
            Some(Path::new("/workspace/../foundation"))
        );

        let unknown = inherited.inherit("absent", Some(inheritance)).unwrap_err();
        assert!(unknown.contains("[workspace.dependencies]"), "{unknown}");

        let alone = inherited.inherit("foundation", None).unwrap_err();
        assert!(alone.contains("not in a workspace"), "{alone}");

        let half = DependencySpec {
            workspace: Some(true),
            version: Some(VersionReq::any()),
            ..DependencySpec::default()
        };
        assert!(half
            .inherit("foundation", Some(inheritance))
            .unwrap_err()
            .contains("taken whole"));
    }

    #[test]
    fn package_names_are_checked() {
        assert!(validate_package_name("path-dependencies").is_ok());
        assert!(validate_package_name("a_b9").is_ok());
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("has space").is_err());
        assert!(validate_package_name("colon:name").is_err());
    }

    #[test]
    fn feature_fields_are_known_and_dependency_defaults_are_explicit() {
        let parsed = manifest(r#"
            [package]
            name = "codec"
            version = "1.0.0"
            [dependencies]
            transport = { path = "../transport", optional = true, features = ["wait"], default-features = false }
            [features]
            default = ["client"]
            [features.client]
            modules = ["client"]
            dependencies = ["transport"]
            typo = true
        "#).unwrap();
        assert_eq!(parsed.unknown_keys(), ["features.client.typo"]);
        let spec = &parsed.dependencies["transport"];
        assert!(spec.optional);
        assert!(!spec.request().default_features);
        assert!(spec.features.contains("wait"));
    }

    #[test]
    fn inherited_feature_requests_add_without_disabling_workspace_defaults() {
        let section: WorkspaceSection = toml::from_str(
            r#"
            [dependencies]
            codec = { path = "codec", features = ["wire"] }
        "#,
        )
        .unwrap();
        let local: DependencySpec = toml::from_str(
            r#"
            workspace = true
            optional = true
            features = ["client"]
        "#,
        )
        .unwrap();
        let inherited = local
            .inherit(
                "codec",
                Some(Inheritance {
                    section: &section,
                    root: Path::new("/workspace"),
                }),
            )
            .unwrap();
        assert!(inherited.optional && inherited.request().default_features);
        assert_eq!(
            inherited
                .features
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["client", "wire"]
        );
        assert_eq!(inherited.path.unwrap(), Path::new("/workspace/codec"));
    }

    #[test]
    fn invalid_feature_definitions_point_at_the_manifest_table() {
        let error = project_from("[package]\nname = \"demo\"\nversion = \"1.0.0\"\n[features.bad]\nmodules = [\"lib\"]\n").unwrap_err();
        assert!(error.contains("SL1053"), "{error}");
        assert!(error.contains("Slopium.toml:4:"), "{error}");
        assert!(error.contains("entry module"), "{error}");
    }
    #[test]
    fn inheriting_does_not_restore_declined_workspace_defaults() {
        let section: WorkspaceSection = toml::from_str(
            "[dependencies]\ncodec = { path = \"codec\", default-features = false }\n",
        )
        .unwrap();
        let inherited: DependencySpec =
            toml::from_str("workspace = true\nfeatures = [\"client\"]\n").unwrap();
        let result = inherited
            .inherit(
                "codec",
                Some(Inheritance {
                    section: &section,
                    root: Path::new("/workspace"),
                }),
            )
            .unwrap();
        assert!(!result.request().default_features);
        assert!(result.features.contains("client"));
        let section: WorkspaceSection =
            toml::from_str("[dependencies]\ncodec = { path = \"codec\" }\n").unwrap();
        let declined: DependencySpec =
            toml::from_str("workspace = true\ndefault-features = false\n").unwrap();
        let error = declined
            .inherit(
                "codec",
                Some(Inheritance {
                    section: &section,
                    root: Path::new("/workspace"),
                }),
            )
            .unwrap_err();
        assert!(
            error.starts_with(codes::WORKSPACE_INHERITANCE) && error.contains("cannot disable"),
            "{error}"
        );
    }
    #[test]
    fn feature_definitions_cannot_hide_a_logical_entry_alias() {
        for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
            for (settings, path) in [
                (
                    "source = \"src\"\nentry = \"src/main.slp\"\n",
                    "src/main.slp",
                ),
                ("source = \"libsrc\"\n", "libsrc/lib.slp"),
                ("", "src/lib.slp"),
            ] {
                let manifest = format!(
                    "[package]\nname = \"demo\"\nversion = \"1.0.0\"\n{settings}[features.client]\nmodules = [\"arch\"]\n[target.\"{target}\".modules]\n\"arch:entry\" = \"{path}\"\n"
                );
                let error = project_from(&manifest).unwrap_err();
                assert!(error.contains("SL1053"), "{error}");
                assert!(error.contains("Slopium.toml:"), "{error}");
                assert!(error.contains("entry module `arch:entry`"), "{error}");
            }
        }
    }
}
