//! Static capability checking and direct implementation selection.
//!
//! Trait members use the existing generic call/value machinery until their
//! receiver is concrete. Specialization removes that last choice before MIR;
//! no runtime dictionary or second calling convention is needed.
use super::*;
use crate::ast::{ImplDecl, TypeBound};

pub(super) const SELF_PARAMETER: &str = "@Self";

impl Analyzer<'_> {
    pub(super) fn prepare_traits(&mut self, program: &Program) -> Vec<Function> {
        self.prepare_clone_protocol(program);
        let mut implementations = Vec::new();
        let mut names = HashSet::new();
        for declaration in &program.traits {
            if !names.insert(declaration.name.clone())
                || self.declared_types.contains(&declaration.name)
            {
                self.error(
                    declaration.span,
                    format!("`{}` is defined more than once", declaration.name),
                );
            }
            let mut methods = HashSet::new();
            self.active_type_params = [SELF_PARAMETER.to_owned()].into_iter().collect();
            let substitutions = [("Self".to_owned(), Type::Named(SELF_PARAMETER.to_owned()))]
                .into_iter()
                .collect();
            for method in &declaration.methods {
                if !methods.insert(method.name.clone()) {
                    self.error(
                        method.span,
                        format!("method `{}` is declared more than once", method.name),
                    );
                }
                if !matches!(method.params.first().map(|p| &p.ty), Some(Type::Ref { inner, .. }) if **inner == Type::Named("Self".to_owned()))
                {
                    self.error(
                        method.span,
                        "a required method's first parameter must be `&Self` or `&mut Self`",
                    );
                }
                let params = method
                    .params
                    .iter()
                    .map(|param| {
                        let ty = substitute_type(&param.ty, &substitutions);
                        self.validate_type(&ty, param.span);
                        self.normalize_type(&ty, param.span)
                    })
                    .collect();
                let result = substitute_type(&method.return_type, &substitutions);
                self.validate_type(&result, method.span);
                let result = self.normalize_type(&result, method.span);
                if contains_borrowed_type(&result) {
                    self.error_with_code(
                        codes::OWNERSHIP,
                        method.span,
                        "borrowed values cannot be returned from functions",
                    );
                }
                self.signatures.insert(
                    format!("{}:{}", declaration.name, method.name),
                    Signature {
                        type_params: vec![SELF_PARAMETER.to_owned()],
                        bounds: vec![TypeBound {
                            parameter: SELF_PARAMETER.to_owned(),
                            trait_name: declaration.name.clone(),
                            span: method.span,
                        }],
                        params,
                        result,
                        is_extern: false,
                        deprecated: None,
                    },
                );
            }
        }
        self.active_type_params.clear();
        for (index, implementation) in program.impls.iter().enumerate() {
            let Some(declaration) = program
                .traits
                .iter()
                .find(|t| t.name == implementation.trait_name)
            else {
                self.error(
                    implementation.span,
                    format!("unknown trait `{}`", implementation.trait_name),
                );
                continue;
            };
            if self.clone_protocol && declaration.name == clone_capability::CLONE_TRAIT {
                self.error_with_code(
                    codes::GENERIC,
                    implementation.span,
                    "structural `Clone` implementations are supplied by the compiler",
                );
                continue;
            }
            self.validate_type(&implementation.receiver, implementation.span);
            let receiver = self.normalize_type(&implementation.receiver, implementation.span);
            if matches!(receiver, Type::Ref { .. }) {
                self.error(
                    implementation.span,
                    "an implementation receiver cannot be a borrow",
                );
                continue;
            }
            let receiver = canonical_type(&receiver, self.instances());
            let trait_owner = program
                .packages
                .get(&declaration.name)
                .map(String::as_str)
                .unwrap_or("");
            let receiver_owner = match &receiver {
                Type::Named(name) | Type::Apply { name, .. } => {
                    program.packages.get(name).map(String::as_str)
                }
                _ => None,
            };
            if trait_owner != implementation.package
                && receiver_owner != Some(implementation.package.as_str())
            {
                self.error_with_code(
                    codes::MODULE,
                    implementation.span,
                    "an implementation's package must own the trait or the nominal receiver type",
                );
            }
            let pair = (declaration.name.clone(), receiver.clone());
            if let Some(previous) = self.trait_impls.insert(pair, implementation.span) {
                self.diagnostics.push(
                    Diagnostic::error(
                        codes::GENERIC,
                        self.file,
                        implementation.span,
                        format!(
                            "trait `{}` is implemented more than once for `{receiver}`",
                            declaration.name
                        ),
                    )
                    .with_label(previous, "previous implementation is here"),
                );
            }
            let substitutions = [("Self".to_owned(), receiver.clone())]
                .into_iter()
                .collect();
            let mut methods = HashSet::new();
            for method in &implementation.methods {
                if !methods.insert(method.name.clone()) {
                    self.error(
                        method.span,
                        format!("method `{}` is implemented more than once", method.name),
                    );
                }
                let Some(required) = declaration.methods.iter().find(|m| m.name == method.name)
                else {
                    self.error(
                        method.span,
                        format!(
                            "trait `{}` has no method `{}`",
                            declaration.name, method.name
                        ),
                    );
                    continue;
                };
                let expected_params = required
                    .params
                    .iter()
                    .map(|p| {
                        canonical_type(&substitute_type(&p.ty, &substitutions), self.instances())
                    })
                    .collect::<Vec<_>>();
                let actual_params = method
                    .params
                    .iter()
                    .map(|p| {
                        canonical_type(&substitute_type(&p.ty, &substitutions), self.instances())
                    })
                    .collect::<Vec<_>>();
                let expected_result = canonical_type(
                    &substitute_type(&required.return_type, &substitutions),
                    self.instances(),
                );
                let actual_result = canonical_type(
                    &substitute_type(&method.return_type, &substitutions),
                    self.instances(),
                );
                if expected_params != actual_params || expected_result != actual_result {
                    self.diagnostics.push(
                        Diagnostic::error(
                            codes::NAME_OR_TYPE,
                            self.file,
                            method.span,
                            format!(
                                "implementation of `{}:{}` does not match the required signature",
                                declaration.name, method.name
                            ),
                        )
                        .with_label(required.span, "required method declared here"),
                    );
                }
                let mut function = method.clone();
                function.name = implementation_name(implementation, index, &method.name);
                for parameter in &mut function.params {
                    parameter.ty = substitute_type(&parameter.ty, &substitutions);
                }
                function.return_type = substitute_type(&function.return_type, &substitutions);
                substitute_expr(&mut function.body, &substitutions);
                self.trait_dispatch.insert(
                    (
                        format!("{}:{}", declaration.name, method.name),
                        receiver.clone(),
                    ),
                    function.name.clone(),
                );
                implementations.push(function);
            }
            for required in &declaration.methods {
                if !methods.contains(&required.name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            codes::NAME_OR_TYPE,
                            self.file,
                            implementation.span,
                            format!(
                                "implementation of `{}` is missing method `{}`",
                                declaration.name, required.name
                            ),
                        )
                        .with_label(required.span, "required method declared here"),
                    );
                }
            }
        }
        implementations
    }

    pub(super) fn check_bounds(
        &mut self,
        signature: &Signature,
        substitutions: &HashMap<String, Type>,
        span: Span,
    ) -> bool {
        let mut satisfied = true;
        for bound in &signature.bounds {
            let Some(ty) = substitutions.get(&bound.parameter) else {
                satisfied = false;
                continue;
            };
            let ty = canonical_type(ty, self.instances());
            let declared = match &ty {
                Type::Named(parameter) if self.active_type_params.contains(parameter) => self
                    .active_bounds
                    .contains(&(parameter.clone(), bound.trait_name.clone())),
                _ => false,
            };
            let proven = if self.clone_protocol && bound.trait_name == clone_capability::CLONE_TRAIT
            {
                self.structural_clone(&ty)
            } else if contains_parameter(&ty, &self.active_type_params) {
                declared
            } else {
                self.trait_impls
                    .contains_key(&(bound.trait_name.clone(), ty.clone()))
            };
            if !proven {
                satisfied = false;
                let mut diagnostic = Diagnostic::error(
                    codes::GENERIC,
                    self.file,
                    span,
                    format!("type `{ty}` does not satisfy trait `{}`", bound.trait_name),
                )
                .with_label(bound.span, "required capability declared here");
                if contains_parameter(&ty, &self.active_type_params) {
                    diagnostic = diagnostic.with_help("declare the required trait bound on the generic parameter; concrete callers cannot supply an undeclared capability");
                }
                self.diagnostics.push(diagnostic);
            }
        }
        satisfied
    }
}

