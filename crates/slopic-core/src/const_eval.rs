//! Required constant evaluation. Arithmetic is shared with release folding;
//! unlike an optimizer, this phase must explain a trap rather than leave it.

use crate::ast::{ExprKind, Program, Type};
use crate::diagnostic::Span;
use crate::mir::BinaryOp;
use crate::opt::{fold_binary, Constant};
use crate::sema::{is_operator, BindingId, TExpr, TExprKind, TypedFunction};
use std::collections::HashMap;

const MAX_DEPTH: usize = 128;
pub(crate) const MAX_STEPS: usize = 1_000_000;
const MAX_CALLS: usize = 64;

pub(crate) struct Failure {
    pub span: Span,
    pub message: String,
    pub trace: Vec<(Span, String)>,
}

fn failure(span: Span, message: impl Into<String>) -> Failure {
    Failure {
        span,
        message: message.into(),
        trace: Vec::new(),
    }
}

/// Resolve syntactic dependencies, including untaken branches. The explicit
/// stack also makes a long chain of constant declarations independent of the
/// compiler thread's call stack.
pub(crate) fn order(program: &Program) -> Result<Vec<usize>, Failure> {
    let names = program
        .consts
        .iter()
        .enumerate()
        .map(|(index, item)| (item.name.as_str(), index))
        .collect::<HashMap<_, _>>();
    let mut edges = Vec::new();
    let mut budget = MAX_STEPS;
    for constant in &program.consts {
        let mut dependencies = Vec::new();
        let mut pending = vec![(&constant.value, 0)];
        while let Some((expr, depth)) = pending.pop() {
            if depth >= MAX_DEPTH || budget == 0 {
                return Err(failure(
                    expr.span,
                    "constant expression exceeds the evaluation limit",
                ));
            }
            budget -= 1;
            match &expr.kind {
                ExprKind::Unit | ExprKind::Bool(_) | ExprKind::Int(_) => {}
                ExprKind::Float(_) | ExprKind::String(_) if depth == 0 => {}
                ExprKind::Var { name, resolved } => {
                    let target = names.get(resolved.as_deref().unwrap_or(name));
                    if let Some(target) = target {
                        dependencies.push((*target, expr.span));
                    } else {
                        return Err(failure(expr.span, format!("`{name}` is not a constant")));
                    }
                }
                ExprKind::Call { callee, args } if is_operator(callee) => {
                    pending.extend(args.iter().rev().map(|arg| (arg, depth + 1)));
                }
                ExprKind::Convert { target, value } if target.is_integer() => {
                    pending.push((value, depth + 1));
                }
                ExprKind::If {
                    condition,
                    then_expr,
                    else_expr,
                } => {
                    pending.push((else_expr, depth + 1));
                    pending.push((then_expr, depth + 1));
                    pending.push((condition, depth + 1));
                }
                ExprKind::Logical { operands, .. } => {
                    // Sema turns an n-ary boolean form into n nested Ifs.
                    if depth + operands.len() >= MAX_DEPTH {
                        return Err(failure(
                            expr.span,
                            "constant expression exceeds the evaluation limit",
                        ));
                    }
                    pending.extend(
                        operands
                            .iter()
                            .rev()
                            .map(|arg| (arg, depth + operands.len())),
                    );
                }
                _ => {
                    return Err(failure(
                        expr.span,
                        "this expression is not supported in a `const` initializer",
                    ))
                }
            }
        }
        edges.push(dependencies);
    }
    let mut states = vec![0; edges.len()];
    let mut ordered = Vec::new();
    for root in 0..edges.len() {
        if states[root] != 0 {
            continue;
        }
        states[root] = 1;
        let mut stack = vec![(root, 0)];
        while let Some((node, next)) = stack.last_mut() {
            if *next == edges[*node].len() {
                let node = *node;
                states[node] = 2;
                ordered.push(node);
                stack.pop();
                continue;
            }
            let (dependency, span) = edges[*node][*next];
            *next += 1;
            match states[dependency] {
                0 => {
                    states[dependency] = 1;
                    stack.push((dependency, 0));
                }
                1 => {
                    return Err(failure(
                        span,
                        format!(
                            "constant dependency cycle reaches `{}`",
                            program.consts[dependency].name
                        ),
                    ))
                }
                _ => {}
            }
        }
    }
    Ok(ordered)
}

