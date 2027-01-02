# Compiler architecture

Slopium deliberately separates the project manager from the compiler.

Every `D-nnn` cited below is an entry in [`decisions.md`](decisions.md), the
project's decision log.

```text
Slopium.toml → package DAG → slopic → module objects → cc → ELF
```

`slopium` owns manifests, profiles, target selection, caching, execution, and
tests. `slopic` consumes an explicitly supplied source root and dependency
roots; it does not discover manifests or access the network. Their
command-line protocol is internal and versioned, and stays internal at 1.0:
`slopium` is the interface a user of the toolchain holds (`D-159`).

## Container distribution

The slim image (`D-169`) packages this compiler/manager boundary unchanged.
Both executables are built inside the same Debian release used by the final
stage, with their runtime and standard library embedded. The final image keeps
native C assembly/link tools and dependency transport tools, not Rust or the
compiler source. It is an amd64 application builder. Manual GHCR previews
(`D-170`) build and smoke-test verified main before publication. Distro-aware
`edge` aliases (`D-171`) distinguish previews from actual release tags; each
promotion is verified, not a multi-tag atomic transaction. Native ARM64,
release provenance and application runtime images remain separate work.

The full SDK (`D-172`) extends slim with the language server and explicit
native-debug/memory/cross-execution tools. Its separate LSP builder is outside
the slim dependency graph; neither final image contains Rust or a compiler
checkout. Native ARM64-host and musl support are not implied by cross tools.

## Compiler stages

1. The lossless syntax layer retains exact tokens, comments, and whitespace
   for formatting and editor features.
2. The semantic lexer and balanced S-expression parser produce a structural
   tree with byte and line/column spans. Between them sits the reader's
   abbreviation table: a sigil is a token standing for structure nobody typed,
   and it is rewritten into that structure here, so no later stage learns it
   was written (`D-149`). The table also holds rows nothing expands, refused by
   name so that the macros `D-109` deferred still have their characters.
3. AST construction validates declaration and expression shapes. It is also
   where a declaration's annotations are read and checked: the list between a
   keyword and a name is an annotation, and one table decides which names
   exist, what each takes and which declarations each may sit on, so all six
   declaration forms refuse alike (`D-122`).
4. Package analysis derives module identities, resolves collected exports,
   imports, privacy, dependency namespaces, and rejects cycles.
5. Semantic analysis checks types, generics, nested match exhaustiveness, and
   affine ownership with control-flow-shortened borrows. It is where a use of a
   `deprecated` declaration becomes a warning, at the use rather than at the
   declaration, and warnings leave the compiler through a sink the caller
   passes in — because a warning belongs to the *compilation* rather than to
   the program, and which of them a run reports depends on what it was asked to
   build (`D-122`). Package analysis answers that: a warning about a
   dependency's own source is the dependency's, and a run building one codegen
   module reports that module's alone, or `slopium` would print every warning
   in the package once per object. It is also where a
   module-level `const` is resolved through an iterative dependency graph,
   typed and reduced to a value before runtime lowering (`D-178`). Required
   evaluation shares checked arithmetic with release folding, but reports a
   source error instead of leaving a trapping operation behind. All branches
   are typed; only selected branches evaluate. Bounded expression depth and
   scanning work prevent unbounded evaluator recursion. The typed use retains
   its constant identity for tooling and its use-site span, while MIR receives
   the reduced literal with the existing ownership behavior (`D-121`).
   Annotated `comptime` functions share that dependency graph (`D-179`); bodies
   are checked once in dependency order, with all branches restricted to the
   scalar subset. Required calls bind typed scalar parameters and immutable
   locals in the same evaluator; runtime calls keep ordinary MIR lowering.
   Work, total expression depth and active calls are bounded independently.
   Operation diagnostics retain bounded call-site labels and constant origins.
   During package remapping, every related label resolves its own source and
   local offset independently of the primary operation. A foreign label carries
   an optional file identity through JSON and text diagnostics into LSP related
   information; UTF-16 conversion uses the corresponding document snapshot.
   A fieldless enum is its tag word, so borrowing one takes its slot's address
   and matching or cloning it through that borrow loads the tag; the
   representation question is answered with the module's enum layouts in hand,
   never from `Named` alone (`D-140`).
6. Reachability-driven monomorphization materializes concrete generic
   functions and aggregate layouts. Generic `try` reads the configured result's
   arguments while they are unresolved applications; its typed node carries the
   enclosing return type through substitution and materialization (`D-180`).
   MIR therefore rebuilds an error using the concrete return instance even when
   the operand's success type differs. Nested lambdas retain their own return
   types, and ordinary scope cleanup is unchanged.
7. Lowering produces whole-package target-independent MIR with locals, basic
   blocks, explicit moves, borrows, loops, calls, and structural drops.
   A `loop` that produces a value writes into one local on every break edge and
   reads it once past the exit, and a `when` guard is a second branch between
   the pattern test and the arm — a block that binds the pattern's names
   without taking the aggregate apart, so a guard that answers `false` leaves
   the scrutinee exactly as the next arm expects it. Neither costs an
   instruction that did not exist: a break value is `Assign` and `Goto`, and a
   guard is `Branch` (`D-121`).
   Assigning a field is `FieldStore` and its `EnumFieldStore` twin, the writing
   half of the two instructions that form a field's address: the place is known
   because the name came from a pattern this function wrote, so a borrow keeps
   the representation it always had and nothing at a call boundary changes
   (`D-120`). One write is a load of the old word, the store, and a drop of what
   came out — in that order, so the field never briefly holds two owners or
   none. A pointer-shaped field's reference binding is then reloaded from that
   same place: its pointer follows the replacement, not the freed former owner.
   Scalar, fieldless-enum and descriptor-word references retain their stable
   field addresses. The reference ABI and both backends' load/store instructions
   are unchanged. A
   `lambda` body becomes a function of its own here and its environment becomes
   a struct, which is why a closure costs neither backend an instruction: the
   block is laid out as an aggregate, so the clone and drop helpers generated
   for every aggregate are its glue, and the runtime does nothing but read one
   out of the block and jump to it (`D-101`). Every statement carries the span
   of the expression it came from, and every block is terminated by
   construction.
   Numeric updates retain their target span in the AST until semantic analysis
   resolves whether the name is a scalar or an exclusive-match place (`D-177`).
   They then become ordinary typed arithmetic and `Set`; a field's old value
   is loaded through its borrow before evaluating the right operand. Both
   backends use existing checked arithmetic, `Assign` and field stores. Package
   span shifting and name/liveness walkers traverse the update's operand and
   retain its target use; editor analysis deduplicates the synthetic read and
   write at the one source occurrence.
   Reading a mutable binding materializes its value in a fresh MIR local before
   later operands run. Returning the mutable binding's slot instead would delay
   the read until a call or binary instruction, allowing a later argument to change
   an already evaluated scalar or replace an owner that was moved earlier.
   The snapshot is an `Assign`, not a structural clone; ownership still moves,
   and a borrowed value still refers to the same pointee.
   Immutable bindings reuse their existing local, avoiding unnecessary copies
   and register pressure.
 8. The release profile runs an optimization pipeline to a fixpoint:
    devirtualization — a call through a closure block built in the same straight
    line names the symbol instead of jumping through the block, which runs before
    inlining because an ordinary call is the only shape the inliner matches
    (`D-141`) — then bounded inlining, cross-block constant propagation — which stops tracking a local
    the moment its address is taken, because a C `extern` with an out-parameter
    writes through that address (`D-124`) — control-flow simplification, and
    dead code elimination. Inlining is followed by dead allocation
    elimination, which takes the block out of a closure whose every remaining
    use is the word a direct call hands to a body that ignores it and the
    block's own drop: a closure with no captures is three code addresses and
    nothing else, so the block becomes a null word and the drop goes with it —
    the one way a drop is deleted, because the release it was going to perform
    is the release of the allocation deleted beside it (`D-164`). Copies are
    safe only when both locals belong to the proven alias set: a merge local
    with multiple definitions is excluded, so assigning a closure to it keeps
    the allocation even if its later return or use is through that local. Two
    behaviours are preserved by construction —
    arithmetic that would trap is never folded away or removed, and drops are
    never deleted or moved across a branch, save that one. Inlining does not cross a module
    boundary, because a module's object is cached on its own body and would go
    stale if it contained a copy of another module's code. An `inline`
    annotation raises the two size ceilings for one callee and changes nothing
    else: every rule that makes inlining sound still decides, which is why the
    annotation is not part of a module's interface and adding one rebuilds
    nothing but the module it is written in (`D-122`).

   Two bounds keep a mistake in a pass from hanging the compiler, and they mean
   opposite things (`D-132`). The pipeline's bound is quiet: every pass is
   sound on its own, so a module still improving when the rounds run out is a
   correct module that was optimized less. Constant propagation's is not: its
   lattice is optimistic until it settles, so a run that reaches the bound
   folds nothing and reports `SL0700`. The block-target half of MIR
   verification runs in every profile for the same reason — the passes index
   blocks by a terminator's target, so an out-of-range one is a panic rather
   than a wrong answer, and the rest of the verifier is off in the only profile
   the pipeline runs in.
