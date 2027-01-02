#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

/* The half of the runtime that needs a C library.
 *
 * It defines the four symbols `slop_rt_core.c` calls and does not define —
 * `sl_rt_alloc`, `sl_rt_free`, `sl_rt_abort`, `sl_rt_panic` (`D-066`, `D-080`)
 * — and adds what only a hosted program can have: stdio, `argv` and `getenv`.
 *
 * `SlString` is opaque here. This file makes strings only by calling
 * `sl_rt_string_new`, so the layout is core's to know and nobody has to keep
 * two copies of it agreeing. */

#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <limits.h>
#include <netdb.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

typedef struct SlString SlString;

SlString *sl_rt_string_new(const char *bytes, uint64_t len);

static int32_t sl_argc = 0;
static char **sl_argv = NULL;

/* The status slot (`D-085`). Zero is success, a positive value is an `errno`,
 * and `-1` is end of input. Every entry point below that can fail clears it on
 * the way in and sets it on the way out; the library reads it in the form
 * immediately after the call and turns it into an `Option` or a `Result`.
 *
 * One slot per thread (`D-108`). Threads arrive after 1.0, and a symbol's
 * storage class cannot move once the ABI holds, so it moved first: each
 * thread reads only what its own calls left. */
static _Thread_local int64_t sl_last_error = 0;

int64_t sl_rt_last_error(void) {
    return sl_last_error;
}

/* A message-less abort, for `panic = "abort"` builds. The generated
 * trampolines call this instead of `sl_rt_panic`, and both halves' error paths
 * route through it (see `RT_FAIL`), so a stripped-down binary carries no error
 * strings and does not pull in `fprintf`. */
_Noreturn void sl_rt_abort(void) {
    exit(101);
}

_Noreturn void sl_rt_panic(const char *message) {
    fprintf(stderr, "slopium runtime error: %s\n", message);
    exit(101);
}

#ifdef SLOPIUM_PANIC_ABORT
#define RT_FAIL(message) sl_rt_abort()
#else
#define RT_FAIL(message) sl_rt_panic(message)
#endif

/* The allocator hooks are raw: they may fail, and core turns a failure into a
 * message because core is the half that knows what it was building. */
void *sl_rt_alloc(uint64_t size) {
    return malloc((size_t)size);
}

void sl_rt_free(void *memory) {
    free(memory);
}

/* The library calls these across the FFI, where a `(& String)` arrives as a
 * `const char *` and the length has to travel beside it: a Slopium string may
 * contain a NUL byte, and stopping at the first one would print less than the
 * caller asked for without saying so (`D-079`). */
void sl_rt_println_bytes(const char *bytes, int64_t len) {
    fwrite(bytes, 1, (size_t)len, stdout);
    fputc('\n', stdout);
}

void sl_rt_print_bytes(const char *bytes, int64_t len) {
    fwrite(bytes, 1, (size_t)len, stdout);
}

void sl_rt_eprintln_bytes(const char *bytes, int64_t len) {
    fwrite(bytes, 1, (size_t)len, stderr);
    fputc('\n', stderr);
}

void sl_rt_eprint_bytes(const char *bytes, int64_t len) {
    fwrite(bytes, 1, (size_t)len, stderr);
}

int64_t sl_rt_stdio_flush(int64_t descriptor);

SlString *sl_rt_read_line(void) {
    sl_last_error = 0;
    uint64_t length = 0;
    uint64_t capacity = 128;
    char *buffer = malloc((size_t)capacity);
    if (buffer == NULL) {
        RT_FAIL("allocation failed");
    }
    int value = 0;
    while ((value = fgetc(stdin)) != EOF && value != '\n') {
        if (length + 1 >= capacity) {
            if (capacity > (uint64_t)SIZE_MAX / 2) {
                free(buffer);
                RT_FAIL("line is too long");
            }
            capacity *= 2;
            void *next = realloc(buffer, (size_t)capacity);
            if (next == NULL) {
                free(buffer);
                RT_FAIL("allocation failed");
            }
            buffer = next;
        }
        buffer[length++] = (char)value;
    }
    /* End of input is a value, not a failure: the library hands back `None`
     * and the program decides (`D-087`). An empty line is a `Some` of an empty
     * string, which is why the slot and not the length is what says so. */
    if (value == EOF && length == 0) {
        free(buffer);
        sl_last_error = -1;
        return sl_rt_string_new("", 0);
    }
    if (length > 0 && buffer[length - 1] == '\r') {
        length -= 1;
    }
    SlString *line = sl_rt_string_new(buffer, length);
    free(buffer);
    return line;
}

SlString *sl_rt_env(const char *name, int64_t len) {
    sl_last_error = 0;
    // Every other string operation is length-based, but getenv stops at the
    // first NUL. A name that contains one cannot name a variable, so this is
    // the same answer as a name that is not set, and not a separate refusal.
    if (memchr(name, '\0', (size_t)len) != NULL) {
        sl_last_error = EINVAL;
        return sl_rt_string_new("", 0);
    }
    const char *value = getenv(name);
    if (value == NULL) {
        sl_last_error = ENOENT;
        return sl_rt_string_new("", 0);
    }
    return sl_rt_string_new(value, (uint64_t)strlen(value));
}

/* A path crosses as a pointer and a length like every other string, and the C
 * calls below take a NUL-terminated one. A path containing a NUL byte names no
 * file, so it is `EINVAL` here rather than a silent truncation (`D-079`). */
static int sl_path_is_usable(const char *path, int64_t len) {
    if (len < 0 || memchr(path, '\0', (size_t)len) != NULL) {
        sl_last_error = EINVAL;
        return 0;
    }
    return 1;
}

SlString *sl_rt_fs_read(const char *path, int64_t len) {
    sl_last_error = 0;
    if (!sl_path_is_usable(path, len)) {
        return sl_rt_string_new("", 0);
    }
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        sl_last_error = errno;
        return sl_rt_string_new("", 0);
    }

    uint64_t length = 0;
    uint64_t capacity = 1024;
    char *buffer = malloc((size_t)capacity);
    if (buffer == NULL) {
        fclose(file);
        RT_FAIL("allocation failed");
    }
    for (;;) {
        size_t read = fread(buffer + length, 1, (size_t)(capacity - length), file);
        length += (uint64_t)read;
        if (length < capacity) {
            break;
        }
        if (capacity > (uint64_t)SIZE_MAX / 2) {
            free(buffer);
            fclose(file);
            RT_FAIL("file is too large");
        }
        capacity *= 2;
        char *next = realloc(buffer, (size_t)capacity);
        if (next == NULL) {
            free(buffer);
            fclose(file);
            RT_FAIL("allocation failed");
        }
        buffer = next;
    }
    if (ferror(file)) {
        sl_last_error = errno;
        free(buffer);
        fclose(file);
        return sl_rt_string_new("", 0);
    }
    fclose(file);
    SlString *contents = sl_rt_string_new(buffer, length);
    free(buffer);
    return contents;
}

int64_t sl_rt_fs_write(const char *path, int64_t path_len, const char *data, int64_t data_len) {
    sl_last_error = 0;
    if (!sl_path_is_usable(path, path_len) || data_len < 0) {
        sl_last_error = EINVAL;
        return -1;
    }
    FILE *file = fopen(path, "wb");
    if (file == NULL) {
        sl_last_error = errno;
        return -1;
    }
    size_t written = fwrite(data, 1, (size_t)data_len, file);
    if (written != (size_t)data_len || fclose(file) != 0) {
        sl_last_error = errno;
        return -1;
    }
    return data_len;
}