fn implementation_name(implementation: &ImplDecl, index: usize, method: &str) -> String {
    if implementation.module.is_empty() {
        format!("@impl{index}_{method}")
    } else {
        format!("{}:@impl{index}_{method}", implementation.module)
    }
}

pub(super) fn selected_method<'a>(
    name: &str,
    arguments: &[Type],
    dispatch: &'a HashMap<(String, Type), String>,
    instances: Instances<'_>,
) -> Option<&'a str> {
    let [receiver] = arguments else { return None };
    dispatch
        .get(&(name.to_owned(), canonical_type(receiver, instances)))
        .map(String::as_str)
}

pub(super) fn canonical_type(ty: &Type, instances: Instances<'_>) -> Type {
    if let Type::Named(name) = ty {
        if let Some((name, args)) = instances.application_of(name) {
            return canonical_type(
                &Type::Apply {
                    name: name.clone(),
                    args: args.clone(),
                },
                instances,
            );
        }
    }
    match ty {
        Type::List(inner) => Type::List(Box::new(canonical_type(inner, instances))),
        Type::Array { element, length } => Type::Array {
            element: Box::new(canonical_type(element, instances)),
            length: *length,
        },
        Type::Slice(inner) => Type::Slice(Box::new(canonical_type(inner, instances))),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(canonical_type(inner, instances)),
        },
        Type::Ptr(inner) => Type::Ptr(Box::new(canonical_type(inner, instances))),
        Type::Apply { name, args } => Type::Apply {
            name: name.clone(),
            args: args
                .iter()
                .map(|ty| canonical_type(ty, instances))
                .collect(),
        },
        Type::Fn { params, result } => Type::Fn {
            params: params
                .iter()
                .map(|ty| canonical_type(ty, instances))
                .collect(),
            result: Box::new(canonical_type(result, instances)),
        },
        _ => ty.clone(),
    }
}

