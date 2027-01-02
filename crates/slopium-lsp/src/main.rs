mod completion;

use completion::{DocumentIndex, Site};
use crossbeam_channel::Sender;
use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::request::{
    Completion, DocumentSymbolRequest, GotoDefinition, HoverRequest, References, Rename,
    Request as LspRequest, SemanticTokensFullRequest,
};
use serde_json::{json, Value};
use slopic_core::analysis::{analyze_source, doc_comment, Analysis, AnalysisSymbolKind};
use slopic_core::ast::{Expr, ExprKind, PatternKind, Program, Type};
use slopic_core::diagnostic::Span;
use slopic_core::package::{
    analyze_package, DeclarationKind, ModuleBinding, ModuleSummary, PackageInput, PackageSource,
};
use slopic_core::syntax::SyntaxKind;
use slopic_core::CompileOptions;
use slopium_manifest::features::FeatureRequest;
use slopium_manifest::lock::Lockfile;
use slopium_manifest::manifest::Project;
use slopium_manifest::resolve::{resolve_workspace_with_features, Resolution};
use slopium_manifest::source::SourceId;
use slopium_manifest::sources::Sources;
use slopium_manifest::std_library::toolchain_package;
use slopium_manifest::store::{Access, Store};
use slopium_manifest::version::Version;
use slopium_manifest::workspace::{load_project, load_workspace, Workspace as PackageWorkspace};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[path = "editor_context.rs"]
mod editor_context;
use editor_context::{
    add_bundled_sources, build_standalone, bundled_root_namespace, context_diagnostic,
    source_identity, ProjectModules, SourceOverlays,
};

const DOCUMENT_SYMBOL: &str = DocumentSymbolRequest::METHOD;
const SEMANTIC_TOKENS_FULL: &str = SemanticTokensFullRequest::METHOD;
const COMPLETION: &str = Completion::METHOD;
const HOVER: &str = HoverRequest::METHOD;
const DEFINITION: &str = GotoDefinition::METHOD;
const REFERENCES: &str = References::METHOD;
const RENAME: &str = Rename::METHOD;

/// The words the language owns that are not builtins — every form, modifier and
/// type name a semantic token may be issued for. `analysis::BUILTINS` is the
/// other half and stays where it is.
/// Library traits such as `Clone` and `Display` remain indexed symbols, not keywords.
///
/// It sits at module scope rather than inside the request handler so that a test
/// can hold the editor's own lists against it. That is the whole reason it moved:
/// `package.rs` already deduplicated the operator table because two copies drift,
/// and the copies of this one that live in Vim and Lua drifted anyway.
const KEYWORDS: &[&str] = &[
    "fn",
    "test",
    "struct",
    "trait",
    "impl",
    "enum",
    "const", // Literal or checked integer/bool initializer (D-178).
    "let",
    "mut",
    "set",
    "+=",
    "-=",
    "*=",
    "/=",
    "%=",
    "++",
    "--",
    "if",
    "match",
    "when",
    "do",
    "defer",
    "format",
    "true",
    "false",
    "_",
    "unit",
    "bool",
    "i8",
    "i16",
    "i32",
    "i64",
    "u8",
    "u16",
    "u32",
    "u64",
    "f64",
    "String",
    "List",
    "Array",
    "Slice",
    "Fn",
    "Ptr",
    "lambda",
    "loop",
    "while",
    "break",
    "continue",
    "return",
    "export",
    "take",
    "extern",
    "try",
    "as",
    ":",
    "and",
    "or",
    "not",
    "unsafe",
    "inline",
    "comptime",
    "deprecated",
    "target",
];

struct Document {
    version: i32,
    text: String,
    analysis: Analysis,
    completion: DocumentIndex,
}

#[derive(Clone)]
struct WorkspaceFile {
    text: String,
}

#[derive(Clone)]
struct WorkspaceLocation {
    uri: String,
    span: Span,
}

/// What hover shows: the name, the sentence a person wrote, and the type the
/// compiler knows, in that order (`D-134`).
///
/// The sentence goes above the type deliberately. A reader who wrote the
/// declaration is looking for the type and finds it either way; a reader who
/// did not is looking for what it is for, and that is the half a type cannot
/// carry.
fn hover_markdown(name: &str, doc: Option<&str>, detail: &str) -> String {
    match doc {
        Some(doc) => format!("`{name}`\n\n{doc}\n\n{detail}"),
        None => format!("`{name}`\n\n{detail}"),
    }
}

/// The documentation window a completion item carries, drawn from the same
/// well hover draws from (`D-134`): the sentence a person wrote, then the type.
///
/// Completion and hover show one name two ways, so both render through
/// `hover_markdown`. Letting each grow its own renderer is how a popup and a
/// hover drift apart on the same declaration.
fn documentation_markdown(name: &str, doc: Option<&str>, detail: &str) -> Value {
    json!({
        "kind": "markdown",
        "value": hover_markdown(name, doc, detail),
    })
}

