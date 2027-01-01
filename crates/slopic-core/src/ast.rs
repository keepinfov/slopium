use crate::diagnostic::{codes, CompileResult, Diagnostic, Span};
use crate::parser::{SExpr, SExprKind};
use serde::Serialize;
use std::fmt;

#[path = "ast_format.rs"]
mod formatting;

/// The refusal a borrow of a borrow gets, wherever it is met.
///
/// `sema` has refused the *expression* `(& (& x))` since borrows existed, and
/// the *type* `&&T` reached the signature table intact, so a declaration
/// nothing could call compiled. Both sides say this now, from one place, so
/// the two cannot come to disagree about a rule they both apply.
pub(crate) fn cannot_borrow_a_borrow(
    file: impl Into<String>,
    span: Span,
    inner: &Type,
) -> Diagnostic {
    Diagnostic::error(
        codes::NAME_OR_TYPE,
        file,
        span,
        format!("`{inner}` cannot be borrowed"),
    )
    .with_help("a borrow of a borrow says nothing the borrow did not say already")
}

/// A reserved declaration name, whether its syntax is deferred or implemented.
pub struct ReservedWord {
    /// The word as it is written.
    pub text: &'static str,
    /// What the row is for, in a sentence a refusal can end with.
    pub means: &'static str,
    /// Whether the word is also refused where a type is named (`D-107`,
    /// `D-110`): a program writing one there is asking for the reserved type,
    /// so it gets this answer rather than `unknown type`.
    pub names_a_type: bool,
}

/// Every reserved word, in the order the decisions reserved them.
///
/// A word listed in a document and accepted by the parser is not reserved, so
/// the builder refuses each of these wherever a program would introduce it —
/// a declaration, a binding, a parameter, a field, a variant, a generic
/// parameter, an import alias — and the three that name types wherever a type
/// is spelled. A *use* needs no rule of its own: nothing can define these
/// names, so a use resolves to nothing, the way any unknown name does.
pub const RESERVED_WORDS: &[ReservedWord] = &[
    ReservedWord {
        text: "async",
        means: "a suspending function, for the concurrency this language has not built yet",
        names_a_type: false,
    },
    ReservedWord {
        text: "await",
        means:
            "the result of a suspended call, for the concurrency this language has not built yet",
        names_a_type: false,
    },
    ReservedWord {
        text: "for",
        means: "iteration over a collection, as `(for (name collection) body...)`",
        names_a_type: false,
    },
    ReservedWord {
        text: "format",
        means: "building a `String` from a literal template, with `{}` as the hole",
        names_a_type: false,
    },
    ReservedWord {
        text: "macro",
        means: "declaring a pattern macro, named in the one namespace every other name lives in",
        names_a_type: false,
    },
    ReservedWord {
        text: "define-syntax",
        means: "declaring a pattern macro, named in the one namespace every other name lives in",
        names_a_type: false,
    },
    ReservedWord {
        text: "usize",
        means: "a pointer-sized unsigned integer, for the first target whose word is not 64 bits",
        names_a_type: true,
    },
    ReservedWord {
        text: "isize",
        means: "a pointer-sized signed integer, for the first target whose word is not 64 bits",
        names_a_type: true,
    },
    ReservedWord {
        text: "f32",
        means: "a second, narrower float, for the targets whose hardware wants one",
        names_a_type: true,
    },
];

/// The heads the parser reads as forms wherever a list begins with one.
///
/// A function named after one of these could never be called: `(return x)`
/// is the form before it is a call, which is why a declaration of one is
/// refused rather than left to fail at every use. Only declarations are
/// refused — a binding or a parameter named `set` is readable as a value, and
/// the standard library has one — and only the heads a call site could meet,
/// which is why the program-level words (`fn`, `take`, `struct`) are not here.
pub const FORM_HEADS: &[&str] = &[
    "let", "set", "do", "unsafe", "if", "when", "and", "or", "loop", "while", "break", "continue",
    "return", "defer", "lambda", "match", "try", "as", "+=", "-=", "*=", "/=", "%=", "++", "--",
];

/// The row for a reserved word, if `name` is one.
pub fn reserved_word(name: &str) -> Option<&'static ReservedWord> {
    RESERVED_WORDS.iter().find(|word| word.text == name)
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize)]
pub enum Type {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F64,
    String,
    List(Box<Type>),
    Array {
        element: Box<Type>,
        length: usize,
    },
    Slice(Box<Type>),
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    Named(String),
    Apply {
        name: String,
        args: Vec<Type>,
    },
    /// The type of a function value, written `(Fn (i64 i64) bool)` (`D-092`).
    ///
    /// Parameters are grouped in their own list so that every arity has one
    /// form: `(Fn () i64)` is nullary and nothing is counted from the right to
    /// find where the result starts.
    ///
    /// A value of this type is one machine word, like every other local, and
    /// since `D-101` that word is a pointer to an owned block rather than a
    /// code address: `[code, drop, clone, capture ...]`. So a `Fn` is not
    /// `Copy` — it owns whatever a `lambda` moved into it — and using one
    /// twice as an argument means borrowing it, exactly as it would for a
    /// `String`.
    Fn {
        params: Vec<Type>,
        result: Box<Type>,
    },
    /// A raw pointer to a scalar, written `(Ptr u16)` (`D-067`).
    ///
    /// The pointee is one of the eight integers, `bool` or `f64`, and that
    /// restriction is the whole reason this type costs so little: nothing
    /// owned can be reached through a pointer, so there is no aliasing rule
    /// for `unsafe` to turn off. What it turns off is narrower and more
    /// honest — memory reached this way is not proven to exist.
    ///
    /// A `Ptr` is a scalar like an integer: one machine word, `Copy`, no drop
    /// and no clone. In particular it is deliberately *not*
    /// `lowering::is_pointer_like`, which means "the word is the address of a
    /// block the compiler manages". This word is a value that happens to be
    /// an address, so `(& p)` takes the address of the slot holding it.
    Ptr(Box<Type>),
}

/// The width and signedness of an integer type (`D-107`).
///
/// The eight integer types are eight `Type` variants, but almost nothing wants
/// to name them one at a time: the backends and the optimizer want the two
/// numbers. Asking for those through one table is what keeps a `== Type::I32`
/// test from silently treating every new type as an `i64`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct IntKind {
    pub bits: u8,
    pub signed: bool,
}

impl IntKind {
    /// Whether a value of this type already fills a machine word, so that the
    /// canonical form of §2 costs nothing.
    pub fn is_full_width(&self) -> bool {
        self.bits == 64
    }

    /// The mask that keeps the bits this type has.
    pub fn mask(&self) -> i64 {
        if self.bits == 64 {
            -1
        } else {
            ((1i128 << self.bits) - 1) as i64
        }
    }

    /// Whether every canonical `source` word is already a canonical word of
    /// this type, so that a conversion between them costs nothing.
    ///
    /// A 64-bit target accepts anything, because the whole word *is* the value.
    /// Below that, a strictly narrower source is accepted when it cannot carry
    /// a bit pattern this type would read differently: an unsigned source is a
    /// small non-negative word whatever this type is, and a signed one is
    /// already extended as long as this type is signed too.
    pub fn accepts(self, source: IntKind) -> bool {
        if self.bits == 64 {
            return true;
        }
        match source.bits.cmp(&self.bits) {
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => source.signed == self.signed,
            std::cmp::Ordering::Less => !source.signed || self.signed,
        }
    }

    /// Reduces a 64-bit computation to this type's canonical machine word:
    /// sign-extended when signed, zero-extended when unsigned (`D-074`).
    pub fn canonicalize(&self, value: i64) -> i64 {
        if self.bits == 64 {
            return value;
        }
        let shift = 64 - u32::from(self.bits);
        if self.signed {
            (value << shift) >> shift
        } else {
            value & self.mask()
        }
    }
}

/// An integer literal as it was written: a magnitude, a sign, and whether it
/// was written as a bit pattern.
///
/// The three travel together because what a literal *means* depends on a type
/// the parser does not know (`D-107`). `255` is a `u8` and not an `i8`; `0xFF`
/// is both, and is `-1` at the second.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct IntLiteral {
    pub magnitude: u64,
    pub negative: bool,
    /// Written `0x` or `0b`, which `D-112` says is a bit pattern rather than a
    /// number.
    pub bits: bool,
}

impl IntLiteral {
    /// The canonical machine word this literal denotes at `kind`, or `None`
    /// when it does not fit there.
    pub fn at(self, kind: IntKind) -> Option<i64> {
        let width = u32::from(kind.bits);
        if self.negative {
            // A written minus sign means a number whatever the radix, and no
            // unsigned type has one. `-128` is an `i8` and `-129` is not, so
            // the magnitude reaches the bound and stops — which is also how
            // `-9223372036854775808` gets written at all.
            if !kind.signed || self.magnitude > (1u64 << (width - 1)) {
                return None;
            }
            return Some((self.magnitude as i64).wrapping_neg());
        }
        if self.bits {
            // A pattern is accepted whenever it fits in the width, and is then
            // read at that width.
            if width < 64 && self.magnitude >= (1u64 << width) {
                return None;
            }
            return Some(kind.canonicalize(self.magnitude as i64));
        }
        let limit = match (kind.signed, width) {
            (false, 64) => u64::MAX,
            (false, _) => (1u64 << width) - 1,
            (true, _) => (1u64 << (width - 1)) - 1,
        };
        if self.magnitude > limit {
            return None;
        }
        Some(self.magnitude as i64)
    }
}

impl fmt::Display for IntLiteral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_str("-")?;
        }
        if self.bits {
            write!(f, "{:#x}", self.magnitude)
        } else {
            write!(f, "{}", self.magnitude)
        }
    }
}

/// The sealed descriptor language item (`D-194`), after package resolution.
pub const OWNED_FD_TYPE: &str = "std:io:OwnedFd";

/// The exact private descriptor ABI rows. Provenance is checked before MIR;
/// the verifier also checks this shape rather than widening all named types.
pub(crate) fn descriptor_ffi(name: &str, symbol: &str, params: &[Type], result: &Type) -> bool {
    let fd = Type::Named(OWNED_FD_TYPE.into());
    let (expected_symbol, expected_params, expected_result) = match name {
        "std:io:adopt-fd" | "std:net:adopt-fd" | "std:net:wait:adopt-fd" => {
            ("sl_rt_fd_adopt", vec![Type::I64], fd)
        }
        "std:io:borrow-fd" | "std:net:borrow-fd" | "std:net:wait:borrow-fd" => (
            "sl_rt_fd_number",
            vec![Type::Ref {
                mutable: false,
                inner: Box::new(fd),
            }],
            Type::I64,
        ),
        "std:net:accept-raw" => (
            "sl_rt_net_accept",
            vec![Type::Ref {
                mutable: false,
                inner: Box::new(fd),
            }],
            Type::I64,
        ),
        "std:net:address-raw" => (
            "sl_rt_net_address",
            vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd),
                },
                Type::Ref {
                    mutable: true,
                    inner: Box::new(Type::List(Box::new(Type::U64))),
                },
                Type::I64,
            ],
            Type::I64,
        ),
        "std:net:shutdown-raw" => (
            "sl_rt_net_shutdown",
            vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd),
                },
                Type::I64,
            ],
            Type::I64,
        ),
        "std:io:close-fd" => ("sl_rt_fd_close", vec![fd], Type::I64),
        "std:io:read-raw" => (
            "sl_rt_io_read",
            vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd),
                },
                Type::Ref {
                    mutable: true,
                    inner: Box::new(Type::List(Box::new(Type::U64))),
                },
                Type::I64,
                Type::I64,
            ],
            Type::I64,
        ),
        "std:io:write-raw" => (
            "sl_rt_io_write",
            vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd),
                },
                Type::Ref {
                    mutable: false,
                    inner: Box::new(Type::String),
                },
                Type::I64,
                Type::I64,
                Type::I64,
            ],
            Type::I64,
        ),
        "std:io:wait:wait-raw" => (
            "sl_rt_io_wait",
            vec![
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd.clone()),
                },
                Type::Ref {
                    mutable: false,
                    inner: Box::new(fd),
                },
                Type::I64,
                Type::I64,
                Type::I64,
            ],
            Type::I64,
        ),
        _ => return false,
    };
    symbol == expected_symbol && params == expected_params && result == &expected_result
}

