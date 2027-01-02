# Runtime ABI

Generated programs reach the C runtime through `sl_rt_*` symbols, and this
document is that ABI, at **version 1**: every symbol a program can reach, its C
signature, and who owns what across each call. Every `D-nnn` cited below is an
entry in [`decisions.md`](decisions.md), the project's decision log.

The rule the version number carries (`D-108`): **a later minor version may add
symbols, and may not change or remove one.** A signature, an ownership rule, a
layout and a storage class written here hold for as long as the toolchain does.
The list is additive rather than closed because what is absent is known to be
absent — threads, atomics — and what those need is permission to grow, not
permission to move what already links.

The list is kept honest by `scripts/runtime-check.sh`: it compiles each runtime
flavor, reads the defined `sl_`-prefixed symbols out of the object with `nm`,
and compares them against the fenced blocks below, both ways. A symbol the
runtime exports that this document does not list fails the check, and so does a
symbol listed here that the runtime does not export. The fenced blocks are
therefore normative, and every declaration in them keeps its name and opening
parenthesis on one line, which is the shape the check parses; the prose around
them says what a symbol list cannot.

## Conventions

A string crosses the boundary as a pointer and a length, never as a
NUL-terminated pointer alone, because a Slopium string may contain a NUL byte
(`D-079`). The runtime's own string buffer is NUL-terminated anyway, one byte
past `len`, as a courtesy to C code that reads it.

`SlString`, `SlList` and `SlSlice` are heap blocks the runtime allocates and
frees. Generated code holds them by pointer and reads into them directly — the
length at offset 0, the data pointer at offset 16 in a string or a slice and at
offset 24 in a list — so the layouts are part of the ABI, not an implementation
detail of `runtime/slop_rt_core.c`:

```c
typedef struct SlString {
    uint64_t len;
    uint64_t cap;
    char *ptr;
} SlString;

typedef struct SlList {
    uint64_t len;
    uint64_t cap;
    uint64_t elem_size;
    unsigned char *ptr;
    void (*drop_element)(void *);
    uint64_t (*clone_element)(uint64_t);
} SlList;

typedef struct SlSlice {
    uint64_t len;
    uint64_t elem_size;
    unsigned char *ptr;
} SlSlice;
```

A list element is one machine word wide as a value — an integer, or a pointer
to what the element owns (`D-107`) — and `elem_size` is its stored width. The
element helpers are `void (*)(void *)` and `uint64_t (*)(uint64_t)`, and either
may be null when elements own nothing.

A function value is a heap block the compiler lays out (`D-101`): the code
address at word 0, a drop helper `void (*)(void *)` at word 1, a clone helper
`void *(*)(const void *)` at word 2, then one word per capture. The two closure
symbols below dispatch through words 1 and 2, so that layout is ABI too.

A runtime failure — an index out of bounds, an allocation refused — is a panic,
not an error value: the hosted runtime prints `slopium runtime error:` and the
message and exits with status 101, and a freestanding one does what its hooks
say. Hosted entry points that can fail *recoverably* report through the error
slot instead (`D-085`), described with `sl_rt_last_error` below.

## The core runtime

`runtime/slop_rt_core.c` is the half a freestanding program can have
(`D-066`): strings, lists, slices, function values, the float bit casts, and
the failure paths. It exports the symbols of this section and no others, and
leaves nothing undefined but the hooks of the next one. The compiler emits
calls to the string, list, slice and closure helpers itself; the raw-byte
string primitives and the float pair are reached through `extern` declarations
in the bundled `core` library (`D-083`, `D-097`).

### Strings

```c
SlString *sl_rt_string_new(const char *bytes, uint64_t len);
uint64_t sl_rt_string_len(const SlString *string);
SlString *sl_rt_string_clone(const SlString *source);
void sl_rt_string_drop(SlString *string);
int64_t sl_rt_string_byte(const char *bytes, int64_t len, int64_t index);
SlString *sl_rt_string_slice(const char *bytes, int64_t len, int64_t start,
                             int64_t end);
SlString *sl_rt_string_concat(const char *left, int64_t left_len,
                              const char *right, int64_t right_len);
SlString *sl_rt_string_from_bytes(const int64_t *bytes, uint64_t count);
SlString *sl_rt_string_from_words(const uint64_t *words, int64_t count,
                                  uint64_t tail, int64_t used);
```