9. A verifier checks the result of each pass: identifier ranges, parameter
   layout, call arity, operand types, and that every read has a reaching
   definition. A call through a function value is checked against the `Fn` type
   of the block it passes along, because a wrong indirect call is the one kind
   that assembles and links (`D-092`, `D-101`). So is every read and address
   taken through a
   borrow: a borrow of a pointer-shaped value is that pointer and a borrow of
   anything else is the address of a slot — a fieldless enum is a scalar word,
   so its borrow is its slot's address and its tag is one load away (`D-140`) —
   so the two field instructions are each garbage in the other's place, and
   getting it wrong reads an integer as a pointer rather than failing
   (`D-099`, `D-100`). So is every field write,
   against the layout it writes into: a word stored where a pointer belongs is a
   heap block the drop glue will follow, and the enum case can only be checked
   as far as the instruction names a layout, since the variant decides a payload
   slot's type and the instruction does not name one (`D-120`). So is every
   aggregate *read* and every aggregate built, against the same layouts, and
   every `Drop` against the local it drops — an index nothing bounded becomes
   `index * 8` in both backends, and a `Drop` whose type disagrees with its
   local releases one shape with another's helper (`D-138`). So is every
   volatile
   access, whose width has to agree with what the pointer points at and with
   the local the value came from or went to: a width one size wrong does not
   fault, it reads or writes the bytes of the neighbouring device register
   (`D-067`). It reports `SL0700` internal errors rather than panicking, and
   runs in debug builds or under `SLOPIUM_VERIFY_MIR=1`.

   What the verifier deliberately does *not* check is that a volatile access
   was neither eliminated nor duplicated, because that is a statement about a
   module before and after a pass and the verifier is handed one module. The
   optimizer compares the counts itself, pass by pass, and `is_pure` is what
   stops dead-code elimination from removing an access whose result nothing
   reads (`D-114`).
10. Backward liveness dataflow yields live intervals over a linear block order,
    and a linear-scan allocator places every local in a register or a frame
    slot. Allocation runs in both profiles: it is part of code generation
    rather than something the release profile turns on.
11. A `Backend` partitions MIR by owner module and consumes `MirModule` plus a
    `TargetSpec`. With debug information requested it also emits `.file` and
    `.loc` directives from the span each statement carries, which the assembler
    turns into a DWARF line table.

Between the syntax tree and typing there is one filter: a declaration annotated
`(target "...")` for a triple other than the one being built is removed, and
what was removed is recorded on the `Program` so an unresolvable name can say
why (`D-136`). Nothing downstream of that point carries a declaration nobody
compiles.

A value position specialized to `unit` still has a logical word: generic local
bindings, assignment and direct/indirect call arguments materialize the canonical
zero after evaluating a void expression once, as aggregate fields already do
(`D-162`). Unit return values remain absent from the calling convention. This
is not blanket materialization for discarded statements or an extension of the
source-level binding rules, and a path that left does not acquire a value.

MIR keeps numbered locals rather than SSA form. The `cfg` module derives what
SSA would have carried implicitly — successors, predecessors, reverse
postorder, reachability, def/use, liveness, and live intervals. Drop
elaboration is fused into lowering: the builder compares per-branch liveness
maps and inserts drops at merges, so ownership correctness lives in the
lowering code rather than in a later pass. `--emit mir-text` renders the whole
module for reading.

Literal `format` keeps template byte pieces in AST and resolves argument types
before lowering (`D-188`). A private direct helper belongs to the caller module;
its parameters are the adapted shared arguments, so ordinary call evaluation
finishes every operand before the helper creates a builder or invokes a method.
Helper bodies use existing builder/format calls and normal generic specialization.
No boxed closure, runtime template parser or new MIR opcode is introduced.
The form records already-typed adapted operands in the same receiving-call loan
frame as normal calls, without evaluating them twice. Missing capabilities do
not enqueue invalid helper bodies. Compiler-generated helpers are excluded from
source symbols. Package-aware local indexing uses checked typed functions with
spans relocated into the open file; it does not resolve a library from a path.

Reference and slice values carry compile-time storage provenance (`D-187`):
a root binding and field projection, propagated through aliases, block/branch
results, borrowed patterns and loop breaks. A receiving-call frame records the
parameter's effective access while subsequent arguments are checked. Aliases'
last lexical uses do not release that pending argument's storage. Shared reads
and disjoint fields are compatible; whole-owner accesses overlap every field,
and unknown element indices conservatively alias. Slice references protect both
the descriptor and underlying storage. No representation or MIR opcode changes.
Last-use release consults the defining lexical scope's remaining expressions,
not an inner block's view of enclosing names. A scope-local owner that really
ends before its reference is received is diagnosed rather than retained.
Concrete generic results are checked again for forbidden borrowed returns after
substitution, before MIR: an opaque result `T` is not an exception to that rule.

Borrowed owned temporaries have a separate call-scoped cleanup stack (`D-126`,
`D-185`). Each site has a stable owner slot and an activation flag. Lowering
initializes both before that call's argument evaluation, then activates a site
only after its owner exists. Cleanup branches on the flag and clears it after
the drop, so merging an `if` or `match` cannot drop an owner from an untaken
path. Initial zero words are dormant storage, never owned values; they also
let the non-relational MIR initialization verifier check every cleanup edge
without treating a flag as proof about another local.

Typed provenance identifies candidate owners through aliases, borrowed pattern
fields, conditionals and loop results. Shadow owner tags in MIR locals then
follow the actual reference selected at runtime. A `break` transfers only that
owner on the exit edge, deactivating its old cleanup and activating storage in
the receiving call around the loop. Normal paths still release the owner at
the original call, and unrelated abandoned arguments die on the exit. A loop
with no enclosing call has no receiving call; `sema` refuses an escaping
borrowed temporary with `SL0300` rather than extending its lifetime. Both
construction and transfer sites release a previous iteration's active owner
before replacing the slot, so repeating an argument loop cannot lose it.
References cannot be reassigned, stored in aggregates or captured across
iterations, so the prior instance cannot remain accessible in the next one.

Nested calls drain only their own suffix. The error edge of `try` releases
pending calls after scope defers have run; a loop exit releases calls entered
inside that loop, not an enclosing call whose argument the loop is producing.
Ordinary MIR locals, branches, assignments and drops express all of this; no
new instruction, heap allocation, reference ABI or backend special case is
introduced. There is no new permission for `return` inside arguments and no
trap unwinding.