/// A function's signature as written, with every parameter typed.
///
/// The index builds a symbol's detail before checking has run, when a
/// parameter may carry no type at all, and drops them rather than invent one:
/// its detail says `fn f -> T` where the declaration names a parameter's type.
/// Once a file parses, `program` holds the types as they were written, and the
/// word someone is about to call is exactly where those belong.
fn written_function_detail(analysis: &Analysis, name: &str) -> Option<String> {
    let program = analysis.program.as_ref()?;
    if let Some(item) = program.functions.iter().find(|item| item.name == name) {
        let params = item
            .params
            .iter()
            .map(|parameter| parameter.ty.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Some(format!("fn {name}({params}) -> {}", item.return_type));
    }
    let item = program.externs.iter().find(|item| item.name == name)?;
    let params = item
        .params
        .iter()
        .map(Type::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("fn {name}({params}) -> {}", item.result))
}

struct WorkspaceSymbol {
    name: String,
    kind: AnalysisSymbolKind,
    detail: String,
    /// The `;;` block above the declaration, in the file it was declared in
    /// (`D-134`).
    doc: Option<String>,
    definition: WorkspaceLocation,
    occurrences: Vec<WorkspaceLocation>,
}

type LocalSymbolIndex = (
    Vec<slopic_core::analysis::AnalysisSymbol>,
    Vec<slopic_core::analysis::SymbolOccurrence>,
);

#[derive(Default)]
struct Workspace {
    files: HashMap<String, WorkspaceFile>,
    diagnostics: HashMap<String, Vec<slopic_core::diagnostic::Diagnostic>>,
    symbols: HashMap<String, WorkspaceSymbol>,
    visible: HashMap<String, Vec<(String, String)>>,
    local_symbols: HashMap<String, LocalSymbolIndex>,
    module_names: Vec<String>,
    module_exports: HashMap<String, Vec<ModuleBinding>>,
    module_sources: HashMap<String, String>,
    file_namespaces: HashMap<String, String>,
    source_uris: HashMap<PathBuf, String>,
}

#[derive(Default)]
struct Server {
    documents: HashMap<String, Document>,
    workspace: Option<Arc<Workspace>>,
    contexts: HashMap<String, Arc<Workspace>>,
    document_contexts: HashMap<String, String>,
    context_errors: HashMap<String, String>,
    /// The last workspace index built for each context. Completion keeps using
    /// it while a file is half-written and package analysis cannot run, so the
    /// project's modules and imported names do not vanish during an edit.
    completion_contexts: HashMap<String, Arc<Workspace>>,
}

fn main() -> Result<(), Box<dyn Error + Sync + Send>> {
    let (connection, threads) = Connection::stdio();
    let (initialize_id, _) = connection.initialize_start()?;
    connection.initialize_finish(
        initialize_id,
        json!({
            "capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": { "openClose": true, "change": 1, "save": { "includeText": true } },
                "hoverProvider": true,
                "completionProvider": { "triggerCharacters": [":", "&"] },
                "definitionProvider": true,
                "referencesProvider": true,
                "documentSymbolProvider": true,
                "renameProvider": true,
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": ["keyword", "function", "variable", "parameter", "property", "type", "enumMember"],
                        "tokenModifiers": ["declaration", "readonly"]
                    },
                    "full": true
                }
            },
            "serverInfo": { "name": "slopium-lsp", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;

    let mut server = Server::default();
    for message in &connection.receiver {
        match message {
            Message::Request(request) => {
                if connection.handle_shutdown(&request)? {
                    break;
                }
                server.handle_request(&connection.sender, request)?;
            }
            Message::Notification(notification) => {
                server.handle_notification(&connection.sender, notification)?;
            }
            Message::Response(_) => {}
        }
    }
    // The writer waits for the last sender to close before its thread exits.
    drop(connection);
    threads.join()?;
    Ok(())
}

impl Server {
    fn handle_notification(
        &mut self,
        sender: &Sender<Message>,
        notification: Notification,
    ) -> Result<(), Box<dyn Error + Sync + Send>> {
        match notification.method.as_str() {
            "textDocument/didOpen" => {
                let uri = string_at(&notification.params, &["textDocument", "uri"])?;
                let text = string_at(&notification.params, &["textDocument", "text"])?;
                let version = i32_at(&notification.params, &["textDocument", "version"])?;
                self.update(uri.clone(), version, text);
                self.publish_open_documents(sender)?;
            }
            "textDocument/didChange" => {
                let uri = string_at(&notification.params, &["textDocument", "uri"])?;
                let version = i32_at(&notification.params, &["textDocument", "version"])?;
                let text = notification
                    .params
                    .pointer("/contentChanges")
                    .and_then(Value::as_array)
                    .and_then(|changes| changes.last())
                    .and_then(|change| change.get("text"))
                    .and_then(Value::as_str)
                    .ok_or("didChange does not contain full text")?
                    .to_owned();
                if self.update(uri.clone(), version, text) {
                    self.publish_open_documents(sender)?;
                }
            }
            "textDocument/didSave" => {
                let uri = string_at(&notification.params, &["textDocument", "uri"])?;
                if let Some(text) = notification.params.get("text").and_then(Value::as_str) {
                    let version = self
                        .documents
                        .get(&uri)
                        .map_or(0, |document| document.version);
                    self.update(uri.clone(), version, text.to_owned());
                }
                self.publish_open_documents(sender)?;
            }
            "textDocument/didClose" => {
                let uri = string_at(&notification.params, &["textDocument", "uri"])?;
                self.documents.remove(&uri);
                let context = self.document_contexts.remove(&uri);
                if let Some(other) = self
                    .document_contexts
                    .iter()
                    .find(|(_, key)| Some(*key) == context.as_ref())
                    .map(|(uri, _)| uri.clone())
                {
                    self.refresh_workspace(&other);
                    self.publish_open_documents(sender)?;
                }
                self.retire_contexts();
                sender.send(Message::Notification(Notification::new(
                    "textDocument/publishDiagnostics".to_owned(),
                    json!({ "uri": uri, "diagnostics": [] }),
                )))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_request(
        &self,
        sender: &Sender<Message>,
        request: Request,
    ) -> Result<(), Box<dyn Error + Sync + Send>> {
        let result = match request.method.as_str() {
            DOCUMENT_SYMBOL => self.document_symbols(&request.params),
            SEMANTIC_TOKENS_FULL => self.semantic_tokens(&request.params),
            COMPLETION => self.completion(&request.params),
            HOVER => self.hover(&request.params),
            DEFINITION => self.definition(&request.params),
            REFERENCES => self.references(&request.params),
            RENAME => self.rename(&request.params),
            _ => {
                sender.send(Message::Response(Response::new_err(
                    request.id,
                    lsp_server::ErrorCode::MethodNotFound as i32,
                    format!("unsupported method `{}`", request.method),
                )))?;
                return Ok(());
            }
        };
        match result {
            Ok(value) => sender.send(Message::Response(Response::new_ok(request.id, value)))?,
            Err(message) => sender.send(Message::Response(Response::new_err(
                request.id,
                lsp_server::ErrorCode::InvalidParams as i32,
                message,
            )))?,
        }
        Ok(())
    }

    fn update(&mut self, uri: String, version: i32, text: String) -> bool {
        if self
            .documents
            .get(&uri)
            .is_some_and(|document| version < document.version)
        {
            return false;
        }
        let analysis = analyze_source(
            &uri,
            &text,
            &CompileOptions {
                validate_entry_point: document_requires_entry_point(&uri),
                ..CompileOptions::default()
            },
        );
        let completion = DocumentIndex::build(&text, &analysis.syntax);
        self.documents.insert(
            uri.clone(),
            Document {
                version,
                text,
                analysis,
                completion,
            },
        );
        self.refresh_workspace(&uri);
        true
    }

    fn publish_open_documents(
        &self,
        sender: &Sender<Message>,
    ) -> Result<(), Box<dyn Error + Sync + Send>> {
        for uri in self.documents.keys() {
            self.publish(sender, uri)?;
        }
        Ok(())
    }

    fn workspace_for(&self, uri: &str) -> Option<&Workspace> {
        if let Some(key) = self.document_contexts.get(uri) {
            return self.contexts.get(key).map(Arc::as_ref);
        }
        self.workspace
            .as_deref()
            .filter(|workspace| workspace.files.contains_key(uri))
    }

    fn completion_workspace_for(&self, uri: &str) -> Option<&Workspace> {
        if let Some(key) = self.document_contexts.get(uri) {
            return self
                .contexts
                .get(key)
                .or_else(|| self.completion_contexts.get(key))
                .map(Arc::as_ref);
        }
        self.workspace
            .as_deref()
            .filter(|workspace| workspace.files.contains_key(uri))
    }

    fn refresh_workspace(&mut self, uri: &str) {
        let Some(path) = file_uri_path(uri) else {
            return;
        };
        let manifest = find_manifest(&path);
        let key = manifest
            .as_ref()
            .map_or_else(|| uri.to_owned(), |path| path_file_uri(path));
        let result = if let Some(manifest) = &manifest {
            build_workspace(manifest, &self.documents, uri)
        } else {
            build_standalone(&path, uri, &self.documents)
        };
        for document_uri in self.documents.keys() {
            let document_key = file_uri_path(document_uri)
                .and_then(|path| find_manifest(&path))
                .map_or_else(|| document_uri.clone(), |path| path_file_uri(&path));
            if document_key == key {
                self.document_contexts
                    .insert(document_uri.clone(), key.clone());
            }
        }
        match result {
            Ok(workspace) => {
                let workspace = Arc::new(workspace);
                self.contexts.insert(key.clone(), workspace.clone());
                self.completion_contexts
                    .insert(key.clone(), workspace.clone());
                self.context_errors.remove(&key);
                self.workspace = Some(workspace.clone());
                for (document_uri, document) in &mut self.documents {
                    if self.document_contexts.get(document_uri) == Some(&key) {
                        if let Some((symbols, occurrences)) =
                            workspace.local_symbols.get(document_uri)
                        {
                            document.analysis.symbols = symbols.clone();
                            document.analysis.occurrences = occurrences.clone();
                        }
                    }
                }
            }
            Err(error) => {
                self.contexts.remove(&key);
                self.context_errors.insert(key, error);
                self.workspace = None;
            }
        }
        self.retire_contexts();
    }

    fn retire_contexts(&mut self) {
        self.contexts.retain(|key, _| {
            self.document_contexts
                .values()
                .any(|context| context == key)
        });
        self.context_errors.retain(|key, _| {
            self.document_contexts
                .values()
                .any(|context| context == key)
        });
    }

    fn diagnostic_related_information(
        &self,
        uri: &str,
        document: &Document,
        diagnostic: &slopic_core::diagnostic::Diagnostic,
    ) -> Vec<Value> {
        diagnostic
            .labels
            .iter()
            .filter_map(|label| {
                let related_uri = label.file.as_ref().map_or_else(
                    || uri.to_owned(),
                    |file| {
                        self.workspace_for(uri)
                            .and_then(|workspace| workspace.source_uris.get(Path::new(file)))
                            .cloned()
                            .unwrap_or_else(|| path_file_uri(Path::new(file)))
                    },
                );
                let text = if related_uri == uri {
                    Some(document.text.as_str())
                } else {
                    self.documents
                        .get(&related_uri)
                        .map(|document| document.text.as_str())
                        .or_else(|| {
                            self.workspace_for(uri)?
                                .files
                                .get(&related_uri)
                                .map(|file| file.text.as_str())
                        })
                }?;
                Some(json!({
                    "location": { "uri": related_uri, "range": span_range(text, label.span) },
                    "message": label.message,
                }))
            })
            .collect()
    }

    fn publish(
        &self,
        sender: &Sender<Message>,
        uri: &str,
    ) -> Result<(), Box<dyn Error + Sync + Send>> {
        let Some(document) = self.documents.get(uri) else {
            return Ok(());
        };
        if let Some(error) = self
            .document_contexts
            .get(uri)
            .and_then(|key| self.context_errors.get(key))
        {
            sender.send(Message::Notification(Notification::new(
                "textDocument/publishDiagnostics".to_owned(),
                json!({"uri":uri,"version":document.version,"diagnostics":[context_diagnostic(error)]}),
            )))?;
            return Ok(());
        }
        let workspace_diagnostics = self
            .workspace_for(uri)
            .and_then(|workspace| workspace.diagnostics.get(uri));
        let diagnostics = workspace_diagnostics
            .map(Vec::as_slice)
            .unwrap_or(&document.analysis.diagnostics)
            .iter()
            .map(|diagnostic| {
                let mut message = diagnostic.message.clone();
                if let Some(help) = &diagnostic.help {
                    message.push_str("\nhelp: ");
                    message.push_str(help);
                }
                for note in &diagnostic.notes {
                    message.push_str("\nnote: ");
                    message.push_str(note);
                }
                json!({
                    "range": span_range(&document.text, diagnostic.span),
                    "severity": match diagnostic.severity {
                        slopic_core::diagnostic::Severity::Error => 1,
                        slopic_core::diagnostic::Severity::Warning => 2,
                    },
                    "code": diagnostic.code,
                    "source": "slopic",
                    "message": message,
                    "relatedInformation": self.diagnostic_related_information(uri, document, diagnostic),
                    "data": { "suggestions": diagnostic.suggestions }
                })
            })
            .collect::<Vec<_>>();
        sender.send(Message::Notification(Notification::new(
            "textDocument/publishDiagnostics".to_owned(),
            json!({
                "uri": uri,
                "version": document.version,
                "diagnostics": diagnostics
            }),
        )))?;
        Ok(())
    }

    fn document<'a>(&'a self, params: &'a Value) -> Result<(&'a str, &'a Document), String> {
        let uri = params
            .pointer("/textDocument/uri")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing textDocument.uri".to_owned())?;
        self.documents
            .get(uri)
            .map(|document| (uri, document))
            .ok_or_else(|| format!("document `{uri}` is not open"))
    }

    fn document_symbols(&self, params: &Value) -> Result<Value, String> {
        let (_, document) = self.document(params)?;
        Ok(Value::Array(
            document
                .analysis
                .symbols
                .iter()
                .filter(|symbol| symbol.definition != Span::default())
                .map(|symbol| {
                    let range = span_range(&document.text, symbol.definition);
                    json!({
                        "name": symbol.name,
                        "detail": symbol.detail,
                        "kind": symbol_kind(symbol.kind),
                        "range": range,
                        "selectionRange": range
                    })
                })
                .collect(),
        ))
    }

    fn semantic_tokens(&self, params: &Value) -> Result<Value, String> {
        let (_, document) = self.document(params)?;
        let mut tokens = Vec::<(usize, usize, u32, u32)>::new();
        for occurrence in &document.analysis.occurrences {
            let Some(symbol) = document
                .analysis
                .symbols
                .iter()
                .find(|symbol| symbol.id == occurrence.symbol)
            else {
                continue;
            };
            let token_type = match symbol.kind {
                AnalysisSymbolKind::Function | AnalysisSymbolKind::Builtin => 1,
                AnalysisSymbolKind::Variable => 2,
                AnalysisSymbolKind::Parameter => 3,
                AnalysisSymbolKind::Field => 4,
                AnalysisSymbolKind::Struct
                | AnalysisSymbolKind::Trait
                | AnalysisSymbolKind::Enum => 5,
                AnalysisSymbolKind::Constructor => 6,
                // A `const` is a compile-time value, and the editor already
                // has a colour for a name that never changes.
                AnalysisSymbolKind::Constant => 2,
            };
            let modifiers = if occurrence.is_definition { 1 } else { 0 };
            tokens.push((
                occurrence.span.start,
                occurrence.span.end,
                token_type,
                modifiers,
            ));
        }
        for token in &document.analysis.syntax.tokens {
            // A reserved word is a word of the language even though nothing
            // defines it: it reads as a keyword, and the diagnostic under it
            // says what it is kept for.
            if token.kind == SyntaxKind::Atom
                && slopic_core::ast::reserved_word(&token.text).is_some()
            {
                tokens.push((token.span.start, token.span.end, 0, 0));
                continue;
            }
            if token.kind == SyntaxKind::Atom && KEYWORDS.contains(&token.text.as_str()) {
                let token_type = if matches!(
                    token.text.as_str(),
                    "unit"
                        | "bool"
                        | "i8"
                        | "i16"
                        | "i32"
                        | "i64"
                        | "u8"
                        | "u16"
                        | "u32"
                        | "u64"
                        | "f64"
                        | "String"
                        | "List"
                        | "Array"
                        | "Slice"
                        | "Fn"
                        | "Ptr"
                ) {
                    5
                } else {
                    0
                };
                tokens.push((token.span.start, token.span.end, token_type, 0));
            }
        }
        tokens.sort_by_key(|token| token.0);
        tokens.dedup_by_key(|token| token.0);
        let mut data = Vec::new();
        let mut previous_line = 0u32;
        let mut previous_start = 0u32;
        for (start, end, token_type, modifiers) in tokens {
            let position = offset_position(&document.text, start);
            let end_position = offset_position(&document.text, end);
            if position["line"] != end_position["line"] {
                continue;
            }
            let line = position["line"].as_u64().unwrap_or(0) as u32;
            let character = position["character"].as_u64().unwrap_or(0) as u32;
            let length = end_position["character"].as_u64().unwrap_or(0) as u32 - character;
            data.extend([
                line - previous_line,
                if line == previous_line {
                    character - previous_start
                } else {
                    character
                },
                length,
                token_type,
                modifiers,
            ]);
            previous_line = line;
            previous_start = character;
        }
        Ok(json!({ "data": data }))
    }

    fn completion(&self, params: &Value) -> Result<Value, String> {
        let (uri, document) = self.document(params)?;
        let offset = request_offset(params, &document.text)?;
        let tokens = &document.analysis.syntax.tokens;
        let word = completion::word_at(&document.text, tokens, offset);
        let site = completion::site_at(&document.text, &document.analysis.syntax, &word, offset);
        let workspace = self.completion_workspace_for(uri);
        let candidates = completion_candidates(uri, document, workspace, &word, &site, offset);
        let range = span_range(
            &document.text,
            Span {
                start: word.start,
                end: word.end,
                line: 0,
                column: 0,
            },
        );
        let mut items = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let kind = match candidate.kind {
                CandidateKind::Symbol(kind) => completion_kind(kind),
                CandidateKind::Keyword => 14,
                CandidateKind::Module => 9,
                CandidateKind::TypeParameter => 25,
            };
            let mut item = json!({
                "label": candidate.label,
                "kind": kind,
                "textEdit": {
                    "range": range,
                    "newText": candidate.label,
                },
            });
            if !candidate.detail.is_empty() {
                item["detail"] = json!(candidate.detail);
            }
            if let Some(doc) = &candidate.doc {
                item["documentation"] =
                    documentation_markdown(&candidate.label, Some(doc), &candidate.detail);
            }
            items.push(item);
        }
        Ok(json!({ "isIncomplete": false, "items": items }))
    }

    fn hover(&self, params: &Value) -> Result<Value, String> {
        let (uri, document) = self.document(params)?;
        let offset = request_offset(params, &document.text)?;
        if let Some(symbol) = self
            .workspace_for(uri)
            .and_then(|workspace| workspace.symbol_at(uri, offset))
        {
            let mut hover = json!({
                "contents": {
                    "kind": "markdown",
                    "value": hover_markdown(&symbol.name, symbol.doc.as_deref(), &symbol.detail),
                },
            });
            if let Some(span) = workspace_span_for_uri(symbol, uri) {
                hover["range"] = span_range(&document.text, span);
            }
            return Ok(hover);
        }
        let Some(symbol) = document.analysis.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        Ok(json!({
            "contents": {
                "kind": "markdown",
                "value": hover_markdown(&symbol.name, symbol.doc.as_deref(), &symbol.detail),
            },
            "range": span_range(&document.text, symbol.definition)
        }))
    }

    fn definition(&self, params: &Value) -> Result<Value, String> {
        let (uri, document) = self.document(params)?;
        let offset = request_offset(params, &document.text)?;
        if let Some((module, _)) = document
            .completion
            .module_references
            .iter()
            .find(|(_, span)| span.start <= offset && offset < span.end)
        {
            // Use this buffer's current token, not a span from a previous
            // successful package check. A module is a file, not a symbol.
            return Ok(self
                .workspace_for(uri)
                .and_then(|workspace| workspace.module_source(uri, module))
                .map_or(Value::Null, |uri| {
                    json!({
                        "uri": uri,
                        "range": {
                            "start": {"line": 0, "character": 0},
                            "end": {"line": 0, "character": 0}
                        }
                    })
                }));
        }
        if let Some(symbol) = self
            .workspace_for(uri)
            .and_then(|workspace| workspace.symbol_at(uri, offset))
        {
            let text = self
                .workspace_for(uri)
                .and_then(|workspace| workspace.files.get(&symbol.definition.uri))
                .map_or("", |file| file.text.as_str());
            return Ok(json!({
                "uri": symbol.definition.uri,
                "range": span_range(text, symbol.definition.span)
            }));
        }
        let Some(symbol) = document.analysis.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        if symbol.definition == Span::default() {
            return Ok(Value::Null);
        }
        Ok(json!({
            "uri": uri,
            "range": span_range(&document.text, symbol.definition)
        }))
    }

    fn references(&self, params: &Value) -> Result<Value, String> {
        let (uri, document) = self.document(params)?;
        let offset = request_offset(params, &document.text)?;
        let include_definition = params
            .pointer("/context/includeDeclaration")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if let Some(symbol) = self
            .workspace_for(uri)
            .and_then(|workspace| workspace.symbol_at(uri, offset))
        {
            let locations = symbol
                .occurrences
                .iter()
                .filter(|location| {
                    include_definition
                        || location.uri != symbol.definition.uri
                        || location.span != symbol.definition.span
                })
                .map(|location| {
                    let text = self
                        .workspace_for(uri)
                        .and_then(|workspace| workspace.files.get(&location.uri))
                        .map_or("", |file| file.text.as_str());
                    json!({
                        "uri": location.uri,
                        "range": span_range(text, location.span)
                    })
                })
                .collect::<Vec<_>>();
            return Ok(Value::Array(locations));
        }
        let Some(symbol) = document.analysis.symbol_at(offset) else {
            return Ok(json!([]));
        };
        Ok(Value::Array(
            document
                .analysis
                .occurrences_of(symbol.id)
                .filter(|occurrence| include_definition || !occurrence.is_definition)
                .map(|occurrence| {
                    json!({ "uri": uri, "range": span_range(&document.text, occurrence.span) })
                })
                .collect(),
        ))
    }

    fn rename(&self, params: &Value) -> Result<Value, String> {
        let (uri, document) = self.document(params)?;
        let offset = request_offset(params, &document.text)?;
        let new_name = params
            .get("newName")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing newName".to_owned())?;
        if new_name.is_empty()
            || new_name
                .chars()
                .any(|character| character.is_whitespace() || "()\";".contains(character))
        {
            return Err("newName is not a valid Slopium atom".to_owned());
        }
        if let Some(symbol) = self
            .workspace_for(uri)
            .and_then(|workspace| workspace.symbol_at(uri, offset))
        {
            let mut changes = serde_json::Map::new();
            for location in &symbol.occurrences {
                let text = self
                    .workspace_for(uri)
                    .and_then(|workspace| workspace.files.get(&location.uri))
                    .map_or("", |file| file.text.as_str());
                let mut span = location.span;
                if symbol.kind == AnalysisSymbolKind::Trait {
                    let Some(written) = text.get(span.start..span.end) else {
                        continue;
                    };
                    // An explicit import alias is a local spelling, not the
                    // declaration's name. Renaming the trait updates its import
                    // path while leaving that alias and its uses intact.
                    let last = written.rsplit(':').next().unwrap_or(written);
                    if last != symbol.name {
                        continue;
                    }
                    let prefix = written.len() - last.len();
                    span.start += prefix;
                    span.column += written[..prefix].chars().count();
                }
                changes
                    .entry(location.uri.clone())
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
                    .expect("workspace edit array")
                    .push(json!({
                        "range": span_range(text, span),
                        "newText": new_name
                    }));
            }
            return Ok(json!({ "changes": changes }));
        }
        let Some(symbol) = document.analysis.symbol_at(offset) else {
            return Ok(Value::Null);
        };
        if symbol.kind == AnalysisSymbolKind::Builtin {
            return Err("builtins cannot be renamed".to_owned());
        }
        let edits = document
            .analysis
            .occurrences_of(symbol.id)
            .map(|occurrence| {
                json!({
                    "range": span_range(&document.text, occurrence.span),
                    "newText": new_name
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "changes": { uri: edits } }))
    }
}

impl Workspace {
    fn module_source(&self, uri: &str, module: &str) -> Option<&str> {
        // Match package::module_path_for_unit: a global identity wins over a
        // package-relative spelling, including inside a dependency checkout.
        let target = self.module_sources.get(module).or_else(|| {
            let namespace = self.file_namespaces.get(uri)?;
            self.module_sources.get(&format!("{namespace}:{module}"))
        })?;
        self.files.contains_key(target).then_some(target.as_str())
    }

    fn symbol_at(&self, uri: &str, offset: usize) -> Option<&WorkspaceSymbol> {
        self.symbols.values().find(|symbol| {
            symbol.occurrences.iter().any(|location| {
                location.uri == uri && location.span.start <= offset && offset < location.span.end
            })
        })
    }
}

/// The symbol's span *within `uri`*, or `None` when it has none. Falling back
/// to the definition would hand back an offset measured against a different
/// file, which produces a nonsensical range at best.
fn workspace_span_for_uri(symbol: &WorkspaceSymbol, uri: &str) -> Option<Span> {
    symbol
        .occurrences
        .iter()
        .find(|location| location.uri == uri)
        .map(|location| location.span)
        .or_else(|| (symbol.definition.uri == uri).then_some(symbol.definition.span))
}

/// How the language server is allowed to reach a dependency's bytes.
///
/// Offline, always. Typing in an editor must not start a fetch: the analysis
/// runs on every keystroke, and a language server that clones a repository
/// because a manifest changed under the cursor is a language server nobody can
/// predict. What it can use is what a build already put in the store, pinned by
/// the lock — so a dependency the project has never built is reported as one,
/// which is the honest answer.
fn editor_sources(
    workspace: &PackageWorkspace,
) -> Result<(Sources, BTreeMap<String, FeatureRequest>), String> {
    let lock = match fs::read_to_string(workspace.lock_path()) {
        Ok(text) => Some(Lockfile::parse(&text)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("cannot read package lock: {error}")),
    };
    let store = Store::open().unwrap_or_else(|_| Store::at(workspace.target_dir().join("store")));
    let requests = lock
        .as_ref()
        .map(|lock| lock.root_features.clone())
        .unwrap_or_default();
    Ok((
        Sources::new(store, Access::Offline, false)
            .with_lock(lock.as_ref())
            .with_registries(slopium_manifest::registry::Registries::from_config(
                &workspace.config,
                &workspace.root,
            )?),
        requests,
    ))
}

/// Whether this package's entry module must define `main`.
///
/// `D-015`: a `lib.slp` entry and a manifest defining `[language-items]` are
/// both library packages, and neither needs an entry point.
fn validates_entry_point(project: &Project) -> bool {
    project.manifest.language_items.is_empty() && !project.is_library()
}

struct ParsedWorkspaceFile {
    uri: String,
    program: Program,
    tokens: Vec<slopic_core::lexer::Token>,
    /// The same file lexed losslessly, because the semantic lexer throws
    /// comments away and a `;;` block is what hover reads (`D-134`).
    trivia: Vec<slopic_core::syntax::SyntaxToken>,
}

/// Analyze the package an open file belongs to.
///
/// The manifest passed in is the nearest one above the file, so in a workspace
/// that is the file's own member: a member is analyzed as itself, against its
/// own dependencies, rather than as part of one flat blob of every member's
/// sources. The workspace is still loaded around it, because a member manifest
/// may inherit fields that only the workspace knows.
fn build_workspace(
    manifest_path: &Path,
    open_documents: &HashMap<String, Document>,
    preferred_uri: &str,
) -> Result<Workspace, String> {
    let loaded = load_workspace(Some(manifest_path.to_path_buf()))?;
    let project = loaded.select(None, false)?[0].clone();
    let source_root = project.source_root()?;
    let overlays = SourceOverlays::new(open_documents, preferred_uri)?;
    let namespace = bundled_root_namespace(&project)?;
    let target = std::env::var("SLOPIUM_TARGET")
        .ok()
        .or_else(|| project.manifest.build.target.clone())
        .unwrap_or_else(|| slopic_core::codegen::DEFAULT_TARGET.into());
    let toolchain_version = Version::parse(slopic_core::STANDARD_LIBRARY_VERSION)?;
    let (policy, requests) = editor_sources(&loaded)?;
    let workspace_resolution =
        resolve_workspace_with_features(&loaded, &toolchain_version, &policy, &requests)?;
    let resolution = workspace_resolution.member(&project.name)?;
    let selection = ProjectModules::new(
        &project,
        &target,
        &resolution.packages[&project.name].activation,
    )?;
    let raw_entry = match project.entry_path() {
        Ok(entry) => entry,
        Err(error) if project.entry.is_none() && project.is_library() => {
            // Bundled library archives have module sources but no lib.slp.
            // Editor analysis needs an anchor, not a synthesized public API.
            overlays
                .paths()
                .filter(|path| path.starts_with(&source_root))
                .min()
                .cloned()
                .ok_or(error)?
        }
        Err(error) => return Err(error),
    };
    let entry = match raw_entry.canonicalize() {
        Ok(entry) => entry,
        Err(error) => {
            let identity = source_identity(&raw_entry)
                .map_err(|error| format!("cannot resolve package entry: {error}"))?;
            if overlays.get(&identity).is_none() {
                return Err(format!("cannot resolve package entry: {error}"));
            }
            identity
        }
    };
    let entry_module = selection
        .name(&source_root, &entry)?
        .ok_or_else(|| "package entry is excluded for the selected target".to_owned())?;
    let entry_module = namespace.as_ref().map_or_else(
        || entry_module.clone(),
        |namespace| format!("{namespace}:{entry_module}"),
    );
    let mut source_paths = Vec::new();
    collect_workspace_sources(&source_root, &mut source_paths)?;
    source_paths.extend(
        overlays
            .paths()
            .filter(|path| {
                path.starts_with(&source_root) && path.extension().is_some_and(|ext| ext == "slp")
            })
            .cloned(),
    );
    let mut source_paths = source_paths
        .iter()
        .map(|path| {
            source_identity(path)
                .map_err(|error| format!("cannot resolve `{}`: {error}", path.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    source_paths.sort();
    source_paths.dedup();

    let mut files = HashMap::new();
    let mut sources = Vec::new();
    let mut excluded_uris = Vec::new();
    for canonical in source_paths {
        let Some(module) = selection.name(&source_root, &canonical)? else {
            excluded_uris.push(overlays.uri(&canonical));
            continue;
        };
        let uri = overlays.uri(&canonical);
        let text = match overlays.get(&canonical) {
            Some((_, document)) => document.text.clone(),
            None => fs::read_to_string(&canonical)
                .map_err(|error| format!("cannot read `{}`: {error}", canonical.display()))?,
        };
        files.insert(uri, WorkspaceFile { text: text.clone() });
        sources.push(PackageSource {
            path: canonical.display().to_string(),
            namespace: namespace.clone(),
            module,
            source: text,
        });
    }
    let language_items = language_items_from(resolution);
    add_resolved_dependencies(
        resolution,
        &policy,
        &target,
        &overlays,
        &mut files,
        &mut sources,
    )?;
    let input = PackageInput {
        name: project.name.clone(),
        entry_module,
        files: sources,
    };
    let mut context = index_context(
        input,
        files,
        CompileOptions {
            target,
            language_items,
            disabled_features: resolution
                .packages
                .values()
                .flat_map(|package| {
                    package.activation.disabled.iter().map(|(module, feature)| {
                        let module = if package.id == resolution.root {
                            module.clone()
                        } else {
                            format!("{}:{module}", package.namespace())
                        };
                        (module, feature.clone())
                    })
                })
                .collect(),
            validate_entry_point: validates_entry_point(&project),
            ..CompileOptions::default()
        },
        &overlays,
    );
    // An explicit exclusion is not a missing context to analyze standalone.
    for uri in excluded_uris {
        context.diagnostics.insert(uri, Vec::new());
    }
    Ok(context)
}

fn index_context(
    input: PackageInput,
    files: HashMap<String, WorkspaceFile>,
    options: CompileOptions,
    overlays: &SourceOverlays<'_>,
) -> Workspace {
    let entry = PathBuf::from(
        &input
            .files
            .iter()
            .find(|source| {
                source.namespace.as_ref().map_or_else(
                    || source.module.clone(),
                    |namespace| format!("{namespace}:{}", source.module),
                ) == input.entry_module
            })
            .expect("entry source supplied")
            .path,
    );
    let package = analyze_package(&input, &options);
    let mut diagnostics = files
        .keys()
        .map(|uri| (uri.clone(), Vec::new()))
        .collect::<HashMap<_, _>>();
    for diagnostic in &package.diagnostics {
        let path = PathBuf::from(&diagnostic.file);
        let uri = if path.is_absolute() {
            overlays.uri(&path)
        } else {
            overlays.uri(&entry)
        };
        diagnostics.entry(uri).or_default().push(diagnostic.clone());
    }

    let mut parsed = HashMap::<String, ParsedWorkspaceFile>::new();
    for source in &input.files {
        let Ok(tokens) = slopic_core::lexer::lex(&source.path, &source.source) else {
            continue;
        };
        // The raw tokens are what `atom_span` searches, so the expansion is
        // handed to the parser and not kept: an abbreviation stands for a form
        // nobody wrote, and no position in the file belongs to it.
        let Ok(expanded) = slopic_core::reader::expand(&source.path, &tokens) else {
            continue;
        };
        let Ok(forms) = slopic_core::parser::parse(&source.path, &expanded) else {
            continue;
        };
        let Ok(mut program) =
            slopic_core::ast::build_program_with_source(&source.path, &source.source, &forms)
        else {
            continue;
        };
        slopic_core::ast::select_for_target(&mut program, &options.target);
        let full_module = source.namespace.as_ref().map_or_else(
            || source.module.clone(),
            |namespace| format!("{namespace}:{}", source.module),
        );
        parsed.insert(
            full_module.clone(),
            ParsedWorkspaceFile {
                uri: overlays.uri(Path::new(&source.path)),
                program,
                tokens,
                trivia: slopic_core::syntax::lex_lossless(&source.source),
            },
        );
    }
    let mut workspace = Workspace {
        files,
        diagnostics,
        symbols: HashMap::new(),
        visible: HashMap::new(),
        local_symbols: HashMap::new(),
        module_names: Vec::new(),
        module_exports: HashMap::new(),
        module_sources: input
            .files
            .iter()
            .map(|source| {
                let module = source.namespace.as_ref().map_or_else(
                    || source.module.clone(),
                    |namespace| format!("{namespace}:{}", source.module),
                );
                (module, overlays.uri(Path::new(&source.path)))
            })
            .collect(),
        source_uris: input
            .files
            .iter()
            .map(|source| {
                (
                    PathBuf::from(&source.path),
                    overlays.uri(Path::new(&source.path)),
                )
            })
            .collect(),
        file_namespaces: input
            .files
            .iter()
            .filter_map(|source| {
                source
                    .namespace
                    .as_ref()
                    .map(|namespace| (overlays.uri(Path::new(&source.path)), namespace.clone()))
            })
            .collect(),
    };
    if let Some(program) = &package.program {
        for (source, base) in input
            .files
            .iter()
            .zip(slopic_core::package::source_bases(&input.files))
        {
            let uri = overlays.uri(Path::new(&source.path));
            if overlays.get(Path::new(&source.path)).is_none() {
                continue;
            }
            let module = source.namespace.as_ref().map_or_else(
                || source.module.clone(),
                |namespace| format!("{namespace}:{}", source.module),
            );
            if let Some(file) = parsed.get(&module) {
                workspace.local_symbols.insert(
                    uri,
                    slopic_core::analysis::index_package_source(
                        &source.source,
                        &file.program,
                        program,
                        base,
                    ),
                );
            }
        }
    }
    let modules = if package.modules.is_empty() {
        synthesized_module_summaries(&input, &parsed)
    } else {
        package.modules
    };
    index_workspace_symbols(&mut workspace, &modules, &parsed);
    workspace
}

/// Module summaries rebuilt from the files that did parse when package
/// analysis stopped at a syntax error. Completion still needs the project's
/// module names and exported names while the file under the cursor is only
/// half-written, and the other modules already have ordinary trees.
fn synthesized_module_summaries(
    input: &PackageInput,
    parsed: &HashMap<String, ParsedWorkspaceFile>,
) -> Vec<ModuleSummary> {
    struct Draft {
        path: String,
        module: String,
        declarations: Vec<slopic_core::package::ModuleDeclaration>,
        local: HashMap<String, String>,
        exports: Vec<(String, String)>,
        takes: Vec<(String, String, String)>,
    }
    let mut drafts = Vec::new();
    for source in &input.files {
        let full_module = source.namespace.as_ref().map_or_else(
            || source.module.clone(),
            |namespace| format!("{namespace}:{}", source.module),
        );
        let mut draft = Draft {
            path: source.path.clone(),
            module: full_module.clone(),
            declarations: Vec::new(),
            local: HashMap::new(),
            exports: Vec::new(),
            takes: Vec::new(),
        };
        let Some(file) = parsed.get(&full_module) else {
            drafts.push(draft);
            continue;
        };
        let mut add = |name: &str, canonical: String, kind: DeclarationKind, span: Span| {
            draft.local.insert(name.to_owned(), canonical.clone());
            draft
                .declarations
                .push(slopic_core::package::ModuleDeclaration {
                    name: name.to_owned(),
                    canonical,
                    kind,
                    span,
                });
        };
        let canonical_for = |name: &str| {
            if full_module == input.entry_module && name == "main" {
                "main".to_owned()
            } else {
                format!("{full_module}:{name}")
            }
        };
        for function in &file.program.functions {
            add(
                &function.name,
                canonical_for(&function.name),
                DeclarationKind::Function,
                function.span,
            );
        }
        for structure in &file.program.structs {
            add(
                &structure.name,
                canonical_for(&structure.name),
                DeclarationKind::Struct,
                structure.span,
            );
        }
        for enumeration in &file.program.enums {
            add(
                &enumeration.name,
                canonical_for(&enumeration.name),
                DeclarationKind::Enum,
                enumeration.span,
            );
        }
        for declaration in &file.program.externs {
            add(
                &declaration.name,
                canonical_for(&declaration.name),
                DeclarationKind::Extern,
                declaration.span,
            );
        }
        for constant in &file.program.consts {
            add(
                &constant.name,
                canonical_for(&constant.name),
                DeclarationKind::Const,
                constant.span,
            );
        }
        for declaration in &file.program.traits {
            add(
                &declaration.name,
                canonical_for(&declaration.name),
                DeclarationKind::Trait,
                declaration.span,
            );
        }
        for export in &file.program.exports {
            for item in &export.items {
                let canonical = if item.path.contains(':') {
                    if let Some((head, tail)) = item.path.split_once(':') {
                        draft
                            .local
                            .get(head)
                            .map_or_else(|| item.path.clone(), |base| format!("{base}:{tail}"))
                    } else {
                        item.path.clone()
                    }
                } else {
                    draft
                        .local
                        .get(&item.path)
                        .cloned()
                        .unwrap_or_else(|| item.path.clone())
                };
                draft.exports.push((item.alias.clone(), canonical));
            }
        }
        for take in &file.program.takes {
            for item in &take.items {
                draft
                    .takes
                    .push((take.module.clone(), item.path.clone(), item.alias.clone()));
            }
        }
        drafts.push(draft);
    }
    let export_maps = drafts
        .iter()
        .map(|draft| (draft.module.clone(), draft.exports.clone()))
        .collect::<HashMap<_, _>>();
    drafts
        .into_iter()
        .map(|draft| {
            let mut export_bindings = draft
                .exports
                .into_iter()
                .map(|(alias, canonical)| ModuleBinding {
                    name: alias,
                    canonical,
                })
                .collect::<Vec<_>>();
            export_bindings.sort_by(|left, right| left.name.cmp(&right.name));
            let mut exports = export_bindings
                .iter()
                .map(|binding| binding.name.clone())
                .collect::<Vec<_>>();
            exports.sort();
            let imports = draft
                .takes
                .into_iter()
                .map(|(module, path, alias)| {
                    let canonical = export_maps
                        .get(&module)
                        .and_then(|bindings| {
                            bindings
                                .iter()
                                .find(|(name, _)| *name == path)
                                .map(|(_, canonical)| canonical.clone())
                        })
                        .unwrap_or_else(|| format!("{module}:{path}"));
                    ModuleBinding {
                        name: alias,
                        canonical,
                    }
                })
                .collect::<Vec<_>>();
            let mut imports = imports;
            imports.sort_by(|left, right| left.name.cmp(&right.name));
            let mut declarations = draft.declarations;
            declarations.sort_by(|left, right| left.name.cmp(&right.name));
            ModuleSummary {
                path: draft.path,
                module: draft.module,
                exports,
                export_bindings,
                imports,
                declarations,
            }
        })
        .collect()
}

/// Turn a resolved graph into the flat source list `analyze_package` wants.
///
/// This replaces a second recursive dependency walk that mirrored the project
/// manager's. Two walks meant the editor could namespace a module differently
/// from the build, and nothing compared them (`D-034`).
fn add_resolved_dependencies(
    resolution: &Resolution,
    policy: &Sources,
    target: &str,
    overlays: &SourceOverlays<'_>,
    files: &mut HashMap<String, WorkspaceFile>,
    sources: &mut Vec<PackageSource>,
) -> Result<(), String> {
    for package in resolution.dependencies() {
        let namespace = package.namespace().to_owned();
        match (&package.id.source, &package.project) {
            // A toolchain dependency's alias is its package name — `SL1077`
            // refuses any other — so the namespace names the bundled package.
            (SourceId::Toolchain, _) => {
                let Some(bundled) = toolchain_package(&package.id.name) else {
                    continue;
                };
                let checksum = package.checksum.as_ref().ok_or_else(|| {
                    format!(
                        "{}: bundled package has no checksum",
                        slopium_manifest::codes::TOOLCHAIN_SOURCE
                    )
                })?;
                let tree = policy.checkout(&package.id, checksum)?;
                add_bundled_sources(bundled, &tree, files, sources)?;
            }
            // A fetched package has been unpacked into the store by the time
            // resolution returns, so it is read like any other directory.
            (
                SourceId::Path(_) | SourceId::Git { .. } | SourceId::Registry { .. },
                Some(project),
            ) => {
                let source_root = project.source_root()?;
                let selection = ProjectModules::new(project, target, &package.activation)?;
                let mut paths = Vec::new();
                collect_workspace_sources(&source_root, &mut paths)?;
                paths.extend(
                    overlays
                        .paths()
                        .filter(|path| {
                            path.starts_with(&source_root)
                                && path.extension().is_some_and(|ext| ext == "slp")
                        })
                        .cloned(),
                );
                let mut paths = paths
                    .iter()
                    .map(|path| {
                        source_identity(path).map_err(|error| {
                            format!("cannot resolve `{}`: {error}", path.display())
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                paths.sort();
                paths.dedup();
                for canonical in paths {
                    let Some(module) = selection.name(&source_root, &canonical)? else {
                        continue;
                    };
                    let uri = overlays.uri(&canonical);
                    let text = match overlays.get(&canonical) {
                        Some((_, document)) => document.text.clone(),
                        None => fs::read_to_string(&canonical).map_err(|error| {
                            format!("cannot read `{}`: {error}", canonical.display())
                        })?,
                    };
                    files.insert(uri, WorkspaceFile { text: text.clone() });
                    sources.push(PackageSource {
                        path: canonical.display().to_string(),
                        namespace: Some(namespace.clone()),
                        module,
                        source: text,
                    });
                }
            }
            (source, None) => {
                return Err(format!(
                    "package `{}` from `{source}` was resolved without a manifest",
                    package.id.name
                ))
            }
        }
    }
    Ok(())
}

/// The language items resolution settled on, in the compiler's shape.
fn language_items_from(resolution: &Resolution) -> slopic_core::LanguageItems {
    language_items_from_entries(
        resolution
            .language_items
            .iter()
            .map(|(name, path)| (name.clone(), path.clone())),
    )
}

fn language_items_from_entries(
    entries: impl IntoIterator<Item = (String, String)>,
) -> slopic_core::LanguageItems {
    let mut items = slopic_core::LanguageItems::default();
    for (name, path) in entries {
        let slot = match name.as_str() {
            "option" => &mut items.option,
            "result" => &mut items.result,
            "result-ok" => &mut items.result_ok,
            "result-err" => &mut items.result_err,
            _ => continue,
        };
        *slot = Some(path.clone());
    }
    items
}

fn index_workspace_symbols(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    parsed: &HashMap<String, ParsedWorkspaceFile>,
) {
    workspace.module_names = modules
        .iter()
        .map(|module| module.module.clone())
        .collect::<Vec<_>>();
    workspace.module_names.sort();
    workspace.module_names.dedup();
    workspace.module_exports = modules
        .iter()
        .map(|module| (module.module.clone(), module.export_bindings.clone()))
        .collect();
    for module in modules {
        let Some(file) = parsed.get(&module.module) else {
            continue;
        };
        let uri = file.uri.clone();
        for declaration in &module.declarations {
            let kind = match declaration.kind {
                DeclarationKind::Function | DeclarationKind::Extern => AnalysisSymbolKind::Function,
                DeclarationKind::Struct => AnalysisSymbolKind::Struct,
                DeclarationKind::Trait => AnalysisSymbolKind::Trait,
                DeclarationKind::Enum => AnalysisSymbolKind::Enum,
                DeclarationKind::Const => AnalysisSymbolKind::Constant,
            };
            let definition = atom_span(&file.tokens, declaration.span, &declaration.name)
                .unwrap_or(declaration.span);
            let detail = declaration_detail(&file.program, &declaration.name, kind);
            let location = WorkspaceLocation {
                uri: uri.clone(),
                span: definition,
            };
            workspace.symbols.insert(
                declaration.canonical.clone(),
                WorkspaceSymbol {
                    name: declaration.name.clone(),
                    kind,
                    detail,
                    doc: doc_comment(&file.trivia, declaration.span),
                    definition: location.clone(),
                    occurrences: vec![location],
                },
            );
        }
        for trait_decl in &file.program.traits {
            let Some(declaration) = module
                .declarations
                .iter()
                .find(|d| d.name == trait_decl.name)
            else {
                continue;
            };
            for method in &trait_decl.methods {
                let canonical = format!("{}:{}", declaration.canonical, method.name);
                let definition =
                    atom_span(&file.tokens, method.span, &method.name).unwrap_or(method.span);
                let params = method
                    .params
                    .iter()
                    .map(|p| p.ty.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                let location = WorkspaceLocation {
                    uri: uri.clone(),
                    span: definition,
                };
                workspace.symbols.insert(
                    canonical,
                    WorkspaceSymbol {
                        name: method.name.clone(),
                        kind: AnalysisSymbolKind::Function,
                        detail: format!(
                            "fn {}:{}({params}) -> {}",
                            trait_decl.name, method.name, method.return_type
                        ),
                        doc: doc_comment(&file.trivia, method.span),
                        definition: location.clone(),
                        occurrences: vec![location],
                    },
                );
            }
        }
        for enumeration in &file.program.enums {
            let Some(declaration) = module
                .declarations
                .iter()
                .find(|declaration| declaration.name == enumeration.name)
            else {
                continue;
            };
            for variant in &enumeration.variants {
                let canonical = format!("{}:{}", declaration.canonical, variant.name);
                let definition =
                    atom_span(&file.tokens, variant.span, &variant.name).unwrap_or(variant.span);
                let location = WorkspaceLocation {
                    uri: uri.clone(),
                    span: definition,
                };
                workspace.symbols.insert(
                    canonical.clone(),
                    WorkspaceSymbol {
                        name: variant.name.clone(),
                        kind: AnalysisSymbolKind::Constructor,
                        detail: format!("constructor {}:{}", enumeration.name, variant.name),
                        // A variant sits inside its enum's list, so a `;;` above
                        // one is inside a form rather than above a declaration
                        // and is not read (`D-134`).
                        doc: None,
                        definition: location.clone(),
                        occurrences: vec![location],
                    },
                );
            }
        }
    }

    for module in modules {
        let Some(uri) = workspace.module_sources.get(&module.module).cloned() else {
            continue;
        };
        let visible = workspace.visible.entry(uri.clone()).or_default();
        for declaration in &module.declarations {
            visible.push((declaration.name.clone(), declaration.canonical.clone()));
        }
        for import in &module.imports {
            visible.push((import.name.clone(), import.canonical.clone()));
        }
        for exported in modules {
            for binding in &exported.export_bindings {
                visible.push((
                    format!("{}:{}", exported.module, binding.name),
                    binding.canonical.clone(),
                ));
            }
        }
        let members = visible
            .iter()
            .flat_map(|(alias, canonical)| {
                let prefix = format!("{canonical}:");
                workspace.symbols.keys().filter_map(move |member| {
                    member
                        .strip_prefix(&prefix)
                        .map(|name| (format!("{alias}:{name}"), member.clone()))
                })
            })
            .collect::<Vec<_>>();
        visible.extend(members);
        visible.sort();
        visible.dedup();

        let Some(file) = parsed.get(&module.module) else {
            continue;
        };
        scan_program_occurrences(workspace, modules, module, file);
    }
}

fn declaration_detail(program: &Program, name: &str, kind: AnalysisSymbolKind) -> String {
    match kind {
        AnalysisSymbolKind::Function => program
            .functions
            .iter()
            .find(|item| item.name == name)
            .map(|item| {
                let params = item
                    .params
                    .iter()
                    .map(|parameter| parameter.ty.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("fn {name}({params}) -> {}", item.return_type)
            })
            // An `extern` is a function this package calls rather than one it
            // defines, so the popup owes its name the same signature a call
            // site needs.
            .or_else(|| {
                program
                    .externs
                    .iter()
                    .find(|item| item.name == name)
                    .map(|item| {
                        let params = item
                            .params
                            .iter()
                            .map(|parameter| parameter.ty.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("fn {name}({params}) -> {}", item.return_type)
                    })
            })
            .unwrap_or_else(|| format!("fn {name}")),
        AnalysisSymbolKind::Struct => format!("struct {name}"),
        AnalysisSymbolKind::Trait => format!("trait {name}"),
        AnalysisSymbolKind::Enum => format!("enum {name}"),
        AnalysisSymbolKind::Constant => program
            .consts
            .iter()
            .find(|item| item.name == name)
            .map(|item| match &item.ty {
                Some(ty) => format!("const {name} : {ty}"),
                None => format!("const {name}"),
            })
            .unwrap_or_else(|| format!("const {name}")),
        _ => name.to_owned(),
    }
}

fn scan_program_occurrences(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
) {
    for export in &file.program.exports {
        for item in &export.items {
            add_workspace_reference(workspace, modules, summary, file, &item.path, item.span);
        }
    }
    for take in &file.program.takes {
        for item in &take.items {
            if let Some(import) = summary
                .imports
                .iter()
                .find(|import| import.name == item.alias)
            {
                add_workspace_occurrence(
                    workspace,
                    &import.canonical,
                    &file.uri,
                    atom_span(&file.tokens, item.span, &item.path).unwrap_or(item.span),
                );
            }
        }
    }
    for implementation in &file.program.impls {
        add_workspace_reference(
            workspace,
            modules,
            summary,
            file,
            &implementation.trait_name,
            implementation.span,
        );
        scan_type_occurrences(
            workspace,
            modules,
            summary,
            file,
            &implementation.receiver,
            implementation.span,
        );
        for method in &implementation.methods {
            let path = format!("{}:{}", implementation.trait_name, method.name);
            if let Some(canonical) = resolve_workspace_name(modules, summary, &path) {
                if let Some(span) = atom_span(&file.tokens, method.span, &method.name) {
                    add_workspace_occurrence(workspace, &canonical, &file.uri, span);
                }
            }
            for parameter in &method.params {
                scan_type_occurrences(
                    workspace,
                    modules,
                    summary,
                    file,
                    &parameter.ty,
                    parameter.span,
                );
            }
            scan_type_occurrences(
                workspace,
                modules,
                summary,
                file,
                &method.return_type,
                method.span,
            );
            scan_expr_occurrences(workspace, modules, summary, file, &method.body);
        }
    }
    for declaration in &file.program.traits {
        for method in &declaration.methods {
            for parameter in &method.params {
                scan_type_occurrences(
                    workspace,
                    modules,
                    summary,
                    file,
                    &parameter.ty,
                    parameter.span,
                );
            }
            scan_type_occurrences(
                workspace,
                modules,
                summary,
                file,
                &method.return_type,
                method.span,
            );
        }
    }
    for function in &file.program.functions {
        for bound in &function.bounds {
            add_workspace_reference(
                workspace,
                modules,
                summary,
                file,
                &bound.trait_name,
                bound.span,
            );
        }
        for parameter in &function.params {
            scan_type_occurrences(
                workspace,
                modules,
                summary,
                file,
                &parameter.ty,
                parameter.span,
            );
        }
        scan_type_occurrences(
            workspace,
            modules,
            summary,
            file,
            &function.return_type,
            function.span,
        );
        scan_expr_occurrences(workspace, modules, summary, file, &function.body);
    }
    for constant in &file.program.consts {
        scan_const_occurrences(workspace, modules, summary, file, &constant.value);
        if let Some(ty) = &constant.ty {
            scan_type_occurrences(workspace, modules, summary, file, ty, constant.span);
        }
    }
    for structure in &file.program.structs {
        for field in &structure.fields {
            scan_type_occurrences(workspace, modules, summary, file, &field.ty, field.span);
        }
    }
    for enumeration in &file.program.enums {
        for variant in &enumeration.variants {
            for field in &variant.fields {
                scan_type_occurrences(workspace, modules, summary, file, &field.ty, field.span);
            }
        }
    }
    for test in &file.program.tests {
        scan_expr_occurrences(workspace, modules, summary, file, &test.body);
    }
}

// Initializers cannot bind locals. Unlike a general raw function expression,
// every value name here is a top-level reference, even after evaluation has
// reduced it away from typed IR.
fn scan_const_occurrences(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
    root: &Expr,
) {
    let mut pending = vec![root];
    while let Some(expression) = pending.pop() {
        match &expression.kind {
            ExprKind::Var { name, .. } => {
                add_workspace_reference(workspace, modules, summary, file, name, expression.span)
            }
            ExprKind::Call { callee, args } => {
                add_workspace_reference(workspace, modules, summary, file, callee, expression.span);
                pending.extend(args);
            }
            ExprKind::Convert { value, .. } => pending.push(value),
            ExprKind::Logical { operands, .. } => pending.extend(operands),
            ExprKind::If {
                condition,
                then_expr,
                else_expr,
            } => {
                pending.extend([condition.as_ref(), then_expr.as_ref(), else_expr.as_ref()]);
            }
            _ => {}
        }
    }
}

fn scan_expr_occurrences(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
    expression: &Expr,
) {
    match &expression.kind {
        ExprKind::Let { ty, value, .. } => {
            if let Some(ty) = ty {
                scan_type_occurrences(workspace, modules, summary, file, ty, expression.span);
            }
            scan_expr_occurrences(workspace, modules, summary, file, value);
        }
        ExprKind::Set { value, .. } | ExprKind::Update { value, .. } => {
            scan_expr_occurrences(workspace, modules, summary, file, value);
        }
        ExprKind::Defer(body) => {
            scan_expr_occurrences(workspace, modules, summary, file, body);
        }
        ExprKind::Compose { operands, .. } => {
            for operand in operands {
                scan_expr_occurrences(workspace, modules, summary, file, operand);
            }
        }
        ExprKind::Do(items) | ExprKind::Unsafe(items) => {
            for item in items {
                scan_expr_occurrences(workspace, modules, summary, file, item);
            }
        }
        ExprKind::If {
            condition,
            then_expr,
            else_expr,
        } => {
            scan_expr_occurrences(workspace, modules, summary, file, condition);
            scan_expr_occurrences(workspace, modules, summary, file, then_expr);
            scan_expr_occurrences(workspace, modules, summary, file, else_expr);
        }
        ExprKind::Loop { body } => {
            scan_expr_occurrences(workspace, modules, summary, file, body);
        }
        ExprKind::While { condition, body } => {
            scan_expr_occurrences(workspace, modules, summary, file, condition);
            scan_expr_occurrences(workspace, modules, summary, file, body);
        }
        ExprKind::Match { value, arms } => {
            scan_expr_occurrences(workspace, modules, summary, file, value);
            for arm in arms {
                scan_pattern_occurrences(workspace, modules, summary, file, &arm.pattern);
                if let Some(guard) = &arm.guard {
                    scan_expr_occurrences(workspace, modules, summary, file, guard);
                }
                scan_expr_occurrences(workspace, modules, summary, file, &arm.body);
            }
        }
        ExprKind::Borrow { value, .. } | ExprKind::Try(value) | ExprKind::Convert { value, .. } => {
            scan_expr_occurrences(workspace, modules, summary, file, value);
        }
        ExprKind::Call { callee, args } => {
            add_workspace_reference(workspace, modules, summary, file, callee, expression.span);
            for argument in args {
                scan_expr_occurrences(workspace, modules, summary, file, argument);
            }
        }
        ExprKind::Lambda {
            params,
            result,
            body,
            ..
        } => {
            for param in params {
                scan_type_occurrences(workspace, modules, summary, file, &param.ty, param.span);
            }
            scan_type_occurrences(workspace, modules, summary, file, result, expression.span);
            scan_expr_occurrences(workspace, modules, summary, file, body);
        }
        ExprKind::Format { args: operands, .. } | ExprKind::Logical { operands, .. } => {
            for operand in operands {
                scan_expr_occurrences(workspace, modules, summary, file, operand);
            }
        }
        ExprKind::Break(value) => {
            if let Some(value) = value {
                scan_expr_occurrences(workspace, modules, summary, file, value);
            }
        }
        ExprKind::Return(value) => {
            scan_expr_occurrences(workspace, modules, summary, file, value);
        }
        ExprKind::Var { name, .. } if name.contains(':') => {
            add_workspace_reference(workspace, modules, summary, file, name, expression.span);
        }
        ExprKind::Unit
        | ExprKind::Bool(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::String(_)
        | ExprKind::Var { .. }
        | ExprKind::Continue => {}
    }
}

fn scan_pattern_occurrences(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
    pattern: &slopic_core::ast::Pattern,
) {
    match &pattern.kind {
        PatternKind::Enum { path, fields } => {
            add_workspace_reference(workspace, modules, summary, file, path, pattern.span);
            for field in fields {
                scan_pattern_occurrences(workspace, modules, summary, file, field);
            }
        }
        PatternKind::Struct { path, fields } => {
            add_workspace_reference(workspace, modules, summary, file, path, pattern.span);
            for field in fields {
                scan_pattern_occurrences(workspace, modules, summary, file, &field.pattern);
            }
        }
        _ => {}
    }
}

fn scan_type_occurrences(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
    type_: &Type,
    span: Span,
) {
    match type_ {
        Type::Named(name) => {
            add_workspace_reference(workspace, modules, summary, file, name, span);
        }
        Type::Apply { name, args } => {
            add_workspace_reference(workspace, modules, summary, file, name, span);
            for argument in args {
                scan_type_occurrences(workspace, modules, summary, file, argument, span);
            }
        }
        Type::List(inner) | Type::Slice(inner) | Type::Ref { inner, .. } => {
            scan_type_occurrences(workspace, modules, summary, file, inner, span);
        }
        Type::Fn { params, result } => {
            for param in params {
                scan_type_occurrences(workspace, modules, summary, file, param, span);
            }
            scan_type_occurrences(workspace, modules, summary, file, result, span);
        }
        Type::Array { element, .. } => {
            scan_type_occurrences(workspace, modules, summary, file, element, span);
        }
        _ => {}
    }
}

fn add_workspace_reference(
    workspace: &mut Workspace,
    modules: &[ModuleSummary],
    summary: &ModuleSummary,
    file: &ParsedWorkspaceFile,
    name: &str,
    outer: Span,
) {
    let Some(canonical) = resolve_workspace_name(modules, summary, name) else {
        return;
    };
    let mut span = atom_span(&file.tokens, outer, name).unwrap_or(outer);
    if let Some((parent, _)) = canonical.rsplit_once(':') {
        if workspace
            .symbols
            .get(parent)
            .is_some_and(|symbol| symbol.kind == AnalysisSymbolKind::Trait)
        {
            if let Some((prefix, member)) = name.rsplit_once(':') {
                let mut trait_span = span;
                trait_span.end = trait_span.start + prefix.len();
                add_workspace_occurrence(workspace, parent, &file.uri, trait_span);
                span.start = span.end - member.len();
                span.column += prefix.chars().count() + 1;
            }
        }
    }
    add_workspace_occurrence(workspace, &canonical, &file.uri, span);
}

fn add_workspace_occurrence(workspace: &mut Workspace, canonical: &str, uri: &str, span: Span) {
    let Some(symbol) = workspace.symbols.get_mut(canonical) else {
        return;
    };
    if !symbol
        .occurrences
        .iter()
        .any(|location| location.uri == uri && location.span == span)
    {
        symbol.occurrences.push(WorkspaceLocation {
            uri: uri.to_owned(),
            span,
        });
    }
}

fn resolve_workspace_name(
    modules: &[ModuleSummary],
    current: &ModuleSummary,
    name: &str,
) -> Option<String> {
    if let Some(declaration) = current
        .declarations
        .iter()
        .find(|declaration| declaration.name == name)
    {
        return Some(declaration.canonical.clone());
    }
    if let Some(import) = current.imports.iter().find(|import| import.name == name) {
        return Some(import.canonical.clone());
    }
    if let Some((head, tail)) = name.split_once(':') {
        if let Some(declaration) = current
            .declarations
            .iter()
            .find(|declaration| declaration.name == head)
        {
            return Some(format!("{}:{tail}", declaration.canonical));
        }
        if let Some(import) = current.imports.iter().find(|import| import.name == head) {
            return Some(format!("{}:{tail}", import.canonical));
        }
    }
    let module = modules
        .iter()
        .filter(|module| {
            name.len() > module.module.len()
                && name.starts_with(&module.module)
                && name.as_bytes().get(module.module.len()) == Some(&b':')
        })
        .max_by_key(|module| module.module.len())?;
    let remainder = name.strip_prefix(&module.module)?.strip_prefix(':')?;
    let (exported, suffix) = remainder
        .split_once(':')
        .map_or((remainder, None), |(head, tail)| (head, Some(tail)));
    let canonical = module
        .export_bindings
        .iter()
        .find(|binding| binding.name == exported)?
        .canonical
        .clone();
    Some(suffix.map_or(canonical.clone(), |suffix| format!("{canonical}:{suffix}")))
}

fn atom_span(tokens: &[slopic_core::lexer::Token], outer: Span, name: &str) -> Option<Span> {
    tokens.iter().find_map(|token| {
        (matches!(&token.kind, slopic_core::lexer::TokenKind::Atom(text) if text == name)
            && token.span.start >= outer.start
            && token.span.end <= outer.end)
            .then_some(token.span)
    })
}

fn find_manifest(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() { path } else { path.parent()? };
    start
        .ancestors()
        .map(|directory| directory.join("Slopium.toml"))
        .find(|candidate| candidate.is_file())
        .and_then(|path| path.canonicalize().ok())
}

fn document_requires_entry_point(uri: &str) -> bool {
    let Some(path) = file_uri_path(uri) else {
        return false;
    };
    let Some(manifest_path) = find_manifest(&path) else {
        return false;
    };
    let Ok(project) = load_project(Some(manifest_path)) else {
        return false;
    };
    if !validates_entry_point(&project) {
        return false;
    }
    let Ok(entry) = project.entry_path() else {
        return false;
    };
    match (source_identity(&path), source_identity(&entry)) {
        (Ok(path), Ok(entry)) => path == entry,
        _ => path == entry,
    }
}

fn collect_workspace_sources(directory: &Path, output: &mut Vec<PathBuf>) -> Result<(), String> {
    slopic_core::collect_slp_sources(directory, output)
        .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))
}

fn module_from_source_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|error| format!("cannot derive module for `{}`: {error}", path.display()))?;
    let mut parts = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let last = parts
        .last_mut()
        .ok_or_else(|| format!("invalid source path `{}`", path.display()))?;
    *last = Path::new(last)
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid source file name `{}`", path.display()))?
        .to_owned();
    Ok(parts.join(":"))
}

fn path_file_uri(path: &Path) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut uri = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push('%');
            uri.push(char::from(HEX[usize::from(byte >> 4)]));
            uri.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    uri
}

fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(encoded.len());
    let input = encoded.as_bytes();
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' && index + 2 < input.len() {
            let hex = std::str::from_utf8(&input[index + 1..index + 3]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            bytes.push(input[index]);
            index += 1;
        }
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

fn string_at(value: &Value, path: &[&str]) -> Result<String, Box<dyn Error + Sync + Send>> {
    let mut value = value;
    for segment in path {
        value = value.get(*segment).ok_or("missing LSP field")?;
    }
    Ok(value
        .as_str()
        .ok_or("LSP field is not a string")?
        .to_owned())
}

fn i32_at(value: &Value, path: &[&str]) -> Result<i32, Box<dyn Error + Sync + Send>> {
    let mut value = value;
    for segment in path {
        value = value.get(*segment).ok_or("missing LSP field")?;
    }
    i32::try_from(value.as_i64().ok_or("LSP field is not an integer")?)
        .map_err(|error| error.into())
}

fn request_offset(params: &Value, text: &str) -> Result<usize, String> {
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing position.line".to_owned())? as u32;
    let character = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing position.character".to_owned())? as u32;
    position_offset(text, line, character).ok_or_else(|| "position is outside document".to_owned())
}

fn position_offset(text: &str, target_line: u32, target_character: u32) -> Option<usize> {
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (index, character) in text.char_indices() {
        if line == target_line {
            let mut utf16 = 0u32;
            for (relative, value) in text[line_start..].char_indices() {
                if value == '\n' {
                    break;
                }
                if utf16 >= target_character {
                    return (utf16 == target_character).then_some(line_start + relative);
                }
                utf16 += value.len_utf16() as u32;
            }
            return (utf16 == target_character).then_some(
                text[line_start..]
                    .find('\n')
                    .map_or(text.len(), |relative| line_start + relative),
            );
        }
        if character == '\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    (line == target_line && target_character == 0).then_some(line_start)
}

fn offset_position(text: &str, offset: usize) -> Value {
    // Spans can arrive from a different file than `text` (multi-module
    // packages shift offsets, and symbol lookups fall back to a definition in
    // another module), so clamping to the length is not enough: the offset has
    // to be walked back onto a character boundary or the slice panics and
    // takes the server down.
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let character = text[line_start..offset]
        .chars()
        .map(|character| character.len_utf16() as u32)
        .sum::<u32>();
    json!({ "line": line, "character": character })
}

fn span_range(text: &str, span: Span) -> Value {
    json!({
        "start": offset_position(text, span.start),
        "end": offset_position(text, span.end.max(span.start))
    })
}

fn symbol_kind(kind: AnalysisSymbolKind) -> u32 {
    match kind {
        AnalysisSymbolKind::Function | AnalysisSymbolKind::Builtin => 12,
        AnalysisSymbolKind::Parameter | AnalysisSymbolKind::Variable => 13,
        AnalysisSymbolKind::Struct => 23,
        AnalysisSymbolKind::Trait => 8,
        AnalysisSymbolKind::Enum => 10,
        AnalysisSymbolKind::Constructor => 22,
        AnalysisSymbolKind::Field => 8,
        AnalysisSymbolKind::Constant => 14,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CandidateKind {
    Symbol(AnalysisSymbolKind),
    Keyword,
    Module,
    TypeParameter,
}

struct CompletionCandidate {
    label: String,
    kind: CandidateKind,
    detail: String,
    doc: Option<String>,
    priority: u8,
    scope_len: usize,
    order_rev: usize,
}

const BUILTIN_TYPE_NAMES: &[&str] = &[
    "unit", "bool", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f64", "String", "List",
    "Array", "Slice", "Fn", "Ptr", "Self",
];

fn is_type_kind(kind: AnalysisSymbolKind) -> bool {
    matches!(
        kind,
        AnalysisSymbolKind::Struct | AnalysisSymbolKind::Trait | AnalysisSymbolKind::Enum
    )
}

fn local_visible(index: &DocumentIndex, symbol: &completion::LocalSymbol, offset: usize) -> bool {
    let hidden_by_lambda = index.lambda_scopes.iter().any(|scope| {
        scope.start <= offset
            && offset < scope.end
            && !(symbol.scope.start >= scope.start && symbol.scope.end <= scope.end)
    });
    !hidden_by_lambda
        && symbol.scope.start <= offset
        && offset < symbol.scope_end
        && symbol.visible_from <= offset
        && symbol.definition.start <= offset
}

fn analysis_symbol_match<'a>(
    document: &'a Document,
    local: &completion::LocalSymbol,
) -> Option<&'a slopic_core::analysis::AnalysisSymbol> {
    document.analysis.symbols.iter().find(|symbol| {
        symbol.name == local.name
            && symbol.definition.start == local.definition.start
            && symbol.definition.end == local.definition.end
    })
}

fn resolve_import_canonical(
    import: &completion::ImportBinding,
    workspace: Option<&Workspace>,
) -> Option<String> {
    let workspace = workspace?;
    if let Some(bindings) = workspace.module_exports.get(&import.module) {
        if let Some(binding) = bindings
            .iter()
            .find(|binding| binding.name == import.path || binding.name == import.alias)
        {
            return Some(binding.canonical.clone());
        }
    }
    let direct = format!("{}:{}", import.module, import.path);
    if workspace.symbols.contains_key(&direct) {
        return Some(direct);
    }
    if workspace.symbols.contains_key(&import.path) {
        return Some(import.path.clone());
    }
    None
}

fn visible_completion_entries(
    uri: &str,
    document: &Document,
    workspace: Option<&Workspace>,
) -> Vec<(String, String)> {
    let mut entries = workspace
        .and_then(|workspace| workspace.visible.get(uri))
        .cloned()
        .unwrap_or_default();
    for import in &document.completion.imports {
        let Some(canonical) = resolve_import_canonical(import, workspace) else {
            continue;
        };
        entries.push((import.alias.clone(), canonical.clone()));
        if let Some(workspace) = workspace {
            let prefix = format!("{canonical}:");
            for key in workspace.symbols.keys() {
                if let Some(member) = key.strip_prefix(&prefix) {
                    entries.push((format!("{}:{member}", import.alias), key.clone()));
                }
            }
        }
    }
    entries.sort();
    entries.dedup();
    entries
}

fn workspace_symbol_candidate(
    label: String,
    canonical: &str,
    workspace: Option<&Workspace>,
    priority: u8,
) -> Option<CompletionCandidate> {
    let symbol = workspace?.symbols.get(canonical)?;
    Some(CompletionCandidate {
        label,
        kind: CandidateKind::Symbol(symbol.kind),
        detail: symbol.detail.clone(),
        doc: symbol.doc.clone(),
        priority,
        scope_len: 0,
        order_rev: 0,
    })
}

fn local_symbol_candidate(
    label: String,
    document: &Document,
    index: &DocumentIndex,
    priority: u8,
    scope_len: usize,
    order_rev: usize,
) -> Option<CompletionCandidate> {
    if let Some(symbol) = index
        .symbols
        .iter()
        .chain(index.qualified.iter())
        .find(|symbol| symbol.name == label)
    {
        let (mut detail, doc) = if let Some(analysis) = analysis_symbol_match(document, symbol) {
            (analysis.detail.clone(), analysis.doc.clone())
        } else {
            (symbol.detail.clone(), symbol.doc.clone())
        };
        if symbol.kind == AnalysisSymbolKind::Function && !label.contains(':') {
            detail = written_function_detail(&document.analysis, &label).unwrap_or(detail);
        }
        return Some(CompletionCandidate {
            label,
            kind: CandidateKind::Symbol(symbol.kind),
            detail,
            doc,
            priority,
            scope_len,
            order_rev,
        });
    }
    let analysis = document
        .analysis
        .symbols
        .iter()
        .find(|symbol| symbol.name == label)?;
    Some(CompletionCandidate {
        label,
        kind: CandidateKind::Symbol(analysis.kind),
        detail: analysis.detail.clone(),
        doc: analysis.doc.clone(),
        priority,
        scope_len,
        order_rev,
    })
}

fn finish_candidates(mut candidates: Vec<CompletionCandidate>) -> Vec<CompletionCandidate> {
    candidates.sort_by(|left, right| {
        (
            left.priority,
            left.scope_len,
            left.order_rev,
            left.label.as_str(),
        )
            .cmp(&(
                right.priority,
                right.scope_len,
                right.order_rev,
                right.label.as_str(),
            ))
    });
    let mut seen = HashSet::new();
    candidates.retain(|candidate| seen.insert(candidate.label.clone()));
    candidates
}

fn expression_candidates(
    document: &Document,
    index: &DocumentIndex,
    workspace: Option<&Workspace>,
    visible: &[(String, String)],
    offset: usize,
    prefix: &str,
) -> Vec<CompletionCandidate> {
    let mut candidates = Vec::new();
    for symbol in &index.symbols {
        if symbol.top_level || symbol.name.contains(':') || !local_visible(index, symbol, offset) {
            continue;
        }
        if !symbol.name.starts_with(prefix) {
            continue;
        }
        let (detail, doc) = if let Some(analysis) = analysis_symbol_match(document, symbol) {
            (analysis.detail.clone(), analysis.doc.clone())
        } else {
            (symbol.detail.clone(), symbol.doc.clone())
        };
        let scope_len = symbol.scope_end.saturating_sub(symbol.scope.start);
        candidates.push(CompletionCandidate {
            label: symbol.name.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail,
            doc,
            priority: 0,
            scope_len,
            order_rev: usize::MAX.saturating_sub(symbol.order),
        });
    }
    for symbol in document.analysis.visible_symbols(offset) {
        if symbol.name.contains(':') || !symbol.name.starts_with(prefix) {
            continue;
        }
        match symbol.kind {
            AnalysisSymbolKind::Builtin | AnalysisSymbolKind::Field => continue,
            AnalysisSymbolKind::Variable | AnalysisSymbolKind::Parameter => {
                if index.symbols.iter().any(|local| {
                    !local.top_level
                        && local.name == symbol.name
                        && local_visible(index, local, offset)
                }) {
                    continue;
                }
                candidates.push(CompletionCandidate {
                    label: symbol.name.clone(),
                    kind: CandidateKind::Symbol(symbol.kind),
                    detail: symbol.detail.clone(),
                    doc: symbol.doc.clone(),
                    priority: 1,
                    scope_len: 1,
                    order_rev: 1,
                });
            }
            AnalysisSymbolKind::Function
            | AnalysisSymbolKind::Struct
            | AnalysisSymbolKind::Trait
            | AnalysisSymbolKind::Enum
            | AnalysisSymbolKind::Constructor
            | AnalysisSymbolKind::Constant => {
                let detail = if symbol.kind == AnalysisSymbolKind::Function {
                    written_function_detail(&document.analysis, &symbol.name)
                        .unwrap_or_else(|| symbol.detail.clone())
                } else {
                    symbol.detail.clone()
                };
                candidates.push(CompletionCandidate {
                    label: symbol.name.clone(),
                    kind: CandidateKind::Symbol(symbol.kind),
                    detail,
                    doc: symbol.doc.clone(),
                    priority: 2,
                    scope_len: 0,
                    order_rev: 0,
                });
            }
        }
    }
    for symbol in index.symbols.iter().filter(|symbol| symbol.top_level) {
        if symbol.name.contains(':') || !symbol.name.starts_with(prefix) {
            continue;
        }
        let (mut detail, doc) = if let Some(analysis) = analysis_symbol_match(document, symbol) {
            (analysis.detail.clone(), analysis.doc.clone())
        } else {
            (symbol.detail.clone(), symbol.doc.clone())
        };
        if symbol.kind == AnalysisSymbolKind::Function && !symbol.name.contains(':') {
            detail = written_function_detail(&document.analysis, &symbol.name).unwrap_or(detail);
        }
        candidates.push(CompletionCandidate {
            label: symbol.name.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail,
            doc,
            priority: 2,
            scope_len: 0,
            order_rev: 0,
        });
    }
    for (label, canonical) in visible {
        if label.contains(':') || !label.starts_with(prefix) {
            continue;
        }
        if let Some(candidate) = workspace_symbol_candidate(label.clone(), canonical, workspace, 2)
        {
            candidates.push(candidate);
        }
    }
    for (name, detail) in slopic_core::analysis::BUILTINS {
        if !name.starts_with(prefix) {
            continue;
        }
        candidates.push(CompletionCandidate {
            label: (*name).to_owned(),
            kind: CandidateKind::Symbol(AnalysisSymbolKind::Builtin),
            detail: (*detail).to_owned(),
            doc: None,
            priority: 3,
            scope_len: 0,
            order_rev: 0,
        });
    }
    for keyword in KEYWORDS.iter().copied().chain(["&", "&mut", "$"]) {
        if !keyword.starts_with(prefix) {
            continue;
        }
        let detail = if keyword == "format" {
            "literal Display formatting -> String; arguments before callbacks".to_owned()
        } else {
            String::new()
        };
        candidates.push(CompletionCandidate {
            label: keyword.to_owned(),
            kind: CandidateKind::Keyword,
            detail,
            doc: None,
            priority: 4,
            scope_len: 0,
            order_rev: 0,
        });
    }
    finish_candidates(candidates)
}

fn qualified_candidates(
    document: &Document,
    index: &DocumentIndex,
    workspace: Option<&Workspace>,
    visible: &[(String, String)],
    prefix: &str,
) -> Vec<CompletionCandidate> {
    let mut candidates = Vec::new();
    for (label, canonical) in visible {
        if !label.contains(':') || !label.starts_with(prefix) {
            continue;
        }
        if let Some(candidate) = workspace_symbol_candidate(label.clone(), canonical, workspace, 1)
        {
            candidates.push(candidate);
        }
    }
    for symbol in &index.qualified {
        if !symbol.name.starts_with(prefix) {
            continue;
        }
        let (detail, doc) = if let Some(analysis) = analysis_symbol_match(document, symbol) {
            (analysis.detail.clone(), analysis.doc.clone())
        } else {
            (symbol.detail.clone(), symbol.doc.clone())
        };
        candidates.push(CompletionCandidate {
            label: symbol.name.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail,
            doc,
            priority: 0,
            scope_len: 0,
            order_rev: symbol.order,
        });
    }
    finish_candidates(candidates)
}

fn type_candidates(
    document: &Document,
    index: &DocumentIndex,
    workspace: Option<&Workspace>,
    visible: &[(String, String)],
    prefix: &str,
    offset: usize,
) -> Vec<CompletionCandidate> {
    let mut candidates = Vec::new();
    if prefix.contains(':') {
        for (label, canonical) in visible {
            if !label.contains(':') || !label.starts_with(prefix) {
                continue;
            }
            let Some(workspace) = workspace else { continue };
            let Some(symbol) = workspace.symbols.get(canonical) else {
                continue;
            };
            if !is_type_kind(symbol.kind) {
                continue;
            }
            candidates.push(CompletionCandidate {
                label: label.clone(),
                kind: CandidateKind::Symbol(symbol.kind),
                detail: symbol.detail.clone(),
                doc: symbol.doc.clone(),
                priority: 1,
                scope_len: 0,
                order_rev: 0,
            });
        }
        return finish_candidates(candidates);
    }
    for name in BUILTIN_TYPE_NAMES {
        if !name.starts_with(prefix) {
            continue;
        }
        candidates.push(CompletionCandidate {
            label: (*name).to_owned(),
            kind: CandidateKind::Keyword,
            detail: "type".to_owned(),
            doc: None,
            priority: 3,
            scope_len: 0,
            order_rev: 0,
        });
    }
    for parameter in &index.type_params {
        if parameter.scope.start <= offset
            && offset < parameter.scope_end
            && parameter.name.starts_with(prefix)
        {
            candidates.push(CompletionCandidate {
                label: parameter.name.clone(),
                kind: CandidateKind::TypeParameter,
                detail: "type parameter".to_owned(),
                doc: None,
                priority: 0,
                scope_len: parameter.scope_end.saturating_sub(parameter.scope.start),
                order_rev: 0,
            });
        }
    }
    for symbol in &index.symbols {
        if !symbol.top_level || !is_type_kind(symbol.kind) || !symbol.name.starts_with(prefix) {
            continue;
        }
        let (detail, doc) = if let Some(analysis) = analysis_symbol_match(document, symbol) {
            (analysis.detail.clone(), analysis.doc.clone())
        } else {
            (symbol.detail.clone(), symbol.doc.clone())
        };
        candidates.push(CompletionCandidate {
            label: symbol.name.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail,
            doc,
            priority: 1,
            scope_len: 0,
            order_rev: 0,
        });
    }
    for symbol in document.analysis.visible_symbols(offset) {
        if !is_type_kind(symbol.kind) || !symbol.name.starts_with(prefix) {
            continue;
        }
        candidates.push(CompletionCandidate {
            label: symbol.name.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail: symbol.detail.clone(),
            doc: symbol.doc.clone(),
            priority: 1,
            scope_len: 0,
            order_rev: 0,
        });
    }
    for (label, canonical) in visible {
        if label.contains(':') || !label.starts_with(prefix) {
            continue;
        }
        let Some(workspace) = workspace else { continue };
        let Some(symbol) = workspace.symbols.get(canonical) else {
            continue;
        };
        if !is_type_kind(symbol.kind) {
            continue;
        }
        candidates.push(CompletionCandidate {
            label: label.clone(),
            kind: CandidateKind::Symbol(symbol.kind),
            detail: symbol.detail.clone(),
            doc: symbol.doc.clone(),
            priority: 2,
            scope_len: 0,
            order_rev: 0,
        });
    }
    finish_candidates(candidates)
}

fn take_module_candidates(workspace: Option<&Workspace>, prefix: &str) -> Vec<CompletionCandidate> {
    let Some(workspace) = workspace else {
        return Vec::new();
    };
    let mut candidates = workspace
        .module_names
        .iter()
        .filter(|module| module.starts_with(prefix))
        .map(|module| CompletionCandidate {
            label: module.clone(),
            kind: CandidateKind::Module,
            detail: "module".to_owned(),
            doc: None,
            priority: 0,
            scope_len: 0,
            order_rev: 0,
        })
        .collect::<Vec<_>>();
    candidates = finish_candidates(candidates);
    candidates
}

fn take_export_candidates(
    module: &str,
    prefix: &str,
    workspace: Option<&Workspace>,
) -> Vec<CompletionCandidate> {
    let Some(workspace) = workspace else {
        return Vec::new();
    };
    let Some(bindings) = workspace.module_exports.get(module) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for binding in bindings {
        if !binding.name.starts_with(prefix) {
            continue;
        }
        match workspace.symbols.get(&binding.canonical) {
            Some(symbol) => candidates.push(CompletionCandidate {
                label: binding.name.clone(),
                kind: CandidateKind::Symbol(symbol.kind),
                detail: symbol.detail.clone(),
                doc: symbol.doc.clone(),
                priority: 0,
                scope_len: 0,
                order_rev: 0,
            }),
            None => candidates.push(CompletionCandidate {
                label: binding.name.clone(),
                kind: CandidateKind::Symbol(AnalysisSymbolKind::Function),
                detail: "export".to_owned(),
                doc: None,
                priority: 0,
                scope_len: 0,
                order_rev: 0,
            }),
        }
    }
    finish_candidates(candidates)
}

fn export_candidates(
    document: &Document,
    index: &DocumentIndex,
    workspace: Option<&Workspace>,
    visible: &[(String, String)],
    prefix: &str,
) -> Vec<CompletionCandidate> {
    let mut candidates = Vec::new();
    for name in &index.top_level_names {
        if !name.starts_with(prefix) {
            continue;
        }
        if let Some(candidate) = local_symbol_candidate(name.clone(), document, index, 0, 0, 0) {
            candidates.push(candidate);
            continue;
        }
        if let Some((_, canonical)) = visible.iter().find(|(label, _)| label == name) {
            if let Some(candidate) =
                workspace_symbol_candidate(name.clone(), canonical, workspace, 0)
            {
                candidates.push(candidate);
            }
        }
    }
    finish_candidates(candidates)
}

fn field_candidates(
    document: &Document,
    index: &DocumentIndex,
    offset: usize,
    base: &str,
    prefix: &str,
) -> Vec<CompletionCandidate> {
    if base.is_empty() {
        return Vec::new();
    }
    let mut details = Vec::new();
    let mut locals = index
        .symbols
        .iter()
        .filter(|symbol| {
            !symbol.top_level && symbol.name == base && local_visible(index, symbol, offset)
        })
        .collect::<Vec<_>>();
    locals.sort_by_key(|symbol| {
        (
            symbol.scope_end.saturating_sub(symbol.scope.start),
            usize::MAX.saturating_sub(symbol.order),
        )
    });
    for symbol in locals {
        let detail = analysis_symbol_match(document, symbol)
            .map_or_else(|| symbol.detail.clone(), |analysis| analysis.detail.clone());
        details.push(detail);
    }
    for symbol in document.analysis.visible_symbols(offset) {
        if symbol.name == base {
            details.push(symbol.detail.clone());
        }
    }
    let mut candidates = Vec::new();
    for detail in details {
        let mut type_name = detail.trim();
        loop {
            if let Some(rest) = type_name.strip_prefix("&mut ") {
                type_name = rest.trim();
            } else if let Some(rest) = type_name.strip_prefix('&') {
                type_name = rest.trim();
            } else {
                break;
            }
        }
        let type_name = type_name
            .split_once('<')
            .map_or(type_name, |(base, _)| base);
        let type_name = type_name.rsplit(':').next().unwrap_or(type_name);
        let Some(fields) = index.struct_fields.get(type_name) else {
            continue;
        };
        for (field, ty) in fields {
            if !field.starts_with(prefix) {
                continue;
            }
            candidates.push(CompletionCandidate {
                label: field.clone(),
                kind: CandidateKind::Symbol(AnalysisSymbolKind::Field),
                detail: ty.clone(),
                doc: None,
                priority: 0,
                scope_len: 0,
                order_rev: 0,
            });
        }
    }
    finish_candidates(candidates)
}

fn completion_candidates(
    uri: &str,
    document: &Document,
    workspace: Option<&Workspace>,
    word: &completion::Word,
    site: &Site,
    offset: usize,
) -> Vec<CompletionCandidate> {
    if word.in_literal_or_comment || matches!(site, Site::None) {
        return Vec::new();
    }
    let prefix = word.prefix.as_str();
    let index = &document.completion;
    let visible = visible_completion_entries(uri, document, workspace);
    match site {
        Site::TakeModule => take_module_candidates(workspace, prefix),
        Site::TakeExport { module } => take_export_candidates(module, prefix, workspace),
        Site::ExportItem => export_candidates(document, index, workspace, &visible, prefix),
        Site::Qualified => qualified_candidates(document, index, workspace, &visible, prefix),
        Site::Type => type_candidates(document, index, workspace, &visible, prefix, offset),
        Site::Field { base } => field_candidates(document, index, offset, base, prefix),
        Site::Expression => {
            expression_candidates(document, index, workspace, &visible, offset, prefix)
        }
        Site::None => Vec::new(),
    }
}

fn completion_kind(kind: AnalysisSymbolKind) -> u32 {
    match kind {
        AnalysisSymbolKind::Function | AnalysisSymbolKind::Builtin => 3,
        AnalysisSymbolKind::Parameter | AnalysisSymbolKind::Variable => 6,
        AnalysisSymbolKind::Struct | AnalysisSymbolKind::Trait | AnalysisSymbolKind::Enum => 7,
        AnalysisSymbolKind::Constructor => 4,
        AnalysisSymbolKind::Field => 5,
        AnalysisSymbolKind::Constant => 21,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_WORKSPACE: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn trait_alias_members_complete_navigate_and_rename_without_losing_qualification() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-trait-lsp-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"trait-editor\"\nversion = \"0.1.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n").unwrap();
        let library = "(export Value)\n(trait Value (fn value ((receiver &Self)) -> i64))\n(impl Value i64 (fn value ((receiver &Self)) -> i64 (clone receiver)))\n";
        let main = "(take lib (Value :as Read))\n(fn read ((T : Read)) ((receiver &T)) -> i64 (Read:value receiver))\n(fn main () -> i64 (let n 42) (read &n))\n";
        fs::write(root.join("src/lib.slp"), library).unwrap();
        fs::write(root.join("src/main.slp"), main).unwrap();
        let main_uri = path_file_uri(&root.join("src/main.slp").canonicalize().unwrap());
        let library_uri = path_file_uri(&root.join("src/lib.slp").canonicalize().unwrap());
        let mut server = Server::default();
        server.update(library_uri.clone(), 1, library.into());
        server.update(main_uri.clone(), 1, main.into());
        let workspace = server.workspace.as_ref().unwrap();
        assert!(
            workspace
                .diagnostics
                .values()
                .flatten()
                .all(|d| d.severity != slopic_core::diagnostic::Severity::Error),
            "{:?}",
            workspace.diagnostics
        );
        let position = offset_position(main, main.find("Read:value").unwrap() + 5);
        let params = json!({ "textDocument": { "uri": main_uri }, "position": position });
        let completion = server.completion(&params).unwrap();
        assert!(completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "Read:value"));
        let definition = server.definition(&params).unwrap();
        assert_eq!(definition["uri"], library_uri);
        let mut rename = params.clone();
        rename["newName"] = json!("measure");
        let edits = server.rename(&rename).unwrap();
        for (uri, edits) in edits["changes"].as_object().unwrap() {
            let text = &server.workspace.as_ref().unwrap().files[uri].text;
            for edit in edits.as_array().unwrap() {
                let start = position_offset(
                    text,
                    edit["range"]["start"]["line"].as_u64().unwrap() as u32,
                    edit["range"]["start"]["character"].as_u64().unwrap() as u32,
                )
                .unwrap();
                let end = position_offset(
                    text,
                    edit["range"]["end"]["line"].as_u64().unwrap() as u32,
                    edit["range"]["end"]["character"].as_u64().unwrap() as u32,
                )
                .unwrap();
                assert_eq!(&text[start..end], "value");
                assert_eq!(edit["newText"], "measure");
            }
        }
        let trait_rename = server.rename(&json!({ "textDocument": { "uri": library_uri }, "position": offset_position(library, library.find("trait Value").unwrap() + 6), "newName": "Readable" })).unwrap();
        assert_eq!(
            trait_rename["changes"][&main_uri].as_array().unwrap().len(),
            1,
            "aliases must stay Read"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn related_diagnostics_use_their_own_uri_and_current_utf16_text() {
        let uri = "file:///primary.slp";
        let related_uri = "file:///peer.slp";
        let mut server = Server::default();
        server.update(uri.into(), 1, "(fn main () -> i32 0)".into());
        server.update(related_uri.into(), 2, "💡éx".into());
        let mut workspace = Workspace::default();
        workspace.files.insert(
            related_uri.into(),
            WorkspaceFile {
                text: "outdated file".into(),
            },
        );
        let workspace = Arc::new(workspace);
        server
            .contexts
            .insert(server.document_contexts[uri].clone(), workspace.clone());
        server.workspace = Some(workspace);
        let mut diagnostic = slopic_core::diagnostic::Diagnostic::error(
            "SL0201",
            "/primary.slp",
            Span::default(),
            "failed",
        )
        .with_label(
            Span {
                start: 6,
                end: 7,
                line: 1,
                column: 3,
            },
            "initializer",
        );
        diagnostic.labels[0].file = Some("/peer.slp".into());
        let related =
            server.diagnostic_related_information(uri, &server.documents[uri], &diagnostic);
        assert_eq!(
            related,
            vec![json!({
                "location": { "uri": related_uri, "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 4 } } },
                "message": "initializer"
            })]
        );
        // Closed source uses the exact workspace snapshot, not the primary file.
        server.documents.remove(related_uri);
        // Release the last-context view before updating this test snapshot.
        server.workspace = None;
        let key = server.document_contexts[uri].clone();
        Arc::get_mut(server.contexts.get_mut(&key).unwrap())
            .unwrap()
            .files
            .get_mut(related_uri)
            .unwrap()
            .text = "💡éx".into();
        assert_eq!(
            server.diagnostic_related_information(uri, &server.documents[uri], &diagnostic),
            related
        );
        // Missing foreign source must not manufacture a range in another file.
        server.workspace = None;
        server.contexts.remove(&key);
        assert!(server
            .diagnostic_related_information(uri, &server.documents[uri], &diagnostic)
            .is_empty());
    }

    #[test]
    fn same_file_related_diagnostics_still_use_the_primary_document() {
        let uri = "file:///primary.slp";
        let mut server = Server::default();
        server.update(uri.into(), 1, "(fn main () -> i32 0)".into());
        let diagnostic = slopic_core::diagnostic::Diagnostic::error(
            "SL0201",
            "/primary.slp",
            Span::default(),
            "failed",
        )
        .with_label(
            Span {
                start: 4,
                end: 8,
                line: 1,
                column: 5,
            },
            "declaration",
        );
        let related =
            server.diagnostic_related_information(uri, &server.documents[uri], &diagnostic);
        assert_eq!(related[0]["location"]["uri"], uri);
        assert_eq!(
            related[0]["location"]["range"],
            json!({ "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 8 } })
        );
    }

    fn editor_file(relative: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../editors/nvim")
            .join(relative);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
    }

    fn is_word_character(character: char) -> bool {
        character.is_alphanumeric() || character == '_' || character == '-'
    }

    /// A `-` is a word character here, so `bit-and` is not found inside
    /// `bit-and-something` and `not` is not found inside `bit-not`.
    fn mentions_word(haystack: &str, word: &str) -> bool {
        haystack.match_indices(word).any(|(index, _)| {
            let before = haystack[..index].chars().next_back();
            let after = haystack[index + word.len()..].chars().next();
            !before.is_some_and(is_word_character) && !after.is_some_and(is_word_character)
        })
    }

    fn without_comments(source: &str) -> String {
        source
            .lines()
            .filter(|line| !line.trim_start().starts_with('"'))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn syntax_keywords(source: &str) -> Vec<String> {
        let mut words = Vec::new();
        for line in source.lines() {
            let Some(rest) = line.strip_prefix("syntax keyword ") else {
                continue;
            };
            for (index, token) in rest.split_whitespace().enumerate() {
                let is_directive =
                    token == "contained" || token == "skipwhite" || token.starts_with("nextgroup=");
                if index == 0 || is_directive {
                    continue;
                }
                words.push(token.to_string());
            }
        }
        words
    }

    fn completion_labels(source: &str) -> Vec<String> {
        const OPENING: &str = "label = \"";
        let mut labels = Vec::new();
        let mut rest = source;
        while let Some(index) = rest.find(OPENING) {
            rest = &rest[index + OPENING.len()..];
            let Some(end) = rest.find('"') else { break };
            labels.push(rest[..end].to_string());
            rest = &rest[end..];
        }
        labels
    }

    fn lispwords(source: &str) -> Vec<String> {
        let after = source
            .split_once("lispwords")
            .expect("the ftplugin sets no `lispwords`")
            .1;
        let opening = after.find('"').expect("`lispwords` is not a string");
        let rest = &after[opening + 1..];
        let end = rest.find('"').expect("`lispwords` is unterminated");
        rest[..end].split(',').map(str::to_string).collect()
    }

    fn language_words() -> Vec<String> {
        slopic_core::analysis::BUILTINS
            .iter()
            .map(|(name, _)| (*name).to_string())
            .chain(KEYWORDS.iter().map(|word| (*word).to_string()))
            .collect()
    }

    /// The lists that live outside Rust must know every word the language has.
    ///
    /// `AGENTS.md` names the Neovim syntax file, its completion table and its
    /// `lispwords` as the companions of a syntax change, and until this test
    /// existed nothing read them. `extern` arrived at v0.5.0 and reached one of
    /// the four lists; `unsafe` and `Ptr` arrived at v0.8.2 and missed the
    /// completion table. Four milestones of green suite said nothing, which is
    /// the failure mode this repository treats as the worst one.
    ///
    /// What it can and cannot see is worth writing down. It holds the editor's
    /// three lists against `BUILTINS` and `KEYWORDS` in both directions, so a
    /// missing word and a word the language has dropped both fail. `lispwords`
    /// is checked against those two rather than the reverse, and that is the
    /// assertion that would have caught `extern`: `lispwords` knew the word
    /// while `KEYWORDS` did not. A form added to none of the five lists is
    /// still invisible — the compiler keeps no single table of its own forms,
    /// and inventing one here would be the sixth copy of the thing that drifts.
    /// The operators the general check above cannot see (`D-139`).
    ///
    /// It skips every name that does not begin with a letter, because an
    /// operator is a regexp in the syntax file rather than a `syntax keyword`,
    /// and a test cannot ask a vim regexp what it matches. So the operators
    /// that are not word-shaped are named here instead. It is a weaker check
    /// than the one above — it asks whether the file mentions them, not whether
    /// it highlights them — and it is the difference between a drift that is
    /// caught and one that is not.
    #[test]
    fn the_syntax_file_mentions_the_operators_that_are_not_words() {
        let syntax = editor_file("syntax/slopium.vim");
        let operators = without_comments(&syntax)
            .lines()
            .find(|line| line.contains("slopiumOperator"))
            .expect("the syntax file matches operators")
            .to_owned();
        for operator in ["<<", ">>"] {
            assert!(
                operators.contains(operator),
                "`{operator}` is an operator of the language and the `slopiumOperator` match \
                 in `editors/nvim/syntax/slopium.vim` does not mention it"
            );
        }
    }

    #[test]
    fn numeric_update_forms_have_completion_and_syntax_entries() {
        let syntax = editor_file("syntax/slopium.vim");
        let completion = completion_labels(&editor_file("lua/slopium/completion.lua"));
        let assignment = syntax
            .lines()
            .find(|line| line.starts_with("syntax match slopiumAssignmentKeyword"))
            .unwrap();
        for form in ["+=", "-=", "*=", "/=", "%=", "++", "--"] {
            assert!(KEYWORDS.contains(&form));
            assert!(completion.iter().any(|label| label == form));
            assert!(assignment.contains(form));
        }
    }

    #[test]
    fn the_editor_lists_know_every_word_the_language_has() {
        let syntax = editor_file("syntax/slopium.vim");
        let completion = editor_file("lua/slopium/completion.lua");
        let ftplugin = editor_file("ftplugin/slopium.lua");

        let known = language_words();
        let highlighted = without_comments(&syntax);
        let labels = completion_labels(&completion);

        for word in &known {
            // An operator is a regexp in the syntax file and a label in the
            // completion table, so only the word-shaped names are looked for
            // here. `_` is a wildcard match rather than a keyword. What this
            // skip costs is covered by the test below, which is why `shl` and
            // `shr` could drift into being spelled as words without anything
            // noticing.
            if !word.starts_with(|character: char| character.is_alphabetic()) {
                continue;
            }
            assert!(
                mentions_word(&highlighted, word),
                "`{word}` is a word of the language and `editors/nvim/syntax/slopium.vim` \
                 does not mention it"
            );
            assert!(
                labels.iter().any(|label| label == word),
                "`{word}` is a word of the language and \
                 `editors/nvim/lua/slopium/completion.lua` does not offer it"
            );
        }

        // `TODO` and its companions belong to the comment highlighting rather
        // than to the language.
        let todo = ["TODO", "FIXME", "NOTE", "SAFETY"];
        for word in syntax_keywords(&syntax) {
            assert!(
                known.contains(&word) || todo.contains(&word.as_str()),
                "`editors/nvim/syntax/slopium.vim` highlights `{word}`, which the language \
                 does not have"
            );
        }

        // A borrow is spelled with a sigil, `$` is the sigil that nests, and
        // `let mut` is two words; none of them is a name the compiler holds in
        // a table.
        let composite = ["let mut", "&", "&mut", "$"];
        for label in &labels {
            assert!(
                known.contains(label) || composite.contains(&label.as_str()),
                "`editors/nvim/lua/slopium/completion.lua` offers `{label}`, which the \
                 language does not have"
            );
        }

        for word in lispwords(&ftplugin) {
            assert!(
                known.contains(&word),
                "`editors/nvim/ftplugin/slopium.lua` indents under `{word}`, which the \
                 language does not have"
            );
        }
    }

    /// The words of the completion table's `reserved` set, which is where a
    /// reserved word lives in that file: as a name never offered, rather than
    /// as a label.
    fn completion_reserved(source: &str) -> Vec<String> {
        let after = source
            .split_once("local reserved = {")
            .expect("the completion table holds no `reserved` set")
            .1;
        let table = &after[..after.find('}').expect("the `reserved` set is unterminated")];
        table
            .split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    }

    /// Reserved declaration names stay known to syntax and scanning. The
    /// implemented `format` form is offered as syntax, never a user binding;
    /// the remaining deferred words are not completions (`SL0101`).
    /// The editor's lists must know each one the
    /// compiler's table holds — the syntax file to mark it, the completion
    /// table to keep it out of what is offered.
    #[test]
    fn the_editor_lists_know_every_reserved_word() {
        let syntax = editor_file("syntax/slopium.vim");
        let completion = editor_file("lua/slopium/completion.lua");
        let highlighted = without_comments(&syntax);
        let refused = completion_reserved(&completion);
        let labels = completion_labels(&completion);
        for word in slopic_core::ast::RESERVED_WORDS {
            assert!(
                mentions_word(&highlighted, word.text),
                "`{}` is reserved and `editors/nvim/syntax/slopium.vim` does not mention it",
                word.text
            );
            assert!(
                refused.iter().any(|name| name == word.text),
                "`{}` is reserved and the `reserved` set in \
                 `editors/nvim/lua/slopium/completion.lua` does not hold it",
                word.text
            );
            if word.text == "format" {
                assert!(labels.iter().any(|label| label == word.text));
                assert!(completion.contains("literal Display formatting"));
            } else {
                assert!(
                    !labels.iter().any(|label| label == word.text),
                    "`{}` is reserved and `editors/nvim/lua/slopium/completion.lua` offers it \
                     as a completion",
                    word.text
                );
            }
        }
    }

    #[test]
    fn utf16_positions_round_trip_unicode() {
        let source = "a💥b\nж";
        for offset in [0, 1, 5, 6, 7, 9] {
            let position = offset_position(source, offset);
            let line = position["line"].as_u64().unwrap() as u32;
            let character = position["character"].as_u64().unwrap() as u32;
            assert_eq!(position_offset(source, line, character), Some(offset));
        }
    }

    #[test]
    fn stale_document_version_is_ignored() {
        let mut server = Server::default();
        assert!(server.update("file:///test.slp".into(), 2, "(fn main () -> i32 0)".into()));
        assert!(!server.update("file:///test.slp".into(), 1, "broken".into()));
        assert_eq!(server.documents["file:///test.slp"].version, 2);
    }

    #[test]
    fn hover_shows_the_sentence_written_above_a_declaration() {
        let uri = "file:///doc.slp";
        let source = concat!(
            ";; The answer, and how long it took to find.\n",
            ";; Deep Thought ran for seven and a half million years.\n",
            "(fn answer () -> i64 42)\n",
            "\n",
            ";; Separated by a blank line, so this belongs to the file.\n",
            "\n",
            "(fn unrelated () -> i64 (answer))\n",
            "(fn main () -> i32 0)\n",
        );
        let mut server = Server::default();
        assert!(server.update(uri.into(), 1, source.into()));

        let position = offset_position(source, source.find("answer () -> i64 42").unwrap());
        let hover = server
            .hover(&json!({ "textDocument": { "uri": uri }, "position": position }))
            .unwrap();
        let rendered = hover["contents"]["value"].as_str().unwrap();
        assert!(
            rendered.contains("Deep Thought ran for seven and a half million years."),
            "hover did not carry the sentence: {rendered}"
        );
        // Both lines of the block, and the type is still there under them.
        assert!(rendered.contains("The answer, and how long it took to find."));
        assert!(rendered.contains("i64"));

        // A comment a blank line above a declaration is about the file.
        let position = offset_position(source, source.find("unrelated").unwrap());
        let hover = server
            .hover(&json!({ "textDocument": { "uri": uri }, "position": position }))
            .unwrap();
        let rendered = hover["contents"]["value"].as_str().unwrap();
        assert!(
            !rendered.contains("belongs to the file"),
            "a comment across a blank line was taken as documentation: {rendered}"
        );
    }

    #[test]
    fn completion_shows_the_block_above_the_declaration_it_offers() {
        let uri = "file:///doc.slp";
        let source = concat!(
            ";; Doubles a value, and says what that is good for.\n",
            "(fn twice ((value i64)) -> i64 (+ value value))\n",
            "\n",
            "(fn main () -> i32 0)\n",
        );
        let mut server = Server::default();
        assert!(server.update(uri.into(), 1, source.into()));

        let position = offset_position(source, source.len());
        let completion = server
            .completion(&json!({ "textDocument": { "uri": uri }, "position": position }))
            .unwrap();
        let items = completion["items"].as_array().unwrap();

        let twice = items
            .iter()
            .find(|item| item["label"] == "twice")
            .expect("a declared function is offered");
        assert_eq!(twice["detail"], "fn twice(i64) -> i64");
        assert_eq!(twice["documentation"]["kind"], "markdown");
        let rendered = twice["documentation"]["value"].as_str().unwrap();
        assert!(
            rendered.contains("Doubles a value, and says what that is good for."),
            "the popup lost the `;;` block: {rendered}"
        );
        assert!(
            rendered.contains("fn twice(i64) -> i64"),
            "the documentation window did not carry the signature: {rendered}"
        );

        // Nothing was written above `main`, so there is nothing to say.
        let main_item = items
            .iter()
            .find(|item| item["label"] == "main")
            .expect("the entry point is offered");
        assert!(main_item["documentation"].is_null());
    }

    #[test]
    fn workspace_completion_shows_the_block_in_the_file_it_points_at() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-doc-item-{}-{id}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"docs\"\nversion = \"0.2.4\"\nentry = \"src/main.slp\"\nsource = \"src\"\n",
        )
        .unwrap();
        let library = concat!(
            "(export distance read-byte)\n",
            ";; Distance from zero, measured up.\n",
            "(fn distance ((n i64)) -> i64 (+ n 1))\n",
            ";; A C function this module calls but does not define.\n",
            "(extern \"external-read\" (read-byte (fd i32)) -> u8)\n",
        );
        fs::write(root.join("src/lib.slp"), library).unwrap();
        let main = "(take lib (distance :as step) (read-byte :as peek))\n\
                    (fn main () -> i32 (do (let seen (step 4)) 0))\n";
        fs::write(root.join("src/main.slp"), main).unwrap();
        let main_uri = path_file_uri(&root.join("src/main.slp").canonicalize().unwrap());

        let mut server = Server::default();
        assert!(server.update(main_uri.clone(), 1, main.into()));
        assert!(server.workspace.is_some());

        let position = offset_position(main, main.rfind("step 4").unwrap());
        let completion = server
            .completion(&json!({ "textDocument": { "uri": main_uri }, "position": position }))
            .unwrap();

        // The heading is the alias, the sentence and the signature belong to
        // the declaration the alias reaches.
        let step = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "step")
            .expect("an imported function is offered under its alias");
        assert_eq!(step["detail"], "fn distance(i64) -> i64");
        let rendered = step["documentation"]["value"].as_str().unwrap();
        assert!(
            rendered.contains("Distance from zero, measured up."),
            "an aliased popup lost the block written where the name is declared: {rendered}"
        );
        assert!(rendered.contains("fn distance(i64) -> i64"));

        let peek = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "peek")
            .expect("an imported extern is offered under its alias");
        assert_eq!(peek["detail"], "fn read-byte(i32) -> u8");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsaved_document_supports_completion_navigation_and_rename() {
        let uri = "file:///test.slp";
        let source = "(fn main () -> i64 (let n 41) (+ n 1))";
        let mut server = Server::default();
        assert!(server.update(uri.into(), 7, source.into()));
        let reference = source.rfind("n 1").unwrap();
        let position = offset_position(source, reference);
        let params = json!({ "textDocument": { "uri": uri }, "position": position });

        let hover = server.hover(&params).unwrap();
        assert!(hover["contents"]["value"].as_str().unwrap().contains("i64"));
        let definition = server.definition(&params).unwrap();
        assert_ne!(definition, Value::Null);
        let completion = server.completion(&params).unwrap();
        assert!(completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "n"));
        let rename = server
            .rename(&json!({
                "textDocument": { "uri": uri },
                "position": position,
                "newName": "answer"
            }))
            .unwrap();
        assert_eq!(rename["changes"][uri].as_array().unwrap().len(), 2);
    }

    #[test]
    fn workspace_links_imports_across_files_and_uses_unsaved_text() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-workspace-{}-{id}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"workspace\"\nversion = \"0.2.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n\n[dependencies]\nstd = { toolchain = true }\n",
        )
        .unwrap();
        let geometry = "(export distance)\n(fn distance ((n i64)) -> i64 (+ n 1))\n";
        let main = "(take std:io println-i64)\n(take geometry (distance :as length))\n\
                    (fn main () -> i32 (do (println-i64 (length 41)) 0))\n";
        let geometry_path = root.join("src/geometry.slp");
        let main_path = root.join("src/main.slp");
        fs::write(&geometry_path, geometry).unwrap();
        fs::write(&main_path, main).unwrap();
        let geometry_uri = path_file_uri(&geometry_path.canonicalize().unwrap());
        let main_uri = path_file_uri(&main_path.canonicalize().unwrap());

        assert!(!document_requires_entry_point(&geometry_uri));
        assert!(document_requires_entry_point(&main_uri));
        let mut server = Server::default();
        assert!(server.update(geometry_uri.clone(), 1, geometry.into()));
        assert!(server.documents[&geometry_uri].analysis.program.is_some());
        assert!(server.update(main_uri.clone(), 1, main.into()));
        assert!(server
            .workspace
            .as_ref()
            .unwrap()
            .diagnostics
            .get(&main_uri)
            .unwrap()
            .is_empty());

        let call = main.rfind("length 41").unwrap();
        let params = json!({
            "textDocument": { "uri": main_uri },
            "position": offset_position(main, call)
        });
        let definition = server.definition(&params).unwrap();
        assert_eq!(definition["uri"], geometry_uri);
        let references = server
            .references(&json!({
                "textDocument": { "uri": main_uri },
                "position": offset_position(main, call),
                "context": { "includeDeclaration": true }
            }))
            .unwrap();
        assert!(references.as_array().unwrap().len() >= 3);
        let completion = server.completion(&params).unwrap();
        assert!(completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "length"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_links_imported_values_inside_constant_initializers() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-const-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"constants\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n").unwrap();
        let limits = "(export base)\n(const base 21)\n";
        let main = "(take limits base)\n(const answer (* base 2))\n(fn main () -> i64 answer)\n";
        let limits_path = root.join("src/limits.slp");
        let main_path = root.join("src/main.slp");
        fs::write(&limits_path, limits).unwrap();
        fs::write(&main_path, main).unwrap();
        let limits_uri = path_file_uri(&limits_path.canonicalize().unwrap());
        let main_uri = path_file_uri(&main_path.canonicalize().unwrap());
        let mut server = Server::default();
        assert!(server.update(main_uri.clone(), 1, main.into()));
        assert!(server
            .workspace
            .as_ref()
            .unwrap()
            .diagnostics
            .get(&main_uri)
            .unwrap()
            .is_empty());
        let definition = server
            .definition(&json!({
                "textDocument": { "uri": main_uri },
                "position": offset_position(main, main.find("base 2").unwrap())
            }))
            .unwrap();
        assert_eq!(definition["uri"], limits_uri);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_links_imported_comptime_calls_in_initializers() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-comptime-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"functions\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n").unwrap();
        let helper = "(export twice) (fn (comptime) twice ((x i64)) -> i64 (* x 2))";
        let main = "(take helper (twice :as calculate)) (const answer (calculate 21)) (fn main () -> i64 answer)";
        let helper_path = root.join("src/helper.slp");
        let main_path = root.join("src/main.slp");
        fs::write(&helper_path, helper).unwrap();
        fs::write(&main_path, main).unwrap();
        let helper_uri = path_file_uri(&helper_path.canonicalize().unwrap());
        let main_uri = path_file_uri(&main_path.canonicalize().unwrap());
        let mut server = Server::default();
        assert!(server.update(main_uri.clone(), 1, main.into()));
        assert!(server
            .workspace
            .as_ref()
            .unwrap()
            .diagnostics
            .get(&main_uri)
            .unwrap()
            .is_empty());
        let params = json!({ "textDocument": { "uri": main_uri }, "position": offset_position(main, main.find("calculate 21").unwrap()) });
        let definition = server.definition(&params).unwrap();
        assert_eq!(definition["uri"], helper_uri);
        let references = server.references(&json!({ "textDocument": { "uri": main_uri }, "position": offset_position(main, main.find("calculate 21").unwrap()), "context": { "includeDeclaration": true } })).unwrap();
        assert!(references.as_array().unwrap().len() >= 3);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_dependency_library_does_not_require_main() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-lsp-foundation-{}-{id}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"foundation\"\nversion = \"0.2.4\"\nentry = \"src/lib.slp\"\nsource = \"src\"\n",
        )
        .unwrap();
        fs::write(
            root.join("src/numbers.slp"),
            "(export forty)\n(fn forty () -> i64 40)\n",
        )
        .unwrap();
        let library = "(export (numbers:forty :as forty))\n";
        let library_path = root.join("src/lib.slp");
        fs::write(&library_path, library).unwrap();
        let library_path = library_path.canonicalize().unwrap();
        let library_uri = path_file_uri(&library_path);

        assert!(!document_requires_entry_point(&library_uri));
        let mut server = Server::default();
        assert!(server.update(library_uri.clone(), 1, library.into()));
        assert!(server.documents[&library_uri].analysis.program.is_some());

        let (sender, receiver) = crossbeam_channel::unbounded();
        server.publish(&sender, &library_uri).unwrap();
        let Message::Notification(published) = receiver.recv().unwrap() else {
            panic!("expected published diagnostics notification");
        };
        assert_eq!(published.method, "textDocument/publishDiagnostics");
        assert!(published.params["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundled_display_exports_resolve_through_std_and_generic_io() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-display-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"display-lsp\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n\n[dependencies]\nstd = { toolchain = true }\n",
        )
        .unwrap();
        let source = r#"
(take std:builder Builder)
(take std:fmt Display write render)
(take std:io println)
(struct Label ((text String)))
(impl Display Label
  (fn fmt ((value &Self) (out &mut Builder)) -> unit
    (match value
      ((Label :text text) (write out text)))))
(fn main () -> i32
  (let value (Label :text "ready"))
  (let text (render &value))
  (let printer println : (Fn ((& String)) unit))
  (printer &text)
  (println &value)
  0)
"#;
        let path = root.join("src/main.slp");
        fs::write(&path, source).unwrap();
        let uri = path_file_uri(&path.canonicalize().unwrap());
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, source.into()));
        let diagnostics = &server.workspace.as_ref().unwrap().diagnostics[&uri];
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let definition = server
            .definition(&json!({
                "textDocument": { "uri": uri },
                "position": offset_position(source, source.rfind("render &value").unwrap())
            }))
            .unwrap();
        let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
        let definition_source =
            fs::read_to_string(&target).expect("bundled definition is readable");
        assert_eq!(target.file_name().unwrap(), "fmt.slp");
        assert!(definition_source.contains("(trait Display"));
        assert!(definition["range"]["start"]["line"].as_u64().unwrap() > 0);
        assert_ne!(definition["range"]["start"], definition["range"]["end"]);
        let completion = server
            .completion(&json!({
                "textDocument": { "uri": uri },
                "position": offset_position(source, source.rfind("0)").unwrap())
            }))
            .unwrap();
        let items = completion["items"].as_array().unwrap();
        for name in ["Display", "write", "render", "println"] {
            assert!(items.iter().any(|item| item["label"] == name), "{name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundled_owned_fd_is_a_library_type_with_source_navigation_and_refusals() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-owned-fd-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"owned-fd-lsp\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n\n[dependencies]\nstd = { toolchain = true }\n").unwrap();
        let source = "(take std:io OwnedFd)\n(fn consume ((fd OwnedFd)) -> unit (do))\n(fn main () -> i64 0)\n";
        let path = root.join("src/main.slp");
        fs::write(&path, source).unwrap();
        let uri = path_file_uri(&path.canonicalize().unwrap());
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, source.into()));
        assert!(server.workspace.as_ref().unwrap().diagnostics[&uri].is_empty());
        let definition = server.definition(&json!({"textDocument": {"uri": uri}, "position": offset_position(source, source.rfind("OwnedFd").unwrap())})).unwrap();
        let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
        assert_eq!(target.file_name().unwrap(), "io.slp");
        assert!(fs::read_to_string(target)
            .unwrap()
            .contains("(struct OwnedFd ())"));
        assert_ne!(definition["range"]["start"], definition["range"]["end"]);
        let completion = server.completion(&json!({"textDocument": {"uri": uri}, "position": offset_position(source, source.rfind("0)").unwrap())})).unwrap();
        let items = completion["items"].as_array().unwrap();
        assert!(items.iter().any(|item| item["label"] == "OwnedFd"));
        for name in ["adopt-fd", "borrow-fd", "close-fd"] {
            assert!(!items.iter().any(|item| item["label"] == name));
        }
        let invalid =
            "(take std:io OwnedFd)\n(fn forge () -> OwnedFd (OwnedFd))\n(fn main () -> i64 0)\n";
        assert!(server.update(uri.clone(), 2, invalid.into()));
        let diagnostics = &server.workspace.as_ref().unwrap().diagnostics[&uri];
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "SL0300" && diagnostic.span.line == 2));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn literal_format_keeps_source_navigation_and_hides_internal_helpers() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-format-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"format-lsp\"\nversion = \"0.1.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n\n[dependencies]\nstd = { toolchain = true }\n").unwrap();
        let source = r#"(take std:io println)
(fn main () -> i32
  (let value 42)
  (let text (format "é{{{}}}" value))
  (println &text)
  0)
"#;
        let path = root.join("src/main.slp");
        fs::write(&path, source).unwrap();
        let uri = path_file_uri(&path.canonicalize().unwrap());
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, source.into()));
        assert!(server.workspace.as_ref().unwrap().diagnostics[&uri].is_empty());
        let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(source,source.rfind("value)").unwrap())})).unwrap();
        assert_eq!(definition["uri"], uri);
        assert_eq!(
            definition["range"]["start"],
            json!(offset_position(source, source.find("value 42").unwrap()))
        );
        let completion=server.completion(&json!({"textDocument":{"uri":uri},"position":offset_position(source,source.rfind("0)").unwrap())})).unwrap();
        let items = completion["items"].as_array().unwrap();
        let form = items.iter().find(|item| item["label"] == "format").unwrap();
        assert_eq!(form["kind"], 14);
        assert!(form["detail"].as_str().unwrap().contains("Display"));
        assert!(!items.iter().any(|item| item["label"]
            .as_str()
            .is_some_and(|label| label.contains("$format") || label == "argument0")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn custom_standard_library_does_not_require_main() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-lsp-custom-std-{}-{id}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"custom-std\"\nversion = \"0.2.4\"\nentry = \"src/lib.slp\"\nsource = \"src\"\n\n[language-items]\noption = \"lib:Option\"\nresult = \"lib:Result\"\nresult-ok = \"lib:Ok\"\nresult-err = \"lib:Err\"\n",
        )
        .unwrap();
        let library = "(export Option Result (Result:Ok :as Ok) (Result:Err :as Err))\n\
                       (enum Option (T) None (Some ((value T))))\n\
                       (enum Result (T E) (Ok ((value T))) (Err ((error E))))\n";
        let library_path = root.join("src/lib.slp");
        fs::write(&library_path, library).unwrap();
        let library_uri = path_file_uri(&library_path.canonicalize().unwrap());

        assert!(!document_requires_entry_point(&library_uri));
        let mut server = Server::default();
        assert!(server.update(library_uri.clone(), 1, library.into()));
        let document = &server.documents[&library_uri];
        assert!(document.analysis.program.is_some());
        assert!(!document
            .analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == slopic_core::diagnostic::codes::ENTRY_POINT));
        assert!(
            !server.workspace.as_ref().unwrap().diagnostics[&library_uri]
                .iter()
                .any(|diagnostic| diagnostic.code == slopic_core::diagnostic::codes::ENTRY_POINT)
        );
        let (sender, receiver) = crossbeam_channel::unbounded();
        server.publish(&sender, &library_uri).unwrap();
        let Message::Notification(published) = receiver.recv().unwrap() else {
            panic!("expected published diagnostics notification");
        };
        assert_eq!(published.method, "textDocument/publishDiagnostics");
        assert!(published.params["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn offsets_inside_a_character_do_not_panic() {
        // Spans can come from another file in the package, so an offset may
        // land in the middle of a multi-byte character in *this* document.
        // Slicing there used to panic and take the server down.
        let text = "(println \"привет\")\nlet ключ 1\n";
        for offset in 0..text.len() + 8 {
            let position = offset_position(text, offset);
            assert!(position["line"].is_number());
            assert!(position["character"].is_number());
        }
        let span = Span {
            start: 11,
            end: 12,
            line: 1,
            column: 1,
        };
        assert!(!text.is_char_boundary(span.start));
        let _ = span_range(text, span);
    }

    fn completion_project(name: &str) -> (PathBuf, String, String) {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-{name}-{}-{id}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Slopium.toml"),
            "[package]\nname = \"completion\"\nversion = \"0.1.0\"\nentry = \"src/main.slp\"\nsource = \"src\"\n\n[dependencies]\nstd = { toolchain = true }\n",
        )
        .unwrap();
        let path = root.join("src/main.slp");
        fs::write(&path, "(fn main () -> i32 0)\n").unwrap();
        let uri = path_file_uri(&path.canonicalize().unwrap());
        (root, uri, "(fn main () -> i32 0)\n".to_owned())
    }

    #[test]
    fn module_definition_uses_current_tokens_and_readable_source_files() {
        let (root, uri, _) = completion_project("module-definition");
        fs::create_dir_all(root.join("src/http")).unwrap();
        let library = "(export value)\n(fn value () -> i64 1)\n";
        let path = root.join("src/http/lib.slp");
        fs::write(&path, library).unwrap();
        let target = path_file_uri(&path.canonicalize().unwrap());
        let initial = "(fn label () -> String \"💡\") (take http:lib (value :as amount))\n(fn main () -> i32 0)\n";
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, initial.into()));
        assert!(server.workspace_for(&uri).unwrap().diagnostics[&uri].is_empty());
        let start = initial.find("http:lib").unwrap();
        for offset in start..start + "http:lib".len() {
            let params =
                json!({"textDocument":{"uri":uri},"position":offset_position(initial,offset)});
            let definition = server.definition(&params).unwrap();
            assert_eq!(definition["uri"], target);
            assert_eq!(
                definition["range"],
                json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}})
            );
            let mut rename = params;
            rename["newName"] = json!("other");
            assert_eq!(
                server.rename(&rename).unwrap(),
                Value::Null,
                "modules are not renameable value symbols"
            );
        }
        let item = server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(initial,initial.find("value :as").unwrap())})).unwrap();
        assert_eq!(item["uri"], target);
        assert_eq!(item["range"]["start"]["line"], 1);

        for (version, text, module, expected) in [
            (2, "\n\n(take http:lib ", "http:lib", Some(target.as_str())),
            (3, "(take unknown:lib value)", "unknown:lib", None),
            (
                4,
                ";; (take http:lib value)\n(fn main () -> i32 0)",
                "http:lib",
                None,
            ),
            (
                5,
                "(fn note () -> String \"(take http:lib value)\")",
                "http:lib",
                None,
            ),
        ] {
            assert!(server.update(uri.clone(), version, text.into()));
            let result = server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.find(module).unwrap())})).unwrap();
            assert_eq!(result.get("uri").and_then(Value::as_str), expected);
        }
        let std_source = "(take std:io:wait read)\n(fn main () -> i32 0)\n";
        assert!(server.update(uri.clone(), 6, std_source.into()));
        let result = server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(std_source,std_source.find("std:io:wait").unwrap()+3)})).unwrap();
        let path = file_uri_path(result["uri"].as_str().unwrap()).unwrap();
        assert!(path.ends_with("src/io/wait.slp"));
        assert!(fs::read_to_string(path).unwrap().contains("(export"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn module_definition_respects_namespace_precedence_and_context_readiness() {
        let uri = "file:///module-context.slp";
        let source = "(take http:lib value)";
        let analysis = analyze_source(uri, source, &CompileOptions::default());
        let completion = DocumentIndex::build(source, &analysis.syntax);
        let mut server = Server::default();
        server.documents.insert(
            uri.into(),
            Document {
                version: 1,
                text: source.into(),
                analysis,
                completion,
            },
        );
        let params = json!({"textDocument":{"uri":uri},"position":offset_position(source,6)});
        assert_eq!(server.definition(&params).unwrap(), Value::Null);
        let local = "file:///dependency/http/lib.slp";
        let global = "file:///global/http/lib.slp";
        let mut workspace = Workspace::default();
        workspace.files.insert(
            uri.into(),
            WorkspaceFile {
                text: source.into(),
            },
        );
        workspace.files.insert(
            local.into(),
            WorkspaceFile {
                text: ";; local".into(),
            },
        );
        workspace.files.insert(
            global.into(),
            WorkspaceFile {
                text: ";; global".into(),
            },
        );
        workspace.file_namespaces.insert(uri.into(), "dep".into());
        workspace
            .module_sources
            .insert("dep:http:lib".into(), local.into());
        server.workspace = Some(Arc::new(workspace));
        assert_eq!(server.definition(&params).unwrap()["uri"], local);
        let workspace = Arc::get_mut(server.workspace.as_mut().unwrap()).unwrap();
        workspace
            .module_sources
            .insert("http:lib".into(), global.into());
        assert_eq!(server.definition(&params).unwrap()["uri"], global);
        let workspace = Arc::get_mut(server.workspace.as_mut().unwrap()).unwrap();
        workspace.files.remove(global);
        assert_eq!(
            server.definition(&params).unwrap(),
            Value::Null,
            "an unreadable global module must not become a different local module"
        );
    }

    #[test]
    fn module_source_map_retains_dependency_namespaces_when_parsing_stops() {
        let main = PackageSource {
            path: "/editor/main.slp".into(),
            namespace: None,
            module: "main".into(),
            source: "(take alias:lib ".into(),
        };
        let library = PackageSource {
            path: "/editor/dependency/lib.slp".into(),
            namespace: Some("alias".into()),
            module: "lib".into(),
            source: "(export value)\n(fn value () -> i64 1)".into(),
        };
        let files = [main, library];
        let bytes = files
            .iter()
            .map(|source| {
                (
                    path_file_uri(Path::new(&source.path)),
                    WorkspaceFile {
                        text: source.source.clone(),
                    },
                )
            })
            .collect();
        let workspace = index_context(
            PackageInput {
                name: "editor".into(),
                entry_module: "main".into(),
                files: files.to_vec(),
            },
            bytes,
            CompileOptions::default(),
            &SourceOverlays::default(),
        );
        assert_eq!(
            workspace.module_source("file:///editor/main.slp", "alias:lib"),
            Some("file:///editor/dependency/lib.slp")
        );
        assert_eq!(
            workspace.module_source("file:///editor/dependency/lib.slp", "lib"),
            Some("file:///editor/dependency/lib.slp")
        );
        assert!(workspace
            .module_source("file:///editor/main.slp", "lib")
            .is_none());
        assert!(workspace
            .module_source("file:///editor/main.slp", "excluded")
            .is_none());
    }

    fn complete_marked(
        server: &mut Server,
        uri: &str,
        version: i32,
        marked: &str,
    ) -> (String, Vec<Value>) {
        let marker = "<|>";
        let offset = marked.find(marker).expect("cursor marker is present");
        let source = marked.replace(marker, "");
        assert!(server.update(uri.to_owned(), version, source.clone()));
        let completion = server
            .completion(&json!({
                "textDocument": { "uri": uri },
                "position": offset_position(&source, offset),
            }))
            .unwrap();
        (source, completion["items"].as_array().unwrap().clone())
    }

    fn labels(items: &[Value]) -> Vec<String> {
        items
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn completion_filters_take_to_the_named_module_and_unqualified_exports() {
        let (root, uri, initial) = completion_project("take-context");
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, initial));

        let (source, items) = complete_marked(
            &mut server,
            &uri,
            2,
            "(take std:io prin<|>)\n(fn main () -> i32 0)\n",
        );
        let found = labels(&items);
        assert_eq!(
            found,
            [
                "print",
                "print-bool",
                "print-i64",
                "print-u64",
                "println",
                "println-bool",
                "println-i64",
                "println-u64",
            ]
        );
        assert!(found.iter().all(|label| !label.contains(':')));
        let println = items
            .iter()
            .find(|item| item["label"] == "println")
            .expect("println is offered");
        assert_eq!(println["textEdit"]["newText"], "println");
        assert_eq!(
            println["textEdit"]["range"],
            span_range(
                &source,
                Span {
                    start: source.find("prin").unwrap(),
                    end: source.find("prin").unwrap() + 4,
                    line: 1,
                    column: 1,
                }
            )
        );

        // The same form is still half-written: no closing paren and no valid
        // package analysis. The module's exports are still the only offer.
        let (_, unfinished) = complete_marked(&mut server, &uri, 3, "(take std:io prin<|>");
        assert_eq!(labels(&unfinished), found);

        let (_, modules) = complete_marked(
            &mut server,
            &uri,
            4,
            "(take std:f<|>)\n(fn main () -> i32 0)\n",
        );
        let module_labels = labels(&modules);
        assert_eq!(module_labels, ["std:float", "std:fmt", "std:fs"]);
        assert!(modules.iter().all(|item| item["kind"] == 9));

        let (_, all_exports) = complete_marked(
            &mut server,
            &uri,
            5,
            "(take std:io <|>)\n(fn main () -> i32 0)\n",
        );
        let exports = labels(&all_exports);
        assert_eq!(
            exports,
            [
                "Error",
                "ErrorKind",
                "Operation",
                "OwnedFd",
                "Pipe",
                "ReadOutcome",
                "close",
                "eflush",
                "eprint",
                "eprintln",
                "flush",
                "pipe",
                "print",
                "print-bool",
                "print-i64",
                "print-u64",
                "println",
                "println-bool",
                "println-i64",
                "println-u64",
                "read",
                "read-i64",
                "read-line",
                "write",
            ]
        );
        assert!(exports.iter().all(|label| !label.contains(':')));
        assert!(!exports.iter().any(|label| label == "fn" || label == "let"));

        let (_, byte_exports) = complete_marked(
            &mut server,
            &uri,
            6,
            "(take std:bytes <|>)\n(fn main () -> i32 0)\n",
        );
        assert_eq!(
            labels(&byte_exports),
            [
                "Buffer",
                "append-byte",
                "append-string",
                "byte-at",
                "capacity",
                "clear",
                "limit",
                "max-size",
                "new",
                "reserve",
                "size",
                "to-string",
                "truncate",
            ]
        );
        let (_, core_errors) = complete_marked(
            &mut server,
            &uri,
            7,
            "(take core:io <|>)\n(fn main () -> i32 0)\n",
        );
        assert_eq!(labels(&core_errors), ["Error", "ErrorKind", "Operation"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completion_exports_only_public_descriptor_wait_operations() {
        let (root, uri, initial) = completion_project("descriptor-wait");
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, initial));
        let (_, items) = complete_marked(
            &mut server,
            &uri,
            2,
            "(take std:io:wait <|>)\n(fn main () -> i32 0)\n",
        );
        assert_eq!(
            labels(&items),
            ["read", "readable", "writable", "write", "write-all"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completion_scopes_qualified_names_types_and_fields() {
        let (root, uri, initial) = completion_project("context-sites");
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, initial));

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            2,
            "(take std:io println)\n(fn main () -> i32 (std:io:pri<|>))\n",
        );
        let qualified = labels(&items);
        assert_eq!(qualified.len(), 8);
        assert!(qualified.iter().all(|label| label.starts_with("std:io:")));
        assert!(qualified.iter().any(|label| label == "std:io:println"));
        assert!(qualified
            .iter()
            .all(|label| !label.starts_with("std:float:")));

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            3,
            "(take std:option Option)\n(fn main () -> i32 (let o (Option:So<|>)) 0)\n",
        );
        assert_eq!(labels(&items), ["Option:Some"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            4,
            "(enum Tree (Leaf ((value i64))) (Node ((left Tree))))\n(fn main () -> i32 (let t (Tree:Le<|>)) 0)\n",
        );
        assert_eq!(labels(&items), ["Tree:Leaf"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            5,
            "(fn build ((depth i6<|>4)) -> i64 0)\n(fn main () -> i32 0)\n",
        );
        let types = labels(&items);
        assert_eq!(types, ["i64"]);
        assert_eq!(items[0]["detail"], "type");

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            6,
            "(fn build () -> T<|>ree 0)\n(enum Tree (Leaf))\n(fn main () -> i32 0)\n",
        );
        assert_eq!(labels(&items), ["Tree"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            7,
            "(struct Point ((x i64) (y i64)))\n(fn main () -> i32\n  (let point (Point :x 1 :y 2))\n  (. point <|>)\n  0)\n",
        );
        assert_eq!(labels(&items), ["x", "y"]);
        let (_, prefixed) = complete_marked(
            &mut server,
            &uri,
            8,
            "(struct Point ((x i64) (y i64)))\n(fn main () -> i32\n  (let point (Point :x 1 :y 2))\n  (. point x<|>)\n  0)\n",
        );
        assert_eq!(labels(&prefixed), ["x"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            9,
            "(struct Point ((x i64) (y i64)))\n(fn f ((p &Point)) -> i64\n  (. p <|>y))\n(fn main () -> i32 0)\n",
        );
        assert_eq!(labels(&items), ["x", "y"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            10,
            "(fn build () -> i64 1)\n(fn main () -> i32 0)\n(export bui<|>)\n",
        );
        assert_eq!(labels(&items), ["build"]);
        assert_eq!(items[0]["detail"], "fn build() -> i64");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completion_tracks_local_scopes_and_shadowing_while_typing() {
        let (root, uri, initial) = completion_project("local-context");
        let mut server = Server::default();
        assert!(server.update(uri.clone(), 1, initial));
        let program = "(take std:io println-i64)\n(fn build ((depth i64)) -> i64\n  (let outer 1)\n  (do\n    (let inner 2)\n    (+ inner outer))\n  (let shadow \"outer\")\n  (do\n    (let shadow 2)\n    shadow)\n  (let value 41)\n  val<|>ue)\n(fn main () -> i32 0)\n";
        let (_, items) = complete_marked(&mut server, &uri, 2, program);
        let value = items
            .iter()
            .find(|item| item["label"] == "value")
            .expect("the local binding is offered");
        assert_eq!(value["detail"], "i64");

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            3,
            "(take std:io println-i64)\n(fn build () -> i64\n  (let outer 1)\n  (do\n    (let inner 2)\n    (+ inn<|>er outer)))\n(fn main () -> i32 0)\n",
        );
        let inner = labels(&items);
        assert!(inner.contains(&"inner".to_owned()), "{inner:?}");
        assert!(!inner.contains(&"let".to_owned()));

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            4,
            "(take std:io println-i64)\n(fn build () -> i64\n  (do\n    (let inner 2)\n    inner)\n  inn<|>er)\n(fn main () -> i32 0)\n",
        );
        assert!(!labels(&items).contains(&"inner".to_owned()));

        let (_, inner_shadow) = complete_marked(
            &mut server,
            &uri,
            5,
            "(take std:io println-i64)\n(fn build () -> i64\n  (let shadow \"outer\")\n  (do\n    (let shadow 2)\n    shadow<|>))\n(fn main () -> i32 0)\n",
        );
        let shadow = inner_shadow
            .iter()
            .find(|item| item["label"] == "shadow")
            .unwrap();
        assert_eq!(shadow["detail"], "i64");

        let (_, outer_shadow) = complete_marked(
            &mut server,
            &uri,
            6,
            "(take std:io println-i64)\n(fn build () -> i64\n  (let shadow \"outer\")\n  (do\n    (let shadow 2)\n    shadow)\n  shadow<|>)\n(fn main () -> i32 0)\n",
        );
        let shadow = outer_shadow
            .iter()
            .find(|item| item["label"] == "shadow")
            .unwrap();
        assert_eq!(shadow["detail"], "String");

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            7,
            "(take std:option Option)\n(fn f ((o &(Option i64))) -> i64\n  (match o\n    ((Option:Some value) val<|>ue)))\n(fn main () -> i32 0)\n",
        );
        assert!(labels(&items).contains(&"value".to_owned()));
        let (_, items) = complete_marked(
            &mut server,
            &uri,
            8,
            "(take std:option Option)\n(fn f ((o &(Option i64))) -> i64\n  (match o\n    ((Option:Some value) value))\n  val<|>ue)\n(fn main () -> i32 0)\n",
        );
        assert!(!labels(&items).contains(&"value".to_owned()));

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            9,
            "(fn main () -> i32\n  (let outer 1)\n  (let f (lambda () () -> i64 out<|>er))\n  0)\n",
        );
        assert!(!labels(&items).contains(&"outer".to_owned()));

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            10,
            "(take std:string from-i64)\n(fn main () -> i32\n  (from-i6<|>",
        );
        assert_eq!(labels(&items), ["from-i64"]);
        let (_, items) = complete_marked(
            &mut server,
            &uri,
            11,
            "(take std:string from-i64)\n(fn main () -> i32\n  (std:string:from-i6<|>",
        );
        assert_eq!(labels(&items), ["std:string:from-i64"]);

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            12,
            "(fn main () -> i32\n  (let len 5)\n  le<|>n)\n",
        );
        let len = items
            .iter()
            .find(|item| item["label"] == "len")
            .expect("the local shadow of the builtin wins");
        assert_eq!(len["detail"], "i64");
        assert_eq!(items[0]["label"], "len");

        let (_, items) = complete_marked(
            &mut server,
            &uri,
            13,
            "(fn main () -> i32\n  le<|>t x 1\n  x)\n",
        );
        assert!(!labels(&items).contains(&"x".to_owned()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_symbol_absent_from_a_file_has_no_range_in_it() {
        let symbol = WorkspaceSymbol {
            name: "helper".into(),
            detail: String::new(),
            kind: AnalysisSymbolKind::Function,
            doc: None,
            definition: WorkspaceLocation {
                uri: "file:///a.slp".into(),
                span: Span {
                    start: 40,
                    end: 46,
                    line: 3,
                    column: 1,
                },
            },
            occurrences: Vec::new(),
        };
        assert!(workspace_span_for_uri(&symbol, "file:///b.slp").is_none());
        assert!(workspace_span_for_uri(&symbol, "file:///a.slp").is_some());
    }

    #[test]
    fn disabled_feature_sources_are_not_read_parsed_or_offered() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("slopium-lsp-features-{}-{id}", std::process::id()));
        fs::create_dir_all(root.join("src/client")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"editor-features\"\nversion = \"1.0.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n[features.client]\nmodules = [\"client\"]\n").unwrap();
        fs::write(root.join("src/main.slp"), "(fn main () -> i32 0)\n").unwrap();
        fs::write(root.join("src/client.slp"), [255, 254]).unwrap();
        fs::write(root.join("src/client/nested.slp"), "(not syntax").unwrap();
        fs::write(root.join("src/client2.slp"), "(fn available () -> i32 1)\n").unwrap();
        let uri = path_file_uri(&root.join("src/main.slp").canonicalize().unwrap());
        let workspace = build_workspace(&root.join("Slopium.toml"), &HashMap::new(), &uri).unwrap();
        assert!(workspace.module_names.contains(&"client2".into()));
        assert!(!workspace
            .module_names
            .iter()
            .any(|name| name == "client" || name.starts_with("client:")));
        assert!(workspace
            .diagnostics
            .values()
            .flatten()
            .all(|diag| diag.severity != slopic_core::diagnostic::Severity::Error));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dependency_features_use_the_same_module_selection_in_editor_analysis() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-lsp-dep-features-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("app/src")).unwrap();
        fs::create_dir_all(root.join("codec/src")).unwrap();
        let manifest = root.join("app/Slopium.toml");
        let base = "[package]\nname = \"app\"\nversion = \"1.0.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n[dependencies]\ncodec = { path = \"../codec\" }\n";
        fs::write(&manifest, base).unwrap();
        fs::write(root.join("codec/Slopium.toml"), "[package]\nname = \"codec\"\nversion = \"1.0.0\"\nsource = \"src\"\n[features.client]\nmodules = [\"client\"]\n").unwrap();
        fs::write(
            root.join("app/src/main.slp"),
            "(take codec:lib value)\n(fn main () -> i32 (value))\n",
        )
        .unwrap();
        fs::write(
            root.join("codec/src/lib.slp"),
            "(export value)\n(fn value () -> i32 0)\n",
        )
        .unwrap();
        fs::write(root.join("codec/src/client.slp"), [255, 254]).unwrap();
        let uri = path_file_uri(&root.join("app/src/main.slp").canonicalize().unwrap());
        let workspace = build_workspace(&manifest, &HashMap::new(), &uri).unwrap();
        assert!(workspace.module_names.contains(&"codec:lib".into()));
        assert!(!workspace.module_names.contains(&"codec:client".into()));
        assert!(workspace
            .diagnostics
            .values()
            .flatten()
            .all(|diag| diag.severity != slopic_core::diagnostic::Severity::Error));
        fs::write(
            &manifest,
            base.replace(
                "path = \"../codec\"",
                "path = \"../codec\", features = [\"client\"]",
            ),
        )
        .unwrap();
        assert!(build_workspace(&manifest, &HashMap::new(), &uri).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn editor_reuses_recorded_root_intent_and_never_rewrites_the_lock() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-lsp-root-features-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        let manifest = root.join("Slopium.toml");
        fs::write(&manifest, "[package]\nname = \"codec\"\nversion = \"1.0.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n[features.client]\nmodules = [\"client\"]\n").unwrap();
        let entry = root.join("src/main.slp");
        fs::write(&entry, "(take client value)\n(fn main () -> i32 (value))\n").unwrap();
        fs::write(
            root.join("src/client.slp"),
            "(export value)\n(fn value () -> i32 0)\n",
        )
        .unwrap();
        let uri = path_file_uri(&entry.canonicalize().unwrap());
        let disabled = build_workspace(&manifest, &HashMap::new(), &uri).unwrap();
        assert!(!disabled.module_names.contains(&"client".into()));
        assert!(disabled
            .diagnostics
            .values()
            .flatten()
            .any(|diag| diag.severity == slopic_core::diagnostic::Severity::Error));
        let loaded = load_workspace(Some(manifest.clone())).unwrap();
        let (policy, _) = editor_sources(&loaded).unwrap();
        let requests = [(
            "codec".into(),
            FeatureRequest {
                features: ["client".into()].into_iter().collect(),
                default_features: true,
            },
        )]
        .into_iter()
        .collect();
        let resolution = resolve_workspace_with_features(
            &loaded,
            &Version::parse(slopic_core::STANDARD_LIBRARY_VERSION).unwrap(),
            &policy,
            &requests,
        )
        .unwrap();
        let mut lock = Lockfile::from_packages(&resolution.packages, &loaded.root);
        lock.root_features = resolution.root_features;
        let before = lock.render();
        fs::write(loaded.lock_path(), &before).unwrap();
        let active = build_workspace(&manifest, &HashMap::new(), &uri).unwrap();
        assert!(active.module_names.contains(&"client".into()));
        assert!(active
            .diagnostics
            .values()
            .flatten()
            .all(|diag| diag.severity != slopic_core::diagnostic::Severity::Error));
        assert_eq!(fs::read_to_string(loaded.lock_path()).unwrap(), before);
        // Root intent, not the package's old effective feature list, selects code.
        lock.root_features
            .get_mut("codec")
            .unwrap()
            .features
            .clear();
        lock.root_features
            .get_mut("codec")
            .unwrap()
            .default_features = false;
        fs::write(loaded.lock_path(), lock.render()).unwrap();
        fs::write(&entry, "(fn main () -> i32 0)\n").unwrap();
        fs::write(root.join("src/client.slp"), [255, 254]).unwrap();
        let disabled = build_workspace(&manifest, &HashMap::new(), &uri).unwrap();
        assert!(!disabled.module_names.contains(&"client".into()));
        assert!(disabled
            .diagnostics
            .values()
            .flatten()
            .all(|diag| diag.severity != slopic_core::diagnostic::Severity::Error));
        assert_eq!(
            fs::read_to_string(loaded.lock_path()).unwrap(),
            lock.render()
        );
        lock.root_features
            .insert("unknown-member".into(), FeatureRequest::default());
        fs::write(loaded.lock_path(), lock.render()).unwrap();
        assert!(build_workspace(&manifest, &HashMap::new(), &uri)
            .err()
            .unwrap()
            .contains("SL1061"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn opening_a_disabled_source_does_not_publish_standalone_errors() {
        let id = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-lsp-open-disabled-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Slopium.toml"), "[package]\nname = \"codec\"\nversion = \"1.0.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n[features.client]\nmodules = [\"client\"]\n").unwrap();
        fs::write(root.join("src/main.slp"), "(fn main () -> i32 0)\n").unwrap();
        let text = "(fn unavailable () -> MissingType (unknown-call))";
        let path = root.join("src/client.slp");
        fs::write(&path, text).unwrap();
        let uri = path_file_uri(&path.canonicalize().unwrap());
        let mut server = Server::default();
        server.update(uri.clone(), 1, text.into());
        assert!(!server.documents[&uri].analysis.diagnostics.is_empty());
        let workspace = server.workspace_for(&uri).unwrap();
        assert!(!workspace.module_names.contains(&"client".into()));
        assert!(!workspace.files.contains_key(&uri));
        assert!(!workspace.module_sources.contains_key("client"));
        let (sender, receiver) = crossbeam_channel::unbounded();
        server.publish(&sender, &uri).unwrap();
        let Message::Notification(message) = receiver.recv().unwrap() else {
            panic!("expected diagnostics")
        };
        assert_eq!(message.params["diagnostics"], json!([]));
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod editor_regressions;