Every `SlString *` that comes out is a fresh allocation the caller owns and
eventually hands to `sl_rt_string_drop`, which takes ownership and accepts null
as a no-op. Every pointer that goes in is borrowed for the call, copied from,
and still the caller's afterwards. The four primitives over raw bytes are what
`core:string` cannot write for itself; `sl_rt_string_from_bytes` takes one
`int64_t` per byte, because the library builds bytes in a `(List i64)`, and
keeps the low eight bits of each. An index or range outside the length is a
panic, not an error value.

`sl_rt_string_from_words` borrows the compact builder's initialized numeric
words and scalar tail (`D-167`). It rejects negative `used`, a count unequal
to `floor(used / 8)`, a null word pointer with nonzero count, a length that
cannot include a NUL within `SIZE_MAX`, or nonzero unused tail bits. This
happens before allocation or a source read; failure panics with
`builder packed string bounds`. The input remains unchanged and borrowed.
Each complete word decodes to eight low-byte-first bytes using explicit
unsigned-byte stores, followed by the partial tail. The result owns a fresh
String header and byte allocation: length is `used`, capacity is `used + 1`,
and `ptr[used]` is NUL. This is one copy, with no source allocation transfer.

### Function values

```c
void sl_rt_closure_drop(void *closure);
void *sl_rt_closure_clone(const void *closure);
```

Both dispatch through the helpers inside the block, because the static type
says `Fn` and cannot say which closure. `sl_rt_closure_drop` consumes the block
and everything its captures own, and accepts null as a no-op;
`sl_rt_closure_clone` borrows the block and returns a new one the caller owns.

### Lists

```c
SlList *sl_rt_list_new(uint64_t elem_size, void (*drop_element)(void *),
                       uint64_t (*clone_element)(uint64_t));
void sl_rt_list_push(SlList *list, const void *element);
uint64_t sl_rt_list_len(const SlList *list);
void *sl_rt_list_get(const SlList *list, uint64_t index);
uint64_t sl_rt_list_try_pop(SlList *list, uint64_t *output);
uint64_t sl_rt_list_remove(SlList *list, uint64_t index);
uint64_t sl_rt_list_replace(SlList *list, uint64_t index, const void *element);
SlList *sl_rt_list_clone(const SlList *source);
void sl_rt_list_drop(SlList *list);
void sl_rt_builder_write_bytes(int64_t *elements, int64_t count,
                               const char *text, int64_t length);
uint64_t sl_rt_builder_pack_words(uint64_t *words, int64_t count,
                                 uint64_t tail, int64_t used,
                                 const char *text, int64_t length);
void sl_rt_bytes_pack_words(uint64_t *words, int64_t count, int64_t used,
                            const char *text, int64_t length);
```

`sl_rt_bytes_pack_words` borrows initialized numeric words exclusively for a
bounded reusable byte buffer (`D-195`). Unlike the builder helper, `count` can
include spare initialized words after a logical reset. Reject negative count,
used or length, overflowing `used + length`, a count smaller than the required
quotient/remainder-rounded word count, a byte span exceeding `SIZE_MAX`, a null
word pointer with nonzero count or null source with nonzero length. Failure is
`byte buffer append bounds`, before any source read or destination write.
Replace exactly `[used, used + length)` in low-byte-first numeric order, preserving
prefix and spare bytes even when old contents are nonzero. Empty input validates
but touches no payload. The caller supplies real, disjoint, initialized word and
source spans and owns both throughout; this helper does not allocate, resize,
retain pointers or publish logical byte length. It is an additive ABI-v1 symbol,
not permission to lend owner headers or a zero-copy read interface.

A list owns its elements. `sl_rt_list_new` returns an empty list the caller
owns; `sl_rt_list_push` copies `elem_size` bytes in and the list owns the
element from then on. `sl_rt_list_try_pop` and `sl_rt_list_remove` hand an
element out as one word the caller now owns — `sl_rt_list_try_pop` answers 0
for an empty list and 1 with the element left in `*output` — and
`sl_rt_list_replace` does both at once: the new element becomes the list's and
the old one becomes the caller's, so exactly one of them is the caller's before
the call and after it (`D-103`). `sl_rt_list_get` returns a pointer into the
list's own storage: a borrow, never freed by the holder, and invalid once the
list grows or drops. `sl_rt_list_clone` copies deeply through `clone_element`;
`sl_rt_list_drop` consumes the list, releasing each element through
`drop_element`, and accepts null as a no-op.