/// Only reviewed public SDK operations may carry the sealed owner (`D-196`..`D-202`).
/// None means this name has no public resource exception.
pub(crate) fn descriptor_public_api(name: &str, params: &[Type], result: &Type) -> Option<bool> {
    let fd = Type::Named(OWNED_FD_TYPE.into());
    let borrow = |ty: Type, mutable| Type::Ref {
        mutable,
        inner: Box::new(ty),
    };
    let outcome = |payload| Type::Apply {
        name: "core:result:Result".into(),
        args: vec![payload, Type::Named("core:io:Error".into())],
    };
    let cancellation = borrow(
        Type::Apply {
            name: "core:option:Option".into(),
            args: vec![fd.clone()],
        },
        false,
    );
    let deadline = borrow(
        Type::Apply {
            name: "core:option:Option".into(),
            args: vec![Type::I64],
        },
        false,
    );
    let (expected, output) = match name {
        "std:net:listen" => (
            vec![
                borrow(Type::Named("std:net:Endpoint".into()), false),
                borrow(Type::Named("std:net:ListenOptions".into()), false),
            ],
            outcome(fd),
        ),
        "std:net:accept" => (vec![borrow(fd.clone(), false)], outcome(fd)),
        "std:net:local" | "std:net:peer" => (
            vec![borrow(fd, false)],
            outcome(Type::Named("std:net:Endpoint".into())),
        ),
        "std:net:shutdown" => (
            vec![borrow(fd, false), Type::Named("std:net:Shutdown".into())],
            outcome(Type::Unit),
        ),
        "std:net:wait:accept" => (
            vec![borrow(fd.clone(), false), cancellation, deadline],
            outcome(fd),
        ),
        "std:net:wait:dial" => (
            vec![
                borrow(Type::String, false),
                Type::I64,
                cancellation,
                deadline,
            ],
            Type::Apply {
                name: "core:result:Result".into(),
                args: vec![fd, Type::Named("std:net:DialError".into())],
            },
        ),
        "std:net:wait:connect" => (
            vec![
                borrow(Type::Named("std:net:Endpoint".into()), false),
                cancellation,
                deadline,
            ],
            outcome(fd),
        ),
        "std:net:wait:reap" => (
            vec![cancellation, deadline],
            Type::Apply {
                name: "core:result:Result".into(),
                args: vec![Type::Unit, Type::Named("std:net:ResolveError".into())],
            },
        ),
        "std:net:wait:resolve" => (
            vec![
                borrow(Type::String, false),
                Type::I64,
                cancellation,
                deadline,
            ],
            Type::Apply {
                name: "core:result:Result".into(),
                args: vec![
                    Type::List(Box::new(Type::Named("std:net:Endpoint".into()))),
                    Type::Named("std:net:ResolveError".into()),
                ],
            },
        ),
        "std:io:pipe" => (vec![], outcome(Type::Named("std:io:Pipe".into()))),
        "std:io:close" => (vec![fd], outcome(Type::Unit)),
        "std:io:read" => (
            vec![
                borrow(fd, false),
                borrow(Type::Named("core:bytes:Buffer".into()), true),
                Type::I64,
            ],
            outcome(Type::Named("std:io:ReadOutcome".into())),
        ),
        "std:io:write" => (
            vec![
                borrow(fd, false),
                borrow(Type::String, false),
                Type::I64,
                Type::I64,
            ],
            outcome(Type::I64),
        ),
        "std:io:wait:readable" | "std:io:wait:writable" => (
            vec![borrow(fd, false), cancellation, deadline],
            outcome(Type::Unit),
        ),
        "std:io:wait:read" => (
            vec![
                borrow(fd, false),
                borrow(Type::Named("core:bytes:Buffer".into()), true),
                Type::I64,
                cancellation,
                deadline,
            ],
            outcome(Type::Named("std:io:ReadOutcome".into())),
        ),
        "std:io:wait:write" | "std:io:wait:write-all" => (
            vec![
                borrow(fd, false),
                borrow(Type::String, false),
                Type::I64,
                Type::I64,
                cancellation,
                deadline,
            ],
            outcome(if name == "std:io:wait:write-all" {
                Type::Unit
            } else {
                Type::I64
            }),
        ),
        _ => return None,
    };
    Some(params == expected && result == &output)
}

