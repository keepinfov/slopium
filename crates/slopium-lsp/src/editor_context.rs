use super::*;

pub(super) fn context_diagnostic(error: &str) -> Value {
    let mut value = json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
        "severity":1,"source":"slopium","message":format!("Cannot analyze project context: {error}")});
    // Resolution already supplies stable codes. An OS failure does not acquire
    // a fabricated language refusal merely because the client needs a range.
    if let Some(code) = error
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find(|part| {
            part.len() == 6
                && part.starts_with("SL")
                && part[2..].bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        value["code"] = json!(code);
    }
    value
}

pub(super) fn add_bundled_sources(
    bundled: &slopium_manifest::std_library::ToolchainPackage,
    tree: &Path,
    files: &mut HashMap<String, WorkspaceFile>,
    sources: &mut Vec<PackageSource>,
) -> Result<(), String> {
    for (module, embedded) in bundled.modules {
        let path = tree
            .join("src")
            .join(format!("{}.slp", module.replace(':', "/")))
            .canonicalize()
            .map_err(|error| format!("cannot resolve bundled source: {error}"))?;
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("cannot read bundled source: {error}"))?;
        if text != *embedded {
            return Err(format!(
                "{}: cached bundled source `{}` differs from its toolchain bytes",
                slopium_manifest::codes::STORE_MISMATCH,
                path.display()
            ));
        }
        files.insert(path_file_uri(&path), WorkspaceFile { text: text.clone() });
        sources.push(PackageSource {
            path: path.display().to_string(),
            namespace: Some(bundled.name.into()),
            module: (*module).into(),
            source: text,
        });
    }
    Ok(())
}

pub(super) fn build_standalone(
    path: &Path,
    uri: &str,
    documents: &HashMap<String, Document>,
) -> Result<Workspace, String> {
    let document = documents.get(uri).expect("open document supplied");
    let overlays = SourceOverlays::new(documents, uri)?;
    let identity = source_identity(path)
        .map_err(|error| format!("cannot resolve `{}`: {error}", path.display()))?;
    let module = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("main")
        .to_owned();
    let mut files = HashMap::from([(
        uri.to_owned(),
        WorkspaceFile {
            text: document.text.clone(),
        },
    )]);
    let mut sources = vec![PackageSource {
        path: identity.display().to_string(),
        namespace: None,
        module: module.clone(),
        source: document.text.clone(),
    }];
    let store = Store::open()?;
    let version = Version::parse(slopic_core::STANDARD_LIBRARY_VERSION)?;
    for name in [slopic_core::CORE_PACKAGE, slopic_core::STD_PACKAGE] {
        let package = toolchain_package(name).expect("bundled library metadata");
        let (archive, digest) = slopium_manifest::std_library::std_archive(package, &version)?;
        if !store.holds(&digest) {
            store.insert(&archive)?;
        }
        let tree = store.checkout(&digest, &format!("{name} v{version}"), Access::Offline)?;
        add_bundled_sources(package, &tree, &mut files, &mut sources)?;
    }
    let options = CompileOptions {
        validate_entry_point: false,
        language_items: language_items_from_entries(
            slopium_manifest::std_library::language_items_of(slopic_core::CORE_PACKAGE),
        ),
        ..CompileOptions::default()
    };
    Ok(index_context(
        PackageInput {
            name: module.clone(),
            entry_module: module,
            files: sources,
        },
        files,
        options,
        &overlays,
    ))
}