`sl_rt_builder_write_bytes` is the one list entry written for a library rather
than for the compiler (`D-145`): it fills the last `length` of the list's
`count` elements with the low byte of each source byte, which is how
the earlier word-per-byte builder copied long pieces in one call.
The caller has already grown the list — `count` is its length and `length` is
the piece's, so `count - length` is where the copy starts — because the buffer
rule above holds here too: C may not resize the list it was handed (`D-124`).
Its caller still pushes one element per byte before that call. Both counts
must be nonnegative and `count >= length`; otherwise the helper panics. An
empty piece writes nothing, so a null element pointer is valid when `count`
is zero. The source is borrowed for the call and may contain NUL or arbitrary
bytes; each byte is widened unsigned into one word.

`sl_rt_builder_pack_words` adds the compact bridge selected by `D-167`.
It borrows an exclusively writable array of `count` initialized numeric words
that the caller has already sized for the append. `used` and `tail` describe
the old logical bytes; `text` borrows exactly `length` source bytes. The first
byte occupies the low eight bits of a word, independently of native endianness.
Existing complete words remain unchanged; newly completed words are replaced,
and the result is the remaining partial tail with unused high bits zero.
The helper neither allocates, resizes an owner header nor retains pointers.

Before touching either pointer, it rejects negative `used` or `length`, signed
addition overflow, a count unequal to `floor((used + length) / 8)`, a null word
pointer with nonzero count, a null source with nonzero length, or nonzero
unused bits in the old tail. Failure panics with `builder packed append bounds`.
An empty append returns the old tail. Source and destination are disjoint live
borrows; NUL, high bytes and UTF-8 receive identical byte semantics. The owning
Slopium caller checks its old word count before growing and lending the new
array. The public builder uses this bridge for every nonempty piece. The
existing `sl_rt_builder_write_bytes` signature and behavior remain part of
ABI v1 for older callers, alongside `sl_rt_string_from_bytes`.

### Slices

```c
SlSlice *sl_rt_slice_new(const SlList *source, uint64_t start, uint64_t end);
SlSlice *sl_rt_slice_clone(const SlSlice *source);
uint64_t sl_rt_slice_len(const SlSlice *slice);
void *sl_rt_slice_get(const SlSlice *slice, uint64_t index);
void sl_rt_slice_drop(SlSlice *slice);
```

A slice is a borrowed view: the caller owns the descriptor and never the
elements, `sl_rt_slice_drop` frees the descriptor alone, and the descriptor is
valid only while the list it views is alive and un-grown. `sl_rt_slice_clone`
copies the descriptor, not the elements. `sl_rt_slice_get` returns a pointer
into the viewed storage, borrowed under the same terms as the descriptor.

### Floats

```c
int64_t sl_rt_f64_bits(double value);
double sl_rt_f64_from_bits(int64_t bits);
```

Bit reinterpretation of one machine word and nothing else: nothing is owned,
nothing rounds, no floating-point flag is read (`D-097`). Every digit of a
decimal expansion is computed above these, in `core:float`.

## The hooks

The core runtime calls four symbols and defines none of them (`D-080`). The
hosted runtime defines all four over libc; a freestanding program supplies its
own, which is the whole seam between a hosted build and a kernel.

```c
void *sl_rt_alloc(uint64_t size);
void sl_rt_free(void *memory);
_Noreturn void sl_rt_abort(void);
_Noreturn void sl_rt_panic(const char *message);
```

`sl_rt_alloc` may return null — core turns a null for a non-zero size into a
panic, so the hook does not have to. `sl_rt_free` must accept null. The message
handed to `sl_rt_panic` is a NUL-terminated static string, borrowed for the
call and never freed. A build with `panic = "abort"` routes every failure to
`sl_rt_abort` and never references `sl_rt_panic`, so such a program supplies
three; the check accordingly holds core's undefined symbols to a subset of
these four, and `scripts/core-check.sh` proves the seam by linking against
them with `-nostdlib`.

## The hosted runtime