/// Reject unsupported values even in branches that evaluation will not visit.
pub(crate) fn validate(
    expr: &TExpr,
    functions: &HashMap<String, TypedFunction>,
    scalar_only: bool,
) -> Result<(), Failure> {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if scalar_only && !scalar_type(&expr.ty) {
            return Err(failure(
                expr.span,
                "only integer, bool and unit values are supported in a `comptime` function",
            ));
        }
        match &expr.kind {
            TExprKind::Unit
            | TExprKind::Bool(_)
            | TExprKind::Int(_)
            | TExprKind::Float(_)
            | TExprKind::String(_) => {}
            TExprKind::Const { value, .. } => pending.push(value),
            TExprKind::Var(_) if scalar_only => {}
            TExprKind::Let {
                mutable: false,
                value,
                ..
            } if scalar_only => pending.push(value),
            TExprKind::Do(expressions) if scalar_only => pending.extend(expressions),
            TExprKind::Call { callee, args } if functions.contains_key(callee) => {
                pending.extend(args)
            }
            TExprKind::Convert { value } if expr.ty.is_integer() && value.ty.is_integer() => {
                pending.push(value)
            }
            TExprKind::If {
                condition,
                then_expr,
                else_expr,
            } if expr.ty.is_integer()
                || expr.ty == Type::Bool
                || (scalar_only && expr.ty == Type::Unit) =>
            {
                pending.extend([condition.as_ref(), then_expr.as_ref(), else_expr.as_ref()]);
            }
            TExprKind::Call { callee, args }
                if is_operator(callee)
                    && args
                        .iter()
                        .all(|arg| arg.ty.is_integer() || arg.ty == Type::Bool) =>
            {
                pending.extend(args)
            }
            _ => {
                return Err(failure(
                    expr.span,
                    "only integer and boolean computation is supported in a `const` initializer",
                ))
            }
        }
    }
    Ok(())
}

pub(crate) fn evaluate(
    expr: &TExpr,
    functions: &HashMap<String, TypedFunction>,
    budget: &mut usize,
) -> Result<TExpr, Failure> {
    Evaluator { functions, budget }.expression(expr, &mut HashMap::new(), 0, 0)
}

struct Evaluator<'a> {
    functions: &'a HashMap<String, TypedFunction>,
    budget: &'a mut usize,
}