int64_t sl_rt_fs_exists(const char *path, int64_t len) {
    sl_last_error = 0;
    if (!sl_path_is_usable(path, len)) {
        return 0;
    }
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        return 0;
    }
    fclose(file);
    return 1;
}

int64_t sl_rt_fs_remove(const char *path, int64_t len) {
    sl_last_error = 0;
    if (!sl_path_is_usable(path, len)) {
        return -1;
    }
    if (remove(path) != 0) {
        sl_last_error = errno;
        return -1;
    }
    return 0;
}

_Noreturn void sl_rt_exit(int64_t code) {
    exit((int)code);
}

void sl_rt_args_init(int32_t argc, char **argv) {
    sl_argc = argc;
    sl_argv = argv;
}

int64_t sl_rt_args_len(void) {
    return sl_argc > 0 ? (int64_t)sl_argc - 1 : 0;
}

/* The library checks the index against `sl_rt_args_len` before calling, so
 * this refusal is a backstop for an `extern` written by hand, not the path an
 * out-of-range index takes in a Slopium program (`D-087`). */
SlString *sl_rt_arg(int64_t index) {
    if (index < 0 || index >= sl_rt_args_len()) {
        RT_FAIL("process argument index out of bounds");
    }
    const char *value = sl_argv[index + 1];
    return sl_rt_string_new(value, (uint64_t)strlen(value));
}

/* What a failing test compared, left by `std:test` and printed beside the
 * verdict (`D-130`). One slot is enough because the harness runs one test at a
 * time and clears the note as it reports, and the copy is bounded because a
 * note is a diagnostic rather than a value the program computes with. */
static char sl_test_note[192];
static int sl_test_noted;

void sl_rt_test_note(const char *message) {
    size_t length = strlen(message);
    if (length >= sizeof sl_test_note) {
        length = sizeof sl_test_note - 1;
    }
    memcpy(sl_test_note, message, length);
    sl_test_note[length] = '\0';
    sl_test_noted = 1;
}

int32_t sl_rt_test_result(const char *name, int32_t passed) {
    if (!passed && sl_test_noted) {
        printf("test %s ... FAILED: %s\n", name, sl_test_note);
    } else {
        printf("test %s ... %s\n", name, passed ? "ok" : "FAILED");
    }
    sl_test_noted = 0;
    return passed ? 0 : 1;
}

/* A clock and entropy, both of which belong to the operating system, so both
 * are here and not in `slop_rt_core.c`.
 *
 * `struct timespec` is not in the `extern` vocabulary (`D-065`), so this is
 * where a reading is flattened into one `int64_t` of nanoseconds — which holds
 * a monotonic reading for as long as a machine stays up and a wall-clock one
 * until the year 2262 (`D-147`). */
static int64_t sl_clock_nanos(clockid_t clock) {
    sl_last_error = 0;
    struct timespec now;
    if (clock_gettime(clock, &now) != 0) {
        sl_last_error = errno;
        return 0;
    }
    return (int64_t)now.tv_sec * 1000000000 + (int64_t)now.tv_nsec;
}

int64_t sl_rt_time_monotonic(void) {
    return sl_clock_nanos(CLOCK_MONOTONIC);
}

int64_t sl_rt_time_realtime(void) {
    return sl_clock_nanos(CLOCK_REALTIME);
}

/* An interrupted backoff belongs to the supervisor, not a hidden retry loop. */
int64_t sl_rt_time_sleep(int64_t nanoseconds) {
    sl_last_error = 0;
    if (nanoseconds < 0) {
        sl_last_error = EINVAL;
        return -1;
    }
    if (nanoseconds == 0) {
        return 0;
    }
    struct timespec duration = {
        .tv_sec = (time_t)(nanoseconds / 1000000000),
        .tv_nsec = (long)(nanoseconds % 1000000000),
    };
    int code = clock_nanosleep(CLOCK_MONOTONIC, 0, &duration, NULL);
    if (code != 0) {
        /* clock_nanosleep returns its error directly and need not set errno. */
        sl_last_error = code;
        return -1;
    }
    return 0;
}

/* `/dev/urandom` is what a kernel without `getrandom` still offers, and what a
 * `getrandom` refused for any reason other than a signal falls back to. */
static int sl_random_from_urandom(unsigned char *out, size_t want) {
    FILE *source = fopen("/dev/urandom", "rb");
    if (source == NULL) {
        return 0;
    }
    size_t got = fread(out, 1, want, source);
    fclose(source);
    return got == want;
}

/* Fills a `(&mut (List u8))` the caller already sized: C is handed the
 * elements and their count and may not resize the collection (`D-124`). One
 * machine word per byte, because that is what a list of any integer type is
 * (`D-107`). Returns how many bytes were written, which the library compares
 * against what it asked for. */
int64_t sl_rt_random_bytes(int64_t *elements, int64_t count) {
    sl_last_error = 0;
    if (count < 0) {
        sl_last_error = EINVAL;
        return 0;
    }
    unsigned char chunk[256];
    int64_t filled = 0;
    while (filled < count) {
        size_t want = (size_t)(count - filled);
        if (want > sizeof chunk) {
            want = sizeof chunk;
        }
        ssize_t got = getrandom(chunk, want, 0);
        if (got < 0) {
            if (errno == EINTR) {
                continue;
            }
            if (!sl_random_from_urandom(chunk, want)) {
                sl_last_error = errno;
                return filled;
            }
            got = (ssize_t)want;
        }
        for (ssize_t index = 0; index < got; index += 1) {
            elements[filled + index] = (int64_t)chunk[index];
        }
        filled += (int64_t)got;
    }
    return filled;
}

/* Starting a child process (`D-148`).
 *
 * The argument vector crosses as one buffer of NUL-separated pieces with its
 * length beside it, which is the shape `D-079` established for every string
 * the runtime is handed and the only one an embedded NUL does not truncate. A
 * list of strings is not in the `extern` vocabulary and adding a row for one
 * would open the boundary to collections of owned values for the sake of this
 * call; joining them is three lines of Slopium over `core:builder`.
 *
 * `capture` decides what the child's standard output is. Zero leaves it the
 * parent's, which is what a build tool wants. Anything else gives the child the
 * write end of a pipe and hands the read end back through `output`, which is
 * what everything else wants and is the half that cannot be worked around from
 * outside. A descriptor owns nothing and has no destructor (`D-084`), so
 * closing it is the caller's `defer`. */
static char *sl_terminated(const char *bytes, int64_t len) {
    char *copy = malloc((size_t)len + 1);
    if (copy == NULL) {
        return NULL;
    }
    if (len > 0) {
        memcpy(copy, bytes, (size_t)len);
    }
    copy[len] = '\0';
    return copy;
}