`runtime/slop_rt_hosted.c` defines the four hooks above — over `malloc`,
`free`, `exit` and `fprintf` — and adds the symbols of this section. The
bundled `std` library reaches them through `extern` declarations, apart from
`sl_rt_args_init` and `sl_rt_test_result`, which the generated entry wrapper
and test harness call directly. A freestanding build links none of them:
everything below exists only where libc does.

### The error slot

```c
int64_t sl_rt_last_error(void);
```

Every entry point below that can fail recoverably clears a slot on the way in
and sets it on the way out, and the standard library reads it in the form
immediately after the call and builds an `Option` or a `Result` from what it
finds (`D-085`). Zero is success, a positive value is an `errno`, and `-1` is
end of input. The slot is thread-local (`D-108`): threads arrive after 1.0,
and a symbol's storage class cannot move once the ABI holds, so it moved
first — each thread already reads only what its own calls left.

### Single-attempt descriptor byte I/O

```c
int64_t sl_rt_io_pipe(int64_t *out, int64_t count);
int64_t sl_rt_io_read(int64_t descriptor, uint64_t *words, int64_t count, int64_t used, int64_t length);
int64_t sl_rt_io_write(int64_t descriptor, const char *bytes, int64_t length, int64_t offset, int64_t count);
int64_t sl_rt_io_error_kind(int64_t code);
```

`D-196` adds these symbols without changing older ABI rows. `pipe` requires a
nonnull initialized two-word output span, calls `pipe2` with `O_NONBLOCK` and
`O_CLOEXEC`, publishes both native numbers only on success and returns0; failure
returns-1 with the exact native cause in the slot and leaves the span unchanged.
The trusted SDK adopts both numbers into separate owners before wrapping them.

`read` borrows initialized word payload, not the List header. Nonnegative used
and length must add without signed overflow, the rounded required word count
must fit the supplied initialized count, and count must fit addressable storage.
Both admitted Linux targets are little-endian. Only the requested byte range may
be written; logical length is published by Slopium after a positive result.
`write` borrows immutable binary bytes and checks offset/count by subtraction.
Neither helper owns or resizes an owner, retains a pointer, allocates a payload,
or interprets NUL. Invalid native descriptor widths fail before narrowing.

Zero-sized valid requests return0 without a syscall. Each nonempty helper calls
read/write once and returns a nonnegative byte count or-1 with captured errno.
A positive read request returning0 means EOF; zero write progress on a nonempty
request is classified as `WriteZero` by the Slopium wrapper, not by the C slot.
The payload pointers/counts remain trusted FFI inputs, not a memory sandbox.

Writes temporarily block SIGPIPE only in the calling Linux thread, preserve
prior pending state, drain after EPIPE only if it was not previously pending,
and restore the prior mask plus captured errno. There is no global disposition
change or pthread link requirement. Standard signals coalesce; attribution of a
concurrent independent SIGPIPE is not promised. Mask setup/query failures return
before write. Unexpected drain/restoration failure uses the runtime panic path.

`error_kind` is pure: it changes neither errno nor the runtime slot. Its private
codes are0 Other,1 WouldBlock,2 Interrupted,3 TimedOut,4 Cancelled,5 Closed,
6 Reset,7 InvalidInput and8 ResourceLimit, explicitly mapped by Slopium rather
than treated as enum ordinals. EAGAIN/EWOULDBLOCK, EINTR, ETIMEDOUT, ECANCELED,
EBADF/EPIPE, ECONNRESET and EINVAL map respectively to1 through7. EMFILE, ENFILE,
ENOMEM, ENOBUFS, ENOSPC and EOVERFLOW map to8; other causes map to0. Allocator
failure remains panic; this mapping does not make allocation recoverable.

### Descriptor readiness and cancellation

```c
int64_t sl_rt_io_wait(int64_t descriptor, int64_t cancellation, int64_t enabled, int64_t interest, int64_t deadline);
```

`D-197` adds this borrowed-word bridge. `enabled` is0 or1; `interest` is0 for
reading or1 for writing. The deadline is one absolute nonnegative monotonic
nanosecond value, or private-ABI sentinel-1 for no deadline. The return is0
for readiness,1 for cancellation HUP,2 for expiry, or-1 with the exact native
cause in the slot. Non-error statuses leave the slot zero. These status codes
are private, not public enum ordinals. No payload, ownership or pointer is kept.

