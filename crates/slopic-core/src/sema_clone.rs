//! Structural clone evidence is derived from stored fields, not import order.
//! Nominal requirements reach a fixed point before generic bodies are checked,
//! so recursive applications and phantom parameters do not unfold forever.
use super::*;

pub(super) const CLONE_TRAIT: &str = "core:clone:Clone";
const CLONE_MEMBER: &str = "core:clone:Clone:clone";
const CLONE_HELPER: &str = "core:clone:copy-value";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CloneRequirement {
    arity: usize,
    possible: bool,
    parameters: Vec<usize>,
}

struct Shape {
    name: String,
    parameters: Vec<String>,
    fields: Vec<Type>,
}

pub(super) fn requirements(program: &Program) -> HashMap<String, CloneRequirement> {
    let shapes = program
        .structs
        .iter()
        .map(|item| Shape {
            name: item.name.clone(),
            parameters: item.type_params.clone(),
            fields: item.fields.iter().map(|field| field.ty.clone()).collect(),
        })
        .chain(program.enums.iter().map(|item| {
            Shape {
                name: item.name.clone(),
                parameters: item.type_params.clone(),
                fields: item
                    .variants
                    .iter()
                    .flat_map(|variant| variant.fields.iter().map(|field| field.ty.clone()))
                    .collect(),
            }
        }))
        .collect::<Vec<_>>();
    // Begin with no requirements. Each round can only add parameter evidence
    // or discover that a stored type is unavailable; a cycle alone owns no T.
    let mut summaries = shapes
        .iter()
        .map(|shape| {
            (
                shape.name.clone(),
                CloneRequirement {
                    arity: shape.parameters.len(),
                    possible: true,
                    parameters: Vec::new(),
                },
            )
        })
        .collect::<HashMap<_, _>>();
    loop {
        let mut next = summaries.clone();
        for shape in &shapes {
            let parameters = shape.parameters.iter().cloned().collect();
            let required = if Type::Named(shape.name.clone()).is_owned_fd() {
                None
            } else {
                shape
                    .fields
                    .iter()
                    .try_fold(HashSet::new(), |mut needed, ty| {
                        needed.extend(required_parameters(ty, &parameters, &summaries)?);
                        Some(needed)
                    })
            };
            next.insert(
                shape.name.clone(),
                CloneRequirement {
                    arity: shape.parameters.len(),
                    possible: required.is_some(),
                    parameters: shape
                        .parameters
                        .iter()
                        .enumerate()
                        .filter_map(|(index, name)| {
                            required
                                .as_ref()
                                .is_some_and(|needed| needed.contains(name))
                                .then_some(index)
                        })
                        .collect(),
                },
            );
        }
        if next == summaries {
            return next;
        }
        summaries = next;
    }
}

fn required_parameters(
    ty: &Type,
    parameters: &HashSet<String>,
    summaries: &HashMap<String, CloneRequirement>,
) -> Option<HashSet<String>> {
    match ty {
        Type::Named(name) if parameters.contains(name) => {
            Some([name.clone()].into_iter().collect())
        }
        Type::Named(name) => {
            let summary = summaries.get(name)?;
            (summary.possible && summary.arity == 0).then(HashSet::new)
        }
        Type::Apply { name, args } => {
            let summary = summaries.get(name)?;
            if !summary.possible || summary.arity != args.len() {
                return None;
            }
            summary
                .parameters
                .iter()
                .try_fold(HashSet::new(), |mut needed, index| {
                    needed.extend(required_parameters(&args[*index], parameters, summaries)?);
                    Some(needed)
                })
        }
        Type::List(inner) | Type::Array { element: inner, .. } => {
            required_parameters(inner, parameters, summaries)
        }
        // A slice copies its descriptor, not its elements; Fn copies an
        // environment whose captures were separately proven clonable.
        Type::Slice(_)
        | Type::Fn { .. }
        | Type::Ptr(_)
        | Type::Unit
        | Type::Bool
        | Type::F64
        | Type::String => Some(HashSet::new()),
        _ if ty.is_integer() => Some(HashSet::new()),
        // A borrow is not a Clone receiver type. The builtin crosses its
        // argument's borrow before asking for evidence, just as a method does.
        _ => None,
    }
}

