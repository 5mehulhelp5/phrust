#ifndef PHRUST_SHIM_H
#define PHRUST_SHIM_H

#include <stddef.h>

/* Starts the PHP engine. Call exactly once per process, before any fork.
 * `ini_overrides` is a newline-separated list of ini directives, or NULL.
 * Returns 0 on success, -1 on failure. */
int phrust_php_init(const char *ini_overrides);

/* Stops the PHP engine. */
void phrust_php_shutdown(void);

/* The PHP version the shim is linked against. Never NULL. */
const char *phrust_php_version(void);

/* Begins a request. Returns 0 on success, -1 on failure. */
int phrust_request_startup(void);

/* Compiles and executes a file in the current request.
 * Returns 0 on success, -1 on PHP failure, -2 on engine bailout. */
int phrust_execute_file(const char *filename);

/* Ends the current request. */
void phrust_request_shutdown(void);

#endif /* PHRUST_SHIM_H */