`--debug` costs more than the line tables it buys, and the cost is worth
knowing (`D-142`). `Item::File` and `Item::Loc` are rendered into assembly text
and discarded by the object layout, and the internal ELF writer emits no
`.debug_*` section, so a debug build is routed through the external `as` and
`cc` — the toolchain dependency `D-028` otherwise removes. Two consequences
follow: `--debug` can fail on a machine where the same build without it
succeeds, and `--debug` with `--target` hands foreign assembly to whatever `cc`
resolved to, which is the host's bare `cc` when the target matches the host
architecture and `<triple>-cc` otherwise (`D-168`), so a debug cross build
needs that driver too.
The library's `compile_to_object` and `compile_package_to_object` refuse a
request carrying `debug` rather than answering with a stripped object.

Ending a scope is two phases, in this order: what the scope deferred runs, then
what it owns is dropped (`D-133`). `drop_scope_except` is the exit that falls
off the end of a scope, and `unwind_scopes` is the one that leaves a range of
them at once — a `break`, a `continue`, a `return`, and the error arm of a
`try`, which used to walk the live set and reproduce the drop order by hand. A
deferred expression is held on its scope and lowered again at each exit,
because there are no landing pads and no unwinder to share one copy between
them. Which exits are paths is what the merges after a branch or an arm ask:
one that no path reaches emits no edge and expects no value, and lowering
tracks that with a single flag — an exit sets it, an `if` or a `match` reports
it upward when every branch left, and a loop clears it at its own exit,
because a `break` inside a loop body leaves the loop and not the branch that
encloses it (`D-163`).

Register allocation is whole-interval: a local lives in one register for its
entire function or in its frame slot for the entire function, with no interval
splitting and no mid-interval reload. A local that loses the scan simply keeps
the slot it would have had, so spilling can neither fail nor add instructions.
Two rules make the register choice safe rather than merely fast. A local whose
address the backend takes — a borrowed scalar, a collection element, a pop
destination — is pinned to memory, because `lea` has no register form. And a
function that calls anything draws only on callee-saved registers, so no
clobber set has to be tracked; a function that calls nothing draws first on
caller-saved registers, which cost no prologue at all.

Debug information is a line table and nothing else. `--debug`, which `slopium`
passes for any profile whose `debug` is on — the default for `dev` — attributes
each instruction to the expression it was lowered from, so a debugger can set a
breakpoint by file and line, step by statement, and produce a backtrace whose
frames name their own module. Adding it changes no instruction: the emitted
assembly is the assembly of a build without it, interleaved with directives.

There are no variable locations. A line table needs only spans, but describing
where a variable lives has to survive register allocation, which gives a local
one register or one slot for a whole function rather than a fixed frame offset,
so it would have to choose between `DW_OP_reg` and `DW_OP_fbreg` per local from
the `Allocation`. Generated code — clone and drop helpers, the entry wrapper,
the panic trampolines — carries no location of its own and inherits the row
before it, because the assembler discards the `.loc` that would say "not in the
source".

## Backends

There are two: Intel-syntax x86-64 for System V AMD64, and AArch64 for AAPCS64.
Both are chosen by triple from a target table, and everything before them —
parsing, typing, ownership, MIR, the optimizer, liveness, and the register
allocator — is the same code producing the same result for either.

The default target is the hosted target of the architecture the compiler was
built for — `aarch64-unknown-linux-gnu` on AArch64 and
`x86_64-unknown-linux-gnu` otherwise — and the default C driver is bare `cc`
when a target shares the host architecture and `<triple>-cc` when it does not,
freestanding targets included (`D-168`). `slopic` and `slopium` resolve both
through the same table, so a native build on either architecture needs no
`--target` and no cross toolchain.

What a backend supplies is a register file, an instruction selection, a calling
convention, and an assembly syntax. What it does not supply is anything the two
have to agree about. Symbol names, which runtime helper releases or copies a
given type, aggregate sizes, and what each builtin call actually does all live
in one module both backends read. That is the point of the split: two backends
deriving those separately would be free to derive them differently, and the
result would be a linker error at best and a value released by the wrong helper
at worst.

Both backends hold every integer in a full machine word, canonical for its type
— sign-extended when signed, zero-extended when unsigned (`D-074`, `D-107`). A
narrow type therefore has no instruction selection of its own: it computes at 64
bits and is put back into its own width afterwards, and it overflows exactly
when that round trip changes the value, which is one compare-and-trap rather
than a bound constant per type. Only `u64` reaches for genuinely unsigned
instructions, because a zero-extended value below 2^32 compares and divides the
same either way. This is also what makes a conversion free of any MIR
instruction: `(as T v)` lowers onto a mask or a shift pair the backends already
emit, so there is no node for the two of them to disagree about. What the
invariant costs is one canonicalisation per narrow parameter in the prologue —
a Slopium caller always places a canonical word, but C leaves the upper half of
a narrow argument register undefined.

Memory is a machine word everywhere too — a frame slot, a struct field, an enum
payload, a list element — with exactly one exception. A volatile access through
a raw pointer reads or writes one, two, four or eight bytes, because a device
register has a width the program did not choose (`D-067`). That is where the
only sub-word encodings in either backend live: `movzx` from a byte and a half
and the `0x66`-prefixed store on x86-64, `ldrb`/`ldrh`/`strb`/`strh` and the
four-byte pair on AArch64. A narrow load zero-extends, which is already an
unsigned type's canonical word, so only a signed one is extended afterwards and
the two paths share the canonicalisation the conversions use. A `(List u8)` is
still one word per element; packing it is a performance decision with a
measurement in front of it, not part of having the type.

The differences that remain are the machine ones. x86-64 lets most instructions
name a frame slot, so its backend decides per instruction whether an operand is
a register or memory. AArch64 is load/store, so its backend reads an operand
into a scratch register whenever the allocator left it in memory. x86-64 gets
overflow from a hardware flag and division faults from the hardware; AArch64
sets the flag with `adds`, checks multiplication against the high half of the
product, and has to reject a zero divisor itself because `sdiv` does not fault.
The frame is upside down between them: x86-64 addresses locals below `rbp` and
pushes stack arguments, AArch64 addresses them upward from `sp` and reserves an
outgoing-argument area at the bottom of its own frame, because `sp` anchors the
locals and cannot move between two statements.

Agreement is checked rather than assumed. `scripts/cross-check.sh` compiles the
whole corpus for both targets, runs the second under `qemu-aarch64`, and
requires identical stdout and exit status, including for the programs that
panic. A separate ABI conformance program links Slopium functions against a C
caller built by the platform toolchain, with more arguments than either
register class holds, so the two only agree if both placed them where the ABI
says.

## Objects

A backend does not produce text. It produces a stream of items — sections,
labels, symbol attributes, data, and instructions — and that one stream is
either rendered as assembly or encoded into a relocatable ELF object. Both
readings come from the same description of the program, so there is nothing for
them to disagree about, and an instruction with no encoding is a compile error
in the compiler rather than a surprise at assembly time.

`asm` owns the half neither architecture decides: section identity, label
scope, symbol binding, and the layout pass that turns labels into addresses and
then into either patched bytes or relocations. A branch to a local label *in
the same section* is arithmetic the compiler can do; a call, or an address
anywhere else, is left to the linker under the same rules a linker expects.
`elf` turns the result into a file, and knows only three things per
architecture: the machine number, which relocation type spells each fixup, and
what a section of instructions is aligned to.

A section's *kind* is a closed set — code, constants, and the empty
`.note.GNU-stack` marker — and how many sections of a kind an object has is
not. A backend obtains one by asking for a kind and naming a function, never by
spelling a string, so the flags and the alignment come from the kind and the
object writer can still see every section that exists. That is what lets a
function own the `.text` its code sits in.