An enabled cancellation endpoint must fit a native descriptor, be read-only
according to `F_GETFL`, and be a FIFO according to `fstat`. Poll it with zero
requested events: bytes do not cancel or busy-loop, and HUP remains sticky
without draining it. NVAL and ERR are errors, never cancellation. Cancellation
precedes expiry, which precedes data readiness. Native clock conversion checks
range and overflow; remaining nanoseconds round up to milliseconds without
addition overflow and clamp to `INT_MAX`. The same deadline is rechecked after
interruptions and wakeups. Data HUP/ERR means ready for an I/O attempt; data
NVAL fails with `EBADF`. The SDK maps detected cancellation and expiry to local
errors with raw0 and preserves actual native failures unchanged.

### Numeric TCP foundation

`D-200` adds these private payload bridges, never public integer-adoption
interfaces. The checked SDK publishes their successful values as owned descriptors.

```c
int64_t sl_rt_net_listen(const uint64_t *words, int64_t count, int64_t backlog,
                         int64_t reuse_address, int64_t reuse_port);
int64_t sl_rt_net_accept(int64_t listener);
int64_t sl_rt_net_address(int64_t descriptor, uint64_t *words, int64_t count,
                          int64_t peer);
int64_t sl_rt_net_shutdown(int64_t descriptor, int64_t direction);
int64_t sl_rt_net_connect(const uint64_t *words, int64_t count,
                          int64_t cancellation, int64_t enabled, int64_t deadline);
```

Endpoint storage contains exactly five initialized numeric words: family 4/6,
high, low, scope, port. IPv4 has zero high/scope and a 32-bit low; IPv6 uses
network-significance 64-bit halves and a 32-bit scope. The port is 0..65535 for
listen and 1..65535 for connect. Reject IPv4-mapped IPv6; IPv6 sockets explicitly
set V6ONLY. No sockaddr bytes or pointers cross this frame. Validate count,
pointer, widths, positive native-int backlog and boolean reuse options before
acquisition. Apply both reuse options explicitly before bind.

Listen/accept/connect return a fresh nonblocking, close-on-exec FD, including
zero, or -1 with captured errno. Failed setup closes its new FD exactly once,
not the borrowed listener/cancellation input. Accept checks that its listening
FD is nonblocking and makes one accept4 attempt; interruption/would-block is
not a hidden retry. Address query `peer=0` means local and `peer=1` means peer;
it writes all five words only after successful native query and validation.
Shutdown directions 0/1/2 mean read/write/both, not public enum ordinals; it
borrows without closing and retains native repeated-call failures.

Connect also returns -2 for detected cancellation and -3 for expiry, both with
error slot zero. Reuse the resolver/wait cancellation validation and absolute
monotonic policy, checking before acquisition, before starting the connection
and before publication. Start connect once; EINPROGRESS waits through the
existing descriptor readiness primitive, then checks SO_ERROR and a supported
established peer. Readiness or SO_ERROR zero alone never publishes an owner.
A starting EINTR returns its native cause after cleanup. This numeric bridge
never resolves names or resets the deadline for a new candidate.

The Slopium listen/connect declarations take `&(Slice u64)` followed only by
the remaining scalar options. Slice lowering already supplies pointer and
length: an extra Slopium count argument would shift the native arguments.
Address query takes `&OwnedFd`, `&mut (List u64)` and its query selector; mutable
List lowering likewise supplies both pointer and initialized word count. The
private accept/address/shutdown rows retain exact borrowed-owner types, while
the existing narrow adoption hooks turn a successful integer into an owner
before ordinary Result allocation. No general FFI type is widened.

### Hostname dial composition

`D-202` adds no C symbol or payload frame. Checked `std:net:wait:dial` calls the
existing resolve and numeric connect bridges sequentially with the identical
cancellation/enabled/deadline values. `DialError:Resolve` retains ResolveError,
while `DialError:Connect` retains core I/O Error; resolver codes never pass
through errno classification as part of this composition. Candidate failures
are already closed by numeric connect. No new adoption hook or general FFI
exception is needed; only the exact canonical public SDK signature is admitted.

### Bounded hostname resolution

