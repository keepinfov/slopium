/* One child process owns the fixture state. Interpose only the final syscall,
 * so a repeated release fails before it can silently close a reused number. */
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>
#include <sys/resource.h>

extern int __real_close(int);
extern void *__real_sl_rt_alloc(uint64_t);
extern void __real_sl_rt_free(void *);
extern int64_t sl_rt_last_error(void);
extern int64_t sl_rt_fd_close(int64_t);
static unsigned char live[4096];
static int active, opened, closed, fail_fd = -1, reused = -1, saved_stdin = -1;
static uint64_t allocations, frees;

void *__wrap_sl_rt_alloc(uint64_t size) {
    ++allocations;
    return __real_sl_rt_alloc(size);
}
void __wrap_sl_rt_free(void *pointer) {
    if (pointer != NULL) ++frees;
    __real_sl_rt_free(pointer);
}
static int pipe_read(void) {
    int pair[2];
    assert(pipe(pair) == 0);
    assert(__real_close(pair[1]) == 0);
    return pair[0];
}
static int64_t register_fd(int fd) {
    assert(fd >= 0 && fd < (int)sizeof(live));
    assert(!live[fd]);
    live[fd] = 1; ++active; ++opened;
    return fd;
}
int64_t sl_test_open(void) { return register_fd(pipe_read()); }
int64_t sl_test_open_zero(void) {
    assert(saved_stdin == -1 && active == 0);
    saved_stdin = dup(0);
    assert(saved_stdin >= 0);
    int fd = pipe_read();
    assert(dup2(fd, 0) == 0);
    assert(__real_close(fd) == 0);
    return register_fd(0);
}
int __wrap_close(int fd) {
    assert(fd >= 0 && fd < (int)sizeof(live) && live[fd]);
    assert(__real_close(fd) == 0);
    live[fd] = 0; --active; ++closed;
    if (fd == fail_fd) {
        fail_fd = -1;
        reused = pipe_read();
        assert(reused == fd);
        errno = EIO;
        return -1;
    }
    return 0;
}
void sl_test_open_check(int64_t fd) {
    assert(fd >= 0 && fd < (int64_t)sizeof(live) && live[fd]);
    assert(fcntl((int)fd, F_GETFD) >= 0);
}
void sl_test_zero_check(int64_t fd) {
    assert(fd == 0);
    sl_test_open_check(fd);
}
void sl_test_closed_check(int64_t fd) {
    assert(fd >= 0 && fd < (int64_t)sizeof(live) && !live[fd]);
    assert(fcntl((int)fd, F_GETFD) == -1 && errno == EBADF);
}
void sl_test_checkpoint(void) { assert(active == 0 && opened == closed); }
void sl_test_cost_zero(void) { assert(allocations == 0 && frees == 0); }
void sl_test_seed_error(void) {
    assert(sl_rt_fd_close(-1) == -1);
    assert(sl_rt_last_error() == EBADF);
    errno = EDOM;
}
void sl_test_check_error(void) {
    assert(sl_rt_last_error() == EBADF && errno == EDOM);
}
void sl_test_fail_close(int64_t fd) {
    assert(fail_fd == -1 && reused == -1);
    fail_fd = (int)fd;
}
void sl_test_reused_check(int64_t status, int64_t error) {
    assert(status == -1 && error == EIO && reused >= 0);
    assert(fcntl(reused, F_GETFD) >= 0);
    assert(__real_close(reused) == 0);
    reused = -1;
}
void sl_test_reused_drop_check(void) {
    assert(reused >= 0 && fail_fd == -1);
    assert(fcntl(reused, F_GETFD) >= 0);
    assert(__real_close(reused) == 0);
    reused = -1;
}
void sl_test_finish(void) {
    sl_test_checkpoint();
    /* The caller still owns its Result; final allocator balance is checked
     * after the generated Slopium entry returns by the atexit hook below. */
    assert(opened >= 30 && saved_stdin >= 0 && fail_fd == -1 && reused == -1);
    assert(dup2(saved_stdin, 0) == 0);
    assert(__real_close(saved_stdin) == 0);
    saved_stdin = -1;
    puts("owned-fd: paths, fd0, error reuse, and allocation counts ... ok");
}
#include <stdlib.h>
static void final_balance(void) {
    assert(active == 0 && opened == closed && allocations == frees);
    /* Restoring stdin creates a new descriptor for this isolated child, not
     * an inherited one. Release the harness-owned restoration after entry
     * returns too, so --track-fds=all can check every newly opened number. */
    assert(saved_stdin == -1);
#ifdef SL_TEST_VALGRIND_STDIO
    /* The Valgrind launcher closes nonstandard parent descriptors before exec.
     * Its "all" mode also counts inherited standard streams as leaks, so close
     * just that known baseline after every resource/allocator assertion. Never
     * sweep descriptors opened by the fixture: the negative control below must
     * still expose both an ordinary descriptor and descriptor zero at exit. */
#ifdef SL_TEST_VALGRIND_LEAK
    assert(pipe_read() >= 3);
#endif
    assert(fclose(stdin) == 0);
    assert(fclose(stdout) == 0);
    assert(fclose(stderr) == 0);
#ifdef SL_TEST_VALGRIND_LEAK
    assert(pipe_read() == STDIN_FILENO);
#endif
#else
    /* Sanitizers retain their reporting streams through process teardown. */
    assert(__real_close(STDIN_FILENO) == 0);
#endif
}
__attribute__((constructor)) static void register_balance(void) {
    struct rlimit no_core = {0, 0};
    assert(setrlimit(RLIMIT_CORE, &no_core) == 0);
    assert(atexit(final_balance) == 0);
}