Linking is still the system linker's. It is what knows where the C runtime
lives, which dynamic loader to name, and how the platform starts a process —
none of which is a code generation question.

The link is asked to keep only what a program uses. The runtime is two C files
of every helper the language might call, so they are compiled with a section
per function and linked with `--gc-sections`: a program that never makes a
slice does not carry `sl_rt_slice_*`. That only ever removes unreferenced code, so it
is unconditional. **A Slopium function is granular the same way**: it owns the
`.text` its own code sits in, so a library module a program takes no longer
brings whatever that module calls. A module is still emitted whole — `emit` is
per module — and the linker is what drops the rest, which is why `basics`
defines seventy-three functions across its objects and links twelve.

Each function's panic trampolines sit inside its section rather than at the end
of a shared one. A trampoline is two or three instructions and only the ones a
function's arithmetic can reach are emitted, so the cost is small and it is
dropped along with the function it serves. The reason it is not shared is that
AArch64 reaches one with a 19-bit conditional branch: within a section that is
a displacement the compiler works out, and it can say so at compile time when
it does not fit, whereas across sections it becomes an `R_AARCH64_CONDBR19`
that no linker will supply a veneer for.

**That branch is also a ceiling, and it is per function.** A 19-bit word
displacement reaches 2^18 words in either direction, so **one function's code
must stay under 1 MiB on AArch64** — every checked operation branches forward
to the trampoline at the end of its own section, and a `while` or an `if`
branches within it. A module and a program are unbounded; only a single
function is not. Before `D-116` moved the trampolines the distance was to the
end of the module's whole text, which grew with the library and was a real
cliff; a megabyte of one function is not one anybody has met. A function past
it is refused with `SL0502` naming the function, because the alternative is
`SL0700` from the object writer — an internal error advising a person to
assemble the program by hand, which fails the same way for the same reason —
or, on the assembly path, a message from `as` about a branch nobody wrote. The
real fix is branch islands or condition inversion, and `D-155` records why
neither is this release's work. Stripping the symbol table is a choice, because it removes
the mangled `sl_fn_*` and runtime names a debugger needs — so it is a flag
(`slopic --strip`), not something the compiler decides. A test body is code
only the harness reaches, so a build without `--test` does not emit it at all,
which is also why `sl_rt_test_result` is absent from an ordinary binary. The two
trap messages are emitted the same way: `"division by zero"` and `"integer
overflow"` are written only when a check can actually reach them, so a program
with no division carries neither string nor trampoline. Which trap a function's
arithmetic can reach is decided once, in `lowering::trap_usage`, so the two
backends cannot disagree about it (`D-025`). `slopic` and `slopium` link through
the same flag list (`slopic_core::cc_flags`), so a package binary and a
standalone one shrink alike. Together these take a small program from roughly
22 KB to 14 KB on disk.

`slopic` is mechanism, not policy: it has `--optimize`, `--debug`, `--strip`,
and `--panic-abort`, and no notion of a "release" — it does not decide when to
optimize, strip, or drop panic messages, only how. The manager holds the policy.
A `Slopium.toml` profile sets `opt-level`, `debug`, `strip`, and `panic`, and
`slopium` resolves each into the flag it passes; `strip` defaults to the
opposite of `debug`, because a binary you can debug and one you ship are opposite
intents. The build cache hashes the resolved answers, so flipping any of them in
the manifest rebuilds.

`panic = "abort"` is the one that removes checks' *messages* without removing
the checks. A trap still fires — the bounds, the overflow, the zero divisor are
all still tested — but the trampoline calls a message-less `sl_rt_abort` and the
runtime is compiled with `-DSLOPIUM_PANIC_ABORT`, which routes its own failures
through the same bare exit. The result carries no error strings and does not
pull in `fprintf`; it also says nothing when it dies, which is why the default
is `"message"`. Removing a *check* is never on the table: a skipped bounds or
allocation test trades a few bytes for undefined behaviour, which no build
profile is allowed to ask for.

Two things send a build back to the platform assembler. Debug information is
one: line tables are built from the `.file` and `.loc` directives, and the
object writer emits no DWARF. The other is `SLOPIUM_OBJECT_WRITER=external`,
which exists so a bug in an encoder has a way around it that is not a different
compiler.

The encoders are checked against the assembler rather than trusted.
`scripts/object-check.sh` compiles the corpus both ways for both targets and
compares the results: byte for byte on AArch64, where fixed-width instructions
make that achievable, and instruction by instruction on x86-64, where this
compiler always uses a 32-bit jump displacement and the assembler shortens the
ones that fit. Relocations and symbol tables are compared on both, and both
objects are linked and run.

`Analysis` combines syntax, diagnostics, optional typed HIR, and a semantic
symbol/occurrence index. `slopium-lsp` discovers `Slopium.toml`, overlays all
open unsaved buffers on the package source tree, re-runs package analysis, and
maintains cross-file definitions, references, rename targets, completion, and
UTF-16 span translation. Editor analysis requires an executable entry point
only for the package entry module. An entry named `lib.slp` and a package that
defines `[language-items]` are analyzed as libraries, so they do not receive a
spurious missing-`main` diagnostic.

Completion reads the lossless tree at the cursor as well as the semantic index:
a `take` suggests the named module's exports without qualification, a qualified
path suggests only that namespace's members, type and field positions narrow
to types and struct fields, and expression positions filter by the typed
prefix and lexical scope. The document's local and pattern bindings are
indexed from the lossless tree, so completion continues while a form is
unfinished or package analysis has stopped at a syntax error; the last
successful per-context workspace index supplies module exports until the next
one builds, and module summaries are rebuilt from the files that did parse when
package analysis cannot produce them. Items carry a `textEdit` replacing the
word under the cursor, so the inserted name is the unqualified or qualified
spelling the context expects.

## Packages and incremental objects

`slopium` resolves an acyclic graph of path and bundled-toolchain
dependencies into a set of packages, each identified by name and version and
appearing once however many dependents reach it. A package's namespace is its
name, so the key in `[dependencies]` must be the package name. The resolved
graph is written to `Slopium.lock`.

Several packages may share one workspace: `[workspace] members` at a root
manifest that need not define a package of its own. A workspace has one
`Slopium.lock` and one `target/`, and resolution covers every member at once, so
building one member cannot rewrite what another recorded. A member reached as a
`path` dependency resolves to that member rather than being read again, which is
what lets it inherit `version` and `[dependencies]` entries from the root. A
lone package is loaded as a workspace of one, so there is one code path rather
than two.

Resolution, the manifest schema, semantic versions, workspaces and the lockfile
live in `slopium-manifest`, which both `slopium` and `slopium-lsp` consume — the
editor and the build cannot namespace a module differently. The bundled library
itself lives one level lower again, in `slopium-std`: the sources are ordinary
`.slp` files under `std/`, and the compiler hands them to name resolution while
the manager hashes them into the lock, so those two cannot disagree about what
the library contains (`D-076`). There are two bundled packages — `core`, which
carries `Option`, `Result`, `string`, `builder`, `fmt`, `float`, `map`, `set`
and the language items, and `std`, which
carries `io`, `process` and `fs`, depends on `core`, and re-exports its
language items through a `prelude` module so that exactly one direct dependency
ever declares them (`D-082`). `std:string` re-exports `core:string` for the
same reason (`D-083`): a package that depends on `std` has no name for `core`. The language server
analyzes an open file as the member that owns it. `slopic` still types
and lowers the package as one semantic unit, then emits only the selected
owner module for each object invocation. Generated function/type/drop/clone
symbols use deterministic global names so objects link independently.

