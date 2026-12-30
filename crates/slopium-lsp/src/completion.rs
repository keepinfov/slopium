//! Context-aware completion support for the language server.
//!
//! The language server has to answer while a file is still being written: the
//! text may not parse, the package may not analyse, and a `take` may name a
//! module that is only half typed. The lossless syntax tree survives all of
//! those states, so the index and the cursor context here are built from it
//! rather than from semantic analysis. Sema still supplies the best detail and
//! documentation when it succeeds; this layer supplies the names, scopes and
//! shape that completion cannot do without.

use slopic_core::analysis::{doc_comment, AnalysisSymbolKind};
use slopic_core::diagnostic::Span;
use slopic_core::syntax::{LosslessSyntax, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub(crate) struct LocalSymbol {
    pub name: String,
    pub kind: AnalysisSymbolKind,
    pub detail: String,
    pub doc: Option<String>,
    pub definition: Span,
    /// The scope a local binding or parameter belongs to.
    pub scope: Span,
    /// Exclusive end of `scope`, extended past an unclosed form's last token
    /// so a cursor at end of input is still inside the form being typed.
    pub scope_end: usize,
    /// A `let` binding only becomes visible after the binding form ends.
    pub visible_from: usize,
    pub order: usize,
    pub top_level: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct TypeParam {
    pub name: String,
    pub scope: Span,
    pub scope_end: usize,
}

struct NewLocal {
    name: String,
    kind: AnalysisSymbolKind,
    detail: String,
    definition: Span,
    scope: Span,
    scope_end: usize,
    visible_from: usize,
}

enum FunctionOwner<'a> {
    TopLevel,
    Method(Option<&'a str>),
}

#[derive(Clone, Debug)]
pub(crate) struct ImportBinding {
    pub module: String,
    pub path: String,
    pub alias: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DocumentIndex {
    pub symbols: Vec<LocalSymbol>,
    pub qualified: Vec<LocalSymbol>,
    pub imports: Vec<ImportBinding>,
    /// Module operands have file locations, not value/type symbol identities.
    pub module_references: Vec<(String, Span)>,
    pub type_params: Vec<TypeParam>,
    pub struct_fields: HashMap<String, Vec<(String, String)>>,
    pub top_level_names: Vec<String>,
    pub lambda_scopes: Vec<Span>,
}

#[derive(Clone, Copy, Debug)]
enum DirectItem<'a> {
    Atom(&'a SyntaxToken),
    Text,
    List(&'a SyntaxNode),
}

#[derive(Clone, Copy, Debug)]
struct DirectEntry<'a> {
    item: DirectItem<'a>,
    span: Span,
}

impl<'a> DirectEntry<'a> {
    fn atom(&self) -> Option<&'a str> {
        match self.item {
            DirectItem::Atom(token) => Some(token.text.as_str()),
            _ => None,
        }
    }

    fn list(&self) -> Option<&'a SyntaxNode> {
        match self.item {
            DirectItem::List(node) => Some(node),
            _ => None,
        }
    }

    fn is_list(&self) -> bool {
        matches!(self.item, DirectItem::List(_))
    }
}

fn direct_entries(node: &SyntaxNode) -> Vec<DirectEntry<'_>> {
    node.children
        .iter()
        .filter_map(|child| match child {
            SyntaxElement::Token(token) => match token.kind {
                SyntaxKind::LeftParen | SyntaxKind::RightParen => None,
                SyntaxKind::Whitespace | SyntaxKind::Comment => None,
                SyntaxKind::Atom if token.text == "|)" => None,
                SyntaxKind::Atom | SyntaxKind::String => Some(DirectEntry {
                    item: if token.kind == SyntaxKind::Atom {
                        DirectItem::Atom(token)
                    } else {
                        DirectItem::Text
                    },
                    span: token.span,
                }),
            },
            SyntaxElement::List(list) => Some(DirectEntry {
                item: DirectItem::List(list),
                span: list.span,
            }),
        })
        .collect()
}

/// Whether this list was closed by its own `)` or by a declaration-tail `|)`.
fn ends_with_pipe(node: &SyntaxNode) -> bool {
    match node.children.last() {
        Some(SyntaxElement::Token(token)) => token.kind == SyntaxKind::Atom && token.text == "|)",
        Some(SyntaxElement::List(inner)) => ends_with_pipe(inner),
        None => false,
    }
}

fn is_closed(node: &SyntaxNode) -> bool {
    match node.children.last() {
        Some(SyntaxElement::Token(token)) => {
            token.kind == SyntaxKind::RightParen
                || (token.kind == SyntaxKind::Atom && token.text == "|)")
        }
        Some(SyntaxElement::List(inner)) => ends_with_pipe(inner),
        None => false,
    }
}