impl Type {
    pub fn is_owned_fd(&self) -> bool {
        matches!(self, Type::Named(name) if name == OWNED_FD_TYPE)
    }

    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Type::Unit | Type::Bool | Type::F64 | Type::Ref { .. } | Type::Ptr(_)
        ) || self.is_integer()
    }

    /// Whether this type stands in for `expected` because it is the exclusive
    /// borrow of what `expected` asks for shared (`D-120`).
    ///
    /// One direction only: a `(& T)` is not a `(&mut T)`, because giving a
    /// permission up is safe and taking one is not. It costs no instruction —
    /// what a borrow *is* at runtime is decided by the referent's shape and
    /// never by its mutability — which is why the verifier accepts it at a call
    /// boundary as readily as `sema` accepts it at an argument.
    pub fn weakens_to(&self, expected: &Type) -> bool {
        matches!(
            (self, expected),
            (
                Type::Ref {
                    mutable: true,
                    inner: from,
                },
                Type::Ref {
                    mutable: false,
                    inner: to,
                },
            ) if from == to
        )
    }

    /// Whether this is a type a raw pointer may point at, and a volatile
    /// access may carry (`D-067`).
    ///
    /// The eight integers, `bool` and `f64` — everything that is one machine
    /// word and owns nothing. A `String` or a `List` behind a pointer would
    /// be an ownership question, and refusing the type is how that question
    /// is kept from arising at all.
    pub fn is_scalar(&self) -> bool {
        matches!(self, Type::Bool | Type::F64) || self.is_integer()
    }

    /// Whether this type is a declared struct or enum, by name.
    pub fn is_named(&self) -> bool {
        matches!(self, Type::Named(_))
    }

    pub fn is_integer(&self) -> bool {
        self.int_kind().is_some()
    }

    /// The width and signedness of an integer type, or `None` for everything
    /// else. The single place the eight types are spelled out.
    pub fn int_kind(&self) -> Option<IntKind> {
        let (bits, signed) = match self {
            Type::I8 => (8, true),
            Type::I16 => (16, true),
            Type::I32 => (32, true),
            Type::I64 => (64, true),
            Type::U8 => (8, false),
            Type::U16 => (16, false),
            Type::U32 => (32, false),
            Type::U64 => (64, false),
            _ => return None,
        };
        Some(IntKind { bits, signed })
    }

    /// The width and signedness a *conversion* treats this type as having.
    ///
    /// An integer's own, and `u64`'s for a raw pointer: an address is a 64-bit
    /// unsigned quantity on both targets, so `(as u8 p)` is a narrowing and has
    /// to truncate like any other (`D-067`, `D-113`).
    ///
    /// Asking `int_kind` here instead answers `None` for a pointer, which sends
    /// the conversion down the "nothing to do" path and leaves a `u8` holding a
    /// whole address — a value outside its own type, which every comparison and
    /// every arithmetic operation downstream then reads at 64 bits.
    pub fn conversion_kind(&self) -> Option<IntKind> {
        match self {
            Type::Ptr(_) => Some(IntKind {
                bits: 64,
                signed: false,
            }),
            _ => self.int_kind(),
        }
    }

    /// What a borrow borrows, or the type itself when it is not one.
    ///
    /// One level, because that is all the language can build: a `(& (& T))` has
    /// no spelling. `clone` uses it to cross the borrow it is handed (`D-091`),
    /// and lowering uses it to pick the glue for what is behind one.
    pub fn strip_ref(&self) -> &Type {
        match self {
            Type::Ref { inner, .. } => inner,
            other => other,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Unit => f.write_str("unit"),
            Type::Bool => f.write_str("bool"),
            Type::I8 => f.write_str("i8"),
            Type::I16 => f.write_str("i16"),
            Type::I32 => f.write_str("i32"),
            Type::I64 => f.write_str("i64"),
            Type::U8 => f.write_str("u8"),
            Type::U16 => f.write_str("u16"),
            Type::U32 => f.write_str("u32"),
            Type::U64 => f.write_str("u64"),
            Type::F64 => f.write_str("f64"),
            Type::String => f.write_str("String"),
            Type::List(inner) => write!(f, "List<{inner}>"),
            Type::Array { element, length } => write!(f, "Array<{element}, {length}>"),
            Type::Slice(inner) => write!(f, "Slice<{inner}>"),
            Type::Ref { mutable, inner } => {
                if *mutable {
                    write!(f, "&mut {inner}")
                } else {
                    write!(f, "&{inner}")
                }
            }
            Type::Named(name) => f.write_str(name),
            Type::Apply { name, args } => {
                write!(f, "({name}")?;
                for argument in args {
                    write!(f, " {argument}")?;
                }
                f.write_str(")")
            }
            // Not the source spelling, for the same reason `List<T>` is not:
            // this rendering is also the mangling, because
            // `sema::generic_instance_name` builds an instance name out of it.
            // It only has to be injective, and hex-encoding in
            // `lowering::function_symbol` makes any of it a legal symbol.
            Type::Fn { params, result } => {
                f.write_str("Fn(")?;
                for (index, param) in params.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{param}")?;
                }
                write!(f, ") -> {result}")
            }
            Type::Ptr(inner) => write!(f, "Ptr<{inner}>"),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Program {
    pub exports: Vec<ExportDecl>,
    pub takes: Vec<TakeDecl>,
    pub functions: Vec<Function>,
    pub traits: Vec<TraitDecl>,
    pub impls: Vec<ImplDecl>,
    /// Canonical declaration owners supplied by package analysis, not import aliases.
    pub packages: std::collections::HashMap<String, String>,
    pub externs: Vec<ExternDecl>,
    pub tests: Vec<Test>,
    pub structs: Vec<StructDecl>,
    pub enums: Vec<EnumDecl>,
    pub consts: Vec<ConstDecl>,
    /// What `(target "...")` left out of this build (`D-136`).
    ///
    /// The program keeps a record of what it is missing and why, so that a name
    /// nobody can resolve can be told apart from a name that exists for another
    /// target — which is the difference between an error a reader can act on
    /// and one they have to go looking for.
    pub omitted: Vec<TargetOmission>,
}

/// A declaration left out because it names a target this build is not for
/// (`D-136`).
#[derive(Clone, Debug, Serialize)]
pub struct TargetOmission {
    pub name: String,
    /// The triple the declaration asked for.
    pub target: String,
    pub span: Span,
}

/// One annotation written on a declaration (`D-122`).
///
/// The name is not a reserved word: it means something only in annotation
/// position, which is a list written between a declaration's keyword and its
/// name. What a name accepts and which declarations it may sit on is one
/// table, `ANNOTATIONS`, so all six declaration forms refuse alike.
#[derive(Clone, Debug, Serialize)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

impl Annotation {
    /// The message this annotation carries, when it carries one.
    pub fn text(&self) -> Option<&str> {
        match self.args.first() {
            Some(AnnotationArg::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// Whether changing this annotation changes what a *caller* compiles to or
    /// reports, so that the manager has to rebuild what depends on it.
    pub fn is_interface(&self) -> bool {
        annotation_spec(&self.name).is_some_and(|spec| spec.interface)
    }
}

#[derive(Clone, Debug, Serialize)]
pub enum AnnotationArg {
    /// A string literal, which is what `deprecated` takes.
    Text(String),
    /// A bare atom, which is what a later `(repr C)` wants (`D-110`).
    Name(String),
}

/// The declaration forms an annotation may sit on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AnnotationTarget {
    Function,
    Extern,
    Struct,
    Enum,
    Const,
    Test,
    /// A `struct`'s field. Not a parameter and not a variant's payload: a
    /// parameter is the caller's business and a bare variant is an atom with
    /// nowhere to put a slot (`D-152`).
    Field,
}

impl AnnotationTarget {
    /// The keyword a reader wrote, with its article, for the refusal that
    /// names it.
    fn described(self) -> &'static str {
        match self {
            AnnotationTarget::Function => "a `fn`",
            AnnotationTarget::Extern => "an `extern`",
            AnnotationTarget::Struct => "a `struct`",
            AnnotationTarget::Enum => "an `enum`",
            AnnotationTarget::Const => "a `const`",
            AnnotationTarget::Test => "a `test`",
            AnnotationTarget::Field => "a field",
        }
    }
}

/// What an annotation takes after its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AnnotationArgs {
    Nothing,
    /// Zero or one string literal.
    OptionalText,
    /// Exactly one string literal. A `target` with nothing after it names no
    /// target, which is a declaration nobody meant to write.
    Text,
}

struct AnnotationSpec {
    name: &'static str,
    args: AnnotationArgs,
    targets: &'static [AnnotationTarget],
    /// Whether this annotation belongs in the interface the project manager
    /// caches a module's dependents against.
    interface: bool,
}

/// Every annotation the language has (`D-122`).
///
/// The mechanism is the point of this table rather than its two rows: a form
/// that carries the slot needs no grammar when `repr` and `interrupt` arrive
/// with the target that wants them (`D-110`).
const ANNOTATIONS: &[AnnotationSpec] = &[
    AnnotationSpec {
        name: "comptime",
        args: AnnotationArgs::Nothing,
        targets: &[AnnotationTarget::Function],
        // Callers may require this body during compilation (D-179).
        interface: true,
    },
    AnnotationSpec {
        name: "inline",
        args: AnnotationArgs::Nothing,
        targets: &[AnnotationTarget::Function],
        // Nothing inlines across a module boundary — that is the whole subject
        // of `opt::inline`'s file comment — so a hint changes this module's
        // object and no other, and rebuilding a dependent for it would be work
        // nobody asked for.
        interface: false,
    },
    AnnotationSpec {
        name: "deprecated",
        args: AnnotationArgs::OptionalText,
        targets: &[
            AnnotationTarget::Function,
            AnnotationTarget::Extern,
            AnnotationTarget::Const,
            AnnotationTarget::Field,
        ],
        // The caller is what warns, so a dependent that does not rebuild is a
        // warning nobody ever sees.
        interface: true,
    },
    AnnotationSpec {
        name: "target",
        args: AnnotationArgs::Text,
        // Every form, because every form can differ by target: a `const` that
        // is a register address, a `struct` that mirrors a chip's layout, an
        // `extern` that only one platform provides, a `test` that only one
        // can run.
        targets: &[
            AnnotationTarget::Function,
            AnnotationTarget::Extern,
            AnnotationTarget::Struct,
            AnnotationTarget::Enum,
            AnnotationTarget::Const,
            AnnotationTarget::Test,
        ],
        // A declaration appearing or disappearing is the interface changing by
        // any definition of the word.
        interface: true,
    },
];

/// Removes the declarations that name a target this build is not for
/// (`D-136`).
///
/// Between `build_program` and `sema`, so that nothing downstream carries a
/// declaration nobody compiles — no typing, no monomorphization, no MIR, no
/// backend, and no diagnostic about a body that was never part of this program.
/// What is removed is recorded on the `Program` rather than dropped on the
/// floor, because the name it took with it is about to be unresolvable and the
/// reader deserves to be told why.
///
/// It is spelled `target` rather than `cfg` deliberately: `cfg` promises a
/// predicate language, and this tests one thing.
pub fn select_for_target(program: &mut Program, target: &str) {
    fn keep<T>(
        items: &mut Vec<T>,
        omitted: &mut Vec<TargetOmission>,
        target: &str,
        describe: impl Fn(&T) -> (&[Annotation], String, Span),
    ) {
        items.retain(|item| {
            let (annotations, name, span) = describe(item);
            let Some(wanted) = annotations
                .iter()
                .find(|annotation| annotation.name == "target")
                .and_then(Annotation::text)
            else {
                return true;
            };
            if wanted == target {
                return true;
            }
            omitted.push(TargetOmission {
                name,
                target: wanted.to_owned(),
                span,
            });
            false
        });
    }

    let mut omitted = Vec::new();
    keep(&mut program.functions, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    keep(&mut program.externs, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    keep(&mut program.tests, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    keep(&mut program.structs, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    keep(&mut program.enums, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    keep(&mut program.consts, &mut omitted, target, |item| {
        (&item.annotations, item.name.clone(), item.span)
    });
    program.omitted.extend(omitted);
}

fn annotation_spec(name: &str) -> Option<&'static AnnotationSpec> {
    ANNOTATIONS.iter().find(|spec| spec.name == name)
}

/// The annotation names, for a diagnostic that has to list them.
fn annotation_names() -> String {
    let names = ANNOTATIONS
        .iter()
        .map(|spec| format!("`{}`", spec.name))
        .collect::<Vec<_>>();
    join_with(&names, "and")
}

fn join_with_or(items: &[String]) -> String {
    join_with(items, "or")
}

fn join_with(items: &[String], conjunction: &str) -> String {
    match items.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} {conjunction} {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExportDecl {
    pub items: Vec<ImportItem>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct TakeDecl {
    pub module: String,
    pub items: Vec<ImportItem>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportItem {
    pub path: String,
    pub alias: String,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Function {
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub type_params: Vec<String>,
    pub bounds: Vec<TypeBound>,
    pub params: Vec<Param>,
    pub return_type: Type,
    pub body: Expr,
    pub span: Span,
}

/// One declared capability of a generic parameter.
#[derive(Clone, Debug, Serialize)]
pub struct TypeBound {
    pub parameter: String,
    pub trait_name: String,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraitDecl {
    pub name: String,
    pub methods: Vec<MethodDecl>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct MethodDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: Type,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImplDecl {
    pub trait_name: String,
    pub receiver: Type,
    pub methods: Vec<Function>,
    /// Filled by the package resolver; empty for a standalone source.
    pub package: String,
    pub module: String,
    pub span: Span,
}

/// A module-level value, reduced before uses are typed (`D-178`).
///
/// Required evaluation leaves a literal, so borrowing and runtime lowering have
/// the same ownership behavior as a literal constant (`D-121`).
#[derive(Clone, Debug, Serialize)]
pub struct ConstDecl {
    pub name: String,
    pub annotations: Vec<Annotation>,
    /// The type written after the value as `: T`, when the literal could not
    /// choose for itself.
    pub ty: Option<Type>,
    pub value: Expr,
    pub span: Span,
}

/// A function this package does not define, reached by its C symbol.
///
/// The symbol is written out because it is not derivable: a C name is whatever
/// the library chose, and the Slopium name is whatever reads well here. The
/// rest is a function declaration without a body, and is checked like one
/// (`D-065`).
#[derive(Clone, Debug, Serialize)]
pub struct ExternDecl {
    /// The unmangled symbol the linker resolves.
    pub symbol: String,
    /// The name calls in this package use.
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub params: Vec<Param>,
    pub return_type: Type,
    pub span: Span,
    /// The span of the symbol literal, for diagnostics that are about the C
    /// side rather than the declaration as a whole.
    pub symbol_span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Param {
    pub name: String,
    pub ty: Type,
    /// What a field carries. A parameter never has one, because the annotation
    /// slot is offered where `param_pairs` is reading a `struct`'s fields and
    /// nowhere else (`D-152`).
    pub annotations: Vec<Annotation>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Test {
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct StructDecl {
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub type_params: Vec<String>,
    pub fields: Vec<Param>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnumDecl {
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub type_params: Vec<String>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<Param>,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

/// Which of the two short-circuiting forms this is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum LogicalOp {
    And,
    Or,
}

impl LogicalOp {
    pub fn name(self) -> &'static str {
        match self {
            LogicalOp::And => "and",
            LogicalOp::Or => "or",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub enum ExprKind {
    Unit,
    Bool(bool),
    Int(IntLiteral),
    Float(f64),
    /// A text literal's bytes (see `lexer::TokenKind::String`).
    String(Vec<u8>),
    /// A literal template split around its holes; semantic lowering borrows
    /// all arguments before calling any implementation (`D-188`).
    Format {
        parts: Vec<Vec<u8>>,
        args: Vec<Expr>,
    },
    /// A bare name: a local, or a top-level `fn` used as a value (`D-092`).
    ///
    /// `resolved` is what the name would mean as a top-level item in the module
    /// this expression was written in — filled in by `package.rs`, which is the
    /// only place that knows the imports, and **advisory**: a name that resolves
    /// to nothing in particular still gets one, and no diagnostic is raised for
    /// it here.
    ///
    /// Sema consults the environment first and reaches for `resolved` only when
    /// the name is not a local, so a local always wins and a `(let count 0)`
    /// beside a `(fn count ...)` keeps meaning what it did.
    Var {
        name: String,
        resolved: Option<String>,
    },
    /// `(let name value)`, or `(let name value : Type)` (`D-121`).
    ///
    /// The type is written on the **value's** side, because it is an
    /// annotation of the value rather than of the name: inference reaches
    /// everywhere it can, and where it cannot — an empty container, whose
    /// element type appears in no argument — the expectation is written down
    /// beside the thing that could not supply it.
    Let {
        name: String,
        mutable: bool,
        ty: Option<Type>,
        value: Box<Expr>,
    },
    Set {
        name: String,
        value: Box<Expr>,
    },
    /// Numeric read/modify/write; references are resolved before expanding it.
    Update {
        name: String,
        name_span: Span,
        operator: String,
        value: Box<Expr>,
        integer_only: bool,
    },
    Do(Vec<Expr>),
    /// `(defer body ...)` — work that runs when the enclosing scope ends
    /// (`D-133`).
    ///
    /// The whole body is evaluated at the end of the scope rather than partly
    /// at the point it is written: nothing is captured here, so a deferred
    /// call reads whatever its operands hold when it runs. That is the simpler
    /// of the two possible rules and the one a reader guesses, since
    /// `(defer (close handle))` is written to say what happens later.
    Defer(Box<Expr>),
    /// A block that permits raw-pointer operations (`D-067`).
    ///
    /// It is a `do` with a permission, not a second type system: the value and
    /// type of the block are the last expression's, and nothing inside it is
    /// checked differently except that a volatile access, a `ptr-offset` and a
    /// conversion to or from a pointer are allowed to appear at all.
    ///
    /// What it does *not* turn off is bounds checks and overflow checks
    /// (`D-031`). A program in an `unsafe` block still cannot index a list past
    /// its end; it buys a pointer, not permission to skip a check.
    Unsafe(Vec<Expr>),
    If {
        condition: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Loop {
        body: Box<Expr>,
    },
    While {
        condition: Box<Expr>,
        body: Box<Expr>,
    },
    /// `(break)`, or `(break value)` in a `loop` (`D-121`).
    ///
    /// A `while` may end by its condition, where there is no value to hand
    /// back, so a value here belongs to a `loop` alone and `sema` says so.
    Break(Option<Box<Expr>>),
    Continue,
    /// `(return expression)`: the enclosing function's result, from any depth
    /// (`D-163`).
    ///
    /// There is exactly one spelling, so a unit function writes `(return ())`
    /// and no bare form exists — an omitted value is a different rule about
    /// the same word, and one spelling keeps the form out of the position a
    /// statement's twin would confuse.
    Return(Box<Expr>),
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Borrow {
        mutable: bool,
        value: Box<Expr>,
    },
    Try(Box<Expr>),
    /// `(and a b ...)` and `(or a b ...)` — forms, not calls (`D-106`).
    ///
    /// A call evaluates its arguments, and short-circuiting is the entire
    /// point: `(and (holds map key) (trust (lookup map key)))` must not look
    /// the key up when the map does not hold it. So they join `if` here.
    ///
    /// They stop at `sema`, which types every operand against `bool` and folds
    /// them into nested `If`s — `(and a b)` is `(if a b false)` and `(or a b)`
    /// is `(if a true b)`. Typing the operands directly is what keeps the
    /// diagnostic honest: a desugar in this file would type the second operand
    /// against the *caller's* expectation and then complain about the
    /// synthesized constant, at a span nobody wrote.
    Logical {
        op: LogicalOp,
        operands: Vec<Expr>,
    },
    /// `(as i64 value)` — a widening between two named numeric types.
    ///
    /// A form rather than a call, so the target type is parsed as a type and
    /// not as a variable that happens to spell one (`D-090`).
    Convert {
        target: Type,
        value: Box<Expr>,
    },
    Call {
        callee: String,
        args: Vec<Expr>,
    },
    /// `(lambda (captures ...) ((parameter type) ...) -> result body)`
    /// (`D-102`).
    ///
    /// A `fn` with the name dropped and one list changed: in a declaration the
    /// second list is what the function is parameterised over, and here it is
    /// what the function closes over. Each capture is the name of a binding in
    /// the enclosing scope, and naming it there moves it in — which is why it
    /// is written rather than inferred, since every other move in the language
    /// is written too.
    /// `(<< f g h)` or `(>> f g h)`, not applied to anything (`D-139`).
    ///
    /// Applied straight away — `((<< f g h) x)` — it never gets here: that is
    /// nested calls, and the parser writes them. This is the value, and it
    /// becomes a `lambda` in `sema`, where the operands' declared types are
    /// known and this file's are not.
    ///
    /// The operands are names rather than arbitrary expressions, because what
    /// this becomes closes over the ones that are local and calls the ones that
    /// are not, and a `lambda` captures names (`D-102`). Each is held as the
    /// `Var` it is so that a module-qualified one is resolved by the pass that
    /// resolves every other name.
    Compose {
        /// `>>` reads in the order things happen, so it composes the other way
        /// round from `<<`, which keeps the order of names a nested call has.
        rightward: bool,
        operands: Vec<Expr>,
    },
    Lambda {
        captures: Vec<Capture>,
        params: Vec<Param>,
        result: Type,
        body: Box<Expr>,
    },
}

/// One name a `lambda` closes over.
#[derive(Clone, Debug, Serialize)]
pub struct Capture {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct MatchArm {
    pub pattern: Pattern,
    /// `((pattern) when condition body)` (`D-121`).
    ///
    /// It runs after the pattern matched and before the arm is taken, so an
    /// arm that carries one proves nothing about exhaustiveness.
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub enum PatternKind {
    Wildcard,
    Binding(String),
    Bool(bool),
    Int(IntLiteral),
    Enum {
        path: String,
        fields: Vec<Pattern>,
    },
    Struct {
        path: String,
        fields: Vec<PatternField>,
    },
}

/// One `:field pattern` pair of a struct pattern.
///
/// The keyword's own span is kept beside the sub-pattern's, because the two
/// say different things: `:label` is the field, and what follows it is a local
/// the author may call anything. A warning about the field belongs on the
/// former, which is what a construction and a read already point at.
#[derive(Clone, Debug, Serialize)]
pub struct PatternField {
    pub name: String,
    pub span: Span,
    pub pattern: Pattern,
}

pub fn build_program(file: &str, forms: &[SExpr]) -> CompileResult<Program> {
    build_program_inner(file, None, forms)
}

/// Retains literal source locations through escape decoding. Callers that
/// already have only S-expressions keep the enclosing literal as their span.
pub fn build_program_with_source(
    file: &str,
    source: &str,
    forms: &[SExpr],
) -> CompileResult<Program> {
    build_program_inner(file, Some(source), forms)
}

fn build_program_inner(
    file: &str,
    source: Option<&str>,
    forms: &[SExpr],
) -> CompileResult<Program> {
    let mut builder = AstBuilder {
        file,
        source,
        diagnostics: Vec::new(),
    };
    let mut program = Program {
        exports: Vec::new(),
        takes: Vec::new(),
        functions: Vec::new(),
        traits: Vec::new(),
        impls: Vec::new(),
        packages: std::collections::HashMap::new(),
        externs: Vec::new(),
        tests: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        consts: Vec::new(),
        omitted: Vec::new(),
    };

    for form in forms {
        let Some(items) = builder.list(form, "top-level declaration") else {
            continue;
        };
        let Some(kind) = items.first().and_then(atom) else {
            builder.error(form.span, "declaration must begin with a name");
            continue;
        };
        match kind {
            "export" => {
                if let Some(export) = builder.export_decl(form.span, items) {
                    program.exports.push(export);
                }
            }
            "take" => {
                if let Some(take) = builder.take_decl(form.span, items) {
                    program.takes.push(take);
                }
            }
            "fn" => {
                if let Some(function) = builder.function(form.span, items) {
                    program.functions.push(function);
                }
            }
            "trait" => {
                if let Some(declaration) = builder.trait_decl(form.span, items) {
                    program.traits.push(declaration);
                }
            }
            "impl" => {
                if let Some(declaration) = builder.impl_decl(form.span, items) {
                    program.impls.push(declaration);
                }
            }
            "extern" => {
                if let Some(declaration) = builder.extern_decl(form.span, items) {
                    program.externs.push(declaration);
                }
            }
            "test" => {
                if let Some(test) = builder.test(form.span, items) {
                    program.tests.push(test);
                }
            }
            "struct" => {
                if let Some(decl) = builder.struct_decl(form.span, items) {
                    program.structs.push(decl);
                }
            }
            "enum" => {
                if let Some(decl) = builder.enum_decl(form.span, items) {
                    program.enums.push(decl);
                }
            }
            "const" => {
                if let Some(decl) = builder.const_decl(form.span, items) {
                    program.consts.push(decl);
                }
            }
            other => builder.error(
                items[0].span,
                format!("unknown top-level declaration `{other}`"),
            ),
        }
    }

    if builder.diagnostics.is_empty() {
        Ok(program)
    } else {
        Err(builder.diagnostics)
    }
}

struct AstBuilder<'a> {
    file: &'a str,
    source: Option<&'a str>,
    diagnostics: Vec<Diagnostic>,
}

impl AstBuilder<'_> {
    fn export_decl(&mut self, span: Span, items: &[SExpr]) -> Option<ExportDecl> {
        if items.len() < 2 {
            self.error(
                span,
                "export syntax is `(export Name (path:Name :as Alias) ...)`",
            );
            return None;
        }
        let mut exported = Vec::new();
        for item in &items[1..] {
            if let Some(item) = self.import_item(item) {
                exported.push(item);
            }
        }
        Some(ExportDecl {
            items: exported,
            span,
        })
    }

    fn take_decl(&mut self, span: Span, items: &[SExpr]) -> Option<TakeDecl> {
        if items.len() < 3 {
            self.error(
                span,
                "take syntax is `(take module Name (other :as Alias) ...)`",
            );
            return None;
        }
        let module = self.required_atom(&items[1], "module path")?.to_owned();
        let mut imported = Vec::new();
        for item in &items[2..] {
            if let Some(item) = self.import_item(item) {
                imported.push(item);
            }
        }
        Some(TakeDecl {
            module,
            items: imported,
            span,
        })
    }

    fn import_item(&mut self, form: &SExpr) -> Option<ImportItem> {
        match &form.kind {
            SExprKind::Atom(path) => {
                // The alias is the name this module now answers to, so it is
                // where the reservation is checked — whether it was written
                // with `:as` or fell out of the path's last segment. The path
                // itself only points at another module's names, and a
                // reserved word cannot be among them.
                let alias = path.rsplit(':').next().unwrap_or(path).to_owned();
                self.check_reserved(&alias, form.span);
                Some(ImportItem {
                    path: path.clone(),
                    alias,
                    span: form.span,
                })
            }
            SExprKind::List(parts) if parts.len() == 3 && atom(&parts[1]) == Some(":as") => {
                let alias = self.required_atom(&parts[2], "import alias")?.to_owned();
                self.check_reserved(&alias, parts[2].span);
                Some(ImportItem {
                    path: self.required_atom(&parts[0], "imported path")?.to_owned(),
                    alias,
                    span: form.span,
                })
            }
            _ => {
                self.error(form.span, "expected `Name` or `(qualified:Name :as Alias)`");
                None
            }
        }
    }

    /// The annotations a declaration carries, and where the declaration
    /// proper begins (`D-122`).
    ///
    /// Every list written between the keyword and the name is one. The slot
    /// ends at the first element that is not a list, which is the
    /// declaration's own name — an atom for `fn`, `struct`, `enum` and
    /// `const`, a string for `extern` and `test` — so nothing any declaration
    /// could already write became ambiguous.
    fn annotations(
        &mut self,
        items: &[SExpr],
        start: usize,
        target: AnnotationTarget,
    ) -> (Vec<Annotation>, usize) {
        let mut annotations: Vec<Annotation> = Vec::new();
        let mut index = start;
        while let Some(item) = items.get(index) {
            let SExprKind::List(parts) = &item.kind else {
                break;
            };
            index += 1;
            let Some(head) = parts.first() else {
                self.error(item.span, "an annotation begins with its name");
                continue;
            };
            let Some(name) = self.required_atom(head, "an annotation name") else {
                continue;
            };
            let name = name.to_owned();
            let Some(spec) = annotation_spec(&name) else {
                self.diagnostics.push(
                    Diagnostic::error(
                        codes::INVALID_SYNTAX,
                        self.file,
                        head.span,
                        format!("unknown annotation `{name}`"),
                    )
                    .with_help(format!("the annotations are {}", annotation_names())),
                );
                continue;
            };
            if !spec.targets.contains(&target) {
                let allowed = spec
                    .targets
                    .iter()
                    .map(|target| target.described().to_owned())
                    .collect::<Vec<_>>();
                self.error(
                    head.span,
                    format!(
                        "`{name}` does not apply to {}; it applies to {}",
                        target.described(),
                        join_with_or(&allowed)
                    ),
                );
                continue;
            }
            if annotations.iter().any(|earlier| earlier.name == name) {
                self.error(head.span, format!("`{name}` is written more than once"));
                continue;
            }
            let Some(args) = self.annotation_args(spec, item.span, &parts[1..]) else {
                continue;
            };
            annotations.push(Annotation {
                name,
                args,
                span: item.span,
            });
        }
        (annotations, index)
    }

    fn annotation_args(
        &mut self,
        spec: &AnnotationSpec,
        span: Span,
        args: &[SExpr],
    ) -> Option<Vec<AnnotationArg>> {
        match (spec.args, args) {
            (AnnotationArgs::Nothing, []) => Some(Vec::new()),
            (AnnotationArgs::Nothing, _) => {
                self.error(span, format!("`{}` takes no arguments", spec.name));
                None
            }
            (AnnotationArgs::OptionalText, []) => Some(Vec::new()),
            (AnnotationArgs::OptionalText, [only]) => match &only.kind {
                SExprKind::String(text) => Some(vec![AnnotationArg::Text(self.text_literal(
                    text,
                    only.span,
                    "an annotation message",
                )?)]),
                _ => {
                    self.error(
                        only.span,
                        format!(
                            "`{}` takes a message written as a string literal",
                            spec.name
                        ),
                    );
                    None
                }
            },
            (AnnotationArgs::OptionalText, _) => {
                self.error(span, format!("`{}` takes at most one message", spec.name));
                None
            }
            (AnnotationArgs::Text, [only]) => match &only.kind {
                SExprKind::String(text) => Some(vec![AnnotationArg::Text(self.text_literal(
                    text,
                    only.span,
                    "an annotation argument",
                )?)]),
                _ => {
                    self.error(
                        only.span,
                        format!("`{}` takes one string literal", spec.name),
                    );
                    None
                }
            },
            (AnnotationArgs::Text, _) => {
                self.error(
                    span,
                    format!("`{}` takes exactly one string literal", spec.name),
                );
                None
            }
        }
    }

    fn function(&mut self, span: Span, items: &[SExpr]) -> Option<Function> {
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Function);
        let items = &items[start..];
        if items.len() < 5 {
            self.error(
                span,
                "function syntax is `(fn name ((arg type) ...) -> type body...)`",
            );
            return None;
        }
        let name = self.required_atom(&items[0], "function name")?.to_owned();
        self.check_reserved(&name, items[0].span);
        self.check_form_head(&name, items[0].span);
        let has_generics = items.len() >= 6 && matches!(items[2].kind, SExprKind::List(_));
        let (type_params, bounds, params_index) = if has_generics {
            let (parameters, bounds) = self.function_type_params(&items[1])?;
            (parameters, bounds, 2)
        } else {
            (Vec::new(), Vec::new(), 1)
        };
        let params = self.params(&items[params_index])?;
        if atom(&items[params_index + 1]) != Some("->") {
            self.error(
                items[params_index + 1].span,
                "expected `->` before the return type",
            );
            return None;
        }
        let return_type = self.ty(&items[params_index + 2])?;
        let body = self.body(&items[params_index + 3..], span)?;
        Some(Function {
            name,
            annotations,
            type_params,
            bounds,
            params,
            return_type,
            body,
            span,
        })
    }

    fn function_type_params(&mut self, form: &SExpr) -> Option<(Vec<String>, Vec<TypeBound>)> {
        let items = self.list(form, "generic parameters")?;
        let mut parameters = Vec::new();
        let mut bounds = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in items {
            let (name, capabilities) = match &item.kind {
                SExprKind::Atom(name) => (name.as_str(), &[][..]),
                SExprKind::List(parts) if parts.len() >= 3 && atom(&parts[1]) == Some(":") => (
                    self.required_atom(&parts[0], "generic parameter")?,
                    &parts[2..],
                ),
                _ => {
                    self.error(item.span, "expected a generic name or `(T : Trait ...)`");
                    return None;
                }
            };
            let name = name.to_owned();
            self.check_reserved(&name, item.span);
            if !seen.insert(name.clone()) {
                self.error(
                    item.span,
                    format!("generic parameter `{name}` is declared more than once"),
                );
            }
            parameters.push(name.clone());
            let mut required = std::collections::HashSet::new();
            for capability in capabilities {
                let trait_name = self.required_atom(capability, "trait bound")?.to_owned();
                if !required.insert(trait_name.clone()) {
                    self.error(
                        capability.span,
                        format!("bound `{trait_name}` is declared more than once"),
                    );
                }
                bounds.push(TypeBound {
                    parameter: name.clone(),
                    trait_name,
                    span: capability.span,
                });
            }
        }
        Some((parameters, bounds))
    }

    fn trait_decl(&mut self, span: Span, items: &[SExpr]) -> Option<TraitDecl> {
        if items.len() < 3 {
            self.error(
                span,
                "trait syntax is `(trait Name (fn method ((value &Self) ...) -> Type) ...)`",
            );
            return None;
        }
        let name = self.required_atom(&items[1], "trait name")?.to_owned();
        self.check_reserved(&name, items[1].span);
        let mut methods = Vec::new();
        for form in &items[2..] {
            let signature = self.list(form, "required method")?;
            if signature.len() != 5 || atom(&signature[0]) != Some("fn") {
                self.error(form.span, "a required method is `(fn name ((value &Self) ...) -> Type)`, without a body or type parameters");
                return None;
            }
            let mut function = signature.to_vec();
            function.push(SExpr {
                kind: SExprKind::List(Vec::new()),
                span: form.span,
            });
            let function = self.function(form.span, &function)?;
            methods.push(MethodDecl {
                name: function.name,
                params: function.params,
                return_type: function.return_type,
                span: form.span,
            });
        }
        Some(TraitDecl {
            name,
            methods,
            span,
        })
    }

    fn impl_decl(&mut self, span: Span, items: &[SExpr]) -> Option<ImplDecl> {
        if items.len() < 4 {
            self.error(
                span,
                "implementation syntax is `(impl Trait Type (fn method ... body...) ...)`",
            );
            return None;
        }
        let trait_name = self
            .required_atom(&items[1], "implemented trait")?
            .to_owned();
        let receiver = self.ty(&items[2])?;
        let mut methods = Vec::new();
        for form in &items[3..] {
            let definition = self.list(form, "method implementation")?;
            if definition.first().and_then(atom) != Some("fn") {
                self.error(form.span, "an implementation contains method definitions");
                return None;
            }
            let method = self.function(form.span, definition)?;
            for annotation in &method.annotations {
                if annotation.name != "inline" {
                    self.error(annotation.span, "an implementation method currently accepts only the `inline` annotation; target selection belongs to its module");
                }
            }
            if !method.type_params.is_empty() {
                self.error(
                    form.span,
                    "implementation methods do not have type parameters",
                );
                return None;
            }
            methods.push(method);
        }
        Some(ImplDecl {
            trait_name,
            receiver,
            methods,
            package: String::new(),
            module: String::new(),
            span,
        })
    }

    fn extern_decl(&mut self, span: Span, items: &[SExpr]) -> Option<ExternDecl> {
        const SYNTAX: &str = "extern syntax is `(extern \"symbol\" (name (arg type) ...) -> type)`";
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Extern);
        let items = &items[start..];
        if items.len() != 4 {
            self.error(span, SYNTAX);
            return None;
        }
        let SExprKind::String(symbol) = &items[0].kind else {
            self.error(items[0].span, "the C symbol must be a string literal");
            return None;
        };
        if symbol.is_empty() {
            self.error(items[0].span, "the C symbol cannot be empty");
            return None;
        }
        let signature = self.list(&items[1], "extern signature")?;
        let Some((head, rest)) = signature.split_first() else {
            self.error(items[1].span, SYNTAX);
            return None;
        };
        let name = self.required_atom(head, "extern name")?.to_owned();
        self.check_reserved(&name, head.span);
        self.check_form_head(&name, head.span);
        // `(name (T) (value T))` is the generic `fn` shape. There is nothing a
        // type parameter could be instantiated to here — the C vocabulary is
        // closed (`D-065`) — so say that instead of complaining that `(T)` is
        // not a `(name type)` pair.
        if let Some(first) = rest.first() {
            if matches!(&first.kind, SExprKind::List(items)
                if items.len() == 1 && atom(&items[0]).is_some())
            {
                self.error(
                    first.span,
                    "an `extern` cannot be generic: the C boundary has a closed set of types",
                );
                return None;
            }
        }
        let params = self.param_pairs(rest, false)?;
        if atom(&items[2]) != Some("->") {
            self.error(items[2].span, "expected `->` before the return type");
            return None;
        }
        let return_type = self.ty(&items[3])?;
        let symbol = self.text_literal(symbol, items[0].span, "a C symbol")?;
        Some(ExternDecl {
            symbol,
            name,
            annotations,
            params,
            return_type,
            span,
            symbol_span: items[0].span,
        })
    }

    fn test(&mut self, span: Span, items: &[SExpr]) -> Option<Test> {
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Test);
        let items = &items[start..];
        if items.len() < 2 {
            self.error(span, "test syntax is `(test \"name\" expression...)`");
            return None;
        }
        let SExprKind::String(name) = &items[0].kind else {
            self.error(items[0].span, "test name must be a string literal");
            return None;
        };
        let name = self.text_literal(name, items[0].span, "a test name")?;
        Some(Test {
            name,
            annotations,
            body: self.body(&items[1..], span)?,
            span,
        })
    }

    fn struct_decl(&mut self, span: Span, items: &[SExpr]) -> Option<StructDecl> {
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Struct);
        let items = &items[start..];
        if !matches!(items.len(), 2 | 3) {
            self.error(
                span,
                "struct syntax is `(struct Name (T ...) ((field type) ...))`",
            );
            return None;
        }
        let has_generics = items.len() == 3;
        let name = self.required_atom(&items[0], "struct name")?.to_owned();
        self.check_reserved(&name, items[0].span);
        Some(StructDecl {
            name,
            annotations,
            type_params: if has_generics {
                self.type_params(&items[1])?
            } else {
                Vec::new()
            },
            fields: self.fields(&items[if has_generics { 2 } else { 1 }])?,
            span,
        })
    }

    fn enum_decl(&mut self, span: Span, items: &[SExpr]) -> Option<EnumDecl> {
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Enum);
        let items = &items[start..];
        if items.len() < 2 {
            self.error(
                span,
                "enum syntax is `(enum Name Variant (Variant ((field type) ...)) ...)`",
            );
            return None;
        }
        let name = self.required_atom(&items[0], "enum name")?.to_owned();
        self.check_reserved(&name, items[0].span);
        let has_generics = items.len() >= 3 && self.type_params_if_present(&items[1]).is_some();
        let type_params = if has_generics {
            self.type_params(&items[1])?
        } else {
            Vec::new()
        };
        let mut variants = Vec::new();
        for item in &items[if has_generics { 2 } else { 1 }..] {
            match &item.kind {
                SExprKind::Atom(variant) => {
                    self.check_reserved(variant, item.span);
                    variants.push(EnumVariant {
                        name: variant.clone(),
                        fields: Vec::new(),
                        span: item.span,
                    });
                }
                SExprKind::List(parts) if !parts.is_empty() => {
                    let Some(variant_name) = self.required_atom(&parts[0], "variant name") else {
                        continue;
                    };
                    self.check_reserved(variant_name, parts[0].span);
                    let fields = if parts.len() == 1 {
                        Vec::new()
                    } else if parts.len() == 2 {
                        self.params(&parts[1])?
                    } else {
                        self.error(item.span, "variant has too many parts");
                        continue;
                    };
                    variants.push(EnumVariant {
                        name: variant_name.to_owned(),
                        fields,
                        span: item.span,
                    });
                }
                _ => self.error(item.span, "invalid enum variant"),
            }
        }
        Some(EnumDecl {
            name,
            annotations,
            type_params,
            variants,
            span,
        })
    }

    /// The names a `lambda` closes over, which are names and nothing else: a
    /// capture is a binding that already exists, so there is no type to give it
    /// and no expression to evaluate.
    fn captures(&mut self, form: &SExpr) -> Option<Vec<Capture>> {
        let items = self.list(form, "capture list")?;
        let mut captures = Vec::new();
        for item in items {
            let Some(name) = self.required_atom(item, "captured name") else {
                continue;
            };
            captures.push(Capture {
                name: name.to_owned(),
                span: item.span,
            });
        }
        Some(captures)
    }

    fn params(&mut self, form: &SExpr) -> Option<Vec<Param>> {
        let items = self.list(form, "parameter or field list")?;
        self.param_pairs(items, false)
    }

    /// A `struct`'s fields, which are `(name type)` pairs that may carry an
    /// annotation before the name (`D-152`).
    fn fields(&mut self, form: &SExpr) -> Option<Vec<Param>> {
        let items = self.list(form, "parameter or field list")?;
        self.param_pairs(items, true)
    }

    /// The `(name type)` pairs themselves, without the list that holds them.
    ///
    /// An `extern` keeps its name and its parameters in one list, so it has the
    /// pairs but no list of its own to hand to `params`.
    fn param_pairs(&mut self, items: &[SExpr], annotated: bool) -> Option<Vec<Param>> {
        let mut params = Vec::new();
        for item in items {
            let Some(pair) = self.list(item, "name/type pair") else {
                continue;
            };
            // The slot is where `D-122` puts one on every declaration with a
            // keyword: before the name. A field has no keyword, so the list
            // itself is where it begins.
            let (annotations, start) = if annotated {
                self.annotations(pair, 0, AnnotationTarget::Field)
            } else {
                (Vec::new(), 0)
            };
            let pair = &pair[start..];
            if pair.len() != 2 {
                self.error(item.span, "expected `(name type)`");
                continue;
            }
            let Some(name) = self.required_atom(&pair[0], "name") else {
                continue;
            };
            self.check_reserved(name, pair[0].span);
            let Some(ty) = self.ty(&pair[1]) else {
                continue;
            };
            params.push(Param {
                name: name.to_owned(),
                ty,
                annotations,
                span: item.span,
            });
        }
        Some(params)
    }

    fn type_params_if_present(&self, form: &SExpr) -> Option<Vec<String>> {
        let SExprKind::List(items) = &form.kind else {
            return None;
        };
        if items.is_empty() {
            return None;
        }
        items
            .iter()
            .map(|item| atom(item).map(str::to_owned))
            .collect()
    }

    fn type_params(&mut self, form: &SExpr) -> Option<Vec<String>> {
        let Some(parameters) = self.type_params_if_present(form) else {
            self.error(form.span, "generic parameter list must contain names");
            return None;
        };
        if let SExprKind::List(items) = &form.kind {
            for item in items {
                if let Some(name) = atom(item) {
                    self.check_reserved(name, item.span);
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for parameter in &parameters {
            if !seen.insert(parameter.clone()) {
                self.error(
                    form.span,
                    format!("generic parameter `{parameter}` is declared more than once"),
                );
            }
        }
        Some(parameters)
    }

    /// The refusal both positions give for `& mut`, so neither drifts.
    fn refuse_borrow_mut_as_two_tokens(&mut self, span: Span) {
        self.diagnostics.push(
            Diagnostic::error(
                codes::INVALID_SYNTAX,
                self.file,
                span,
                "`&mut` is one token, and `& mut` is two",
            )
            .with_help(
                "an exclusive borrow of `T` is `&mut T`, written without a space; with one, \
                 `&` stands before `mut` and borrows it",
            ),
        );
    }

    fn ty(&mut self, form: &SExpr) -> Option<Type> {
        match &form.kind {
            // A sigil that reached a type on its own lost its operand to the
            // list around it: `(Fn (&T) i64)` reads as the borrow `(& T)`,
            // because a head sigil whose form ends the list is that list
            // (`D-149`). The parameter list of one keeps its parentheses.
            SExprKind::Atom(name)
                if crate::reader::sigil_of(name).is_some_and(|sigil| {
                    matches!(sigil.expansion, crate::reader::Expands::Around(_))
                }) =>
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        codes::INVALID_SYNTAX,
                        self.file,
                        form.span,
                        format!("`{name}` is a sigil and not a type"),
                    )
                    .with_help(format!(
                        "a borrow of `T` is `{name}T`, and a list holding one borrowed type \
                         keeps its parentheses, as in `(({name} T))`"
                    )),
                );
                None
            }
            // A reserved type name is answered here, where the type is
            // spelled, so a program asking for `usize` hears what the word is
            // held for rather than `unknown type` from a pass later.
            SExprKind::Atom(name) if reserved_word(name).is_some_and(|word| word.names_a_type) => {
                let word = reserved_word(name).expect("checked above");
                self.diagnostics
                    .push(reserved_refusal(self.file, form.span, word));
                None
            }
            SExprKind::Atom(name) => Some(match name.as_str() {
                "unit" => Type::Unit,
                "bool" => Type::Bool,
                "i8" => Type::I8,
                "i16" => Type::I16,
                "i32" => Type::I32,
                "i64" => Type::I64,
                "u8" => Type::U8,
                "u16" => Type::U16,
                "u32" => Type::U32,
                "u64" => Type::U64,
                "f64" => Type::F64,
                "String" => Type::String,
                name => Type::Named(name.to_owned()),
            }),
            SExprKind::List(parts)
                if parts.len() == 2 && matches!(atom(&parts[0]), Some("List")) =>
            {
                Some(Type::List(Box::new(self.ty(&parts[1])?)))
            }
            SExprKind::List(parts)
                if parts.len() == 3 && matches!(atom(&parts[0]), Some("Array")) =>
            {
                // The same literal grammar as everywhere else: an array of
                // `0x100` is a length written the way a program that cares
                // about a power of two writes one.
                let length = match numeric_atom(self.required_atom(&parts[2], "array length")?) {
                    NumericAtom::Integer(length) if !length.negative => {
                        usize::try_from(length.magnitude).ok()
                    }
                    _ => None,
                };
                let Some(length) = length else {
                    self.error(parts[2].span, "array length must be a non-negative integer");
                    return None;
                };
                Some(Type::Array {
                    element: Box::new(self.ty(&parts[1])?),
                    length,
                })
            }
            SExprKind::List(parts)
                if parts.len() == 2 && matches!(atom(&parts[0]), Some("Ptr")) =>
            {
                // The pointee is checked in `sema`, not here: this is where a
                // type is spelled, and `(Ptr String)` is a well-formed
                // spelling of a type the language refuses.
                Some(Type::Ptr(Box::new(self.ty(&parts[1])?)))
            }
            SExprKind::List(parts)
                if parts.len() == 2 && matches!(atom(&parts[0]), Some("Slice")) =>
            {
                Some(Type::Slice(Box::new(self.ty(&parts[1])?)))
            }
            SExprKind::List(parts)
                if parts.len() == 2 && matches!(atom(&parts[0]), Some("&" | "&mut")) =>
            {
                let inner = self.ty(&parts[1])?;
                // Refused where it is written, so the caret is on the mistake
                // rather than on every call to the declaration it is part of.
                if matches!(inner, Type::Ref { .. }) {
                    self.diagnostics
                        .push(cannot_borrow_a_borrow(self.file, form.span, &inner));
                    return None;
                }
                Some(Type::Ref {
                    mutable: atom(&parts[0]) == Some("&mut"),
                    inner: Box::new(inner),
                })
            }
            // `&mut` is a sigil only as a whole atom, so a space inside it is
            // two tokens rather than one: `(& mut String)` reads as the borrow
            // `(& mut)` with a `String` standing after it, and what reaches
            // here is a list whose head is a list. A reader arriving from Rust
            // writes that space, where it is legal and means nothing different,
            // so the spelling is named rather than left to the catch-all below.
            SExprKind::List(parts) if parts.first().is_some_and(borrow_mut_as_two_tokens) => {
                self.refuse_borrow_mut_as_two_tokens(form.span);
                None
            }
            // Before the generic catch-all, and matching on the head alone
            // rather than on the whole shape: `D-088` wrote `(Fn i64 i64)`
            // while naming a feature it was refusing, so that is the spelling
            // someone will try, and it deserves the correct form in a message
            // rather than "unknown generic type `Fn`" from two passes later.
            SExprKind::List(parts) if matches!(parts.first().and_then(atom), Some("Fn")) => {
                let Some(SExprKind::List(params)) = parts.get(1).map(|part| &part.kind) else {
                    self.error(
                        form.span,
                        "a function type is written `(Fn (parameter ...) result)`",
                    );
                    return None;
                };
                if parts.len() != 3 {
                    self.error(
                        form.span,
                        "a function type is written `(Fn (parameter ...) result)`",
                    );
                    return None;
                }
                let mut types = Vec::new();
                for param in params {
                    types.push(self.ty(param)?);
                }
                Some(Type::Fn {
                    params: types,
                    result: Box::new(self.ty(&parts[2])?),
                })
            }
            SExprKind::List(parts) if !parts.is_empty() && atom(&parts[0]).is_some() => {
                let name = atom(&parts[0]).expect("checked above").to_owned();
                if let Some(word) = reserved_word(&name).filter(|word| word.names_a_type) {
                    self.diagnostics
                        .push(reserved_refusal(self.file, parts[0].span, word));
                    return None;
                }
                let mut args = Vec::new();
                for argument in &parts[1..] {
                    args.push(self.ty(argument)?);
                }
                Some(Type::Apply { name, args })
            }
            _ => {
                self.error(form.span, "invalid type");
                None
            }
        }
    }

    /// `((<< f g h) x)` — composition applied where it is written (`D-139`).
    ///
    /// It expands here, to `(f (g (h x)))`, because that is what it means and
    /// the nesting is what it would have cost anyway. Nothing downstream learns
    /// that a composition was written: no allocation, no indirect call, no
    /// lifted lambda. `Ok(None)` means this form is not one.
    fn applied_composition(&mut self, span: Span, items: &[SExpr]) -> Option<Option<Expr>> {
        let Some(SExprKind::List(head)) = items.first().map(|item| &item.kind) else {
            return Some(None);
        };
        let Some(word) = head.first().and_then(atom) else {
            return Some(None);
        };
        if word != "<<" && word != ">>" {
            return Some(None);
        }
        let operands = self.composition_operands(span, word, &head[1..])?;
        if items.len() != 2 {
            self.error(
                span,
                format!(
                    "`{word}` composes functions of one argument, so applying it takes one \
                     argument and {} were given",
                    items.len() - 1
                ),
            );
            return None;
        }
        // Innermost first: the last function in the chain is the one the
        // argument reaches.
        let mut expression = self.expr(&items[1])?;
        for operand in operands.into_iter().rev() {
            let ExprKind::Var { name, .. } = operand.kind else {
                return None;
            };
            expression = Expr {
                kind: ExprKind::Call {
                    callee: name,
                    args: vec![expression],
                },
                span: operand.span,
            };
        }
        Some(Some(expression))
    }

    /// The names `<<` or `>>` composes, in the order they are to be applied.
    ///
    /// `>>` reads in the order things happen and `<<` keeps the order a nested
    /// call has, so one is the other reversed and that is the whole difference
    /// between them.
    ///
    /// They are names and not expressions: what an unapplied composition becomes
    /// closes over them, and a `lambda` captures names (`D-102`). A composition
    /// of something without a name is a `let` away from being one.
    fn composition_operands(
        &mut self,
        span: Span,
        word: &str,
        items: &[SExpr],
    ) -> Option<Vec<Expr>> {
        if items.is_empty() {
            self.error(span, format!("`{word}` composes at least one function"));
            return None;
        }
        let mut operands = Vec::with_capacity(items.len());
        for item in items {
            let Some(name) = atom(item) else {
                self.error(
                    item.span,
                    format!("`{word}` composes functions by name; give this one a name with `let`"),
                );
                return None;
            };
            operands.push(Expr {
                kind: ExprKind::Var {
                    name: name.to_owned(),
                    resolved: None,
                },
                span: item.span,
            });
        }
        if word == ">>" {
            operands.reverse();
        }
        Some(operands)
    }

    fn body(&mut self, forms: &[SExpr], span: Span) -> Option<Expr> {
        if forms.is_empty() {
            self.error(span, "body cannot be empty");
            return None;
        }
        let mut expressions = Vec::new();
        for form in forms {
            if let Some(expr) = self.expr(form) {
                expressions.push(expr);
            }
        }
        if expressions.len() == 1 {
            expressions.pop()
        } else {
            Some(Expr {
                kind: ExprKind::Do(expressions),
                span,
            })
        }
    }

    fn expr(&mut self, form: &SExpr) -> Option<Expr> {
        let kind = match &form.kind {
            SExprKind::String(value) => ExprKind::String(value.clone()),
            SExprKind::Atom(value) => {
                if value == "true" {
                    ExprKind::Bool(true)
                } else if value == "false" {
                    ExprKind::Bool(false)
                } else {
                    match numeric_atom(value) {
                        NumericAtom::Integer(number) => ExprKind::Int(number),
                        NumericAtom::Float(number) => ExprKind::Float(number),
                        NumericAtom::Malformed => {
                            self.error(form.span, format!("`{value}` is not a number"));
                            return None;
                        }
                        NumericAtom::Name => ExprKind::Var {
                            name: value.clone(),
                            resolved: None,
                        },
                    }
                }
            }
            SExprKind::List(items) if items.is_empty() => ExprKind::Unit,
            SExprKind::List(items) => {
                // `((<< f g) x)` is the one shape whose head is a list rather
                // than a name, and it is composition applied straight away —
                // which is nested calls and nothing else, so it never reaches
                // `sema` as a composition at all (`D-139`).
                if let Some(applied) = self.applied_composition(form.span, items)? {
                    return Some(applied);
                }
                let Some(head) = items.first().and_then(atom) else {
                    // The same mistake as in type position, and the same
                    // message: `(& mut text)` is a borrow of `mut` standing
                    // before `text`, so what a call finds at its head is a list.
                    if items.first().is_some_and(borrow_mut_as_two_tokens) {
                        self.refuse_borrow_mut_as_two_tokens(form.span);
                        return None;
                    }
                    self.error(form.span, "call head must be a name");
                    return None;
                };
                match head {
                    "format" => return self.format_expr(form.span, items),
                    "let" => return self.let_expr(form.span, items),
                    "set" => {
                        if items.len() != 3 {
                            self.error(form.span, "`set` expects a name and a value");
                            return None;
                        }
                        ExprKind::Set {
                            name: self.required_atom(&items[1], "binding name")?.to_owned(),
                            value: Box::new(self.expr(&items[2])?),
                        }
                    }
                    "+=" | "-=" | "*=" | "/=" | "%=" | "++" | "--" => {
                        let unary = matches!(head, "++" | "--");
                        let arity = if unary { 2 } else { 3 };
                        if items.len() != arity {
                            let expects = if unary {
                                "a name"
                            } else {
                                "a name and a value"
                            };
                            self.error(form.span, format!("`{head}` expects {expects}"));
                            return None;
                        }
                        ExprKind::Update {
                            name: self.required_atom(&items[1], "binding name")?.to_owned(),
                            name_span: items[1].span,
                            operator: head[..1].to_owned(),
                            value: Box::new(if unary {
                                Expr {
                                    kind: ExprKind::Int(IntLiteral {
                                        magnitude: 1,
                                        negative: false,
                                        bits: false,
                                    }),
                                    span: items[0].span,
                                }
                            } else {
                                self.expr(&items[2])?
                            }),
                            integer_only: unary,
                        }
                    }
                    "do" => {
                        let mut body = Vec::new();
                        for item in &items[1..] {
                            body.push(self.expr(item)?);
                        }
                        ExprKind::Do(body)
                    }
                    "unsafe" => {
                        let mut body = Vec::new();
                        for item in &items[1..] {
                            body.push(self.expr(item)?);
                        }
                        ExprKind::Unsafe(body)
                    }
                    // The tail of an `if` is its `else` branch and takes as
                    // many expressions as it needs; `then` stays one (`D-127`).
                    // With an `else` that is never optional there is no second
                    // boundary to find, and the shape this language writes is
                    // an answer on one line above the work that follows it.
                    "if" => {
                        if items.len() < 4 {
                            self.error(form.span, "`if` expects condition, then, and else");
                            return None;
                        }
                        ExprKind::If {
                            condition: Box::new(self.expr(&items[1])?),
                            then_expr: Box::new(self.expr(&items[2])?),
                            else_expr: Box::new(self.body(&items[3..], form.span)?),
                        }
                    }
                    // `when` is an `if` whose `else` is nothing, and it answers
                    // `unit` however the condition falls (`D-127`). The body is
                    // a `do` with a `unit` after it rather than a branch of its
                    // own type, so a body that ends in a value drops it exactly
                    // where a `do` would.
                    "when" => {
                        if items.len() < 3 {
                            self.error(form.span, "`when` expects a condition and a body");
                            return None;
                        }
                        let condition = Box::new(self.expr(&items[1])?);
                        let mut body = Vec::new();
                        for item in &items[2..] {
                            body.push(self.expr(item)?);
                        }
                        body.push(Expr {
                            kind: ExprKind::Unit,
                            span: form.span,
                        });
                        ExprKind::If {
                            condition,
                            then_expr: Box::new(Expr {
                                kind: ExprKind::Do(body),
                                span: form.span,
                            }),
                            else_expr: Box::new(Expr {
                                kind: ExprKind::Unit,
                                span: form.span,
                            }),
                        }
                    }
                    // A `defer` belongs to the innermost scope open where it
                    // is written, and answers `unit` there and then (`D-133`).
                    // Its body is as many expressions as it needs, like every
                    // other body since `D-127`.
                    "defer" => {
                        if items.len() < 2 {
                            self.error(form.span, "`defer` expects a body");
                            return None;
                        }
                        ExprKind::Defer(Box::new(self.body(&items[1..], form.span)?))
                    }
                    // Composition, not applied to anything yet: a value, and
                    // the only shape that has to reach `sema`, because a
                    // lambda needs the types its operands are declared with
                    // and this file has none (`D-139`).
                    "<<" | ">>" => {
                        let operands = self.composition_operands(form.span, head, &items[1..])?;
                        // `(<< f)` is `f`. Composing one function is the
                        // function, and refusing it would be a rule about
                        // arity where there is no question of meaning.
                        if operands.len() == 1 {
                            return operands.into_iter().next();
                        } else {
                            ExprKind::Compose {
                                rightward: head == ">>",
                                operands,
                            }
                        }
                    }
                    "and" | "or" => {
                        let op = if head == "and" {
                            LogicalOp::And
                        } else {
                            LogicalOp::Or
                        };
                        // At least two, because `(and x)` is `x` spelled longer
                        // and `(and)` is a puzzle rather than a program.
                        // Refusing them now stays compatible with allowing them
                        // after the freeze; the reverse would not be.
                        if items.len() < 3 {
                            self.error(
                                form.span,
                                format!("`{head}` expects at least two operands"),
                            );
                            return None;
                        }
                        let mut operands = Vec::new();
                        for item in &items[1..] {
                            operands.push(self.expr(item)?);
                        }
                        ExprKind::Logical { op, operands }
                    }
                    "loop" => {
                        if items.len() < 2 {
                            self.error(form.span, "`loop` expects a body");
                            return None;
                        }
                        ExprKind::Loop {
                            body: Box::new(self.body(&items[1..], form.span)?),
                        }
                    }
                    "while" => {
                        if items.len() < 3 {
                            self.error(form.span, "`while` expects a condition and body");
                            return None;
                        }
                        ExprKind::While {
                            condition: Box::new(self.expr(&items[1])?),
                            body: Box::new(self.body(&items[2..], form.span)?),
                        }
                    }
                    "break" => match items.len() {
                        1 => ExprKind::Break(None),
                        2 => ExprKind::Break(Some(Box::new(self.expr(&items[1])?))),
                        _ => {
                            self.error(form.span, "`break` expects at most one value");
                            return None;
                        }
                    },
                    "continue" => {
                        if items.len() != 1 {
                            self.error(form.span, "`continue` does not accept a value");
                            return None;
                        }
                        ExprKind::Continue
                    }
                    "return" => {
                        if items.len() != 2 {
                            self.error(form.span, "`return` expects one expression");
                            return None;
                        }
                        ExprKind::Return(Box::new(self.expr(&items[1])?))
                    }
                    "lambda" => {
                        if items.len() < 6 || atom(&items[3]) != Some("->") {
                            self.error(
                                form.span,
                                "lambda syntax is \
                                 `(lambda (capture ...) ((arg type) ...) -> type body...)`",
                            );
                            return None;
                        }
                        let captures = self.captures(&items[1])?;
                        ExprKind::Lambda {
                            captures,
                            params: self.params(&items[2])?,
                            result: self.ty(&items[4])?,
                            body: Box::new(self.body(&items[5..], form.span)?),
                        }
                    }
                    "match" => return self.match_expr(form.span, items),
                    "try" => {
                        if items.len() != 2 {
                            self.error(form.span, "`try` expects one Result expression");
                            return None;
                        }
                        ExprKind::Try(Box::new(self.expr(&items[1])?))
                    }
                    "as" => {
                        if items.len() != 3 {
                            self.error(form.span, "`as` expects a target type and a value");
                            return None;
                        }
                        ExprKind::Convert {
                            target: self.ty(&items[1])?,
                            value: Box::new(self.expr(&items[2])?),
                        }
                    }
                    "&" | "&mut" => {
                        if items.len() != 2 {
                            self.error(form.span, format!("`{head}` expects one value"));
                            return None;
                        }
                        ExprKind::Borrow {
                            mutable: head == "&mut",
                            value: Box::new(self.expr(&items[1])?),
                        }
                    }
                    callee => {
                        let mut args = Vec::new();
                        for item in &items[1..] {
                            args.push(self.expr(item)?);
                        }
                        ExprKind::Call {
                            callee: callee.to_owned(),
                            args,
                        }
                    }
                }
            }
        };
        Some(Expr {
            kind,
            span: form.span,
        })
    }

    fn let_expr(&mut self, span: Span, items: &[SExpr]) -> Option<Expr> {
        let (mutable, name_index, value_index) = if items.get(1).and_then(atom) == Some("mut") {
            (true, 2, 3)
        } else {
            (false, 1, 2)
        };
        if items.len() <= value_index {
            self.error(
                span,
                "`let` syntax is `(let name value)`, `(let mut name value)`, \
                 or either with `: Type` after the value",
            );
            return None;
        }
        let name = self
            .required_atom(&items[name_index], "binding name")?
            .to_owned();
        self.check_reserved(&name, items[name_index].span);
        let value = Box::new(self.expr(&items[value_index])?);
        let ty = self.ascription(span, &items[value_index + 1..], "let")?;
        Some(Expr {
            kind: ExprKind::Let {
                name,
                mutable,
                ty,
                value,
            },
            span,
        })
    }

    /// The `: Type` a value may carry after it (`D-121`).
    ///
    /// Shared by `let` and `const`, which is the whole reason it is a function:
    /// two forms that annotate a value in two different ways would be two
    /// things to remember rather than one.
    fn ascription(&mut self, span: Span, tail: &[SExpr], form: &str) -> Option<Option<Type>> {
        match tail {
            [] => Some(None),
            [marker, written] if atom(marker) == Some(":") => Some(Some(self.ty(written)?)),
            _ => {
                self.error(
                    span,
                    format!("`{form}` writes a type as `: Type` after the value"),
                );
                None
            }
        }
    }

    fn const_decl(&mut self, span: Span, items: &[SExpr]) -> Option<ConstDecl> {
        let (annotations, start) = self.annotations(items, 1, AnnotationTarget::Const);
        let items = &items[start..];
        if items.len() < 2 {
            self.error(
                span,
                "`const` syntax is `(const name value)` or `(const name value : Type)`",
            );
            return None;
        }
        let name = self.required_atom(&items[0], "constant name")?.to_owned();
        self.check_reserved(&name, items[0].span);
        let value = self.expr(&items[1])?;
        let ty = self.ascription(span, &items[2..], "const")?;
        Some(ConstDecl {
            name,
            annotations,
            ty,
            value,
            span,
        })
    }

    fn match_expr(&mut self, span: Span, items: &[SExpr]) -> Option<Expr> {
        if items.len() < 3 {
            self.error(span, "`match` expects a value and at least one arm");
            return None;
        }
        let value = Box::new(self.expr(&items[1])?);
        let mut arms = Vec::new();
        for item in &items[2..] {
            let Some(parts) = self.list(item, "match arm") else {
                continue;
            };
            // A pattern and a body is an arm, and `when` in the second place
            // makes it a guarded one (`D-121`). The body is as many
            // expressions as it needs (`D-127`), which is why the guard is
            // found by the word rather than by counting: an arm of four
            // elements is now a body of three.
            let (guard_form, body_forms) = match parts {
                [_, marker, guard, body @ ..]
                    if atom(marker) == Some("when") && !body.is_empty() =>
                {
                    (Some(guard), body)
                }
                [_, body @ ..] if !body.is_empty() => (None, body),
                _ => {
                    self.error(
                        item.span,
                        "match arm syntax is `(pattern expression ...)` or \
                         `(pattern when condition expression ...)`",
                    );
                    continue;
                }
            };
            let pattern = self.pattern(&parts[0])?;
            let guard = match guard_form {
                Some(form) => Some(self.expr(form)?),
                None => None,
            };
            let body = self.body(body_forms, item.span)?;
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: item.span,
            });
        }
        Some(Expr {
            kind: ExprKind::Match { value, arms },
            span,
        })
    }

    fn pattern(&mut self, form: &SExpr) -> Option<Pattern> {
        if let SExprKind::List(items) = &form.kind {
            if let Some(path) = items.first().and_then(atom) {
                if path.contains(':') {
                    let mut fields = Vec::new();
                    for item in &items[1..] {
                        fields.push(self.pattern(item)?);
                    }
                    return Some(Pattern {
                        kind: PatternKind::Enum {
                            path: path.to_owned(),
                            fields,
                        },
                        span: form.span,
                    });
                }
                if items.len() > 1 {
                    if (items.len() - 1) % 2 != 0 {
                        self.error(
                            form.span,
                            "struct pattern fields use `:field pattern` pairs",
                        );
                        return None;
                    }
                    let mut fields = Vec::new();
                    for pair in items[1..].chunks(2) {
                        let field = self.required_atom(&pair[0], "struct pattern field")?;
                        let Some(field) = field.strip_prefix(':') else {
                            self.error(pair[0].span, "struct pattern field must start with `:`");
                            return None;
                        };
                        fields.push(PatternField {
                            name: field.to_owned(),
                            span: pair[0].span,
                            pattern: self.pattern(&pair[1])?,
                        });
                    }
                    return Some(Pattern {
                        kind: PatternKind::Struct {
                            path: path.to_owned(),
                            fields,
                        },
                        span: form.span,
                    });
                }
            }
        }
        let atom_value = match &form.kind {
            SExprKind::Atom(value) => Some(value.as_str()),
            SExprKind::List(items) if items.len() == 1 => atom(&items[0]),
            _ => None,
        };
        let Some(value) = atom_value else {
            self.error(
                form.span,
                "patterns are bindings, `_`, literals, enum variants, or struct patterns",
            );
            return None;
        };
        let kind = match value {
            "_" => PatternKind::Wildcard,
            "true" => PatternKind::Bool(true),
            "false" => PatternKind::Bool(false),
            value if value.contains(':') => PatternKind::Enum {
                path: value.to_owned(),
                fields: Vec::new(),
            },
            // A malformed number here is the sharpest edge the literal parser
            // closes: this used to fall through to `Binding`, so `0xZZ` in an
            // arm bound a variable named `0xZZ`, matched everything, and made
            // every arm below it unreachable without a word being said.
            value => match numeric_atom(value) {
                NumericAtom::Integer(value) => PatternKind::Int(value),
                NumericAtom::Float(_) | NumericAtom::Malformed => {
                    self.error(form.span, format!("`{value}` is not a pattern"));
                    return None;
                }
                NumericAtom::Name => {
                    self.check_reserved(value, form.span);
                    PatternKind::Binding(value.to_owned())
                }
            },
        };
        Some(Pattern {
            kind,
            span: form.span,
        })
    }

    /// A string literal in a position that is genuinely *text*.
    ///
    /// A text literal holds bytes, and most of them are a value the program
    /// carries. Two are not: a C symbol is a name the linker resolves and a
    /// test name is something the harness prints, so both have to be readable
    /// as text and neither may be an arbitrary payload.
    fn text_literal(&mut self, bytes: &[u8], span: Span, purpose: &str) -> Option<String> {
        match std::str::from_utf8(bytes) {
            Ok(text) => Some(text.to_owned()),
            Err(_) => {
                self.error(span, format!("{purpose} must be text, not arbitrary bytes"));
                None
            }
        }
    }

    fn required_atom<'a>(&mut self, form: &'a SExpr, purpose: &str) -> Option<&'a str> {
        let value = atom(form);
        if value.is_none() {
            self.error(form.span, format!("expected {purpose}"));
        }
        value
    }

    fn list<'a>(&mut self, form: &'a SExpr, purpose: &str) -> Option<&'a [SExpr]> {
        if let SExprKind::List(items) = &form.kind {
            Some(items)
        } else {
            self.error(form.span, format!("expected {purpose}"));
            None
        }
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic::error(
            codes::INVALID_SYNTAX,
            self.file,
            span,
            message,
        ));
    }

    /// Refuses `name` where a program would introduce it, if it is reserved.
    ///
    /// Recorded rather than fatal: the declaration around the name still
    /// builds, so one pass reports every reserved name a file holds, and the
    /// diagnostic's existence is what makes `build_program` refuse the
    /// program.
    fn check_reserved(&mut self, name: &str, span: Span) {
        if let Some(word) = reserved_word(name) {
            self.diagnostics
                .push(reserved_refusal(self.file, span, word));
        }
    }

    /// Refuses a function named after a form (`D-163`). Bindings and
    /// parameters are left alone: naming one `set` is legal and the standard
    /// library does it, because a binding is read as a value — it is a
    /// declaration, which exists to be called, that a form head takes away.
    fn check_form_head(&mut self, name: &str, span: Span) {
        if FORM_HEADS.contains(&name) {
            self.diagnostics.push(
                Diagnostic::error(
                    codes::INVALID_SYNTAX,
                    self.file,
                    span,
                    format!("`{name}` is the head of a form and cannot name a function"),
                )
                .with_help(
                    "every call would read as the form before it read as a call; give the function another name",
                ),
            );
        }
    }
}

/// The refusal a reserved word gets, wherever it is met.
fn reserved_refusal(file: &str, span: Span, word: &ReservedWord) -> Diagnostic {
    Diagnostic::error(
        codes::RESERVED_WORD,
        file,
        span,
        format!("`{}` is reserved", word.text),
    )
    .with_note(format!("it is held for {}", word.means))
}

/// `(& mut T)` — the two tokens somebody writes for `&mut` with a space in it.
///
/// The reader expands a sigil around the form that follows it, so the space
/// makes `(& mut)` a borrow of `mut`, and the head of the list holding it is a
/// list rather than the atom every other type spelling has there.
fn borrow_mut_as_two_tokens(head: &SExpr) -> bool {
    match &head.kind {
        SExprKind::List(parts) => {
            parts.len() == 2 && atom(&parts[0]) == Some("&") && atom(&parts[1]) == Some("mut")
        }
        _ => false,
    }
}

fn atom(form: &SExpr) -> Option<&str> {
    match &form.kind {
        SExprKind::Atom(value) => Some(value),
        _ => None,
    }
}

/// What an atom that might be a number turned out to be.
pub enum NumericAtom {
    Integer(IntLiteral),
    Float(f64),
    /// It began like a number and is not one. Distinguishing this from a name
    /// is the whole point of the type: `0xZZ` used to become a *variable* in an
    /// expression and a catch-all *binding* in a pattern, and neither said a
    /// word about the literal being wrong.
    Malformed,
    /// It never looked like a number at all.
    Name,
}

/// Reads an integer or float literal, in every base the language has
/// (`D-106`).
///
/// **A hexadecimal or binary literal is a bit pattern; a decimal one is a
/// number.** So `0xFFFF_FFFF_FFFF_FFFF` is `-1` and `0x8000_0000_0000_0000` is
/// the smallest `i64`, while the same values in decimal are refused for being
/// out of range. A mask is not a magnitude, and requiring one to be written as
/// a negative decimal is how `core:float` ended up taking the sign bit off a
/// double by adding `2^62` to it twice.
///
/// What this does *not* decide is whether a literal fits, because since
/// `D-107` that depends on a type only `sema` knows: `255` is a `u8` and not
/// an `i8`, and `0xFF` is both. So the magnitude, the sign and the radix all
/// travel forward and the only check here is that the digits fit in 64 bits.
///
/// An `_` may appear only *between* digits. `_1` is a name, and `1_` and
/// `0x_ff` are malformed: the separator groups digits and does not blur the
/// line between a number and a name.
pub fn numeric_atom(text: &str) -> NumericAtom {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if !digits.starts_with(|ch: char| ch.is_ascii_digit()) {
        return NumericAtom::Name;
    }

    let (radix, body) = match digits.get(..2) {
        Some("0x" | "0X") => (16, &digits[2..]),
        Some("0b" | "0B") => (2, &digits[2..]),
        _ => (10, digits),
    };
    let Some(body) = strip_separators(body) else {
        return NumericAtom::Malformed;
    };

    if radix == 10 && body.contains(['.', 'e', 'E']) {
        // A float keeps the range and the spelling Rust gives it; `D-106` adds
        // separators to integer literals and says nothing about these.
        return match text.parse::<f64>() {
            Ok(number) => NumericAtom::Float(number),
            Err(_) => NumericAtom::Malformed,
        };
    }

    let Ok(magnitude) = u64::from_str_radix(&body, radix) else {
        return NumericAtom::Malformed;
    };
    NumericAtom::Integer(IntLiteral {
        magnitude,
        negative,
        bits: radix != 10,
    })
}

/// Removes the `_`s from a literal, or refuses one that is not between digits.
fn strip_separators(body: &str) -> Option<String> {
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') {
        return None;
    }
    if body.contains("__") {
        return None;
    }
    Some(body.replace('_', ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser, reader};

    #[test]
    fn numeric_update_forms_check_arity_and_target_shape() {
        for head in ["+=", "-=", "*=", "/=", "%=", "++", "--"] {
            let unary = matches!(head, "++" | "--");
            for args in ["", "n", "n 1", "n 1 2"] {
                let source = format!("(fn main () -> i32 ({head} {args}) 0)");
                let tokens = lexer::lex("updates.slp", &source).unwrap();
                let forms = parser::parse("updates.slp", &tokens).unwrap();
                let result = build_program("updates.slp", &forms);
                assert_eq!(
                    result.is_ok(),
                    args == if unary { "n" } else { "n 1" },
                    "{source}"
                );
            }
            let args = if unary { "(get xs 0)" } else { "(get xs 0) 1" };
            let source = format!("(fn main () -> i32 ({head} {args}) 0)");
            let tokens = lexer::lex("updates.slp", &source).unwrap();
            let forms = parser::parse("updates.slp", &tokens).unwrap();
            assert!(build_program("updates.slp", &forms).is_err());
        }
    }

    #[test]
    fn builds_function_and_test() {
        let source = "(fn add ((a i64) (b i64)) -> i64 (+ a b))\n(test \"add\" (= (add 1 2) 3))";
        let tokens = lexer::lex("test.slp", source).unwrap();
        let tokens = reader::expand("test.slp", &tokens).unwrap();
        let forms = parser::parse("test.slp", &tokens).unwrap();
        let program = build_program("test.slp", &forms).unwrap();
        assert_eq!(program.functions.len(), 1);
        assert_eq!(program.tests.len(), 1);
        assert_eq!(program.functions[0].params.len(), 2);
    }

    fn reserved_codes(source: &str) -> Vec<String> {
        let tokens = lexer::lex("test.slp", source).unwrap();
        let tokens = reader::expand("test.slp", &tokens).unwrap();
        let forms = parser::parse("test.slp", &tokens).unwrap();
        build_program("test.slp", &forms)
            .expect_err("a reserved word must be refused")
            .into_iter()
            .map(|diagnostic| diagnostic.code)
            .collect()
    }

    /// The introduction positions the compile-fail fixtures do not exercise:
    /// a struct name, an enum variant, a generic parameter, and a pattern
    /// binding. Each is a place a name is born, so each refuses a reserved
    /// word with the reservation's own code.
    #[test]
    fn every_place_a_name_is_born_refuses_a_reserved_word() {
        for source in [
            "(struct usize ((value i64)))",
            "(enum Task Idle (await ((value i64))))",
            "(fn pick (for) ((value for)) -> for value)",
            "(fn tell ((value i64)) -> i64 (match value (macro macro)))",
        ] {
            let codes = reserved_codes(source);
            assert!(
                codes.contains(&codes::RESERVED_WORD.to_owned()),
                "`{source}` was not refused as reserved: {codes:?}"
            );
        }
    }

    /// One file, every reserved name it holds reported: the refusal records
    /// and continues rather than stopping at the first word.
    #[test]
    fn a_file_of_reserved_names_reports_each_one() {
        let codes = reserved_codes("(fn async () -> i64 (let await 1))");
        assert_eq!(
            codes,
            vec![
                codes::RESERVED_WORD.to_owned(),
                codes::RESERVED_WORD.to_owned()
            ]
        );
    }
}