impl Evaluator<'_> {
    fn expression(
        &mut self,
        expr: &TExpr,
        locals: &mut HashMap<BindingId, TExpr>,
        depth: usize,
        calls: usize,
    ) -> Result<TExpr, Failure> {
        if depth >= MAX_DEPTH || *self.budget == 0 {
            return Err(failure(
                expr.span,
                "constant expression exceeds the evaluation limit",
            ));
        }
        *self.budget -= 1;
        let kind = match &expr.kind {
            TExprKind::Unit
            | TExprKind::Bool(_)
            | TExprKind::Int(_)
            | TExprKind::Float(_)
            | TExprKind::String(_) => expr.kind.clone(),
            TExprKind::Var(id) => locals.get(id).expect("typed scalar local").kind.clone(),
            TExprKind::Let { id, value, .. } => {
                let value = self.expression(value, locals, depth + 1, calls)?;
                locals.insert(*id, value);
                TExprKind::Unit
            }
            TExprKind::Do(expressions) => {
                let mut last = TExprKind::Unit;
                for value in expressions {
                    last = self.expression(value, locals, depth + 1, calls)?.kind;
                }
                last
            }
            TExprKind::Call { callee, args } if !is_operator(callee) => {
                if calls >= MAX_CALLS {
                    return Err(failure(
                        expr.span,
                        "constant function call exceeds the evaluation limit",
                    ));
                }
                let functions = self.functions;
                let function = functions.get(callee).expect("validated annotated callee");
                let mut parameters = HashMap::new();
                for (parameter, arg) in function.params.iter().zip(args) {
                    parameters.insert(
                        parameter.id,
                        self.expression(arg, locals, depth + 1, calls)?,
                    );
                }
                self.expression(&function.body, &mut parameters, depth + 1, calls + 1)
                    .map_err(|mut error| {
                        error
                            .trace
                            .push((expr.span, format!("while evaluating `{callee}`")));
                        error
                    })?
                    .kind
            }
            TExprKind::Const { value, .. } => {
                self.expression(value, locals, depth + 1, calls)?.kind
            }
            TExprKind::Convert { value } => {
                let value = self.expression(value, locals, depth + 1, calls)?;
                let TExprKind::Int(word) = value.kind else {
                    unreachable!("validated integer conversion")
                };
                TExprKind::Int(
                    expr.ty
                        .int_kind()
                        .expect("validated integer target")
                        .canonicalize(word),
                )
            }
            TExprKind::If {
                condition,
                then_expr,
                else_expr,
            } => {
                let condition = self.expression(condition, locals, depth + 1, calls)?;
                let TExprKind::Bool(value) = condition.kind else {
                    unreachable!("typed condition")
                };
                self.expression(
                    if value { then_expr } else { else_expr },
                    locals,
                    depth + 1,
                    calls,
                )?
                .kind
            }
            TExprKind::Call { callee, args } => {
                let left = self.expression(&args[0], locals, depth + 1, calls)?;
                let op = match callee.as_str() {
                    "+" => BinaryOp::Add,
                    "-" => BinaryOp::Sub,
                    "*" => BinaryOp::Mul,
                    "/" => BinaryOp::Div,
                    "%" => BinaryOp::Rem,
                    "<" => BinaryOp::Less,
                    ">" => BinaryOp::Greater,
                    "<=" => BinaryOp::LessEqual,
                    ">=" => BinaryOp::GreaterEqual,
                    "=" | "not" => BinaryOp::Equal,
                    "!=" => BinaryOp::NotEqual,
                    "bit-and" => BinaryOp::BitAnd,
                    "bit-or" => BinaryOp::BitOr,
                    "bit-xor" | "bit-not" => BinaryOp::BitXor,
                    "shl" => BinaryOp::Shl,
                    "shr" => BinaryOp::Shr,
                    _ => unreachable!("validated operator"),
                };
                let (lhs, rhs) = if args.len() == 2 {
                    (
                        scalar(&left),
                        scalar(&self.expression(&args[1], locals, depth + 1, calls)?),
                    )
                } else {
                    match callee.as_str() {
                        "-" => (Constant::Int(0), scalar(&left)),
                        "not" => (scalar(&left), Constant::Bool(false)),
                        "bit-not" => (
                            scalar(&left),
                            Constant::Int(left.ty.int_kind().unwrap().canonicalize(-1)),
                        ),
                        _ => unreachable!("typed unary operator"),
                    }
                };
                let result = fold_binary(op, &left.ty, lhs, rhs).ok_or_else(|| {
                    let reason = if op.shifts() {
                        "invalid shift count"
                    } else if matches!(op, BinaryOp::Div | BinaryOp::Rem) && rhs == Constant::Int(0)
                    {
                        "division by zero"
                    } else {
                        "integer overflow"
                    };
                    failure(
                        expr.span,
                        format!("{reason} in constant operator `{callee}`"),
                    )
                })?;
                match result {
                    Constant::Int(value) => TExprKind::Int(value),
                    Constant::Bool(value) => TExprKind::Bool(value),
                    Constant::Float(_) => unreachable!("validated integer/bool operands"),
                }
            }
            _ => unreachable!("validated constant expression"),
        };
        Ok(TExpr {
            kind,
            ty: expr.ty.clone(),
            span: expr.span,
            temporary_owners: Vec::new(),
            borrow_origins: Vec::new(),
        })
    }
}