pub(super) struct ProjectModules {
    named: HashMap<PathBuf, String>,
    candidates: HashSet<PathBuf>,
    activation: slopium_manifest::features::Activation,
}
impl ProjectModules {
    pub(super) fn new(
        project: &Project,
        target: &str,
        activation: &slopium_manifest::features::Activation,
    ) -> Result<Self, String> {
        let root = project.source_root()?;
        let mut selection = Self {
            named: HashMap::new(),
            candidates: HashSet::new(),
            activation: activation.clone(),
        };
        for (triple, modules) in &project.target_modules {
            for (name, path) in modules {
                let full = project.root.join(path).canonicalize().map_err(|error| {
                    format!(
                        "{}: cannot resolve target module `{name}`: {error}",
                        slopium_manifest::codes::TARGET_MODULE
                    )
                })?;
                if !full.starts_with(&root) {
                    return Err(format!(
                        "{}: target module `{name}` is outside the package source root",
                        slopium_manifest::codes::TARGET_MODULE
                    ));
                }
                selection.candidates.insert(full.clone());
                if triple == target {
                    selection.named.insert(full, name.clone());
                }
            }
        }
        Ok(selection)
    }
    pub(super) fn name(&self, root: &Path, path: &Path) -> Result<Option<String>, String> {
        if let Some(name) = self.named.get(path) {
            return Ok(self
                .activation
                .required_feature(name)
                .is_none()
                .then(|| name.clone()));
        }
        if self.candidates.contains(path) {
            return Ok(None);
        }
        let name = module_from_source_path(root, path)?;
        Ok(self
            .activation
            .required_feature(&name)
            .is_none()
            .then_some(name))
    }
}

pub(super) fn bundled_root_namespace(project: &Project) -> Result<Option<String>, String> {
    let Some(package) = toolchain_package(&project.name) else {
        return Ok(None);
    };
    let (_, digest) = slopium_manifest::std_library::std_archive(package, &project.version)?;
    let expected = Store::open()?.checkout_path(&digest);
    let expected = expected.canonicalize().unwrap_or(expected);
    Ok((project.root == expected).then(|| package.name.to_owned()))
}

// A new buffer has no inode yet. Resolve its existing ancestors without
// creating it, preserving errors other than a genuinely missing suffix.
pub(super) fn source_identity(path: &Path) -> std::io::Result<PathBuf> {
    let mut ancestor = path;
    let mut suffix = Vec::new();
    loop {
        match ancestor.canonicalize() {
            Ok(mut resolved) => {
                for component in suffix.into_iter().rev() {
                    match component {
                        std::path::Component::Normal(name) => resolved.push(name),
                        std::path::Component::ParentDir => {
                            resolved.pop();
                        }
                        std::path::Component::CurDir => {}
                        _ => unreachable!("a missing suffix cannot contain a root"),
                    }
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(component) = ancestor.components().next_back() else {
                    return Err(error);
                };
                let Some(parent) = ancestor.parent() else {
                    return Err(error);
                };
                suffix.push(component);
                ancestor = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

#[derive(Default)]
pub(super) struct SourceOverlays<'a> {
    sources: HashMap<PathBuf, (&'a str, &'a Document)>,
}

impl<'a> SourceOverlays<'a> {
    pub(super) fn new(
        documents: &'a HashMap<String, Document>,
        preferred_uri: &str,
    ) -> Result<Self, String> {
        let mut sources = HashMap::new();
        let mut ordered = documents.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|(uri, _)| *uri);
        for (uri, document) in ordered {
            let Some(path) = file_uri_path(uri) else {
                continue;
            };
            let path = match source_identity(&path) {
                Ok(path) => path,
                // An inaccessible buffer in another context must not poison
                // this one; filesystem sources still report their read errors.
                Err(error) if uri == preferred_uri => {
                    return Err(format!("cannot resolve `{}`: {error}", path.display()));
                }
                Err(_) => continue,
            };
            let overlay = (uri.as_str(), document);
            if uri == preferred_uri {
                sources.insert(path, overlay);
            } else {
                sources.entry(path).or_insert(overlay);
            }
        }
        Ok(Self { sources })
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.sources.keys()
    }

    pub(super) fn get(&self, path: &Path) -> Option<(&'a str, &'a Document)> {
        self.sources.get(path).copied()
    }

    pub(super) fn uri(&self, path: &Path) -> String {
        self.get(path)
            .map_or_else(|| path_file_uri(path), |(uri, _)| uri.to_owned())
    }
}
