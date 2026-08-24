#ifndef PHRUST_SHIM_H
#define PHRUST_SHIM_H

#include <stddef.h>

/* --- engine lifecycle (process-global, once per process) --- */

/* Starts the PHP engine. Call exactly once per process, before any fork.
 * `ini_overrides` is a newline-separated list of ini directives, or NULL.
 * Returns 0 on success, -1 on failure. */
int phrust_php_init(const char *ini_overrides);

/* Stops the PHP engine. */
void phrust_php_shutdown(void);

/* The PHP version the shim is linked against. Never NULL. */
const char *phrust_php_version(void);

/* --- request lifecycle --- */

/* Begins a request. Returns 0 on success, -1 on failure. */
int phrust_request_startup(void);

/* Ends the current request. This tears down the executor and frees the request
 * arena, destroying everything userland created - including a booted
 * application. A child calls this only immediately before exiting, so that
 * sessions are written back and shutdown functions run. */
void phrust_request_shutdown(void);

/* --- per-request SAPI state, safe to cycle inside one request --- */

/* Resets SAPI-side request state: the header list, `headers_sent`, the POST
 * plumbing. Unlike phrust_request_shutdown this does NOT touch the executor
 * heap, so the booted application survives. */
void phrust_sapi_activate(void);

/* Tears down SAPI-side request state. */
void phrust_sapi_deactivate(void);

/* Rebuilds $_SERVER/$_GET/$_POST/$_COOKIE/$_FILES from the current request
 * info. Call after phrust_set_request_info and phrust_sapi_activate. */
void phrust_refresh_superglobals(void);

/* Points SG(request_info) at this request. The shim copies every string, so
 * the caller may free its own buffers immediately. Any argument may be NULL. */
void phrust_set_request_info(const char *method,
                             const char *request_uri,
                             const char *query_string,
                             const char *content_type,
                             size_t content_length,
                             const char *cookies);

/* Adds one entry to $_SERVER. Only valid from the register-variables callback,
 * where `track_vars_array` is the zval the callback was handed. */
void phrust_register_variable(const char *name, const char *value, void *track_vars_array);

/* --- script execution --- */

/* Compiles and executes a file in the current request. Returns 0 on success,
 * -1 if the script failed to run, -2 on a fatal error, -3 on a clean exit(). */
int phrust_execute_file(const char *filename);

/* Flushes PHP's output buffers and sends headers, as end-of-request would.
 * Needed because a child does not run a full request shutdown per request. */
void phrust_finish_request_output(void);

/* Applies .user.ini files from the document root down to the script's own
 * directory, as php-fpm does. Safe to call with NULL for either argument. */
void phrust_activate_user_ini(const char *docroot, const char *script_path);

/* phrust_sapi_activate() and phrust_refresh_superglobals() together, under a
 * bailout guard. Returns 0 if PHP bailed out while activating the request --
 * building superglobals allocates, so exhausting memory_limit lands here.
 * Prefer this to calling the two separately from Rust: an unguarded bailout
 * longjmps through the calling Rust frames without running their destructors. */
int phrust_activate_request(void);

#endif /* PHRUST_SHIM_H */
