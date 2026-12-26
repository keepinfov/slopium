use super::*;

/// The owned storage a reference or slice may still read. Projections keep
/// independently borrowed fields independent; an unknown element aliases every
/// element at that depth. This metadata never reaches the runtime ABI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BorrowOrigin {
    root: BindingId,
    projection: Vec<usize>,
    definition: Span,
}

impl BorrowOrigin {
    pub(super) fn root(root: BindingId, definition: Span) -> Self {
        Self {
            root,
            projection: Vec::new(),
            definition,
        }
    }

    pub(super) fn field(root: BindingId, definition: Span, index: usize) -> Self {
        Self {
            root,
            definition,
            projection: vec![index],
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && self
                .projection
                .iter()
                .zip(&other.projection)
                .all(|(left, right)| left == right || *left == usize::MAX || *right == usize::MAX)
    }
}

#[derive(Clone, Debug)]
pub(super) struct ArgumentLoan {
    origin: BorrowOrigin,
    exclusive: bool,
    span: Span,
}

pub(super) fn extend_origins(target: &mut Vec<BorrowOrigin>, origins: &[BorrowOrigin]) {
    for origin in origins {
        if !target.contains(origin) {
            target.push(origin.clone());
        }
    }
}

fn borrowed(ty: &Type) -> bool {
    matches!(ty, Type::Ref { .. } | Type::Slice(_))
}

impl Analyzer<'_> {
    pub(super) fn argument(&mut self, expr: &Expr, expected: Option<&Type>) -> TExpr {
        self.argument_access(expr, expected, None)
    }

    pub(super) fn argument_access(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        access: Option<bool>,
    ) -> TExpr {
        let before = self.diagnostics.len();
        let value = self.expr(expr, expected);
        if !borrowed(&value.ty) || self.diagnostics.len() != before {
            return value;
        }
        let exclusive = access.unwrap_or_else(|| {
            matches!(
                expected.unwrap_or(&value.ty),
                Type::Ref { mutable: true, .. }
            )
        });
        self.retain_call_argument(&value, exclusive, expr.span);
        value
    }

    /// Syntax that has already typed an operand uses the same receiving-call
    /// frame as an ordinary argument, without evaluating it a second time.
    pub(super) fn retain_call_argument(&mut self, value: &TExpr, exclusive: bool, span: Span) {
        if borrowed(&value.ty) && self.check_call_access(&value.borrow_origins, exclusive, span) {
            if let Some(frame) = self.call_loans.last_mut() {
                frame.extend(
                    value
                        .borrow_origins
                        .iter()
                        .cloned()
                        .map(|origin| ArgumentLoan {
                            origin,
                            exclusive,
                            span,
                        }),
                );
            }
        }
    }

    pub(super) fn check_call_access(
        &mut self,
        origins: &[BorrowOrigin],
        exclusive: bool,
        span: Span,
    ) -> bool {
        // Do not turn an earlier refusal into a cascade or change the wording
        // of a state-based diagnostic that already explains this expression.
        if !self.diagnostics.is_empty() {
            return false;
        }
        let conflict = self
            .call_loans
            .iter()
            .flatten()
            .find(|loan| {
                (exclusive || loan.exclusive)
                    && origins.iter().any(|origin| origin.overlaps(&loan.origin))
            })
            .cloned();
        let Some(conflict) = conflict else {
            return true;
        };
        self.diagnostics.push(Diagnostic::error(codes::OWNERSHIP, self.file, span,
            if exclusive { "cannot modify, move or exclusively borrow storage held by an earlier call argument" }
            else { "cannot read storage exclusively borrowed by an earlier call argument" })
            .with_label(conflict.span, "this argument keeps its borrow until the receiving call returns"));
        false
    }

    pub(super) fn binding_borrow_origins(&self, id: BindingId) -> Vec<BorrowOrigin> {
        self.env.bindings.get(&id).map_or_else(Vec::new, |binding| {
            binding
                .borrow_origins
                .clone()
                .unwrap_or_else(|| vec![BorrowOrigin::root(id, binding.definition)])
        })
    }