fn exclusive_end(span: Span, closed: bool) -> usize {
    if closed {
        span.end
    } else {
        span.end.saturating_add(1)
    }
}

fn snippet(source: &str, span: Span) -> String {
    source
        .get(span.start..span.end)
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn synthetic_span(start: usize, end: usize) -> Span {
    Span {
        start,
        end,
        line: 0,
        column: 0,
    }
}

fn looks_numeric(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(first) = bytes.first().copied() else {
        return false;
    };
    first.is_ascii_digit()
        || ((first == b'-' || first == b'+')
            && bytes.get(1).is_some_and(|byte| byte.is_ascii_digit()))
}

fn literal_type(token: &SyntaxToken, kind: SyntaxKind) -> Option<&'static str> {
    if kind == SyntaxKind::String {
        return Some("String");
    }
    match token.text.as_str() {
        "true" | "false" => Some("bool"),
        text if text.contains('.') && looks_numeric(text) => Some("f64"),
        text if looks_numeric(text) => Some("i64"),
        _ => None,
    }
}

fn guess_value_type(source: &str, entry: &DirectEntry<'_>) -> String {
    match entry.item {
        DirectItem::Text => "String".to_owned(),
        DirectItem::Atom(token) => literal_type(token, SyntaxKind::Atom)
            .unwrap_or("binding")
            .to_owned(),
        DirectItem::List(node) => {
            let entries = direct_entries(node);
            let Some(head) = entries.first().and_then(DirectEntry::atom) else {
                return "binding".to_owned();
            };
            match head {
                "list" => "List".to_owned(),
                "array" => "Array".to_owned(),
                "lambda" => "Fn".to_owned(),
                "as" => entries
                    .get(1)
                    .map(|entry| snippet(source, entry.span))
                    .unwrap_or_else(|| "binding".to_owned()),
                "if" => entries
                    .get(2)
                    .map(|entry| guess_value_type(source, entry))
                    .unwrap_or_else(|| "binding".to_owned()),
                "do" | "unsafe" => entries
                    .last()
                    .map(|entry| guess_value_type(source, entry))
                    .unwrap_or_else(|| "binding".to_owned()),
                head if head.contains(':') => head
                    .split_once(':')
                    .map_or_else(|| "binding".to_owned(), |(name, _)| name.to_owned()),
                head if head.chars().next().is_some_and(char::is_uppercase) => head.to_owned(),
                _ => "binding".to_owned(),
            }
        }
    }
}

fn parse_pair(source: &str, pair: &SyntaxNode) -> Option<(String, Span, String)> {
    let entries = direct_entries(pair);
    let name_index = entries.iter().position(|entry| entry.atom().is_some())?;
    let name = entries[name_index].atom()?.to_owned();
    let detail = entries
        .get(name_index + 1)
        .map_or_else(String::new, |first| {
            let last = entries.last().expect("there is at least one entry");
            snippet(source, synthetic_span(first.span.start, last.span.end))
        });
    Some((name, entries[name_index].span, detail))
}