int64_t sl_rt_process_spawn(const char *program, int64_t program_len,
                            const char *arguments, int64_t arguments_len,
                            int64_t capture, int64_t *output) {
    sl_last_error = 0;
    *output = -1;
    if (program_len <= 0 || arguments_len < 0 ||
        !sl_path_is_usable(program, program_len)) {
        sl_last_error = EINVAL;
        return 0;
    }

    /* `argv[0]` is the program's own name, which is convention rather than
     * something `execvp` needs, and then one entry per NUL-separated piece. */
    int64_t pieces = arguments_len > 0 ? 1 : 0;
    for (int64_t index = 0; index < arguments_len; index += 1) {
        if (arguments[index] == '\0') {
            pieces += 1;
        }
    }
    char *name = sl_terminated(program, program_len);
    char *blob = sl_terminated(arguments, arguments_len);
    char **argv = calloc((size_t)pieces + 2, sizeof *argv);
    if (name == NULL || blob == NULL || argv == NULL) {
        free(name);
        free(blob);
        free(argv);
        RT_FAIL("allocation failed");
    }
    argv[0] = name;
    int64_t at = 1;
    int64_t start = 0;
    for (int64_t index = 0; index <= arguments_len && arguments_len > 0; index += 1) {
        if (index == arguments_len || blob[index] == '\0') {
            argv[at] = blob + start;
            at += 1;
            start = index + 1;
        }
    }
    argv[at] = NULL;

    /* A child must not overtake buffered startup output. The resolver's raw
     * fork is deliberately separate: its _exit child never uses stdio. */
    if (sl_rt_stdio_flush(1) < 0 || sl_rt_stdio_flush(2) < 0) {
        free(name);
        free(blob);
        free(argv);
        return 0;
    }

    int channel[2] = {-1, -1};
    if (capture != 0 && pipe(channel) != 0) {
        sl_last_error = errno;
        free(name);
        free(blob);
        free(argv);
        return 0;
    }

    pid_t child = fork();
    if (child < 0) {
        sl_last_error = errno;
        if (capture != 0) {
            close(channel[0]);
            close(channel[1]);
        }
        free(name);
        free(blob);
        free(argv);
        return 0;
    }
    if (child == 0) {
        if (capture != 0) {
            close(channel[0]);
            if (dup2(channel[1], 1) < 0) {
                _exit(127);
            }
            close(channel[1]);
        }
        execvp(name, argv);
        /* What a shell reports for a command it could not run. The parent sees
         * it as an ordinary exit status, because a failed `exec` after a
         * successful `fork` is the child's news to deliver. */
        _exit(127);
    }

    if (capture != 0) {
        close(channel[1]);
        *output = (int64_t)channel[0];
    }
    free(name);
    free(blob);
    free(argv);
    return (int64_t)child;
}

/* The exit status, or `128 + signal` for a child something killed, which is
 * what a shell reports and what a caller comparing against 0 already handles.
 * `-1` is never a status: it means the wait itself failed and the slot says
 * why. */
int64_t sl_rt_process_wait(int64_t pid) {
    sl_last_error = 0;
    if (pid <= 0) {
        sl_last_error = ESRCH;
        return -1;
    }
    int status = 0;
    pid_t done;
    do {
        done = waitpid((pid_t)pid, &status, 0);
    } while (done < 0 && errno == EINTR);
    if (done < 0) {
        sl_last_error = errno;
        return -1;
    }
    if (WIFEXITED(status)) {
        return (int64_t)WEXITSTATUS(status);
    }
    if (WIFSIGNALED(status)) {
        return (int64_t)(128 + WTERMSIG(status));
    }
    sl_last_error = EINVAL;
    return -1;
}

/* Everything left on a descriptor, to end of input. A child that writes more
 * than a pipe holds blocks until this drains it, so a caller that captures
 * reads before it waits. */
SlString *sl_rt_process_read(int64_t descriptor) {
    sl_last_error = 0;
    if (descriptor < 0) {
        sl_last_error = EBADF;
        return sl_rt_string_new("", 0);
    }
    uint64_t length = 0;
    uint64_t capacity = 1024;
    char *buffer = malloc((size_t)capacity);
    if (buffer == NULL) {
        RT_FAIL("allocation failed");
    }
    for (;;) {
        if (length == capacity) {
            if (capacity > (uint64_t)SIZE_MAX / 2) {
                free(buffer);
                RT_FAIL("child output is too large");
            }
            capacity *= 2;
            char *next = realloc(buffer, (size_t)capacity);
            if (next == NULL) {
                free(buffer);
                RT_FAIL("allocation failed");
            }
            buffer = next;
        }
        ssize_t got = read((int)descriptor, buffer + length, (size_t)(capacity - length));
        if (got < 0) {
            if (errno == EINTR) {
                continue;
            }
            sl_last_error = errno;
            free(buffer);
            return sl_rt_string_new("", 0);
        }
        if (got == 0) {
            break;
        }
        length += (uint64_t)got;
    }
    SlString *text = sl_rt_string_new(buffer, length);
    free(buffer);
    return text;
}

/* Closing a descriptor that was never opened is not a failure: a `Child` that
 * inherited the parent's output carries `-1`, and a `defer` written the same
 * way for both is the point. */
int64_t sl_rt_process_close(int64_t descriptor) {
    sl_last_error = 0;
    if (descriptor < 0) {
        return 0;
    }
    if (close((int)descriptor) != 0) {
        sl_last_error = errno;
        return -1;
    }
    return 0;
}

/* Private SDK hooks: the caller proves that adoption transfers one fresh,
 * valid, uniquely owned descriptor. Neither a range check nor a registry can
 * establish that obligation for arbitrary C. Borrowing transfers nothing. */
int64_t sl_rt_fd_adopt(int64_t descriptor) {
    return descriptor;
}

int64_t sl_rt_fd_number(int64_t descriptor) {
    return descriptor;
}

/* Linux may already have released the number when close reports an error.
 * Retrying could close an unrelated descriptor opened in the meantime. */
int64_t sl_rt_fd_close(int64_t descriptor) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) {
        sl_last_error = EBADF;
        return -1;
    }
    if (close((int)descriptor) != 0) {
        sl_last_error = errno;
        return -1;
    }
    return 0;
}

/* A temporary may die before the caller reads a preceding failure's slot.
 * Cleanup must not replace that failure with the result of its own close. */
void sl_rt_fd_drop(int64_t descriptor) {
    int previous_errno = errno;
    int64_t previous_error = sl_last_error;
    (void)sl_rt_fd_close(descriptor);
    sl_last_error = previous_error;
    errno = previous_errno;
}

/* D-196: these payload bridges borrow storage, never an owner header. */
static int64_t sl_io_failure(int error) {
    sl_last_error = error;
    errno = error;
    return -1;
}

int64_t sl_rt_io_pipe(int64_t *out, int64_t count) {
    sl_last_error = 0;
    if (count != 2 || out == NULL) return sl_io_failure(EINVAL);
    int descriptors[2];
    if (pipe2(descriptors, O_CLOEXEC | O_NONBLOCK) != 0)
        return sl_io_failure(errno);
    out[0] = descriptors[0];
    out[1] = descriptors[1];
    return 0;
}

int64_t sl_rt_io_read(int64_t descriptor, uint64_t *words, int64_t count,
                      int64_t used, int64_t length) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) return sl_io_failure(EBADF);
    if (count < 0 || (uint64_t)count > SIZE_MAX / sizeof(uint64_t) ||
        used < 0 || length < 0 || used > INT64_MAX - length || (count && !words))
        return sl_io_failure(EINVAL);
    int64_t needed = used + length;
    int64_t required = needed / 8 + (needed % 8 != 0);
    if (required > count) return sl_io_failure(EINVAL);
    if (length == 0) return 0;
    /* Both admitted Linux targets are little-endian: numeric words and their
     * initialized byte payload have the same ordering. */
    ssize_t got = read((int)descriptor, (unsigned char *)words + used, (size_t)length);
    if (got < 0) return sl_io_failure(errno);
    return (int64_t)got;
}