Library formatting (`D-186`) uses that ordinary static dispatch. `core:fmt`
imports `core:builder` but never `core:float`; the float module owns the `f64`
implementation and may import `Display`. `std:fmt` re-exports the canonical
protocol, while `std:io` specializes generic `print`/`println` over borrowed
values. Each printer renders one owned string before the existing length-aware
runtime call, with no new ABI or hosted dependency in `core:fmt`. This includes the
extra render/copy for a `String`, and `write-f64` keeps its own intermediate
string allocation. Old numeric helpers use byte output directly; old float
helpers preserve their string boundary instead of creating unused IO-owned
`f64` specializations. Concrete boolean helpers keep their digit spelling.

`display-check.sh` inspects actual separate-module executables in both profiles
and targets: integer-only output must omit float formatter symbols, while an
`f64` positive control must contain them. It also checks output and records
text sizes. This proves module-level isolation, not per-function dead-code
elimination. The ordinary compiler/header graph also supplies formatter symbols
to the language server; neither editor keyword tables nor compiler builtin
lists grow just because a library exports `Display`, `write` and `render`.

Static traits (`D-184`) are collected with module headers. Resolution preserves
canonical trait/member names through imports and re-exports, records each
nominal declaration's canonical package owner, and keeps contextual `Self`
inside signatures and implementation bodies. Coherence includes private
implementations in all selected modules; import order cannot select a winner.
Exported required signatures cannot expose private nominal types. The compiler
uses the supplied graph namespaces, never manifest discovery or network access.

Semantic analysis checks exact method sets/signatures, borrowed receivers,
package ownership and uniqueness of each concrete trait/type pair. Generic
bodies carry only their declared capabilities, including when unused. Trait
member calls and function references retain a receiver type until ordinary
specialization chooses the concrete method. Ground applications are compared
through canonical type-instance identities, not encoded-name parsing. Methods
become ordinary functions owned by their implementation module before MIR;
there is no runtime dictionary, vtable, new instruction or ABI. Both encoders,
module-by-object links and freestanding builds therefore use existing call,
borrow and function-value paths. Ordinary traits do not change clone/drop policy.

The canonical `core:clone:Clone` capability (`D-191`) has structural evidence
rather than user implementations. `sema_clone.rs` computes a fixed point of
stored-field parameter requirements for nominal shapes. It substitutes only
required arguments, preserving phantom parameters and terminating on growing
recursive applications without expanding their instance graph. Builtin `clone`
checks the referent against that evidence; generic bodies cannot defer missing
bounds to specialization. A lambda's owned captures must also satisfy it,
preserving the clonable environment contract behind the erased `Fn` signature.
Function argument/result types, slice elements and pointer referents are not
owned captures. Existing borrow-storage/escape checks remain independent.

The compiler validates the canonical core trait and private `copy-value` helper
signatures before using their protocol. Aliases preserve identity. Qualified
method calls and function references target the checked ordinary helper before
MIR, retaining normal specialization and module object ownership. No new clone
instruction, runtime dictionary or backend-specific rule is involved. Concrete
builtin cloning remains usable without the protocol import; only generic
parameter evidence depends on canonical declared bounds.

The sealed `std:io:OwnedFd` language item (`D-194`) is a canonical named leaf,
not an empty allocated record. `sema_resource.rs` checks its nongeneric empty
SDK declaration and exact private extern rows with std package provenance;
package analysis rejects FD-bearing SDK exports before wrappers can expose raw
adoption. Construction and record patterns are refused. Structural Clone's
fixed point marks the leaf impossible, propagating only through stored fields.
The descriptor ABI entered in compiler protocol `9`; current protocol `10` also
carries explicit disabled-module diagnostic origins (`D-204`).

MIR retains normal affine liveness and `D-185`'s initialized-owner flags. Zero
is a valid active descriptor, never a heap-null test. A borrow is a slot address
(or a field address in a borrowed aggregate), not the word itself; the private
C number-access row loads that word. Shared lowering chooses `sl_rt_fd_drop`
for cleanup independently of any struct helper. Both backends omit ordinary
record glue for this leaf and omit clone helpers for transitive owner-bearing
aggregates. Helper absence alone is not evidence that copying is legal: the
shared clonability predicate and MIR clone/construction checks guard that split.
Container drop callbacks still release every initialized element, including fd
zero. Normal pattern consumption moves/drops fields then frees only the wrapper.

Argument lowering stops immediately when an argument leaves its loop or
function. The exit already releases abandoned temporary owners; neither a
subsequent argument nor an arity-short direct/indirect call is emitted on that
path. This also covers unit-valued arguments without inventing a missing word.

Consuming operands also stay in guarded, stable slots while later operands
are evaluated. Their flags are cleared only at the receiving call or aggregate
construction, not when an earlier source binding is marked moved. An abandoned
receiver releases its initialized arguments/fields/elements. Struct/enum
construction opens a nested pending-owner region, without extending borrowed
lifetimes. Only borrowed sites carry provenance for reference-valued breaks;
a consuming operand cannot escape by borrowing its already moved binding.
The last consuming operand requires no flag because no source expression is
left to abandon that receiver before transfer.

Resource drops remain observable under optimization. The dead closure allocation
exception is restricted to `Fn`-typed, capture-free blocks, never descriptor or
ordinary record locals; the existing owned-capture proof prevents erased owner
captures. Native counter tests cover both profiles, aggregate/container drops,
fd zero, overwritten and abandoned owners, normal exits and fallible close
followed by number reuse. The runtime cleanup primitive preserves the previous
error state rather than replacing an operation's error during temporary cleanup.

Source indexing retains the source member's canonical identity even after its
call becomes an implementation function. Trait qualifiers and member names
have separate source ranges for navigation and rename; aliases keep their local
qualifier. Formatter body grouping and Neovim syntax/indent/snippets recognize
both declarations, and LSP lists and member completion use the same identities.

Object cache keys include the selected module body plus every module
interface. A body-only change keeps independent objects fresh; an interface
change invalidates consumers. Generic owner modules additionally include
consumer bodies because their reachable concrete instance set can change.

A module's interface is everything a *consumer's object* can depend on, which
is more than its signatures. A `const` is inlined at every use (`D-121`), so
its value is interface: a dependent that does not rebuild keeps the old number
compiled into it. Initializer structure is serialized without source spans,
including constant references, import bindings and untaken branches (`D-178`).
Every module's interface contributes to the object key, covering transitive
constant changes. A `comptime` function's body and lexical imports are also
interface (`D-179`), covering transitive required calls at unchanged signatures.
Trait signatures, function bounds, implementation bodies and their lexical
imports are interface too (`D-184`): changing any can alter a consumer's method
selection or specialization. These structures exclude source spans. Module
selection occurs first, so an excluded target implementation contributes neither
coherence nor cache interface. Unrelated ordinary bodies remain excluded.
A `deprecated` annotation is interface
too, because the caller
is what warns. An `inline` annotation is not, because nothing inlines
across a module boundary (`D-122`).
Objects live under `objects/<package>/`, because two members can compile a
module of the same name.

A package's test harness carries that package's tests only. A dependency's
tests belong to the dependency: codegen emits a test body only in the object
that owns it, so collecting a dependency's tests would leave the harness calling
functions no object defines. The same rule holds one level down: every
module of a `--test` build emits the tests it owns, and the entry module's
object holds the harness alone (`D-156`).

A package with immutable bytes records a `checksum` in the lock — the digest of
its archive, a ustar tar with timestamps, owners and entry order removed so that
the same tree always hashes the same (`docs/packaging.md`). `slopium package`
writes one; `slopium vendor` copies such packages into a vendor directory
through the content-addressed store in `$SLOPIUM_HOME`, where an archive is
verified before it is unpacked. A vendored copy is checked on every build by
re-archiving it. Replacement is invisible to resolution: a replaced package
keeps its identity, its source and its lock entry, so vendoring cannot change
what a project resolves to.

