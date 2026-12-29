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
        path: path.display().to_string(),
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
        documents,
    ))
}

pub(super) struct ProjectModules {
    named: HashMap<PathBuf, String>,
    candidates: HashSet<PathBuf>,
}
impl ProjectModules {
    pub(super) fn new(project: &Project, target: &str) -> Result<Self, String> {
        let root = project.source_root()?;
        let mut selection = Self {
            named: HashMap::new(),
            candidates: HashSet::new(),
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
            return Ok(Some(name.clone()));
        }
        if self.candidates.contains(path) {
            return Ok(None);
        }
        module_from_source_path(root, path).map(Some)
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
