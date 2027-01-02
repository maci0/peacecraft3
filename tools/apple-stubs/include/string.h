/* Minimal ISO C <string.h> for cross-compiling to macOS without its SDK. */
#ifndef APPLE_STUBS_STRING_H
#define APPLE_STUBS_STRING_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
void *memchr(const void *, int, size_t);
int memcmp(const void *, const void *, size_t);
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
char *strchr(const char *, int);
int strcmp(const char *, const char *);
size_t strlen(const char *);
int strncmp(const char *, const char *, size_t);
char *strrchr(const char *, int);
#ifdef __cplusplus
}
#endif
#endif