A git dependency is fetched by running `git`, which the manager treats the way
it treats `cc`: an external program that already knows about transports and
credentials. What comes back is `git archive` of the resolved commit, normalized
into that same archive format and stored under its digest — so a fetched package
is the same kind of object as a published one, and the lock records the commit
*and* the digest. Resolution pins a full commit and never asks again: a
dependency the lock names is not re-resolved, which is what makes a moved branch
unable to move a build. The compiler is still handed a directory, so nothing
below the manager knows a repository was involved.

A registry is a static index tree and an archive next to it, reached over
`file://` or through `curl`. It is the first source offering more than one
version of a package, so it is what puts weight on selection: the resolver takes
the newest version a requirement allows and backtracks when that makes some
other requirement unsatisfiable. Candidate requirements come out of the index,
because downloading every candidate to read its manifest is the cost an index
exists to avoid — and what is downloaded is then checked against both the entry
that selected it and the digest it was published under. Again the compiler is
handed a directory in the store, so the resolver is the only part of the system
that knows registries exist at all.

Signing sits at that same boundary, and at one point inside it. `slopium
publish` writes an Ed25519 signature over a statement naming the package, its
version and its digest — never over the digest alone, which would be
transplantable — into the registry beside the archive and into the index line.
Consumption is a policy of the consuming checkout: `[registry.<name>]
trusted-keys` lists who may sign, an empty list checks nothing, and there is no
trust on first use to make the first download a decision. The check happens in
the one function that turns a resolved package into a directory, so it runs on
every build rather than only on the download that filled the store, and adding a
key takes effect immediately. Nothing about it reaches the compiler either.

`lib.buildSlopiumPackage` inverts the direction: Nix reads a `Slopium.lock` this
resolver wrote and turns it into fixed-output derivations keyed by the very
checksums it recorded, then builds `--offline --locked`. There is one resolver
and it runs once, which is why the two build paths cannot disagree about a
graph.

## Runtime boundary

Generated programs link a small C runtime through the `sl_rt_*` ABI — version
1, additive under `D-108`: a later minor version may add symbols and may not
change or remove one. Every symbol, its signature and its ownership rule is
listed in `docs/runtime-abi.md`, and `scripts/runtime-check.sh` compares that
list against what each built runtime object exports, both ways. The runtime
provides allocation, strings, owned lists/arrays, borrowed slice descriptors,
printing, input, files, and process arguments. It does not evaluate source or
own language semantics, and since v0.5.3 it does not format or parse a number
either — that is Slopium, in `core:string` (`D-086`, `D-087`). A float is the
same: `sl_rt_f64_bits` and `sl_rt_f64_from_bits` reinterpret one machine word
and do nothing else, and every digit of a decimal expansion is computed in
`core:float` (`D-097`). Generated clone/drop helpers recursively copy and destroy
collection elements, structs, and enum payloads.

It is two translation units, and the seam between them is the boundary a
freestanding program would sit on (`D-066`).

`runtime/slop_rt_core.c` is the strings, the lists, the slices and the failure
paths. It includes no hosted header and calls exactly four symbols it does not
define: `sl_rt_alloc`, `sl_rt_free`, `sl_rt_abort` and `sl_rt_panic`
(`D-080`). The split is deliberately not "core never allocates" — a kernel has
an allocator; what it does not have is libc. So core is the code and hosted is
the providers.

`runtime/slop_rt_hosted.c` defines those four over `malloc`, `free`, `exit` and
`fprintf`, and adds stdio, `argv`, `getenv` and whole-file reads and writes
(`D-084`).

A hosted call that can fail has one channel for its result and none for its
error, because the FFI vocabulary has no out-parameter and no struct return.
So the hosted half keeps a status slot: every such call clears it on the way in
and sets it to an `errno` on the way out, `sl_rt_last_error` reads it, and the
library turns it into an `Option` or a `Result` in the form immediately after
the call (`D-085`). Zero is success, a positive value is an `errno`, and `-1`
is end of input. The slot is thread-local (`D-108`): threads arrive after 1.0,
and a symbol's storage class cannot move once the ABI holds, so it moved first.

Which units link is the environment's to say, and the environment is the
target's default overridden by `slopic --freestanding` (`D-081`). It decides
four things and no others: the runtime units, whether the `main(argc, argv)`
wrapper is emitted at all, whether a lone file's default library is `std` or
`core`, and what the link says — `-nostdlib -nostartfiles -static -no-pie`
beside the freestanding compile flags (`D-117` widens `D-081` by that fourth
one). `x86_64-unknown-none` is the row that supplies it, so a freestanding build
is a `--target` and not a mode; the override remains for the two hosted triples,
which is how a freestanding AArch64 object is still checked before there is a
freestanding AArch64 target.

The layout is the program's. `[build] linker-script` names a script inside the
package and the manager passes it as `-T`; without one the link takes the
toolchain's default. The entry point is the program's too, because no wrapper is
emitted: a freestanding program supplies `_start` — through `[package]
c-sources`, which has always handed a `.s` to `cc` and now has a fixture saying
so — and reaches its own entry by the name that entry links under. A program's
`main` keeps its bare name where every other function is qualified by its
module, so that name is `sl_fn_6d61696e`, and it is the seam a boot stub is
written against.

`scripts/core-check.sh` is the check that makes this real rather than
aspirational. It builds a `core`-only program — one that sends its answer out
through `core:string` and `core:float` and reads it back, so the string and
float libraries are covered too (`D-083`, `D-097`) — links it against
`slop_rt_core.o` with `-nostdlib` and a supplied
`_start`, requires `nm -u` to show nothing but the four hooks, and runs it.
This existed before any freestanding target did, on purpose: the ABI now
written down in `docs/runtime-abi.md` would otherwise have frozen a half
nothing had ever linked, which is freezing a guess.

It then links the same program a second time and lets the compiler write the
command line, over `x86_64-unknown-none` and with no `--library`, so that the
hand-written link and the shipped one have to agree about the flags and about
the entry point. `tests/projects/freestanding` makes the same claim about a
package, where the linker script and the entry stub come from a manifest.

`scripts/kernel-check.sh` is where the environment stops being a set of flags
and becomes a machine. It boots `tests/projects/freestanding/kernel` under
`qemu-system-x86_64`: a multiboot stub enters in 32-bit protected mode, zeroes
`.bss`, identity-maps the first 8 MiB, switches to long mode and calls
`sl_fn_6d61696e`, and the Slopium above it writes the VGA text framebuffer
through a volatile `(Ptr u16)` at `0xB8000`, **reads it back through the same
pointer**, and sends what it found out of a serial port through a UART driver
written in Slopium over an `extern` pair of port instructions. Port-mapped I/O
is the one thing a raw pointer cannot express — it is a separate address space
that no address names — so `in` and `out` cross the C boundary rather than
becoming operators, which keeps `lowering.rs` target-neutral (`D-025`).

The image QEMU is handed is a 32-bit re-wrap of the linked kernel, because
QEMU's multiboot loader refuses a 64-bit one. `objcopy` rewrites the container
and nothing else; the contents and the entry stay where the linker script put
them, and every address fits because the whole image lives at 1 MiB — which is
also what keeps the small code model the compiler emits correct, there being no
`-mcmodel=kernel` to offer. Interrupts are never enabled and no IDT is ever
loaded, which is what makes the red zone sound: only an asynchronous push could
corrupt it.

Generated hosted executables use a small C ABI `main(argc, argv)` wrapper.
Language functions, including the user `main`, retain compiler-mangled symbols.
Unrecoverable runtime errors print a normalized message and exit with status
101.

The host `cc` is used only to assemble and link emitted assembly. No LLVM,
Cranelift, VM, or interpreter is involved.

## Compact builder storage