```c
int64_t sl_rt_net_resolve(const char *host, int64_t length, int64_t port,
                         uint64_t *endpoints, int64_t words,
                         int64_t *cause, int64_t cause_words,
                         int64_t cancellation, int64_t enabled, int64_t deadline);
int64_t sl_rt_net_resolve_kind(int64_t code);
int64_t sl_rt_net_resolver_reap(int64_t cancellation, int64_t enabled, int64_t deadline);
```

`D-199` adds this native boundary before its checked library surface. Host is
1..255 NUL-free bytes, port is 0..65535, and enabled/deadline/cancellation follow
`D-197`. `words` is a nonnull initialized span of exactly 320 words (64 endpoints
of five words); cause is a disjoint initialized two-word span. Caller pointers
are trusted FFI inputs, not a sandbox. No pointer or application FD is retained.

A successful positive endpoint count publishes only its five-word records:
family 4/6, high, low, scope, port. IPv4 uses high/scope 0 and low is a numeric
32-bit address; IPv6 uses two network-significance numeric halves and a 32-bit
scope. Numeric words are not native sockaddr bytes. Unused output is unchanged.
Results retain system order with exact duplicates removed. More than 64 distinct
results return -5 without partial publication. An empty supported-result set
returns `EAI_NONAME`; mapped IPv6 results are not silently dual-stack.

Return -1 captures native errno in the error slot; -2 means cancellation, -3
expiry, -4 a resolver failure and -5 result-limit exhaustion. Non-native statuses
clear the slot. Only -4 writes cause: signed `EAI_*` and errno for `EAI_SYSTEM`,
otherwise zero. All other failures leave both outputs unchanged. Input ranges
are validated before creating a helper; an enabled cancellation FIFO is checked
before expiry, and expiry before admission or publication.

One per-process slot covers active and killed-but-unreaped helpers. Admission
polls pending reap in bounded slices with the same absolute deadline; no public
call blocks in `waitpid(...,0)`. Parent `SIGCHLD` disposition is not changed;
`SIG_IGN`/`SA_NOCLDWAIT` are refused with `ENOTSUP`. Delivery is blocked while
managing the child and the original mask restored on all returns. The helper
resets handlers, closes inherited FDs through Linux close-range or a procfs FD
walk fallback, then runs the system resolver and sends one bounded frame.
A missing close mechanism fails closed; it never runs lookup with application
sockets still inherited. The parent requires exactly one complete frame followed
by EOF, rejecting short/trailing data and a helper that stalls after writing a
frame. No helper pointer, reply descriptor or stale PID is exposed as an
application-owned resource. These primitives are not thread-safe resolver
service APIs; application threading remains deferred by `D-108`.

`resolver_reap` drains the pending helper without launching another lookup. It
uses the same cancellation/absolute-deadline policy and signal-mask preservation,
returns 0 when collected/no helper, -1 for native failure, -2 for cancellation,
-3 for expiry. Interrupted/drain-timeout calls keep the slot accounted. Call it
at quiescence or bounded shutdown after the last lookup; do not rely on a later
lookup or fixture-owned waitpid to collect a final pending child. It never uses
a blocking waitpid or installs a global SIGCHLD handler.

`resolve_kind` is pure: 1 NoName, 2 Temporary, 3 ResourceLimit, 4 System, 0 Other.
It maps `EAI_NONAME`/available `EAI_NODATA`, `EAI_AGAIN`, `EAI_MEMORY` and
`EAI_SYSTEM` respectively, preserving both errno and the existing status slot.
These are private classification codes, not public enum ordinals. The only
new FD-bearing extern is the exact private `std:net:wait:borrow-fd` declaration
for existing `sl_rt_fd_number`; other resource admission rules remain unchanged.

### Descriptor close primitives

```c
int64_t sl_rt_fd_adopt(int64_t descriptor);
int64_t sl_rt_fd_number(int64_t descriptor);
int64_t sl_rt_fd_close(int64_t descriptor);
void sl_rt_fd_drop(int64_t descriptor);
```

These remain raw hosted ABI operations (`D-190`). The sealed Slopium
`std:io:OwnedFd` leaf uses them through private, validated SDK declarations
(`D-194`), rather than making every integer a resource. A caller of close owns
the descriptor and relinquishes ownership on both success and failure. Repeating
a close is never safe: a released number may identify an unrelated descriptor.
No implicit `dup`, handle registry or user-defined destructor is introduced.