/* Scoped SIGPIPE handling is shared by descriptor writes and stdio flushes:
 * neither operation may change the process-wide disposition or consume a
 * signal that was pending before it began (`D-196`, `D-205`). */
static int sl_pipe_guard_begin(sigset_t *previous, int *was_pending) {
    sigset_t blocked, pending;
    if (sigemptyset(&blocked) != 0 || sigaddset(&blocked, SIGPIPE) != 0)
        return (int)sl_io_failure(errno);
    if (sigprocmask(SIG_BLOCK, &blocked, previous) != 0)
        return (int)sl_io_failure(errno);
    if (sigpending(&pending) != 0) {
        int saved = errno;
        if (sigprocmask(SIG_SETMASK, previous, NULL) != 0)
            RT_FAIL("cannot restore the signal mask after pipe write");
        return (int)sl_io_failure(saved);
    }
    *was_pending = sigismember(&pending, SIGPIPE);
    return 0;
}

static void sl_pipe_guard_end(const sigset_t *previous, int was_pending,
                               int error) {
    if (error == EPIPE && !was_pending) {
        sigset_t blocked;
        if (sigemptyset(&blocked) != 0 || sigaddset(&blocked, SIGPIPE) != 0)
            RT_FAIL("cannot prepare to drain the pipe write signal");
        struct timespec zero = {0, 0};
        int received;
        do { received = sigtimedwait(&blocked, NULL, &zero); }
        while (received < 0 && errno == EINTR);
        /* An ignored signal is discarded rather than queued. Standard signals
         * coalesce, so a previously pending one must never be consumed here. */
        if (received != SIGPIPE && !(received < 0 && errno == EAGAIN))
            RT_FAIL("cannot drain the pipe write signal");
    }
    if (sigprocmask(SIG_SETMASK, previous, NULL) != 0)
        RT_FAIL("cannot restore the signal mask after pipe write");
}

int64_t sl_rt_io_write(int64_t descriptor, const char *bytes, int64_t length,
                       int64_t offset, int64_t count) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) return sl_io_failure(EBADF);
    if (length < 0 || offset < 0 || count < 0 || offset > length ||
        count > length - offset || (length && !bytes)) return sl_io_failure(EINVAL);
    if (count == 0) return 0;
    sigset_t previous;
    int was_pending;
    if (sl_pipe_guard_begin(&previous, &was_pending) < 0) return -1;
    ssize_t wrote = write((int)descriptor, bytes + offset, (size_t)count);
    int saved = errno;
    sl_pipe_guard_end(&previous, was_pending, wrote < 0 ? saved : 0);
    errno = saved;
    if (wrote < 0) return sl_io_failure(saved);
    return (int64_t)wrote;
}

int64_t sl_rt_stdio_flush(int64_t descriptor) {
    sl_last_error = 0;
    if (descriptor != 1 && descriptor != 2) return sl_io_failure(EINVAL);
    sigset_t previous;
    int was_pending;
    if (sl_pipe_guard_begin(&previous, &was_pending) < 0) return -1;
    errno = 0;
    int result = fflush(descriptor == 1 ? stdout : stderr);
    int saved = result == 0 ? 0 : (errno ? errno : EIO);
    sl_pipe_guard_end(&previous, was_pending, saved);
    if (result != 0) return sl_io_failure(saved);
    return 0;
}

int64_t sl_rt_log_bytes(int64_t descriptor, const char *bytes, int64_t length) {
    sl_last_error = 0;
    if ((descriptor != 1 && descriptor != 2) || length < 0 || (length && !bytes))
        return sl_io_failure(EINVAL);
    if (length > 4095) return sl_io_failure(EOVERFLOW);
    if (length && (memchr(bytes, '\r', (size_t)length) ||
                   memchr(bytes, '\n', (size_t)length))) return sl_io_failure(EINVAL);
    char record[4096];
    if (length) memcpy(record, bytes, (size_t)length);
    record[length] = '\n';
    return sl_rt_io_write(descriptor, record, length + 1, 0, length + 1);
}

/* Private fixed classification codes, not Slopium enum ordinals. Pure so the
 * captured failure survives classifying it before an Error is allocated. */
int64_t sl_rt_io_error_kind(int64_t code) {
    if (code == EAGAIN || code == EWOULDBLOCK) return 1;
    if (code == EINTR) return 2;
    if (code == ETIMEDOUT) return 3;
    if (code == ECANCELED) return 4;
    if (code == EBADF || code == EPIPE) return 5;
    if (code == ECONNRESET) return 6;
    if (code == EINVAL) return 7;
    if (code == EMFILE || code == ENFILE || code == ENOMEM || code == ENOBUFS ||
        code == ENOSPC || code == EOVERFLOW) return 8;
    return 0;
}

/* D-197: cancellation observes HUP only; readable bytes must not spin. */
static int sl_wait_cancel(int descriptor) {
    struct pollfd source = {descriptor, 0, 0};
    int status = poll(&source, 1, 0);
    if (status < 0) return (int)sl_io_failure(errno);
    if (source.revents & POLLNVAL) return (int)sl_io_failure(EBADF);
    if (source.revents & POLLERR) return (int)sl_io_failure(EIO);
    return (source.revents & POLLHUP) ? 1 : 0;
}

static int sl_wait_timeout(int64_t deadline, int *timeout) {
    *timeout = -1;
    if (deadline < 0) return 0;
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0)
        return (int)sl_io_failure(errno);
    if (now.tv_sec < 0 || now.tv_nsec < 0 || now.tv_nsec >= 1000000000 ||
        (uint64_t)now.tv_sec > (uint64_t)(INT64_MAX - now.tv_nsec) / 1000000000)
        return (int)sl_io_failure(EOVERFLOW);
    int64_t nanos = (int64_t)now.tv_sec * 1000000000 + now.tv_nsec;
    if (nanos >= deadline) return 2;
    int64_t remaining = deadline - nanos;
    int64_t millis = remaining / 1000000 + (remaining % 1000000 != 0);
    *timeout = millis > INT_MAX ? INT_MAX : (int)millis;
    return 0;
}

/* 0 ready, 1 cancelled, 2 expired, -1 native failure. The first three clear
 * the error slot; they are private statuses, not public ErrorKind ordinals. */