`D-167` defines `core:builder:Builder`: complete numeric words live in an
ordinary `List u64`, zero to seven remaining low-byte-first bytes in a scalar
`tail`, and logical byte length in `used: i64`. Ordinary collection widths,
headers, generic glue and the compiler's ownership rules are unchanged. The
qualified type and public function names are preserved; replacing public
`bytes` constructor/field patterns is the explicitly approved migration.

The fields remain constructible. Every builder function validates nonnegative
length, exact complete-word count and zero unused tail bits before unchecked
access or payload growth. Logical addition rejects negative length and signed
overflow before mutation. Division by eight needs no overflow-prone rounding
addition. List capacity keeps its checked four-element initial capacity and
doubling policy. Ordinary structural clone/drop copy and release owned fields;
they do not interpret logical byte metadata, so even forged metadata does not
turn the list into a raw pointer owner. Library operations reject that state.

Byte writes combine the scalar tail and push only when it completes. Piece
writes load metadata once, share the scalar invariant validator, check logical
addition and initialize one word per completed word. The exclusive C borrow
begins after list growth; `sl_rt_builder_pack_words` sees sized words and old
tail/count, replaces newly completed words and returns the new tail. The owner
is valid again at return. No other owner operation runs during the temporary
payload borrow; the source String remains borrowed and unchanged. Empty pieces
still validate metadata but make no pack call. One reserve per piece remains
deferred; no owner-header FFI or new compiler builtin is assumed.

Integer writes retain `D-166` quotient-first emission. A public operation
validates once and checks room for every byte before emitting a sign or digit.
Unsigned magnitude or signed sign-plus-magnitude needs at most twenty bytes;
near the signed length limit the exact decimal width is counted before any
mutation. Private recursion then writes without validating per digit.
`core:float:write-f64` keeps the same qualified Builder parameter and passes its
formatted temporary String through the same checked piece writer.

`size` validates and returns logical bytes. Consuming `build` validates before
creating a shared slice of the words. `sl_rt_string_from_words` checks count,
length, pointers and tail padding before allocation or reads, allocates a fresh
String header and `used + 1` bytes, decodes each full word with eight explicit
unsigned-byte stores, then the partial tail and NUL. Length excludes NUL and
capacity includes it. The source slice and consumed word owner drop normally
after the copy. There is no transfer of the list allocation, native-endian byte
view, mutable String header or retained source pointer. Existing runtime ABI
symbols remain, including the legacy word-per-byte writer and converter.

Module interfaces already include struct field names/types, and module object
keys include every interface, including bundled modules. The cache regression
changes Builder-shaped fields with an unchanged compiler and clone consumer,
requires the consumer stamp to change and checks its output, then checks a
fresh repeated build. Bundled library source hashes also change and the
consumer digest is regenerated serially; no cache format or release version
change is required for this representation migration.

The actual-module storage checker verifies both target/profile pairs, invalid
public states across size/writes/build, arithmetic failures, ownership loans,
clone/drop, native memory tools, core-only hooks and exact growth/pack counts.
Reference bytes use independent String operations. Runtime finalization checks
use exactly sized word allocations over 4098 lengths, verify every output byte,
header/NUL/source preservation, and read results after releasing inputs.
External builder/string/float fixtures cover the qualified public API; the old
constructor fixture and matching diagnostic snapshots make the breaking field
change explicit. Complete strict verification and actual production measurements
remain gates for each implementation change.

Concrete generic fields of ordinary structs and enum variants are normalized
before checking function bodies, just like function signatures. Constructors,
field reads and nested patterns therefore agree on materialized type identities;
post-monomorphization normalization is not a substitute for this earlier check.

Editor analysis distinguishes a standalone module from a package entry (`D-189`).
The LSP supplies bundled sources to standalone package analysis, preserves source
overlays, and publishes resolution/read failures as context errors instead of
running a second semantic pass without dependencies. Bundled sources are existing
verified store checkouts; source text accompanies every navigation URI. The
compiler still receives explicit roots only. Module operands in `take` have their
own current lossless spans and resolve through the same target-selected source
map, with global-before-package-relative namespace precedence (`D-198`). They
navigate to the source file's start, not a synthetic value/type declaration;
ordinary imported symbols keep their own declaration ranges. Unknown modules or
unavailable context do not fall back to guessed paths or stale completion maps.
Saved-file fallback delegates project selection and offline resolution to manager
`check --read-only`, and filters structured diagnostics by source file before
mapping byte offsets into the buffer.

Editor source membership uses physical paths, including a new file's nearest
existing ancestor and missing suffix. Client URIs remain the keys for overlay
text, diagnostics, symbol occurrences and navigation; escaped path spellings
are not replaced by canonical URIs. Canonical manifest identities coalesce
project contexts, and target/dependency overlays use the same matching. No
source file, missing directory or lock is created to obtain an identity.


## Bounded reusable byte storage

`D-195` adds a library-owned `core:bytes:Buffer`, canonically re-exported by
`std:bytes`, without compiler layout changes. Its ordinary `List u64` length
counts initialized backing words, not visible bytes. Separate used/limit fields
are checked before each public operation: `0 <= used <= limit <= max-size`,
`ceil(used/8) <= words.len <= ceil(limit/8)`. Quotient/remainder rounding and the
aligned signed maximum keep both word planning and capacity multiplication safe.
The initialized public capacity is clamped to the limit, not the allocator's
hidden geometric reserve.

Clear/truncate retain initialized words; indexed reads still check logical
length. Recoverable preflight errors occur before mutation or growth. Piece
append lends only initialized exclusive payload to `sl_rt_bytes_pack_words` and
publishes length afterward; the helper replaces numeric bytes while preserving
prefix/spare data, never resizes the header or retains a pointer. Immutable
snapshots mask stale tail bits and copy through the existing allocated Slice
and String ABI. Normal structural Clone/drop handle retained storage and do not
trust logical metadata to decide which memory to free. No new ownership rule,
MIR primitive, aggregate loan view or generic narrow collection follows.

`core:io` owns portable fieldless operation/category tags and a four-field Error
record, canonically exported by `std:io`. Buffer failures are local (raw code
zero, completed count zero); later hosted operations must snapshot raw OS cause
and cumulative progress before allocation or cleanup. Records and Result keep
normal heap costs. This byte/error foundation (`D-195`) did not change `D-194`'s
private descriptor guard or add syscalls. The subsequent `D-196` delivery below
admits reviewed immediate I/O, but still no retry/deadline loop.


### Immediate descriptor transport

`D-196` narrows the package-level resource export guard for four exact ordinary,
nongeneric canonical SDK functions. Extern substitutions, malformed signatures,
private hook aliases and other FD-bearing SDK wrappers remain rejected before
semantic analysis. The descriptor FFI predicate admits only two additional
exact private borrowed read/write rows. Existing owner representation, MIR,
initialization flags, cleanup effects and encoder rules are unchanged. Object
and differential fixtures exercise the new calls on both backends.

The hosted bridge acquires nonblocking CLOEXEC pipes atomically, captures errno
before signal cleanup/allocation and touches only checked initialized payload.
The Slopium wrapper validates Buffer metadata/ranges, reserves before reading,
and publishes only actual positive progress. The write bridge masks SIGPIPE in
the calling Linux thread and preserves pre-existing pending state; control-plane
restoration failure panics rather than returning an altered signal environment.
Syscall and signal fault injection belongs to test links, not shipped hooks.

There is no hidden retry, global signal handler, descriptor registry or general
Writer/Drop facility. The subsequent waiting module depends on this raw layer
without a reverse import; it is not implemented or exported by this delivery.

The public-operation cost oracle links real compiled Slopium wrappers, interposes
only native calls/allocator hooks, and accounts for every allocation and free.
It checks 23 paths in each profile/target, including captured error construction,
short progress, no-op/EOF, cold reserve, consuming close and fd0. The allocator
deliberately changes both errno and the runtime error slot; the returned Error
must retain the earlier cause. An extra-allocation negative control must fail.
Current requested-byte costs (excluding caller setup, not an ABI guarantee):