`sl_rt_fd_adopt` and `sl_rt_fd_number` return their argument unchanged and do not
alter either error state or allocate an owner wrapper. Adoption requires a
valid, live, uniquely owned descriptor supplied by trusted acquisition code;
this cannot be proven from its numeric range. Number access is borrowed and C
must not retain or close it. Both C signatures carry `int64_t` values: a
Slopium `&OwnedFd` points at the owned word, which the call boundary loads, not
an `int64_t *` passed to C. These hooks are private SDK plumbing, not safe
public integer adoption or a public close/error API.

`sl_rt_fd_close` clears the error slot, calls Linux `close` at most once and
returns 0 on success or -1 with the captured `errno` in the slot on failure.
Negative values and values greater than `INT_MAX` return -1 with `EBADF` without
calling `close`; they must never truncate to a different descriptor. A valid
number that fails with `EINTR` or another error is not retried: Linux may have
already released it. The caller must not retain ownership or retry the number
merely because close reported an error. Read the slot immediately as usual.

`sl_rt_fd_drop` attempts the same close and suppresses its result, preserving
both the incoming runtime error slot and C `errno`, including success, EOF and
failure states. This exception to the usual slot-clearing rule is deliberate:
cleanup between a fallible call and its wrapper's error read must not replace
the original failure. Invalid or absent descriptor values cause no syscall and
leave both states intact. This is a fallback release, not a way to observe or
recover a delayed close error.

`std:process:Child` and `sl_rt_process_close` keep their existing explicit
`defer` contract and negative-descriptor no-op. No existing struct becomes an
automatic descriptor owner by calling these new primitives.

### Standard streams

```c
void sl_rt_println_bytes(const char *bytes, int64_t len);
void sl_rt_print_bytes(const char *bytes, int64_t len);
void sl_rt_eprintln_bytes(const char *bytes, int64_t len);
void sl_rt_eprint_bytes(const char *bytes, int64_t len);
int64_t sl_rt_stdio_flush(int64_t descriptor);
int64_t sl_rt_log_bytes(int64_t descriptor, const char *bytes, int64_t length);
SlString *sl_rt_read_line(void);
```

The bytes are borrowed for the call and written whole, embedded NUL bytes
included (`D-079`). `sl_rt_read_line` returns a string the caller owns; at end
of input it returns an empty string and sets the slot to `-1`, because an
empty line is a value and the slot is what tells them apart (`D-087`).

Printing uses buffered libc streams, returns no error, and does not promise
that the bytes have already reached the underlying descriptor. The `eprint`
variants use stderr with the same borrowed length-aware payload contract.
`sl_rt_stdio_flush` accepts only 1 (stdout) or 2 (stderr), returns 0 or -1 and
captures the native error in the status slot; an invalid selector is `EINVAL`.
It does not retry `EINTR` or report a reliable partial byte count. Both flushing
and records use the scoped `SIGPIPE` mask/pending policy of `D-196`.

`sl_rt_log_bytes` borrows fd1 or fd2 without closing either. Reject invalid
selectors, negative lengths, missing nonempty payloads or CR/LF with `EINVAL`,
and lengths above 4095 with `EOVERFLOW`, before copying or transmitting. Append
one LF in a fixed stack buffer and issue exactly one descriptor write, returning
its count or -1 plus the native cause. A zero-length payload still writes LF;
NUL/high bytes are preserved. No allocation, stdio flush or write-all retry is
implicit. Successful records are atomic on Linux pipes/FIFOs, whose `PIPE_BUF`
is at least 4096 on both admitted targets, not on arbitrary sinks. A short count
is exposed to the SDK and must not be blindly replayed (`D-205`).

### Process and environment

```c
SlString *sl_rt_env(const char *name, int64_t len);
_Noreturn void sl_rt_exit(int64_t code);
void sl_rt_args_init(int32_t argc, char **argv);
int64_t sl_rt_args_len(void);
SlString *sl_rt_arg(int64_t index);
```