fn scalar(expr: &TExpr) -> Constant {
    match expr.kind {
        TExprKind::Int(value) => Constant::Int(value),
        TExprKind::Bool(value) => Constant::Bool(value),
        _ => unreachable!("validated scalar operand"),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Item {
    Constant(usize),
    Function(usize),
}

pub(crate) fn annotated(function: &crate::ast::Function) -> bool {
    function.annotations.iter().any(|a| a.name == "comptime")
}

/// Functions and constants share a graph: a function may read a constant that
/// calls another function, but no syntactic cycle may depend on evaluation.
pub(crate) fn plan(program: &Program) -> Result<Vec<Item>, Failure> {
    use std::collections::HashSet;
    if !program.functions.iter().any(annotated) {
        return order(program).map(|indices| indices.into_iter().map(Item::Constant).collect());
    }
    let mut items = (0..program.consts.len())
        .map(Item::Constant)
        .collect::<Vec<_>>();
    items.extend(
        program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| annotated(f))
            .map(|(i, _)| Item::Function(i)),
    );
    let mut constants = HashMap::new();
    let mut functions = HashMap::new();
    for (node, item) in items.iter().enumerate() {
        match *item {
            Item::Constant(i) => {
                constants.insert(program.consts[i].name.as_str(), node);
            }
            Item::Function(i) => {
                let f = &program.functions[i];
                if !f.type_params.is_empty()
                    || !scalar_type(&f.return_type)
                    || f.params.iter().any(|p| !scalar_type(&p.ty))
                {
                    return Err(failure(
                        f.span,
                        "`comptime` functions require non-generic integer, bool or unit signatures",
                    ));
                }
                functions.insert(f.name.as_str(), node);
            }
        }
    }
    enum Task<'a> {
        Expr(&'a crate::ast::Expr, usize),
        Scoped(&'a crate::ast::Expr, usize),
        Bind(&'a str),
        Leave,
    }
    let mut edges = Vec::new();
    let mut budget = MAX_STEPS;
    for item in &items {
        let (expr, pure, parameters) = match *item {
            Item::Constant(i) => (&program.consts[i].value, false, Vec::new()),
            Item::Function(i) => (
                &program.functions[i].body,
                true,
                program.functions[i]
                    .params
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect(),
            ),
        };
        let mut scopes = vec![parameters.into_iter().collect::<HashSet<_>>()];
        let mut tasks = vec![Task::Expr(expr, 0)];
        let mut dependencies = Vec::new();
        while let Some(task) = tasks.pop() {
            let (expr, depth) = match task {
                Task::Bind(name) => {
                    scopes.last_mut().unwrap().insert(name);
                    continue;
                }
                Task::Leave => {
                    scopes.pop();
                    continue;
                }
                Task::Scoped(expr, depth) => {
                    scopes.push(HashSet::new());
                    tasks.push(Task::Leave);
                    tasks.push(Task::Expr(expr, depth));
                    continue;
                }
                Task::Expr(expr, depth) => (expr, depth),
            };
            if depth >= MAX_DEPTH || budget == 0 {
                return Err(failure(
                    expr.span,
                    "constant expression exceeds the evaluation limit",
                ));
            }
            budget -= 1;
            match &expr.kind {
                ExprKind::Unit | ExprKind::Int(_) | ExprKind::Bool(_) => {}
                ExprKind::Float(_) | ExprKind::String(_) if !pure && depth == 0 => {}
                ExprKind::Var { name, resolved } => {
                    if scopes
                        .iter()
                        .rev()
                        .any(|scope| scope.contains(name.as_str()))
                    {
                        continue;
                    }
                    if let Some(&node) = constants.get(resolved.as_deref().unwrap_or(name)) {
                        dependencies.push((node, expr.span));
                    } else {
                        return Err(failure(expr.span, format!("`{name}` is not a constant")));
                    }
                }
                ExprKind::Call { callee, args } => {
                    if !is_operator(callee) {
                        if let Some(&node) = functions.get(callee.as_str()) {
                            dependencies.push((node, expr.span));
                        } else {
                            return Err(failure(
                                expr.span,
                                if pure {
                                    "only direct calls to `comptime` functions are supported"
                                } else {
                                    "this expression is not supported in a `const` initializer"
                                },
                            ));
                        }
                    }
                    tasks.extend(args.iter().rev().map(|arg| Task::Expr(arg, depth + 1)));
                }
                ExprKind::Convert { target, value } if target.is_integer() => {
                    tasks.push(Task::Expr(value, depth + 1))
                }
                ExprKind::If {
                    condition,
                    then_expr,
                    else_expr,
                } => {
                    tasks.push(Task::Scoped(else_expr, depth + 1));
                    tasks.push(Task::Scoped(then_expr, depth + 1));
                    tasks.push(Task::Expr(condition, depth + 1));
                }
                ExprKind::Logical { operands, .. } => {
                    if depth + operands.len() >= MAX_DEPTH {
                        return Err(failure(
                            expr.span,
                            "constant expression exceeds the evaluation limit",
                        ));
                    }
                    tasks.extend(
                        operands
                            .iter()
                            .rev()
                            .map(|arg| Task::Expr(arg, depth + operands.len())),
                    );
                }
                ExprKind::Do(expressions) if pure => {
                    scopes.push(HashSet::new());
                    tasks.push(Task::Leave);
                    tasks.extend(
                        expressions
                            .iter()
                            .rev()
                            .map(|expr| Task::Expr(expr, depth + 1)),
                    );
                }
                ExprKind::Let {
                    name,
                    mutable: false,
                    value,
                    ..
                } if pure => {
                    tasks.push(Task::Bind(name));
                    tasks.push(Task::Expr(value, depth + 1));
                }
                _ => {
                    return Err(failure(
                        expr.span,
                        if pure {
                            "this expression is not supported in a `comptime` function"
                        } else {
                            "this expression is not supported in a `const` initializer"
                        },
                    ))
                }
            }
        }
        edges.push(dependencies);
    }
    let mut states = vec![0; items.len()];
    let mut ordered = Vec::new();
    for root in 0..items.len() {
        if states[root] != 0 {
            continue;
        }
        states[root] = 1;
        let mut stack = vec![(root, 0)];
        while let Some((node, next)) = stack.last_mut() {
            if *next == edges[*node].len() {
                states[*node] = 2;
                ordered.push(items[*node]);
                stack.pop();
                continue;
            }
            let (dependency, span) = edges[*node][*next];
            *next += 1;
            match states[dependency] {
                0 => {
                    states[dependency] = 1;
                    stack.push((dependency, 0));
                }
                1 => {
                    let name = match items[dependency] {
                        Item::Constant(i) => &program.consts[i].name,
                        Item::Function(i) => &program.functions[i].name,
                    };
                    return Err(failure(
                        span,
                        format!("constant/function dependency cycle reaches `{name}`"),
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(ordered)
}

fn scalar_type(ty: &Type) -> bool {
    ty.is_integer() || matches!(ty, Type::Bool | Type::Unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_limit_survives_removal_of_implicit_blocks() {
        let mut source = "(fn main () -> i32 0)".to_owned();
        for i in 0..75 {
            source.push_str(&format!("(fn (comptime) g{i} () -> i64 (g{}))", i + 1));
        }
        source.push_str("(fn (comptime) g75 () -> i64 42)");
        let typed =
            crate::compile_to_hir("calls.slp", &source, &crate::CompileOptions::default()).unwrap();
        let functions = typed
            .functions
            .into_iter()
            .map(|mut f| {
                // Expression depth can otherwise fire before the independent call
                // bound: an implicit block is not essential to either semantics.
                if let TExprKind::Do(expressions) = &mut f.body.kind {
                    assert_eq!(expressions.len(), 1);
                    f.body = expressions.remove(0);
                }
                (f.name.clone(), f)
            })
            .collect();
        let expr = TExpr {
            kind: TExprKind::Call {
                callee: "g0".into(),
                args: Vec::new(),
            },
            ty: Type::I64,
            span: Span::default(),
            temporary_owners: Vec::new(),
            borrow_origins: Vec::new(),
        };
        let mut budget = MAX_STEPS;
        let Err(error) = evaluate(&expr, &functions, &mut budget) else {
            panic!("call limit must fail");
        };
        assert!(error.message.contains("function call exceeds"));
        assert_eq!(error.trace.len(), MAX_CALLS);
    }
}