impl Analyzer<'_> {
    pub(super) fn prepare_clone_protocol(&mut self, program: &Program) {
        let Some(declaration) = program.traits.iter().find(|item| {
            item.name == CLONE_TRAIT
                && program
                    .packages
                    .get(&item.name)
                    .is_some_and(|owner| owner == "core")
        }) else {
            return;
        };
        let shared = |ty| Type::Ref {
            mutable: false,
            inner: Box::new(ty),
        };
        let method_valid = declaration.methods.len() == 1
            && declaration.methods.iter().all(|method| {
                method.name == "clone"
                    && method.params.len() == 1
                    && method.params[0].ty == shared(Type::Named("Self".into()))
                    && method.return_type == Type::Named("Self".into())
            });
        let helper_valid = program
            .functions
            .iter()
            .find(|function| {
                function.name == CLONE_HELPER
                    && program
                        .packages
                        .get(&function.name)
                        .is_some_and(|owner| owner == "core")
            })
            .is_some_and(|helper| {
                let [parameter] = helper.type_params.as_slice() else {
                    return false;
                };
                helper.params.len() == 1
                    && helper.params[0].ty == shared(Type::Named(parameter.clone()))
                    && helper.return_type == Type::Named(parameter.clone())
                    && helper.bounds.len() == 1
                    && helper.bounds[0].parameter == *parameter
                    && helper.bounds[0].trait_name == CLONE_TRAIT
            });
        if method_valid && helper_valid {
            self.clone_protocol = true;
        } else {
            self.error_with_code(codes::STANDARD_LIBRARY, declaration.span,
                "structural Clone requires the canonical `core:clone` trait and copy helper contract");
        }
    }

    pub(super) fn structural_clone(&self, ty: &Type) -> bool {
        let ty = traits::canonical_type(ty, self.instances());
        required_parameters(&ty, &self.active_type_params, &self.clone_requirements).is_some_and(
            |needed| {
                needed.iter().all(|parameter| {
                    self.clone_protocol
                        && self
                            .active_bounds
                            .contains(&(parameter.clone(), CLONE_TRAIT.to_owned()))
                })
            },
        )
    }

    pub(super) fn require_clone(&mut self, ty: &Type, span: Span, operation: &str) {
        if !self.structural_clone(ty) {
            self.diagnostics.push(Diagnostic::error(codes::GENERIC, self.file, span,
                format!("{operation} requires structural `Clone` for `{ty}`"))
                .with_help("import `core:clone:Clone` (or its std reexport) and declare the required `(T : Clone)` bounds; concrete callers cannot provide an undeclared capability"));
        }
    }

    pub(super) fn clone_target<'a>(&self, name: &'a str) -> &'a str {
        if self.clone_protocol && name == CLONE_MEMBER {
            CLONE_HELPER
        } else {
            name
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ast, lexer, parser, reader};

    fn summary(source: &str) -> HashMap<String, CloneRequirement> {
        let tokens =
            reader::expand("clone.slp", &lexer::lex("clone.slp", source).unwrap()).unwrap();
        let forms = parser::parse("clone.slp", &tokens).unwrap();
        requirements(&ast::build_program("clone.slp", &forms).unwrap())
    }

    #[test]
    fn the_copy_helper_must_belong_to_the_canonical_core_package() {
        let source = "(trait core:clone:Clone (fn clone ((value &Self)) -> Self)) (fn core:clone:copy-value ((T : core:clone:Clone)) ((value &T)) -> T (clone value)) (fn main () -> i64 0)";
        let tokens =
            reader::expand("clone.slp", &lexer::lex("clone.slp", source).unwrap()).unwrap();
        let forms = parser::parse("clone.slp", &tokens).unwrap();
        let mut program = ast::build_program("clone.slp", &forms).unwrap();
        program.packages.insert(CLONE_TRAIT.into(), "core".into());
        program
            .packages
            .insert(CLONE_HELPER.into(), "imposter".into());
        let diagnostics = analyze("clone.slp", &program)
            .expect_err("a same-spelled helper from another package is not the protocol");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "SL0453"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn phantom_and_polymorphic_recursion_do_not_invent_requirements() {
        let summaries = summary(
            "(struct Phantom (T) ()) (enum Growing (T) End (More ((next (Growing (List T))))))",
        );
        assert!(summaries["Phantom"].possible);
        assert!(summaries["Phantom"].parameters.is_empty());
        assert!(summaries["Growing"].possible);
        assert!(summaries["Growing"].parameters.is_empty());
    }

    #[test]
    fn requirements_propagate_through_recursive_field_substitutions() {
        let summaries = summary("(enum Left (T U) End (More ((next (Right U T))))) (enum Right (A B) End (More ((next (Left B A)))) (Stored ((value A))))");
        assert_eq!(summaries["Left"].parameters, [1]);
        assert_eq!(summaries["Right"].parameters, [0]);
    }

    #[test]
    fn an_unavailable_owned_leaf_cannot_hide_behind_a_cycle() {
        let summaries = summary(
            "(enum Left End (Next ((next Right)))) (enum Right End (Next ((next Left))) (Owner ((value MissingOwner))))",
        );
        assert!(!summaries["Left"].possible);
        assert!(!summaries["Right"].possible);
    }

    #[test]
    fn function_signatures_and_slice_elements_are_not_owned_captures() {
        let summaries =
            summary("(struct Call (T) ((f (Fn (T) T)))) (struct View (T) ((view (Slice T))))");
        assert!(summaries["Call"].parameters.is_empty());
        assert!(summaries["View"].parameters.is_empty());
    }
}