`sl_rt_args_init` is called once by the generated entry wrapper, before user
code runs, and holds the vector without copying — the vector C hands `main`
outlives the program, and nothing else may be passed. `sl_rt_arg` returns an
owned copy; index 0 is the first argument after the program's own name, and an
index outside `sl_rt_args_len` is a panic, which is why the library checks
first. `sl_rt_env` borrows the name and returns an owned copy of the value,
setting the slot to `ENOENT` for a variable that is not set and `EINVAL` for a
name containing a NUL byte.

### Files

```c
SlString *sl_rt_fs_read(const char *path, int64_t len);
int64_t sl_rt_fs_write(const char *path, int64_t path_len, const char *data,
                       int64_t data_len);
int64_t sl_rt_fs_exists(const char *path, int64_t len);
int64_t sl_rt_fs_remove(const char *path, int64_t len);
```

A file is read and written whole, because a handle has no destructor
(`D-084`). Paths and data are borrowed for the call; `sl_rt_fs_read` returns a
string the caller owns, empty with the slot set when the read failed.
`sl_rt_fs_write` returns the bytes written, or `-1` with the slot set;
`sl_rt_fs_exists` answers 1 or 0, and `sl_rt_fs_remove` answers 0, or `-1`
with the slot set. A path containing a NUL byte names no file and is `EINVAL`,
never a truncation (`D-079`).

### The test harness

```c
void sl_rt_test_note(const char *message);
int32_t sl_rt_test_result(const char *name, int32_t passed);
```

`sl_rt_test_note` copies the message into a bounded internal buffer, so the
string it was read from is still the caller's to drop (`D-130`).
`sl_rt_test_result` borrows the name, prints the verdict with the pending note
when the test failed, clears the note, and returns 0 for a pass and 1 for a
failure.

### Time and randomness

```c
int64_t sl_rt_time_monotonic(void);
int64_t sl_rt_time_realtime(void);
int64_t sl_rt_time_sleep(int64_t nanoseconds);
int64_t sl_rt_random_bytes(int64_t *elements, int64_t count);
```

A clock reading is one `int64_t` of nanoseconds (`D-147`), zero with the slot
set when the clock failed. `sl_rt_random_bytes` fills a buffer the caller
already sized and may not resize (`D-124`), one word per byte (`D-107`), and
returns how many bytes it wrote, which the library compares against what it
asked for.

`sl_rt_time_sleep` waits for a relative monotonic nanosecond duration (`D-203`).
It returns zero with a clear last-error slot on success, including a zero
no-op; negative input returns -1 with `EINVAL` before a syscall. Positive
input is split into normalized seconds/nanoseconds for
`clock_nanosleep(CLOCK_MONOTONIC, 0, ..., NULL)`. Any nonzero return from that
call, notably `EINTR`, is copied directly to the last-error slot and returns -1.
It is not read from `errno` and is not retried. No handler is installed and no
remaining duration is returned; a bounded retry recomputes from the caller's
original absolute deadline. Scheduling can delay a successful return beyond the
requested duration; a successful sleep does not finish early.

### Child processes

```c
int64_t sl_rt_process_spawn(const char *program, int64_t program_len,
                            const char *arguments, int64_t arguments_len,
                            int64_t capture, int64_t *output);
int64_t sl_rt_process_wait(int64_t pid);
SlString *sl_rt_process_read(int64_t descriptor);
int64_t sl_rt_process_close(int64_t descriptor);
```

The program name and the argument vector — one buffer of NUL-separated pieces
with its length beside it — are borrowed for the call (`D-148`).
`sl_rt_process_spawn` returns the child's pid, or 0 with the slot set; a
non-zero `capture` hands the read end of a pipe back through `output`, and
that descriptor is the caller's to close with `sl_rt_process_close`, while
`-1` there means nothing was opened and close accepts it as a no-op.
`sl_rt_process_wait` returns the exit status, `128` plus the signal for a
child something killed, or `-1` with the slot saying why the wait itself
failed. `sl_rt_process_read` drains the descriptor to end of input and returns
a string the caller owns.

After validating arguments and preparing their storage, spawn flushes stdout and
then stderr before opening a capture pipe or calling fork. Failure prevents the
spawn, leaves `output` at -1 and preserves the flush cause. This can block on a
blocking sink. It does not change the managed resolver's raw fork: that child
uses no application stdio, exits with `_exit`, and never adds an unbounded flush
to the shared connection deadline (`D-199`, `D-205`).