| Public operation | Allocations | Requested bytes |
| --- | ---: | ---: |
| Single write / successful close | 1 | 16 |
| Warm read with data | 2 | 32 |
| Read NoOp / EOF | 2 | 24 |
| Local or native error, without growth | 2 | 48 |
| Read error after cold reserve | 4 | 128 |
| Read data after cold reserve | 4 | 112 |
| Pipe success / failure | 4 | 112 / 128 |

These costs include Result, ReadOutcome, Error, temporary acquisition storage
and reserve as applicable. A warmed backing buffer does not make the complete
public call allocation-free. Both allocation and descriptor ledgers must be
empty after the full owner scope, including errors and descriptor zero.


### Waiting descriptor transport

`D-197` adds exactly five nongeneric SDK export rows and one borrowed-word wait
FFI row; the existing provenance/shape predicates remain the boundary. No owner,
MIR, cleanup, aggregate, optimizer or instruction encoding representation changes.
The embedded module registry names `io:wait`; source and bundled archive paths
map the separator to `io/wait.slp`, retaining all flat module paths unchanged.

The C bridge validates the cancellation FIFO and uses poll with zero requested
cancellation events, observing sticky HUP rather than draining bytes. Checked
monotonic conversion and rounded/clamped remaining time retain one absolute
deadline through interruptions. Cancellation is checked before expiry and data;
readiness is not a data/error category. Native statuses are private scalars, not
public enum ordinals. The Slopium module layers retries and cumulative write-all
progress over the unchanged immediate operations and relabels failures with the
outer operation. Payload validation and no-op paths precede policy checks.

The independent native oracle wraps poll, fortified `__poll_chk`, monotonic time
and metadata queries without disabling hardening; checked spans remain checked.
Public compiled wrappers have 23 injected fault/cost paths, ordinary and fd0
owner ledgers, captured-cause checks during allocator slot clobbering and exact
allocation/byte assertions. Write retries check every suffix and the unchanged
deadline. Three native mutation controls and an extra-allocation control must be
rejected; baseline and exact ordinary/fd0 leak controls retain memory-checker
sensitivity. Native sanitizer/Valgrind and both-profile ARM/QEMU runs remain
required before acceptance, not assumptions from source inspection.


Current measured waiting costs exclude caller setup and include ordinary Result,
Error, ReadOutcome and retry wrappers; they are not ABI guarantees. A six-byte
write-all completed in three two-byte writes makes10 allocations/160 requested
bytes; two transient retries make16/288. Cancellation, timeout or native wait
failure after two bytes makes9/192, with completed2. A single short waiting write
makes3/48. Warm EOF makes4/56; warm native read failure4/80; read cancellation or
expiry4/96. Empty read makes2/24; empty write/write-all1/16. All backing growth
and Error constructions remain ordinary allocations; warmed storage alone does
not imply a zero-allocation public operation.


### Managed resolver boundary

`D-199` exposes checked hostname resolution through `std:net:wait` over a
versioned numeric pipe frame. The parent runtime retains at most one helper PID
per process, including pending reap, and waits in bounded admission slices using
`D-197` cancellation/clock helpers. Forked application bookkeeping is reset by
PID provenance. Helpers reset inherited handlers, close inherited FDs through
close-range or a procfs walk and exit without application cleanup/stdio flush.
The parent blocks SIGCHLD while it owns a live kill target, refuses auto-reap,
restores the original mask and never performs a blocking cleanup waitpid.

The public source row and private borrowed-cancellation FFI row are exact
compiler/SDK exceptions. No new resource type, adoption hook, backend instruction
or generic FFI relaxation is introduced. Ordinary sized exclusive List payloads
carry 320 endpoint words and two separate cause words. Outputs publish only after
complete frame+EOF, policy recheck and structural validation. EAI and errno are
captured before cleanup and remain distinct. Lists and Endpoint/Error records
still allocate; libc/NSS allocation inside the isolated helper is not bounded
by the 64-result publication limit. Hostname connection must carry this deadline
into subsequent TCP candidates; this resolver boundary is not that orchestration.

`std:net:wait:reap` explicitly drains the pending helper during quiescence or
bounded shutdown. It reuses admission's process-provenance, cancellation and
absolute-time checks without creating a child. Success proves no pending
managed child remains; interruption/expiry preserves accounted state. This is
a second exact public SDK row, not a global SIGCHLD handler or generic Drop.


### Numeric TCP native boundary

`D-200` extends the hosted boundary with checked numeric listen/accept,
local/peer query, borrowed shutdown and established-only connect. Endpoint
frames reuse the resolver's five-word numeric form, never a native sockaddr
layout. Acquisition sets nonblocking/close-on-exec atomically; failed setup
closes only the unpublished new descriptor after capturing errno. Query output
publishes a complete initialized endpoint rather than partial native storage.

Numeric connect reuses resolver cancellation validation and the descriptor
wait's deadline/readiness policy. Pending connect requires both SO_ERROR and
an established-peer query before publication; one unchanged deadline is checked
before acquisition/start and after the proof. Checked canonical SDK rows expose
socket acquisition without raw integer adoption; publication adopts the FD
before allocating its ordinary Result. Readonly endpoint frames use existing
Slice pointer-plus-length lowering, with no duplicate explicit length. This
numeric surface does not complete hostname orchestration.


### Hostname connection orchestration

`D-202` composes managed resolution and numeric TCP in `std:net:wait:dial`,
not a new native acquisition primitive. The wrapper borrows its hostname,
cancellation owner and absolute deadline, resolves once and borrows each
bounded endpoint in system order. Every numeric connect sees the same policy
arguments; failed attempts have already rolled back before the next call.
The first success moves the existing adopted owner into the result. Typed
`DialError` preserves resolver and I/O domains, stopping terminal policy/input/
resource/interruption failures and retaining the last other connection error.

Only one exact nongeneric canonical public descriptor SDK row is added.
Existing C ABI, private adoption hooks, loan rules and both backends' lowering
remain unchanged. Full-operation tests compile the real wrapper for both
profiles/targets; mutated wrappers reset budgets or change error domains and
must fail the same native oracle. This is sequential bounded fallback, not
parallel address racing, a new runtime or an HTTP timeout implementation.

## Package feature selection

`D-204` adds whole-module component activation to the manifest layer. One
backtracking workspace search unions active incoming feature/default requests,
closes acyclic prerequisites and adds newly enabled optional edges until the
graph settles. Each member receives its reachable projection of that same
activated graph. Inactive optional sources are not fetched or queried. Registry
index metadata carries the definitions and edge requests; all of it, including
inactive edges and source identities, is checked against the selected archive.

The manager expands disabled logical module subtrees into exact compiler module
exclusions before module-interface parsing and object generation. Both artifact
and object cache identities include sorted effective feature sets. LSP resolves
the same workspace graph offline and filters source files before reading,
parsing or indexing them. Named target modules are selected by their logical
name before feature gating, so renaming a file cannot bypass exclusion.

The lock stores non-default root requests separately from effective feature
closures. Normal graph-selection commands construct requests for selected roots;
source-maintenance commands preserve the recorded requests. LSP and read-only
saved diagnostics reuse that same intent, rather than trying to infer it from
the unioned effective feature sets. Frozen checks compare root intent before
following any newly activated optional source and final activation afterwards.

The compiler still never reads a manifest or resolves dependencies. Its source
inputs already contain the selected graph. `CompileOptions.disabled_features`
and CLI `--disabled-feature MODULE=FEATURE` add diagnostic origins only: an
`SL0450` missing-module error retains its import span and names the enabling
feature when an explicitly disabled subtree matches. The map does not activate
modules, affect typechecking, or introduce a feature predicate into the language.