/// Consumes one type starting at `start`: a sigil run such as `&` followed by
/// an atom or a parenthesised type. The lossless tree keeps `&Point` as two
/// atoms because the reader's pieces are separate tokens, so a single entry is
/// not always the whole type.
fn consume_type(source: &str, entries: &[DirectEntry<'_>], start: usize) -> (String, usize) {
    let mut end = start;
    while end < entries.len() && matches!(entries[end].atom(), Some("&") | Some("&mut")) {
        end += 1;
    }
    if end < entries.len() {
        end += 1;
    }
    if end == start {
        return (String::new(), start);
    }
    let span = synthetic_span(entries[start].span.start, entries[end - 1].span.end);
    (snippet(source, span), end)
}

fn parse_pairs(source: &str, list: &SyntaxNode) -> Vec<(String, Span, String)> {
    direct_entries(list)
        .into_iter()
        .filter_map(|entry| entry.list())
        .filter_map(|pair| parse_pair(source, pair))
        .collect()
}

impl DocumentIndex {
    pub(crate) fn build(source: &str, syntax: &LosslessSyntax) -> Self {
        let mut index = Self::default();
        let mut order = 0usize;
        for child in &syntax.root.children {
            if let SyntaxElement::List(form) = child {
                index.top_level(source, &syntax.tokens, form, &mut order);
            }
        }
        index
    }

    fn top_level(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        order: &mut usize,
    ) {
        let entries = direct_entries(form);
        let Some(head) = entries.first().and_then(DirectEntry::atom) else {
            return;
        };
        match head {
            "fn" => self.function_form(
                source,
                tokens,
                form,
                &entries,
                FunctionOwner::TopLevel,
                order,
            ),
            "trait" => self.trait_form(source, tokens, form, &entries, order),
            "impl" => self.impl_form(source, tokens, form, &entries, order),
            "struct" => self.struct_form(source, tokens, form, &entries, order),
            "enum" => self.enum_form(source, tokens, form, &entries, order),
            "const" => self.const_form(source, form, &entries, order),
            "extern" => self.extern_form(source, form, &entries, order),
            "test" => self.test_form(source, tokens, form, &entries, order),
            "take" => self.take_form(&entries),
            _ => {}
        }
    }

    fn add_top_level(
        &mut self,
        name: String,
        kind: AnalysisSymbolKind,
        detail: String,
        doc: Option<String>,
        definition: Span,
        order: &mut usize,
    ) {
        self.top_level_names.push(name.clone());
        self.symbols.push(LocalSymbol {
            name,
            kind,
            detail,
            doc,
            definition,
            scope: synthetic_span(0, usize::MAX),
            scope_end: usize::MAX,
            visible_from: 0,
            order: *order,
            top_level: true,
        });
        *order += 1;
    }

    fn add_local(&mut self, local: NewLocal, order: &mut usize) {
        self.symbols.push(LocalSymbol {
            name: local.name,
            kind: local.kind,
            detail: local.detail,
            doc: None,
            definition: local.definition,
            scope: local.scope,
            scope_end: local.scope_end,
            visible_from: local.visible_from,
            order: *order,
            top_level: false,
        });
        *order += 1;
    }

    fn function_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        owner: FunctionOwner<'_>,
        order: &mut usize,
    ) {
        let Some(name_index) = entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| entry.atom().is_some())
            .map(|(index, _)| index)
        else {
            for entry in entries.iter().skip(1) {
                self.walk_entry(
                    source,
                    tokens,
                    *entry,
                    form.span,
                    exclusive_end(form.span, is_closed(form)),
                    order,
                );
            }
            return;
        };
        let name = entries[name_index].atom().expect("checked atom").to_owned();
        let name_span = entries[name_index].span;
        let mut position = name_index + 1;
        let mut type_params_node = None;
        let mut params_node = None;
        if entries.get(position).is_some_and(DirectEntry::is_list) {
            if entries.get(position + 1).is_some_and(DirectEntry::is_list) {
                type_params_node = entries[position].list();
                params_node = entries[position + 1].list();
                position += 2;
            } else {
                params_node = entries[position].list();
                position += 1;
            }
        }
        let closed = is_closed(form);
        let scope_end = exclusive_end(form.span, closed);
        if let Some(type_params) = type_params_node {
            for entry in direct_entries(type_params) {
                match entry.item {
                    DirectItem::Atom(token) => {
                        self.type_params.push(TypeParam {
                            name: token.text.clone(),
                            scope: form.span,
                            scope_end,
                        });
                    }
                    DirectItem::List(parameter) => {
                        let parts = direct_entries(parameter);
                        if let Some(token_name) = parts.first().and_then(DirectEntry::atom) {
                            self.type_params.push(TypeParam {
                                name: token_name.to_owned(),
                                scope: form.span,
                                scope_end,
                            });
                        }
                    }
                    DirectItem::Text => {}
                }
            }
        }
        let mut param_types = Vec::new();
        if let Some(params) = params_node {
            for (index, param) in parse_pairs(source, params).into_iter().enumerate() {
                let _ = index;
                self.add_local(
                    NewLocal {
                        name: param.0,
                        kind: AnalysisSymbolKind::Parameter,
                        detail: param.2.clone(),
                        definition: param.1,
                        scope: form.span,
                        scope_end,
                        visible_from: 0,
                    },
                    order,
                );
                param_types.push(param.2);
            }
        }
        let arrow_index =
            (position..entries.len()).find(|index| entries[*index].atom() == Some("->"));
        let (return_type, body_start) = match arrow_index {
            Some(index) => consume_type(source, entries, index + 1),
            None => (String::new(), entries.len()),
        };
        let detail = if return_type.is_empty() {
            format!("fn {name}")
        } else {
            format!("fn {name}({}) -> {return_type}", param_types.join(", "))
        };
        if matches!(owner, FunctionOwner::TopLevel) {
            self.add_top_level(
                name.clone(),
                AnalysisSymbolKind::Function,
                detail.clone(),
                doc_comment(tokens, form.span),
                name_span,
                order,
            );
        }
        if let FunctionOwner::Method(Some(trait_name)) = owner {
            let qualified = format!("{trait_name}:{name}");
            self.qualified.push(LocalSymbol {
                name: qualified,
                kind: AnalysisSymbolKind::Function,
                detail: detail.clone(),
                doc: doc_comment(tokens, form.span),
                definition: name_span,
                scope: form.span,
                scope_end,
                visible_from: 0,
                order: *order,
                top_level: true,
            });
            *order += 1;
        }
        for entry in entries.iter().skip(body_start) {
            self.walk_entry(source, tokens, *entry, form.span, scope_end, order);
        }
    }

    fn trait_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let Some(name_index) = entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| entry.atom().is_some())
            .map(|(index, _)| index)
        else {
            return;
        };
        let name = entries[name_index].atom().expect("checked atom").to_owned();
        self.add_top_level(
            name.clone(),
            AnalysisSymbolKind::Trait,
            format!("trait {name}"),
            doc_comment(tokens, form.span),
            entries[name_index].span,
            order,
        );
        for entry in entries.iter().skip(name_index + 1) {
            let Some(method) = entry.list() else { continue };
            let method_entries = direct_entries(method);
            if method_entries.first().and_then(DirectEntry::atom) == Some("fn") {
                self.function_form(
                    source,
                    tokens,
                    method,
                    &method_entries,
                    FunctionOwner::Method(Some(&name)),
                    order,
                );
            }
        }
    }

    fn impl_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        _form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let trait_name = entries
            .iter()
            .skip(1)
            .find_map(DirectEntry::atom)
            .map(str::to_owned);
        for entry in entries.iter().skip(1) {
            let Some(method) = entry.list() else { continue };
            let method_entries = direct_entries(method);
            if method_entries.first().and_then(DirectEntry::atom) == Some("fn") {
                self.function_form(
                    source,
                    tokens,
                    method,
                    &method_entries,
                    FunctionOwner::Method(trait_name.as_deref()),
                    order,
                );
            }
        }
    }

    fn struct_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let Some(name_index) = entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| entry.atom().is_some())
            .map(|(index, _)| index)
        else {
            return;
        };
        let name = entries[name_index].atom().expect("checked atom").to_owned();
        let fields_node = entries
            .iter()
            .skip(name_index + 1)
            .find_map(DirectEntry::list);
        if let Some(fields) = fields_node {
            let parsed = parse_pairs(source, fields);
            self.struct_fields.insert(
                name.clone(),
                parsed
                    .iter()
                    .map(|(field, _, ty)| (field.clone(), ty.clone()))
                    .collect(),
            );
        }
        self.add_top_level(
            name.clone(),
            AnalysisSymbolKind::Struct,
            format!("struct {name}"),
            doc_comment(tokens, form.span),
            entries[name_index].span,
            order,
        );
    }

    fn enum_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let Some(name_index) = entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| entry.atom().is_some())
            .map(|(index, _)| index)
        else {
            return;
        };
        let name = entries[name_index].atom().expect("checked atom").to_owned();
        self.add_top_level(
            name.clone(),
            AnalysisSymbolKind::Enum,
            format!("enum {name}"),
            doc_comment(tokens, form.span),
            entries[name_index].span,
            order,
        );
        for entry in entries.iter().skip(name_index + 1) {
            let Some(variant) = entry.list() else {
                continue;
            };
            let variant_entries = direct_entries(variant);
            let Some(variant_name) = variant_entries.first().and_then(DirectEntry::atom) else {
                continue;
            };
            let qualified = format!("{name}:{variant_name}");
            let definition = variant_entries[0].span;
            self.qualified.push(LocalSymbol {
                name: qualified.clone(),
                kind: AnalysisSymbolKind::Constructor,
                detail: format!("constructor {qualified}"),
                doc: None,
                definition,
                scope: synthetic_span(0, usize::MAX),
                scope_end: usize::MAX,
                visible_from: 0,
                order: *order,
                top_level: true,
            });
            self.top_level_names.push(qualified.clone());
            *order += 1;
            if let Some(fields) = variant_entries.iter().skip(1).find_map(DirectEntry::list) {
                let parsed = parse_pairs(source, fields);
                self.struct_fields.insert(
                    qualified,
                    parsed
                        .iter()
                        .map(|(field, _, ty)| (field.clone(), ty.clone()))
                        .collect(),
                );
            }
        }
    }

    fn const_form(
        &mut self,
        source: &str,
        _form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let Some(name_index) = (1..entries.len()).find(|index| entries[*index].atom().is_some())
        else {
            return;
        };
        let name = entries[name_index].atom().expect("checked atom").to_owned();
        let detail = match entries
            .iter()
            .position(|entry| entry.atom() == Some(":"))
            .and_then(|index| entries.get(index + 1).map(|first| (index, first)))
        {
            Some((_, first)) => {
                let last = entries.last().expect("there is a type entry");
                format!(
                    "const {name} : {}",
                    snippet(source, synthetic_span(first.span.start, last.span.end))
                )
            }
            None => format!("const {name}"),
        };
        self.add_top_level(
            name,
            AnalysisSymbolKind::Constant,
            detail,
            None,
            entries[name_index].span,
            order,
        );
    }

    fn extern_form(
        &mut self,
        source: &str,
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let signature = entries.iter().skip(1).find_map(DirectEntry::list);
        let Some(signature) = signature else { return };
        let signature_entries = direct_entries(signature);
        let Some(name_entry) = signature_entries.first() else {
            return;
        };
        let Some(name) = name_entry.atom() else {
            return;
        };
        let detail = match signature_entries
            .iter()
            .position(|entry| entry.atom() == Some("->"))
        {
            Some(index) => {
                let (result, _) = consume_type(source, &signature_entries, index + 1);
                if result.is_empty() {
                    format!("fn {name}")
                } else {
                    format!("fn {name}() -> {result}")
                }
            }
            None => format!("fn {name}"),
        };
        let _ = form;
        self.add_top_level(
            name.to_owned(),
            AnalysisSymbolKind::Function,
            detail,
            None,
            name_entry.span,
            order,
        );
    }

    fn test_form(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        form: &SyntaxNode,
        entries: &[DirectEntry<'_>],
        order: &mut usize,
    ) {
        let scope_end = exclusive_end(form.span, is_closed(form));
        let body_start = entries
            .iter()
            .position(|entry| matches!(entry.item, DirectItem::Text))
            .map_or(1, |index| index + 1);
        for entry in entries.iter().skip(body_start) {
            self.walk_entry(source, tokens, *entry, form.span, scope_end, order);
        }
    }

    fn take_form(&mut self, entries: &[DirectEntry<'_>]) {
        let Some(module) = entries.get(1).and_then(DirectEntry::atom) else {
            return;
        };
        let module = module.to_owned();
        self.module_references
            .push((module.clone(), entries[1].span));
        for entry in entries.iter().skip(2) {
            match entry.item {
                DirectItem::Atom(token) => {
                    let path = token.text.clone();
                    let alias = path.rsplit(':').next().unwrap_or(path.as_str()).to_owned();
                    self.top_level_names.push(alias.clone());
                    self.imports.push(ImportBinding {
                        module: module.clone(),
                        path,
                        alias,
                    });
                }
                DirectItem::List(node) => {
                    let parts = direct_entries(node);
                    let Some(path) = parts.first().and_then(DirectEntry::atom) else {
                        continue;
                    };
                    let alias = if parts.len() >= 3 && parts[1].atom() == Some(":as") {
                        parts[2].atom().unwrap_or(path)
                    } else {
                        path.rsplit(':').next().unwrap_or(path)
                    };
                    self.top_level_names.push(alias.to_owned());
                    self.imports.push(ImportBinding {
                        module: module.clone(),
                        path: path.to_owned(),
                        alias: alias.to_owned(),
                    });
                }
                DirectItem::Text => {}
            }
        }
    }

    fn walk_entry(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        entry: DirectEntry<'_>,
        block_span: Span,
        block_end: usize,
        order: &mut usize,
    ) {
        if let Some(node) = entry.list() {
            self.walk_expression(source, tokens, node, block_span, block_end, order);
        }
    }

    fn walk_expression(
        &mut self,
        source: &str,
        tokens: &[SyntaxToken],
        node: &SyntaxNode,
        block_span: Span,
        block_end: usize,
        order: &mut usize,
    ) {
        let entries = direct_entries(node);
        let Some(head) = entries.first().and_then(DirectEntry::atom) else {
            for entry in &entries {
                self.walk_entry(source, tokens, *entry, block_span, block_end, order);
            }
            return;
        };
        match head {
            "let" => {
                let name_index = if entries.get(1).and_then(DirectEntry::atom) == Some("mut") {
                    2
                } else {
                    1
                };
                let Some(name_entry) = entries.get(name_index) else {
                    return;
                };
                let Some(name) = name_entry.atom().map(str::to_owned) else {
                    return;
                };
                let value_index = name_index + 1;
                let value = entries.get(value_index).copied();
                if let Some(value) = value {
                    self.walk_entry(source, tokens, value, block_span, block_end, order);
                }
                let annotation =
                    if entries.get(value_index + 1).and_then(DirectEntry::atom) == Some(":") {
                        entries.get(value_index + 2).map(|first| {
                            let last = entries.last().expect("there is a type entry");
                            snippet(source, synthetic_span(first.span.start, last.span.end))
                        })
                    } else {
                        None
                    };
                let detail = annotation
                    .or_else(|| value.map(|entry| guess_value_type(source, &entry)))
                    .unwrap_or_else(|| "binding".to_owned());
                let visible_from = exclusive_end(node.span, is_closed(node));
                self.add_local(
                    NewLocal {
                        name,
                        kind: AnalysisSymbolKind::Variable,
                        detail,
                        definition: name_entry.span,
                        scope: block_span,
                        scope_end: block_end,
                        visible_from,
                    },
                    order,
                );
            }
            "do" | "unsafe" => {
                let scope = node.span;
                let scope_end = exclusive_end(scope, is_closed(node));
                for entry in entries.iter().skip(1) {
                    self.walk_entry(source, tokens, *entry, scope, scope_end, order);
                }
            }
            "if" => {
                for entry in entries.iter().skip(1) {
                    self.walk_entry(source, tokens, *entry, block_span, block_end, order);
                }
            }
            "when" | "while" | "loop" | "defer" | "return" | "try" | "break" => {
                for entry in entries.iter().skip(1) {
                    self.walk_entry(source, tokens, *entry, block_span, block_end, order);
                }
            }
            "match" => {
                if let Some(value) = entries.get(1) {
                    self.walk_entry(source, tokens, *value, block_span, block_end, order);
                }
                for arm in entries.iter().skip(2) {
                    let Some(arm_node) = arm.list() else { continue };
                    let arm_entries = direct_entries(arm_node);
                    let Some(pattern) = arm_entries.first().copied() else {
                        continue;
                    };
                    let arm_closed = is_closed(arm_node);
                    let arm_end = exclusive_end(arm_node.span, arm_closed);
                    let pattern_end = exclusive_end(pattern.span, is_closed_list_or_atom(pattern));
                    self.collect_pattern(pattern, arm_node.span, arm_end, pattern_end, order);
                    let mut index = 1;
                    if arm_entries.get(index).and_then(DirectEntry::atom) == Some("when") {
                        index += 1;
                        if let Some(guard) = arm_entries.get(index).copied() {
                            self.walk_entry(source, tokens, guard, arm_node.span, arm_end, order);
                        }
                        index += 1;
                    }
                    for body in arm_entries.iter().skip(index) {
                        self.walk_entry(source, tokens, *body, arm_node.span, arm_end, order);
                    }
                }
            }
            "lambda" => {
                self.lambda_scopes.push(node.span);
                let mut position = 1;
                let captures = entries.get(position).and_then(DirectEntry::list);
                if captures.is_some() {
                    position += 1;
                }
                let params = entries.get(position).and_then(DirectEntry::list);
                if params.is_some() {
                    position += 1;
                }
                let scope = node.span;
                let scope_end = exclusive_end(scope, is_closed(node));
                if let Some(captures) = captures {
                    for entry in direct_entries(captures) {
                        let Some(token) = (match entry.item {
                            DirectItem::Atom(token) => Some(token),
                            _ => None,
                        }) else {
                            continue;
                        };
                        if token.text == "mut" {
                            continue;
                        }
                        self.add_local(
                            NewLocal {
                                name: token.text.clone(),
                                kind: AnalysisSymbolKind::Variable,
                                detail: "binding".to_owned(),
                                definition: token.span,
                                scope,
                                scope_end,
                                visible_from: scope.start,
                            },
                            order,
                        );
                    }
                }
                if let Some(params) = params {
                    for param in parse_pairs(source, params) {
                        self.add_local(
                            NewLocal {
                                name: param.0,
                                kind: AnalysisSymbolKind::Parameter,
                                detail: param.2,
                                definition: param.1,
                                scope,
                                scope_end,
                                visible_from: 0,
                            },
                            order,
                        );
                    }
                }
                let arrow = entries.iter().position(|entry| entry.atom() == Some("->"));
                let body_start = arrow.map_or(position, |index| index + 2);
                for entry in entries.iter().skip(body_start) {
                    self.walk_entry(source, tokens, *entry, scope, scope_end, order);
                }
            }
            "test" => {
                let scope_end = exclusive_end(node.span, is_closed(node));
                for entry in entries.iter().skip(1) {
                    self.walk_entry(source, tokens, *entry, node.span, scope_end, order);
                }
            }
            _ => {
                for entry in &entries {
                    self.walk_entry(source, tokens, *entry, block_span, block_end, order);
                }
            }
        }
    }

    fn collect_pattern(
        &mut self,
        pattern: DirectEntry<'_>,
        scope: Span,
        scope_end: usize,
        visible_from: usize,
        order: &mut usize,
    ) {
        match pattern.item {
            DirectItem::List(node) => {
                let entries = direct_entries(node);
                let Some(head) = entries.first().and_then(DirectEntry::atom) else {
                    for entry in &entries {
                        self.collect_pattern(*entry, scope, scope_end, visible_from, order);
                    }
                    return;
                };
                if head.contains(':') {
                    for entry in entries.iter().skip(1) {
                        self.collect_pattern(*entry, scope, scope_end, visible_from, order);
                    }
                } else {
                    let mut index = 1;
                    while index < entries.len() {
                        if let Some(field) = entries[index].atom() {
                            if field.starts_with(':') {
                                if let Some(subpattern) = entries.get(index + 1).copied() {
                                    self.collect_pattern(
                                        subpattern,
                                        scope,
                                        scope_end,
                                        visible_from,
                                        order,
                                    );
                                }
                                index += 2;
                                continue;
                            }
                        }
                        self.collect_pattern(entries[index], scope, scope_end, visible_from, order);
                        index += 1;
                    }
                }
            }
            DirectItem::Atom(token) => {
                let name = token.text.as_str();
                if name == "_" || name == "true" || name == "false" || looks_numeric(name) {
                    return;
                }
                if name.starts_with(':') || name.contains(':') {
                    return;
                }
                self.add_local(
                    NewLocal {
                        name: name.to_owned(),
                        kind: AnalysisSymbolKind::Variable,
                        detail: "binding".to_owned(),
                        definition: token.span,
                        scope,
                        scope_end,
                        visible_from,
                    },
                    order,
                );
            }
            DirectItem::Text => {}
        }
    }
}

fn is_closed_list_or_atom(entry: DirectEntry<'_>) -> bool {
    match entry.item {
        DirectItem::List(node) => is_closed(node),
        DirectItem::Atom(token) => token.kind == SyntaxKind::Atom && !token.text.is_empty(),
        DirectItem::Text => true,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Word {
    pub start: usize,
    pub end: usize,
    pub prefix: String,
    pub has_token: bool,
    pub in_literal_or_comment: bool,
}

pub(crate) fn word_at(source: &str, tokens: &[SyntaxToken], offset: usize) -> Word {
    for token in tokens {
        if token.span.start <= offset && offset <= token.span.end {
            match token.kind {
                SyntaxKind::Atom => {
                    let start = token.span.start;
                    let end = token.span.end;
                    return Word {
                        start,
                        end,
                        prefix: source[start..offset.min(end)].to_owned(),
                        has_token: true,
                        in_literal_or_comment: false,
                    };
                }
                SyntaxKind::String | SyntaxKind::Comment => {
                    return Word {
                        start: offset,
                        end: offset,
                        prefix: String::new(),
                        has_token: false,
                        in_literal_or_comment: true,
                    };
                }
                _ => {}
            }
        }
    }
    Word {
        start: offset,
        end: offset,
        prefix: String::new(),
        has_token: false,
        in_literal_or_comment: false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    TakeModule,
    TakeExport { module: String },
    ExportItem,
    Qualified,
    Type,
    Field { base: String },
    Expression,
    None,
}

fn list_contains(node: &SyntaxNode, offset: usize) -> bool {
    if offset < node.span.start {
        return false;
    }
    if is_closed(node) {
        offset < node.span.end
    } else {
        offset <= node.span.end
    }
}

fn find_list_path<'a>(node: &'a SyntaxNode, offset: usize, path: &mut Vec<&'a SyntaxNode>) {
    for child in &node.children {
        if let SyntaxElement::List(inner) = child {
            if list_contains(inner, offset) {
                path.push(inner);
                find_list_path(inner, offset, path);
                return;
            }
        }
    }
}

fn entry_index(entries: &[DirectEntry<'_>], word: &Word, offset: usize) -> usize {
    if word.has_token {
        if let Some(index) = entries.iter().position(|entry| {
            entry.span.start == word.start && entry.span.end == word.end && entry.atom().is_some()
        }) {
            return index;
        }
        entries
            .iter()
            .take_while(|entry| entry.span.end <= word.start)
            .count()
    } else {
        entries
            .iter()
            .take_while(|entry| entry.span.end <= offset)
            .count()
    }
}

fn is_type_position(source: &str, path: &[&SyntaxNode], offset: usize, word: &Word) -> bool {
    let Some(deepest) = path.last().copied() else {
        return false;
    };
    let entries = direct_entries(deepest);
    let index = entry_index(&entries, word, offset);
    if index > 0 {
        let previous = entries[index - 1].atom();
        if previous == Some("->") || previous == Some(":") {
            return true;
        }
    }
    if let Some(head) = entries.first().and_then(DirectEntry::atom) {
        if head == "as" && index == 1 {
            return true;
        }
        if matches!(head, "List" | "Array" | "Slice" | "Ptr" | "Fn") && index >= 1 {
            return true;
        }
        if head == "impl" && matches!(index, 1 | 2) {
            return true;
        }
    }
    // A type inside the parameter/field list of a declaration header, rather
    // than inside its body. A `do` in a body is also made of lists, so the
    // header boundary is what tells the two shapes apart.
    if entries.first().and_then(DirectEntry::atom).is_some() && index >= 1 && path.len() >= 2 {
        let parent = path[path.len() - 2];
        let parent_entries = direct_entries(parent);
        if !parent_entries.is_empty() && parent_entries.iter().all(|entry| entry.is_list()) {
            let declaration = path[..path.len() - 1].iter().rev().find(|node| {
                direct_entries(node)
                    .first()
                    .and_then(DirectEntry::atom)
                    .is_some_and(|head| {
                        matches!(
                            head,
                            "fn" | "extern" | "struct" | "enum" | "trait" | "impl" | "lambda"
                        )
                    })
            });
            if let Some(declaration) = declaration {
                let declaration_entries = direct_entries(declaration);
                let head = declaration_entries
                    .first()
                    .and_then(DirectEntry::atom)
                    .unwrap_or("");
                if matches!(head, "fn" | "extern" | "lambda") {
                    if let Some(arrow) = declaration_entries
                        .iter()
                        .position(|entry| entry.atom() == Some("->"))
                    {
                        if offset < declaration_entries[arrow].span.start {
                            return true;
                        }
                        if let Some(result) = declaration_entries.get(arrow + 1) {
                            if offset <= result.span.end {
                                return true;
                            }
                        }
                    }
                } else if matches!(head, "struct" | "enum") {
                    return true;
                } else if head == "trait" || head == "impl" {
                    if let Some(arrow) = declaration_entries
                        .iter()
                        .position(|entry| entry.atom() == Some("->"))
                    {
                        if offset <= declaration_entries[arrow].span.end {
                            return true;
                        }
                    }
                }
            }
        }
    }
    // The parameter list of an `Fn` type is itself a list of types.
    if path.len() >= 2 {
        let parent = path[path.len() - 2];
        let parent_entries = direct_entries(parent);
        if parent_entries.first().and_then(DirectEntry::atom) == Some("Fn") {
            let child_index = parent_entries.iter().position(|entry| {
                entry.is_list() && entry.list().is_some_and(|list| std::ptr::eq(list, deepest))
            });
            if child_index == Some(1) {
                return true;
            }
        }
    }
    let _ = source;
    false
}

pub(crate) fn site_at(source: &str, syntax: &LosslessSyntax, word: &Word, offset: usize) -> Site {
    if word.in_literal_or_comment {
        return Site::None;
    }
    let mut path = Vec::new();
    find_list_path(&syntax.root, offset, &mut path);
    for depth in (0..path.len()).rev() {
        let node = path[depth];
        let entries = direct_entries(node);
        let Some(head) = entries.first().and_then(DirectEntry::atom) else {
            continue;
        };
        if head == "take" {
            let Some(module_entry) = entries.get(1) else {
                return Site::TakeModule;
            };
            if offset <= module_entry.span.end
                || (word.has_token && word.start <= module_entry.span.end)
            {
                return Site::TakeModule;
            }
            let Some(module) = module_entry.atom() else {
                return Site::TakeModule;
            };
            if depth + 1 < path.len() {
                let nested = path[depth + 1];
                let nested_entries = direct_entries(nested);
                let index = entry_index(&nested_entries, word, offset);
                if let Some(as_index) = nested_entries
                    .iter()
                    .position(|entry| entry.atom() == Some(":as"))
                {
                    if index > as_index {
                        return Site::None;
                    }
                }
            }
            return Site::TakeExport {
                module: module.to_owned(),
            };
        }
        if head == "export" {
            if depth + 1 < path.len() {
                let nested = path[depth + 1];
                let nested_entries = direct_entries(nested);
                let index = entry_index(&nested_entries, word, offset);
                if let Some(as_index) = nested_entries
                    .iter()
                    .position(|entry| entry.atom() == Some(":as"))
                {
                    if index > as_index {
                        return Site::None;
                    }
                }
            }
            return Site::ExportItem;
        }
    }
    if let Some(deepest) = path.last().copied() {
        let entries = direct_entries(deepest);
        if entries.first().and_then(DirectEntry::atom) == Some(".") {
            let index = entry_index(&entries, word, offset);
            if index >= 2 {
                let base = entries
                    .get(1)
                    .and_then(DirectEntry::atom)
                    .unwrap_or("")
                    .to_owned();
                return Site::Field { base };
            }
        }
    }
    if is_type_position(source, &path, offset, word) {
        return Site::Type;
    }
    if word.prefix.contains(':') {
        return Site::Qualified;
    }
    Site::Expression
}
