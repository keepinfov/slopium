/* Valgrind's all-FD mode also checks the inherited test stdio baseline.
 * Link only into memory-test executables, never into the shipped runtime. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef SL_TEST_STDIO_LEAKS
#include <unistd.h>
#endif

static int input_open = 1;

/* The raw fd0 child transfers this baseline slot before acquiring its pipe.
 * Skipping it afterwards makes a leaked owner at fd0 visible to Valgrind. */
void sl_test_stdio_release_stdin(void) {
    assert(input_open);
    assert(fclose(stdin) == 0);
    input_open = 0;
}

static void finish_stdio(void) {
#ifdef SL_TEST_STDIO_LEAKS
    int ordinary[2];
    assert(pipe(ordinary) == 0 && ordinary[0] >= 3);
    assert(close(ordinary[1]) == 0);
#endif
    /* Never sweep arbitrary descriptors: owner/allocator ledgers run first. */
    if (input_open) assert(fclose(stdin) == 0);
    assert(fclose(stdout) == 0);
    assert(fclose(stderr) == 0);
#ifdef SL_TEST_STDIO_LEAKS
    int zero[2];
    assert(pipe(zero) == 0 && zero[0] == 0);
    assert(close(zero[1]) == 0);
#endif
}

__attribute__((constructor)) static void register_stdio(void) {
    assert(atexit(finish_stdio) == 0);
}