int64_t sl_rt_io_wait(int64_t descriptor, int64_t cancellation,
                      int64_t enabled, int64_t interest, int64_t deadline) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) return sl_io_failure(EBADF);
    if ((enabled != 0 && enabled != 1) || (interest != 0 && interest != 1) ||
        deadline < -1) return sl_io_failure(EINVAL);
    if (enabled) {
        if (cancellation < 0 || cancellation > INT_MAX) return sl_io_failure(EBADF);
        int flags = fcntl((int)cancellation, F_GETFL);
        if (flags < 0) return sl_io_failure(errno);
        struct stat metadata;
        if (fstat((int)cancellation, &metadata) != 0) return sl_io_failure(errno);
        if ((flags & O_ACCMODE) != O_RDONLY || !S_ISFIFO(metadata.st_mode))
            return sl_io_failure(EINVAL);
    }
    for (;;) {
        if (enabled) {
            int cancelled = sl_wait_cancel((int)cancellation);
            if (cancelled < 0 && sl_last_error == EINTR) {
                sl_last_error = 0;
                int ignored_timeout;
                int interrupted_expiry = sl_wait_timeout(deadline, &ignored_timeout);
                if (interrupted_expiry != 0) return interrupted_expiry;
                continue;
            }
            if (cancelled != 0) return cancelled;
        }
        int timeout;
        int expired = sl_wait_timeout(deadline, &timeout);
        if (expired != 0) return expired;
        struct pollfd sources[2] = {
            {(int)descriptor, interest == 0 ? POLLIN : POLLOUT, 0},
            {enabled ? (int)cancellation : -1, 0, 0}
        };
        int status = poll(sources, enabled ? 2 : 1, timeout);
        if (status < 0) {
            if (errno == EINTR) continue;
            return sl_io_failure(errno);
        }
        /* Check again even when data won the wakeup race. Each check can
         * observe only its own instant, not signals arriving afterward. */
        if (enabled) {
            int cancelled = sl_wait_cancel((int)cancellation);
            if (cancelled < 0 && sl_last_error == EINTR) {
                sl_last_error = 0;
                int ignored_timeout;
                int interrupted_expiry = sl_wait_timeout(deadline, &ignored_timeout);
                if (interrupted_expiry != 0) return interrupted_expiry;
                continue;
            }
            if (cancelled != 0) return cancelled;
        }
        expired = sl_wait_timeout(deadline, &timeout);
        if (expired != 0) return expired;
        if (sources[0].revents & POLLNVAL) return sl_io_failure(EBADF);
        if (sources[0].revents & (POLLIN | POLLOUT | POLLHUP | POLLERR)) return 0;
    }
}

/* D-199: one helper slot per calling process, including pending reap. A forked
 * application's copied PID bookkeeping never owns the parent's helper. */
static pid_t sl_resolver_owner = 0;
static pid_t sl_resolver_child = 0;
#define SL_RESOLVE_LIMIT 64
#define SL_RESOLVE_WORDS (SL_RESOLVE_LIMIT * 5)
#define SL_RESOLVE_FRAME (6 + SL_RESOLVE_WORDS)
#define SL_RESOLVE_MAGIC UINT64_C(0x534c444e533031)

static int sl_resolver_check(int64_t cancellation, int64_t enabled,
                             int64_t deadline, int *timeout) {
    if (enabled) {
        for (;;) {
            int cancelled = sl_wait_cancel((int)cancellation);
            if (cancelled < 0 && sl_last_error == EINTR) {
                int expired = sl_wait_timeout(deadline, timeout);
                if (expired != 0) return expired;
                continue;
            }
            if (cancelled != 0) return cancelled;
            break;
        }
    }
    return sl_wait_timeout(deadline, timeout);
}

static int sl_resolver_cancel_valid(int64_t cancellation, int64_t enabled,
                                    int64_t deadline) {
    if ((enabled != 0 && enabled != 1) || deadline < -1)
        return (int)sl_io_failure(EINVAL);
    if (!enabled) return 0;
    if (cancellation < 0 || cancellation > INT_MAX)
        return (int)sl_io_failure(EBADF);
    int flags = fcntl((int)cancellation, F_GETFL);
    if (flags < 0) return (int)sl_io_failure(errno);
    struct stat metadata;
    if (fstat((int)cancellation, &metadata) != 0)
        return (int)sl_io_failure(errno);
    if ((flags & O_ACCMODE) != O_RDONLY || !S_ISFIFO(metadata.st_mode))
        return (int)sl_io_failure(EINVAL);
    return 0;
}

static int sl_resolver_admit(int64_t cancellation, int64_t enabled,
                             int64_t deadline) {
    pid_t owner = getpid();
    if (sl_resolver_owner != owner) {
        sl_resolver_owner = owner;
        sl_resolver_child = 0;
    }
    for (;;) {
        int timeout;
        int checked = sl_resolver_check(cancellation, enabled, deadline, &timeout);
        if (checked < 0 && sl_last_error == EINTR) continue;
        if (checked != 0) return checked;
        if (!sl_resolver_child) return 0;
        int status;
        pid_t reaped = waitpid(sl_resolver_child, &status, WNOHANG);
        if (reaped == sl_resolver_child || (reaped < 0 && errno == ECHILD)) {
            sl_resolver_child = 0;
            continue;
        }
        if (reaped < 0) {
            if (errno == EINTR) continue;
            return (int)sl_io_failure(errno);
        }
        /* A killed child still occupies the slot. Never block in waitpid or
         * grant each admission slice a fresh deadline. */
        if (timeout < 0 || timeout > 10) timeout = 10;
        struct pollfd source = {.fd = enabled ? (int)cancellation : -1};
        if (poll(&source, enabled ? 1 : 0, timeout) < 0 && errno != EINTR)
            return (int)sl_io_failure(errno);
    }
}

static int sl_resolver_close_inherited(int keep) {
#ifdef SYS_close_range
    if (syscall(SYS_close_range, 0U, (unsigned int)keep - 1U, 0U) == 0 &&
        syscall(SYS_close_range, (unsigned int)keep + 1U, UINT_MAX, 0U) == 0)
        return 0;
#endif
    /* No new kernel-version floor. procfs enumerates even descriptors above a
     * subsequently lowered RLIMIT_NOFILE; guessing that limit can leak an FD. */
    DIR *directory = opendir("/proc/self/fd");
    if (!directory) return errno;
    int scan = dirfd(directory);
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(directory);
        if (!entry) {
            int saved = errno;
            closedir(directory);
            return saved;
        }
        unsigned int descriptor = 0;
        const char *name = entry->d_name;
        if (*name < '0' || *name > '9') continue;
        while (*name >= '0' && *name <= '9') {
            unsigned int digit = (unsigned int)(*name++ - '0');
            if (descriptor > ((unsigned int)INT_MAX - digit) / 10U) break;
            descriptor = descriptor * 10U + digit;
        }
        if (*name) continue;
        if ((int)descriptor != keep && (int)descriptor != scan)
            close((int)descriptor);
    }
}

static uint64_t sl_resolver_half(const unsigned char *bytes) {
    uint64_t word = 0;
    for (int i = 0; i < 8; ++i) word = (word << 8) | bytes[i];
    return word;
}