    pub(super) fn propagate_borrow_origins(&mut self, value: &mut TExpr) {
        if let TExprKind::Let {
            id,
            value: initializer,
            ..
        } = &value.kind
        {
            if let Some(binding) = self.env.bindings.get_mut(id) {
                binding.borrow_origins =
                    borrowed(&initializer.ty).then(|| initializer.borrow_origins.clone());
            }
        }
        if !borrowed(&value.ty) {
            return;
        }
        let mut origins = Vec::new();
        match &value.kind {
            TExprKind::Borrow { id, .. } => {
                if let Some(binding) = self.env.bindings.get(id) {
                    origins.push(BorrowOrigin::root(*id, binding.definition));
                    if matches!(binding.ty, Type::Slice(_)) {
                        if let Some(underlying) = &binding.borrow_origins {
                            extend_origins(&mut origins, underlying);
                        }
                    }
                }
            }
            TExprKind::Var(id) => origins = self.binding_borrow_origins(*id),
            TExprKind::Const { value, .. } => origins = value.borrow_origins.clone(),
            TExprKind::Do(items) => {
                origins = items
                    .last()
                    .map_or_else(Vec::new, |last| last.borrow_origins.clone())
            }
            TExprKind::If {
                then_expr,
                else_expr,
                ..
            } => {
                extend_origins(&mut origins, &then_expr.borrow_origins);
                extend_origins(&mut origins, &else_expr.borrow_origins);
            }
            TExprKind::Match { arms, .. } => {
                for arm in arms {
                    extend_origins(&mut origins, &arm.body.borrow_origins);
                }
            }
            TExprKind::Loop { .. } => origins = value.borrow_origins.clone(),
            TExprKind::Call { callee, args } => {
                if callee == "get-ref" {
                    if let Some(first) = args.first() {
                        origins = first.borrow_origins.clone();
                        for origin in &mut origins {
                            origin.projection.push(usize::MAX);
                        }
                    }
                } else {
                    for arg in args {
                        extend_origins(&mut origins, &arg.borrow_origins);
                    }
                }
            }
            TExprKind::GenericCall { args, .. } | TExprKind::CallValue { args, .. } => {
                for arg in args {
                    extend_origins(&mut origins, &arg.borrow_origins);
                }
            }
            // BorrowTemporary has no named owner to move or mutate through an
            // alias. D126/D185's separate owner tags retain that actual value.
            _ => {}
        }
        value.borrow_origins = origins;
    }

    pub(super) fn pattern_borrow_origins(&mut self, pattern: &TPattern, origins: &[BorrowOrigin]) {
        match pattern {
            TPattern::Binding(binding) => {
                if let Some(binding) = self.env.bindings.get_mut(&binding.id) {
                    binding.borrow_origins = Some(origins.to_vec());
                }
            }
            TPattern::Struct { fields, .. } | TPattern::Enum { fields, .. } => {
                for (index, field) in fields.iter().enumerate() {
                    let projected = origins
                        .iter()
                        .cloned()
                        .map(|mut origin| {
                            origin.projection.push(index);
                            origin
                        })
                        .collect::<Vec<_>>();
                    self.pattern_borrow_origins(&field.pattern, &projected);
                }
            }
            _ => {}
        }
    }

    pub(super) fn check_borrow_escape(&mut self, value: &TExpr, span: Span) {
        if !self.diagnostics.is_empty() {
            return;
        }
        if let Some(origin) = value
            .borrow_origins
            .iter()
            .find(|origin| !self.env.bindings.contains_key(&origin.root))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    codes::OWNERSHIP,
                    self.file,
                    span,
                    "a borrowed value cannot leave the scope that owns its storage",
                )
                .with_label(
                    origin.definition,
                    "this local owner ends before the receiving call",
                ),
            );
        }
    }
}