fn substitute_self_path(path: &mut String, substitutions: &HashMap<String, Type>) {
    let suffix = if path == "Self" {
        ""
    } else if let Some(suffix) = path.strip_prefix("Self:") {
        suffix
    } else {
        return;
    };
    if let Some(Type::Named(name) | Type::Apply { name, .. }) = substitutions.get("Self") {
        *path = if suffix.is_empty() {
            name.clone()
        } else {
            format!("{name}:{suffix}")
        };
    }
}

fn substitute_pattern(pattern: &mut Pattern, substitutions: &HashMap<String, Type>) {
    match &mut pattern.kind {
        PatternKind::Struct { path, fields } => {
            substitute_self_path(path, substitutions);
            for field in fields {
                substitute_pattern(&mut field.pattern, substitutions);
            }
        }
        PatternKind::Enum { path, fields } => {
            substitute_self_path(path, substitutions);
            for field in fields {
                substitute_pattern(field, substitutions);
            }
        }
        _ => {}
    }
}

fn substitute_expr(expr: &mut Expr, substitutions: &HashMap<String, Type>) {
    match &mut expr.kind {
        ExprKind::Let { ty, value, .. } => {
            if let Some(ty) = ty {
                *ty = substitute_type(ty, substitutions);
            }
            substitute_expr(value, substitutions);
        }
        ExprKind::Set { value, .. }
        | ExprKind::Update { value, .. }
        | ExprKind::Defer(value)
        | ExprKind::Borrow { value, .. }
        | ExprKind::Try(value)
        | ExprKind::Return(value)
        | ExprKind::Break(Some(value)) => substitute_expr(value, substitutions),
        ExprKind::Do(items)
        | ExprKind::Unsafe(items)
        | ExprKind::Logical {
            operands: items, ..
        }
        | ExprKind::Compose {
            operands: items, ..
        } => items
            .iter_mut()
            .for_each(|item| substitute_expr(item, substitutions)),
        ExprKind::Convert { target, value } => {
            *target = substitute_type(target, substitutions);
            substitute_expr(value, substitutions);
        }
        ExprKind::If {
            condition,
            then_expr,
            else_expr,
        } => {
            substitute_expr(condition, substitutions);
            substitute_expr(then_expr, substitutions);
            substitute_expr(else_expr, substitutions);
        }
        ExprKind::Loop { body } => substitute_expr(body, substitutions),
        ExprKind::While { condition, body } => {
            substitute_expr(condition, substitutions);
            substitute_expr(body, substitutions);
        }
        ExprKind::Match { value, arms } => {
            substitute_expr(value, substitutions);
            for arm in arms {
                substitute_pattern(&mut arm.pattern, substitutions);
                if let Some(guard) = &mut arm.guard {
                    substitute_expr(guard, substitutions);
                }
                substitute_expr(&mut arm.body, substitutions);
            }
        }
        ExprKind::Call { callee, args } => {
            substitute_self_path(callee, substitutions);
            args.iter_mut()
                .for_each(|arg| substitute_expr(arg, substitutions));
        }
        ExprKind::Var { name, resolved } if name.starts_with("Self:") => {
            if let Some(resolved) = resolved {
                substitute_self_path(resolved, substitutions);
            } else {
                substitute_self_path(name, substitutions);
            }
        }
        ExprKind::Lambda {
            params,
            result,
            body,
            ..
        } => {
            for parameter in params {
                parameter.ty = substitute_type(&parameter.ty, substitutions);
            }
            *result = substitute_type(result, substitutions);
            substitute_expr(body, substitutions);
        }
        _ => {}
    }
}