static void sl_resolver_lookup(const char *host, int64_t port, uint64_t *frame) {
    char service[6];
    snprintf(service, sizeof(service), "%u", (unsigned int)port);
    struct addrinfo hints = {0}, *addresses = NULL;
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_protocol = IPPROTO_TCP;
    hints.ai_flags = AI_NUMERICSERV;
    int code = getaddrinfo(host, service, &hints, &addresses);
    int saved = errno;
    if (code != 0) {
        frame[2] = 4;
        frame[3] = (uint64_t)(int64_t)code;
        frame[4] = code == EAI_SYSTEM ? (uint64_t)saved : 0;
        if (addresses) freeaddrinfo(addresses);
        return;
    }
    for (const struct addrinfo *item = addresses; item; item = item->ai_next) {
        uint64_t endpoint[5] = {0, 0, 0, 0, (uint64_t)port};
        if (item->ai_family == AF_INET && item->ai_addr &&
            item->ai_addrlen >= sizeof(struct sockaddr_in)) {
            const struct sockaddr_in *address = (const struct sockaddr_in *)item->ai_addr;
            endpoint[0] = 4;
            endpoint[2] = ntohl(address->sin_addr.s_addr);
        } else if (item->ai_family == AF_INET6 && item->ai_addr &&
                   item->ai_addrlen >= sizeof(struct sockaddr_in6)) {
            const struct sockaddr_in6 *address = (const struct sockaddr_in6 *)item->ai_addr;
            if (IN6_IS_ADDR_V4MAPPED(&address->sin6_addr)) continue;
            endpoint[0] = 6;
            endpoint[1] = sl_resolver_half(address->sin6_addr.s6_addr);
            endpoint[2] = sl_resolver_half(address->sin6_addr.s6_addr + 8);
            endpoint[3] = address->sin6_scope_id;
        } else {
            continue;
        }
        uint64_t count = frame[5];
        int duplicate = 0;
        for (uint64_t i = 0; i < count; ++i)
            if (memcmp(frame + 6 + i * 5, endpoint, sizeof(endpoint)) == 0)
                duplicate = 1;
        if (duplicate) continue;
        if (count == SL_RESOLVE_LIMIT) {
            frame[2] = 5;
            frame[5] = 0;
            break;
        }
        memcpy(frame + 6 + count * 5, endpoint, sizeof(endpoint));
        frame[5] = count + 1;
    }
    freeaddrinfo(addresses);
    if (frame[2] == 0 && frame[5] == 0) {
        frame[2] = 4;
        frame[3] = (uint64_t)(int64_t)EAI_NONAME;
    }
}

static _Noreturn void sl_resolver_run(int output, const char *host, int64_t port,
                                     const sigset_t *mask) {
    /* The fork window inherits a blocked mask. No copied application handler
     * may run after its descriptors have been closed. */
    struct sigaction action = {0};
    action.sa_handler = SIG_DFL;
    sigemptyset(&action.sa_mask);
    for (int signal_number = 1; signal_number < NSIG; ++signal_number)
        if (signal_number != SIGKILL && signal_number != SIGSTOP)
            sigaction(signal_number, &action, NULL);
    uint64_t frame[SL_RESOLVE_FRAME] = {SL_RESOLVE_MAGIC, 1, 0, 0, 0, 0};
    int failure = 0;
    if (output != 3 && dup2(output, 3) < 0) failure = errno;
    if (!failure) failure = sl_resolver_close_inherited(3);
    if (sigprocmask(SIG_SETMASK, mask, NULL) != 0 && !failure) failure = errno;
    if (failure) {
        frame[2] = 1;
        frame[4] = (uint64_t)failure;
    } else {
        sl_resolver_lookup(host, port, frame);
    }
    /* Linux PIPE_BUF is at least4096; one frame is2608 bytes. No stdio flush
     * or application cleanup executes in this child. */
    ssize_t sent;
    do { sent = write(3, frame, sizeof(frame)); } while (sent < 0 && errno == EINTR);
    _exit(sent == (ssize_t)sizeof(frame) ? 0 : 1);
}

static void sl_resolver_stop(void) {
    if (!sl_resolver_child) return;
    int status;
    pid_t reaped = waitpid(sl_resolver_child, &status, WNOHANG);
    if (reaped == sl_resolver_child || (reaped < 0 && errno == ECHILD)) {
        sl_resolver_child = 0;
        return;
    }
    /* SIGCHLD remains blocked and auto-reap was refused, so the PID cannot
     * be recycled between this observation and kill. Never kill a stale PID
     * later, after restoring delivery to an application's handler. */
    kill(sl_resolver_child, SIGKILL);
    reaped = waitpid(sl_resolver_child, &status, WNOHANG);
    if (reaped == sl_resolver_child || (reaped < 0 && errno == ECHILD))
        sl_resolver_child = 0;
}

static int sl_resolver_frame_valid(const uint64_t *frame, int64_t port) {
    if (frame[0] != SL_RESOLVE_MAGIC || frame[1] != 1) return 0;
    if (frame[2] == 1)
        return frame[3] == 0 && frame[5] == 0 && frame[4] > 0 && frame[4] <= INT_MAX;
    if (frame[2] == 4)
        return (int64_t)frame[3] != 0 && (int64_t)frame[3] >= INT_MIN &&
            (int64_t)frame[3] <= INT_MAX && frame[5] == 0 &&
            ((int64_t)frame[3] == EAI_SYSTEM ? frame[4] > 0 && frame[4] <= INT_MAX
                                           : frame[4] == 0);
    if (frame[2] == 5) return frame[3] == 0 && frame[4] == 0 && frame[5] == 0;
    if (frame[2] != 0 || frame[3] || frame[4] || frame[5] == 0 ||
        frame[5] > SL_RESOLVE_LIMIT) return 0;
    for (uint64_t i = 0; i < frame[5]; ++i) {
        const uint64_t *endpoint = frame + 6 + i * 5;
        if (endpoint[4] != (uint64_t)port) return 0;
        if (endpoint[0] == 4) {
            if (endpoint[1] || endpoint[2] > UINT32_MAX || endpoint[3]) return 0;
        } else if (endpoint[0] == 6) {
            if (endpoint[3] > UINT32_MAX) return 0;
        } else {
            return 0;
        }
    }
    return 1;
}

