#ifndef PHRUST_SHIM_H
#define PHRUST_SHIM_H

#include <stddef.h>
#include <stdbool.h>

/* --- engine lifecycle (process-global, once per process) --- */

/* Starts the PHP engine. Call exactly once per process, before any fork.
 * `ini_overrides` is a newline-separated list of ini directives, or NULL.
 * `ini_file` selects the primary php.ini, or NULL for normal PHP discovery.
 * Returns 0 on success, -1 on failure. */
int phrust_php_init(const char *ini_overrides, const char *ini_file, bool native_requests);

/* Pause PHP's execution timer before a warm zygote waits for children. */
int phrust_php_prepare_fork(void);

/* Reinitialize PHP in the child of a single-threaded zygote. */
int phrust_php_after_fork(void);

/* Stops the PHP engine. */
void phrust_php_shutdown(void);

/* Each ZTS worker thread can run several scripts before detaching. */
int phrust_php_zts(void);
size_t phrust_php_heap(void);
void phrust_thread_start(void);
void phrust_arm_deadline(unsigned int seconds);
size_t phrust_poll_deadlines(void);
void phrust_thread_reset(void);
void phrust_thread_stop(void);

/* The PHP version the shim is linked against. Never NULL. */
const char *phrust_php_version(void);

/* --- request lifecycle --- */

/* Begins a request. Returns 0 on success, -1 on failure. */
int phrust_request_startup(void);

/* Ends the current request. This tears down the executor and frees the request
 * arena. Returns 0 on a fatal error, including failures during shutdown. */
int phrust_request_shutdown(void);

/* --- per-request SAPI state, safe to cycle inside one request --- */

/* Tears down SAPI-side request state. Returns 0 on bailout. */
int phrust_sapi_deactivate(void);

/* Offsets into the thread's string buffer. Each name is NUL-terminated
 * immediately before its value. Matches request::ServerVar. */
typedef struct {
    size_t name;
    size_t value;
    size_t value_len;
} phrust_server_var;

/* Borrow Rust's buffers until SAPI deactivation or shutdown. A non-NULL
 * remote_addr selects native HTTP header pairs instead of CGI variables.
 * The body is binary and valid for exactly content_length bytes. */
void phrust_set_request_info(char *method, char *request_uri, char *query_string,
                             char *content_type, size_t content_length, char *cookies,
                             const char *root, const char *script, const char *strings,
                             const phrust_server_var *vars, size_t count,
                             const char *remote_addr, const unsigned char *body,
                             const char *script_name, const char *path_info);

/* --- script execution --- */

/* Compiles and executes a file in the current request. Returns 0 on success,
 * -1 if the script failed to run, -2 on a fatal error, -3 on a clean exit(). */
int phrust_execute_file(const char *filename);

/* Flushes PHP's output buffers and sends headers, as end-of-request would.
 * Needed because a child does not run a full request shutdown per request. */
int phrust_finish_request_output(void);

/* phrust_sapi_activate() and phrust_refresh_superglobals() together, under a
 * bailout guard. Returns 0 if PHP bailed out while activating the request --
 * building superglobals allocates, so exhausting memory_limit lands here.
 * Prefer this to calling the two separately from Rust: an unguarded bailout
 * longjmps through the calling Rust frames without running their destructors. */
int phrust_activate_request(void);

#endif /* PHRUST_SHIM_H */
