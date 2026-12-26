use super::*;

impl Analyzer<'_> {
    pub(super) fn format_expr(&mut self, expr: &Expr, parts: &[Vec<u8>], args: &[Expr]) -> TExpr {
        let library = self.format_library(expr.span);
        let Some((builder_type, write)) = library else {
            return self.typed(expr, Type::String, TExprKind::String(Vec::new()));
        };
        let mut arguments = Vec::new();
        let mut referents = Vec::new();
        let mut valid = true;
        for argument in args {
            let before = self.diagnostics.len();
            let place = match &argument.kind {
                ExprKind::Var { name, .. } => self
                    .env
                    .lookup_id(name)
                    .and_then(|id| self.env.bindings.get(&id))
                    .is_some_and(|binding| !matches!(binding.ty, Type::Ref { .. })),
                _ => false,
            };
            let mut value = if place {
                self.borrow(argument, false, argument)
            } else {
                let value = self.expr(argument, None);
                if matches!(value.ty, Type::Ref { .. }) {
                    value
                } else {
                    self.borrow_typed_temporary(argument, false, argument.span, value)
                }
            };
            self.propagate_temporary_owners(&mut value);
            self.propagate_borrow_origins(&mut value);
            self.retain_call_argument(&value, false, argument.span);
            if self.diagnostics.len() != before {
                valid = false;
                arguments.push(value);
                continue;
            }
            let Type::Ref { inner, .. } = &value.ty else {
                continue;
            };
            let referent = inner.as_ref().clone();
            valid &= self.check_bounds(
                &write,
                &[(write.type_params[0].clone(), referent.clone())]
                    .into_iter()
                    .collect(),
                argument.span,
            );
            referents.push(referent);
            arguments.push(value);
        }
        if !valid {
            for argument in &arguments {
                if let Some((origin, true)) = self.reference_loan(argument) {
                    self.env.discharge_loan(origin);
                }
            }
            return self.typed(expr, Type::String, TExprKind::String(Vec::new()));
        }
        // A direct helper call inherits ordinary call evaluation and temporary
        // cleanup. Its body cannot run before the last argument is evaluated.
        let name = loop {
            let prefix = if self.current_module.is_empty() {
                "main".to_owned()
            } else {
                format!("{}:__format", self.current_module)
            };
            let name = format!("{prefix}$format${}", self.next_format);
            self.next_format += 1;
            if !self.signatures.contains_key(&name) {
                break name;
            }
        };
        let mut type_params = self.active_type_params.iter().cloned().collect::<Vec<_>>();
        type_params.sort();
        let type_args = type_params.iter().cloned().map(Type::Named).collect();
        let params = referents
            .iter()
            .zip(args)
            .enumerate()
            .map(|(index, (ty, arg))| TypedParam {
                id: self.fresh_id(),
                name: format!("argument{index}"),
                ty: shared(ty.clone()),
                span: arg.span,
            })
            .collect::<Vec<_>>();
        let builder = self.fresh_id();
        let mut body = vec![self.typed(
            expr,
            Type::Unit,
            TExprKind::Let {
                id: builder,
                name: "builder".into(),
                mutable: true,
                value: Box::new(self.typed(
                    expr,
                    builder_type.clone(),
                    TExprKind::Call {
                        callee: "core:builder:new".into(),
                        args: Vec::new(),
                    },
                )),
            },
        )];
        for (index, part) in parts.iter().enumerate() {
            if !part.is_empty() {
                let owner = self.fresh_temporary_owner();
                let mut text = self.typed(
                    expr,
                    shared(Type::String),
                    TExprKind::BorrowTemporary {
                        value: Box::new(self.typed(
                            expr,
                            Type::String,
                            TExprKind::String(part.clone()),
                        )),
                        owner,
                    },
                );
                text.temporary_owners.push(owner);
                body.push(self.typed(
                    expr,
                    Type::Unit,
                    TExprKind::Call {
                        callee: "core:builder:write-str".into(),
                        args: vec![self.format_builder(expr, builder, &builder_type), text],
                    },
                ));
            }
            if let Some(parameter) = params.get(index) {
                body.push(self.typed(
                    expr,
                    Type::Unit,
                    TExprKind::GenericCall {
                        callee: "core:fmt:write".into(),
                        type_args: vec![referents[index].clone()],
                        args: vec![
                            self.format_builder(expr, builder, &builder_type),
                            self.typed(expr, parameter.ty.clone(), TExprKind::Var(parameter.id)),
                        ],
                    },
                ));
            }
        }
        body.push(self.typed(
            expr,
            Type::String,
            TExprKind::Call {
                callee: "core:builder:build".into(),
                args: vec![self.typed(expr, builder_type, TExprKind::Var(builder))],
            },
        ));
        self.signatures.insert(
            name.clone(),
            Signature {
                type_params: type_params.clone(),
                bounds: Vec::new(),
                params: params.iter().map(|param| param.ty.clone()).collect(),
                result: Type::String,
                is_extern: false,
                deprecated: None,
            },
        );
        self.format_functions.push(TypedFunction {
            generated: true,
            name: name.clone(),
            inline: false,
            type_params: type_params.clone(),
            params,
            return_type: Type::String,
            body: self.typed(expr, Type::String, TExprKind::Do(body)),
            span: expr.span,
        });
        let kind = if type_params.is_empty() {
            TExprKind::Call {
                callee: name,
                args: arguments,
            }
        } else {
            TExprKind::GenericCall {
                callee: name,
                type_args,
                args: arguments,
            }
        };
        self.typed(expr, Type::String, kind)
    }

    fn format_builder(&self, expr: &Expr, id: BindingId, ty: &Type) -> TExpr {
        self.typed(
            expr,
            Type::Ref {
                mutable: true,
                inner: Box::new(ty.clone()),
            },
            TExprKind::Borrow { id, mutable: true },
        )
    }

    fn format_library(&mut self, span: Span) -> Option<(Type, Signature)> {
        let signatures = [
            "core:builder:new",
            "core:builder:build",
            "core:builder:write-str",
            "core:fmt:write",
        ]
        .iter()
        .map(|name| self.signatures.get(*name).cloned())
        .collect::<Option<Vec<_>>>();
        if let Some(signatures) = signatures {
            let [new, build, append, write] = signatures.as_slice() else {
                unreachable!()
            };
            if let [parameter] = write.type_params.as_slice() {
                let builder = &new.result;
                let output = Type::Ref {
                    mutable: true,
                    inner: Box::new(builder.clone()),
                };
                if new.params.is_empty()
                    && new.type_params.is_empty()
                    && build.type_params.is_empty()
                    && build.params == [builder.clone()]
                    && build.result == Type::String
                    && append.type_params.is_empty()
                    && append.params == [output.clone(), shared(Type::String)]
                    && append.result == Type::Unit
                    && write.params == [output, shared(Type::Named(parameter.clone()))]
                    && write.result == Type::Unit
                    && write.bounds.len() == 1
                    && write.bounds.iter().any(|bound| {
                        bound.parameter == *parameter && bound.trait_name == "core:fmt:Display"
                    })
                {
                    return Some((builder.clone(), write.clone()));
                }
            }
        }
        self.error_with_code(
            codes::STANDARD_LIBRARY,
            span,
            "`format` requires the `core:fmt` and `core:builder` formatting library contract",
        );
        None
    }
}

fn shared(ty: Type) -> Type {
    Type::Ref {
        mutable: false,
        inner: Box::new(ty),
    }
}