int64_t sl_rt_net_resolve(const char *host, int64_t length, int64_t port,
                          uint64_t *endpoints, int64_t words,
                          int64_t *cause, int64_t cause_words,
                          int64_t cancellation, int64_t enabled, int64_t deadline) {
    sl_last_error = 0;
    if (!host || length < 1 || length > 255 || memchr(host, 0, (size_t)length) ||
        port < 0 || port > 65535 || !endpoints || words != SL_RESOLVE_WORDS ||
        !cause || cause_words != 2) return sl_io_failure(EINVAL);
    if (sl_resolver_cancel_valid(cancellation, enabled, deadline) < 0) return -1;
    struct sigaction disposition;
    if (sigaction(SIGCHLD, NULL, &disposition) != 0) return sl_io_failure(errno);
    if (disposition.sa_handler == SIG_IGN || (disposition.sa_flags & SA_NOCLDWAIT))
        return sl_io_failure(ENOTSUP);
    sigset_t blocked, previous;
    sigemptyset(&blocked);
    sigaddset(&blocked, SIGCHLD);
    if (sigprocmask(SIG_BLOCK, &blocked, &previous) != 0) return sl_io_failure(errno);
    int64_t result = -1;
    int launched = 0;
    int descriptors[2] = {-1, -1};
    int status = sl_resolver_admit(cancellation, enabled, deadline);
    if (status != 0) {
        result = status < 0 ? -1 : status == 1 ? -2 : -3;
        goto done;
    }
    char name[256];
    memcpy(name, host, (size_t)length);
    name[length] = 0;
    if (pipe2(descriptors, O_CLOEXEC | O_NONBLOCK) != 0) {
        sl_io_failure(errno);
        goto done;
    }
    sigset_t all, launch_mask;
    sigfillset(&all);
    if (sigprocmask(SIG_SETMASK, &all, &launch_mask) != 0) {
        sl_io_failure(errno);
        goto done;
    }
    pid_t child = fork();
    int launch_error = errno;
    if (child == 0) sl_resolver_run(descriptors[1], name, port, &previous);
    if (child > 0) { sl_resolver_child = child; launched = 1; }
    if (sigprocmask(SIG_SETMASK, &launch_mask, NULL) != 0) {
        if (launched) sl_resolver_stop();
        RT_FAIL("cannot restore the signal mask after resolver launch");
    }
    if (child < 0) {
        sl_io_failure(launch_error);
        goto done;
    }
    close(descriptors[1]);
    descriptors[1] = -1;
    uint64_t frame[SL_RESOLVE_FRAME];
    size_t received = 0;
    for (;;) {
        status = (int)sl_rt_io_wait(descriptors[0], cancellation, enabled, 0, deadline);
        if (status != 0) {
            result = status < 0 ? -1 : status == 1 ? -2 : -3;
            goto done;
        }
        unsigned char extra;
        ssize_t got = received < sizeof(frame)
            ? read(descriptors[0], (unsigned char *)frame + received, sizeof(frame) - received)
            : read(descriptors[0], &extra, 1);
        if (got < 0) {
            if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK) continue;
            sl_io_failure(errno);
            goto done;
        }
        if (got == 0 && received == sizeof(frame)) break;
        if (got == 0 || received == sizeof(frame)) {
            sl_io_failure(EIO);
            goto done;
        }
        received += (size_t)got;
    }
    int timeout;
    status = sl_resolver_check(cancellation, enabled, deadline, &timeout);
    if (status != 0) {
        if (status < 0) result = -1;
        else result = status == 1 ? -2 : -3;
        goto done;
    }
    if (!sl_resolver_frame_valid(frame, port)) {
        sl_io_failure(EIO);
        goto done;
    }
    if (frame[2] == 1) {
        sl_io_failure((int)frame[4]);
    } else if (frame[2] == 4) {
        cause[0] = (int64_t)frame[3];
        cause[1] = (int64_t)frame[4];
        result = -4;
    } else if (frame[2] == 5) {
        result = -5;
    } else {
        memcpy(endpoints, frame + 6, (size_t)frame[5] * 5 * sizeof(uint64_t));
        result = (int64_t)frame[5];
    }
done:;
    int saved_error = (int)sl_last_error;
    int saved_errno = errno;
    if (descriptors[0] >= 0) close(descriptors[0]);
    if (descriptors[1] >= 0) close(descriptors[1]);
    /* A failed admission must not touch the previous call's already-killed
     * pending child. It is reaped only by admission, never killed by stale PID. */
    if (launched && sl_resolver_child) sl_resolver_stop();
    if (sigprocmask(SIG_SETMASK, &previous, NULL) != 0)
        RT_FAIL("cannot restore the signal mask after resolver wait");
    sl_last_error = result == -1 ? saved_error : 0;
    errno = saved_errno;
    return result;
}

/* EAI values are their own domain; this pure classifier never consumes errno. */
int64_t sl_rt_net_resolve_kind(int64_t code) {
    if (code == EAI_NONAME) return 1;
#ifdef EAI_NODATA
    if (code == EAI_NODATA) return 1;
#endif
    if (code == EAI_AGAIN) return 2;
    if (code == EAI_MEMORY) return 3;
    if (code == EAI_SYSTEM) return 4;
    return 0;
}

/* A quiescent caller can drain the last pending PID without starting lookup.
 * Shutdown uses its own remaining budget; no implicit global signal handler. */
int64_t sl_rt_net_resolver_reap(int64_t cancellation, int64_t enabled, int64_t deadline) {
    sl_last_error = 0;
    if (sl_resolver_cancel_valid(cancellation, enabled, deadline) < 0) return -1;
    struct sigaction disposition;
    if (sigaction(SIGCHLD, NULL, &disposition) != 0) return sl_io_failure(errno);
    if (disposition.sa_handler == SIG_IGN || (disposition.sa_flags & SA_NOCLDWAIT))
        return sl_io_failure(ENOTSUP);
    sigset_t blocked, previous;
    sigemptyset(&blocked);
    sigaddset(&blocked, SIGCHLD);
    if (sigprocmask(SIG_BLOCK, &blocked, &previous) != 0) return sl_io_failure(errno);
    int status = sl_resolver_admit(cancellation, enabled, deadline);
    int saved_error = (int)sl_last_error;
    int saved_errno = errno;
    if (sigprocmask(SIG_SETMASK, &previous, NULL) != 0)
        RT_FAIL("cannot restore the signal mask after resolver reap");
    sl_last_error = status < 0 ? saved_error : 0;
    errno = saved_errno;
    return status < 0 ? -1 : status == 1 ? -2 : status == 2 ? -3 : 0;
}

/* D-200: endpoint words are numeric values, never a native sockaddr layout. */
static int sl_net_sockaddr(const uint64_t *words, int64_t count, int connecting,
                           struct sockaddr_storage *storage, socklen_t *length) {
    if (count != 5 || !words) return (int)sl_io_failure(EINVAL);
    if (words[4] > 65535 || (connecting && words[4] == 0))
        return (int)sl_io_failure(EINVAL);
    memset(storage, 0, sizeof(*storage));
    if (words[0] == 4) {
        if (words[1] || words[2] > UINT32_MAX || words[3])
            return (int)sl_io_failure(EINVAL);
        struct sockaddr_in *address = (struct sockaddr_in *)storage;
        address->sin_family = AF_INET;
        address->sin_port = htons((uint16_t)words[4]);
        address->sin_addr.s_addr = htonl((uint32_t)words[2]);
        *length = sizeof(*address);
    } else if (words[0] == 6) {
        if (words[3] > UINT32_MAX ||
            (words[1] == 0 && (words[2] >> 32) == UINT64_C(0xffff)))
            return (int)sl_io_failure(EINVAL);
        struct sockaddr_in6 *address = (struct sockaddr_in6 *)storage;
        address->sin6_family = AF_INET6;
        address->sin6_port = htons((uint16_t)words[4]);
        address->sin6_scope_id = (uint32_t)words[3];
        for (int i = 0; i < 8; ++i) {
            address->sin6_addr.s6_addr[i] = (uint8_t)(words[1] >> (56 - i * 8));
            address->sin6_addr.s6_addr[i + 8] = (uint8_t)(words[2] >> (56 - i * 8));
        }
        *length = sizeof(*address);
    } else return (int)sl_io_failure(EINVAL);
    return 0;
}

static int sl_net_endpoint(const struct sockaddr_storage *storage, socklen_t length,
                           uint64_t *words) {
    uint64_t complete[5] = {0, 0, 0, 0, 0};
    if (storage->ss_family == AF_INET) {
        if (length < sizeof(struct sockaddr_in)) return (int)sl_io_failure(EIO);
        const struct sockaddr_in *address = (const struct sockaddr_in *)storage;
        complete[0] = 4;
        complete[2] = ntohl(address->sin_addr.s_addr);
        complete[4] = ntohs(address->sin_port);
    } else if (storage->ss_family == AF_INET6) {
        if (length < sizeof(struct sockaddr_in6)) return (int)sl_io_failure(EIO);
        const struct sockaddr_in6 *address = (const struct sockaddr_in6 *)storage;
        complete[0] = 6;
        for (int i = 0; i < 8; ++i) {
            complete[1] = (complete[1] << 8) | address->sin6_addr.s6_addr[i];
            complete[2] = (complete[2] << 8) | address->sin6_addr.s6_addr[i + 8];
        }
        if (complete[1] == 0 && (complete[2] >> 32) == UINT64_C(0xffff))
            return (int)sl_io_failure(EINVAL);
        complete[3] = address->sin6_scope_id;
        complete[4] = ntohs(address->sin6_port);
    } else return (int)sl_io_failure(EAFNOSUPPORT);
    memcpy(words, complete, sizeof(complete));
    return 0;
}

