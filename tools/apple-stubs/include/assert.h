/* Minimal ISO C <assert.h> for cross-compiling to macOS without its SDK. */
#undef assert
#ifdef NDEBUG
#define assert(expression) ((void)0)
#else
void __assert_rtn(const char *, const char *, int, const char *) __attribute__((noreturn));
#define assert(expression) \
  ((expression) ? (void)0 : __assert_rtn(__func__, __FILE__, __LINE__, #expression))
#endif
#ifndef __cplusplus
#undef static_assert
#define static_assert _Static_assert
#endif