static int sl_net_socket(int family) {
    int descriptor = socket(family, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC,
                            IPPROTO_TCP);
    if (descriptor < 0) return (int)sl_io_failure(errno);
    if (family == AF_INET6) {
        int only = 1;
        if (setsockopt(descriptor, IPPROTO_IPV6, IPV6_V6ONLY, &only, sizeof(only)) != 0) {
            int saved = errno;
            close(descriptor);
            return (int)sl_io_failure(saved);
        }
    }
    return descriptor;
}

static int64_t sl_net_rollback(int descriptor, int error) {
    close(descriptor);
    return sl_io_failure(error);
}

int64_t sl_rt_net_listen(const uint64_t *words, int64_t count, int64_t backlog,
                         int64_t reuse_address, int64_t reuse_port) {
    sl_last_error = 0;
    if (backlog < 1 || backlog > INT_MAX ||
        (reuse_address != 0 && reuse_address != 1) ||
        (reuse_port != 0 && reuse_port != 1)) return sl_io_failure(EINVAL);
    struct sockaddr_storage address;
    socklen_t length;
    if (sl_net_sockaddr(words, count, 0, &address, &length) != 0) return -1;
    int descriptor = sl_net_socket(address.ss_family);
    if (descriptor < 0) return -1;
    int shared_address = (int)reuse_address, shared_port = (int)reuse_port;
    if (setsockopt(descriptor, SOL_SOCKET, SO_REUSEADDR, &shared_address,
                   sizeof(shared_address)) != 0)
        return sl_net_rollback(descriptor, errno);
    if (setsockopt(descriptor, SOL_SOCKET, SO_REUSEPORT, &shared_port,
                   sizeof(shared_port)) != 0)
        return sl_net_rollback(descriptor, errno);
    if (bind(descriptor, (const struct sockaddr *)&address, length) != 0)
        return sl_net_rollback(descriptor, errno);
    if (listen(descriptor, (int)backlog) != 0)
        return sl_net_rollback(descriptor, errno);
    sl_last_error = 0;
    return descriptor;
}

int64_t sl_rt_net_accept(int64_t listener) {
    sl_last_error = 0;
    if (listener < 0 || listener > INT_MAX) return sl_io_failure(EBADF);
    int flags = fcntl((int)listener, F_GETFL);
    if (flags < 0) return sl_io_failure(errno);
    /* accept4's flags apply to the new socket, not to the listening syscall. */
    if (!(flags & O_NONBLOCK)) return sl_io_failure(EINVAL);
    int descriptor = accept4((int)listener, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
    if (descriptor < 0) return sl_io_failure(errno);
    return descriptor;
}

int64_t sl_rt_net_address(int64_t descriptor, uint64_t *words, int64_t count,
                          int64_t peer) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) return sl_io_failure(EBADF);
    if (count != 5 || !words || (peer != 0 && peer != 1)) return sl_io_failure(EINVAL);
    struct sockaddr_storage address;
    memset(&address, 0, sizeof(address));
    socklen_t length = sizeof(address);
    int status = peer ? getpeername((int)descriptor, (struct sockaddr *)&address, &length)
                      : getsockname((int)descriptor, (struct sockaddr *)&address, &length);
    if (status != 0) return sl_io_failure(errno);
    if (sl_net_endpoint(&address, length, words) != 0) return -1;
    return 0;
}

int64_t sl_rt_net_shutdown(int64_t descriptor, int64_t direction) {
    sl_last_error = 0;
    if (descriptor < 0 || descriptor > INT_MAX) return sl_io_failure(EBADF);
    if (direction < 0 || direction > 2) return sl_io_failure(EINVAL);
    int how = direction == 0 ? SHUT_RD : direction == 1 ? SHUT_WR : SHUT_RDWR;
    if (shutdown((int)descriptor, how) != 0) return sl_io_failure(errno);
    return 0;
}

static int64_t sl_net_policy_failure(int descriptor, int status) {
    int saved = (int)sl_last_error;
    if (descriptor >= 0) close(descriptor);
    if (status < 0) return sl_io_failure(saved);
    sl_last_error = 0;
    errno = 0;
    return status == 1 ? -2 : -3;
}

int64_t sl_rt_net_connect(const uint64_t *words, int64_t count,
                          int64_t cancellation, int64_t enabled, int64_t deadline) {
    sl_last_error = 0;
    struct sockaddr_storage address;
    socklen_t length;
    if (sl_net_sockaddr(words, count, 1, &address, &length) != 0) return -1;
    /* These are the same policy checks used by bounded resolution, so numeric
     * candidates cannot accidentally receive a different cancellation budget. */
    if (sl_resolver_cancel_valid(cancellation, enabled, deadline) != 0) return -1;
    int timeout;
    int checked = sl_resolver_check(cancellation, enabled, deadline, &timeout);
    if (checked != 0) return sl_net_policy_failure(-1, checked);
    int descriptor = sl_net_socket(address.ss_family);
    if (descriptor < 0) return -1;
    checked = sl_resolver_check(cancellation, enabled, deadline, &timeout);
    if (checked != 0) return sl_net_policy_failure(descriptor, checked);
    if (connect(descriptor, (const struct sockaddr *)&address, length) != 0) {
        int saved = errno;
        if (saved != EINPROGRESS) return sl_net_rollback(descriptor, saved);
        int64_t status = sl_rt_io_wait(descriptor, cancellation, enabled, 1, deadline);
        if (status != 0) return sl_net_policy_failure(descriptor, (int)status);
        int failure = 0;
        socklen_t failure_size = sizeof(failure);
        if (getsockopt(descriptor, SOL_SOCKET, SO_ERROR, &failure, &failure_size) != 0)
            return sl_net_rollback(descriptor, errno);
        if (failure_size != sizeof(failure)) return sl_net_rollback(descriptor, EIO);
        if (failure != 0) return sl_net_rollback(descriptor, failure);
    }
    struct sockaddr_storage peer;
    memset(&peer, 0, sizeof(peer));
    socklen_t peer_length = sizeof(peer);
    if (getpeername(descriptor, (struct sockaddr *)&peer, &peer_length) != 0)
        return sl_net_rollback(descriptor, errno);
    if (peer.ss_family != address.ss_family) return sl_net_rollback(descriptor, EIO);
    uint64_t verified[5];
    if (sl_net_endpoint(&peer, peer_length, verified) != 0)
        return sl_net_rollback(descriptor, (int)sl_last_error);
    checked = sl_resolver_check(cancellation, enabled, deadline, &timeout);
    if (checked != 0) return sl_net_policy_failure(descriptor, checked);
    sl_last_error = 0;
    return descriptor;
}
