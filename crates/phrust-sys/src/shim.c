#include "shim.h"

#include <main/php.h>
#include <main/SAPI.h>
#include <main/php_main.h>
#include <main/php_variables.h>
#include <main/php_ini.h>
#include <main/php_output.h>
#include <Zend/zend_API.h>
#include <Zend/zend_stream.h>
#include <Zend/zend_exceptions.h>
#include <ext/session/php_session.h>

/* Long enough for any real document root; a longer one is not served. */
#define PHRUST_USER_INI_PATH_MAX 4096

#include <string.h>
#include <stdlib.h>

/* ------------------------------------------------------------------------ */
/* The worker contract                                                       */
/*                                                                           */
/* `phrust_handle_request(callable $handler): bool` is a real PHP function,   */
/* registered as an extension below. It inverts control: the application      */
/* boots once and then drives the loop, so nothing is re-bootstrapped between */
/* requests.                                                                  */
/*                                                                            */
/*     $app = require 'bootstrap.php';        // once, ever                   */
/*     while (phrust_handle_request(fn () => $app->handle())) {}              */
/*                                                                            */
/* Each call blocks until the master sends a request, installs the            */
/* superglobals for it, invokes the handler, flushes the response, and        */
/* returns true — or false when this child should retire.                     */
/* ------------------------------------------------------------------------ */

extern int phrust_rs_worker_next_request(void);
extern void phrust_rs_worker_finish(void);

ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_phrust_handle_request, 0, 1, _IS_BOOL, 0)
    ZEND_ARG_TYPE_INFO(0, handler, IS_CALLABLE, 0)
ZEND_END_ARG_INFO()

PHP_FUNCTION(phrust_handle_request)
{
    zend_fcall_info fci;
    zend_fcall_info_cache fcc;
    zval retval;

    ZEND_PARSE_PARAMETERS_START(1, 1)
        Z_PARAM_FUNC(fci, fcc)
    ZEND_PARSE_PARAMETERS_END();

    int next = phrust_rs_worker_next_request();
    if (next < 0) {
        /* Called outside worker mode. Returning false here would end the
         * script's loop before its first iteration and hand the client a blank
         * 200 with nothing logged, which is how a misconfigured mode used to
         * present. An application that must be resident — a Magento worker,
         * say — needs to fail loudly instead. */
        zend_throw_error(
            NULL,
            "phrust_handle_request() requires worker mode; this process is not "
            "running a worker script. Start phrust with --mode worker --worker "
            "<script>, or check $_SERVER['PHRUST_WORKER']."
        );
        RETURN_THROWS();
    }
    if (next == 0) {
        /* No more work: the child is retiring. */
        RETURN_FALSE;
    }

    ZVAL_UNDEF(&retval);
    fci.retval = &retval;
    fci.param_count = 0;
    fci.params = NULL;

    /* exit() is ordinary PHP, not an error: wp_redirect(), wp_die() and
     * Symfony's Runtime all end a perfectly good response with it. In worker
     * mode it must end the *request*, not the worker.
     *
     * zend_bailout() longjmps out of the handler's VM frames without unwinding
     * them, so EG's execute state still points into the abandoned call when
     * control lands back here. Returning into the worker's `while` loop from
     * that state took the child down with it — every request booted a fresh
     * application and worker mode quietly degraded into fork-per-request.
     *
     * `zend_try` and not `zend_first_try`, which is the rule for an entry point
     * called from Rust and exactly wrong here. This is a PHP function: the VM
     * called it, so EG(bailout) already holds php_execute_script's address.
     * zend_first_try expands to `EG(bailout)=NULL; zend_try`, so the save that
     * zend_try makes captures NULL, and zend_end_try restores NULL — the outer
     * address is destroyed by the first request and never comes back. Any
     * later bailout that is not inside a nested zend_try then reaches
     * `if (!EG(bailout))` in _zend_bailout(), prints "Bailed out without a
     * bailout address!" and calls exit(-1) — running atexit handlers and PHP's
     * module shutdown inside a forked child, which is precisely what the
     * zygote uses _exit() everywhere else to prevent.
     *
     * The window is not theoretical: phrust_rs_worker_next_request() runs
     * before this point and builds the superglobals, which is where a request
     * that exhausts memory_limit bails out.
     *
     * NOTE: the catch below contains the bailout so the worker survives, but
     * it does not repair EG's execute state. See docs/internals/failure-model.md
     * for what that means and what it does not. */
    zend_try {
        if (zend_call_function(&fci, &fcc) == SUCCESS) {
            zval_ptr_dtor(&retval);
        }

        /* PHP 8 does not bail out on exit(); it throws an "unwind exit"
         * sentinel that propagates like an exception. zend_call_function
         * therefore returns normally with EG(exception) still set, and the VM
         * carries on unwinding the moment control returns — taking the worker's
         * own `while` loop with it. The response had already been sent, so the
         * symptom was not an error but a silent one: every request booted a
         * fresh application, and worker mode degraded into fork-per-request
         * while still looking like it worked.
         *
         * Clearing the sentinel is what makes exit() mean "this request is
         * finished". It is ordinary PHP — wp_redirect(), wp_die() and Symfony's
         * Runtime all end a perfectly good response with it. */
        if (EG(exception)
            && (zend_is_unwind_exit(EG(exception)) || zend_is_graceful_exit(EG(exception)))) {
            OBJ_RELEASE(EG(exception));
            EG(exception) = NULL;
        } else if (EG(exception)) {
            /* A genuinely uncaught exception. Report it the way PHP would --
             * this bails out, and the catch below contains it -- so the client
             * gets the error and the worker survives to serve the next request. */
            zend_exception_error(EG(exception), E_ERROR);
        }
    } zend_catch {
        /* A fatal. The response, whatever there is of it, is still sent below,
         * and the loop continues: one bad request must not retire the worker. */
    } zend_end_try();

    phrust_rs_worker_finish();
    RETURN_TRUE;
}

static const zend_function_entry phrust_functions[] = {
    PHP_FE(phrust_handle_request, arginfo_phrust_handle_request)
    PHP_FE_END
};

static zend_module_entry phrust_module_entry = {
    STANDARD_MODULE_HEADER,
    "phrust",
    phrust_functions,
    NULL, NULL, NULL, NULL, NULL,
    "0.1.0",
    STANDARD_MODULE_PROPERTIES
};

/* Implemented in Rust (crates/phrust-sys/src/lib.rs). */
extern size_t phrust_rs_ub_write(const char *str, size_t len);
extern void phrust_rs_log_message(const char *message, int syslog_type_int);
extern void phrust_rs_register_variables(void *track_vars_array);
extern void phrust_rs_header(const char *line, size_t len);
extern void phrust_rs_status(int status);
extern size_t phrust_rs_read_post(char *buffer, size_t count_bytes);

/* ------------------------------------------------------------------------ */
/* Request info storage                                                      */
/*                                                                           */
/* SG(request_info) holds borrowed `char *`. PHP frees the fields it creates  */
/* itself (content_type_dup, auth_*), but never these, exactly as the cgi and */
/* fpm SAPIs assume. So the shim owns them and frees them on the next set.    */
/* ------------------------------------------------------------------------ */

/* SAPI_API sapi_activate() only creates the request-body stream when
 * SG(server_context) is non-NULL - it uses it as "is there really a request
 * here?". Other SAPIs point it at their per-request context; phrust keeps its
 * request state on the Rust side, so a stable sentinel address is enough. */
static int phrust_server_context = 0;

static char *ri_method = NULL;
static char *ri_uri = NULL;
static char *ri_query = NULL;
static char *ri_content_type = NULL;
static char *ri_cookies = NULL;

static char *replace(char **slot, const char *value)
{
    free(*slot);
    *slot = value ? strdup(value) : NULL;
    return *slot;
}

void phrust_set_request_info(const char *method,
                             const char *request_uri,
                             const char *query_string,
                             const char *content_type,
                             size_t content_length,
                             const char *cookies)
{
    SG(request_info).request_method = replace(&ri_method, method);
    SG(request_info).request_uri = replace(&ri_uri, request_uri);
    SG(request_info).query_string = replace(&ri_query, query_string);
    SG(request_info).content_type = replace(&ri_content_type, content_type);
    SG(request_info).cookie_data = replace(&ri_cookies, cookies);
    SG(request_info).content_length = (zend_long) content_length;
    SG(request_info).path_translated = ri_uri;
    SG(request_info).proto_num = 1001;
    SG(server_context) = &phrust_server_context;
}

void phrust_register_variable(const char *name, const char *value, void *track_vars_array)
{
    php_register_variable((char *) name, (char *) value, (zval *) track_vars_array);
}

/* ------------------------------------------------------------------------ */
/* SAPI callbacks                                                            */
/* ------------------------------------------------------------------------ */

static size_t sapi_phrust_ub_write(const char *str, size_t str_length)
{
    return phrust_rs_ub_write(str, str_length);
}

static void sapi_phrust_flush(void *server_context)
{
    (void) server_context;
}

static void sapi_phrust_log_message(const char *message, int syslog_type_int)
{
    phrust_rs_log_message(message, syslog_type_int);
}

static int sapi_phrust_send_headers(sapi_headers_struct *sapi_headers)
{
    sapi_header_struct *header;
    zend_llist_position pos;

    phrust_rs_status(sapi_headers->http_response_code);

    header = (sapi_header_struct *) zend_llist_get_first_ex(&sapi_headers->headers, &pos);
    while (header != NULL) {
        phrust_rs_header(header->header, header->header_len);
        header = (sapi_header_struct *) zend_llist_get_next_ex(&sapi_headers->headers, &pos);
    }

    return SAPI_HEADER_SENT_SUCCESSFULLY;
}

static char *sapi_phrust_read_cookies(void)
{
    return ri_cookies;
}

static size_t sapi_phrust_read_post(char *buffer, size_t count_bytes)
{
    return phrust_rs_read_post(buffer, count_bytes);
}

static void sapi_phrust_register_variables(zval *track_vars_array)
{
    php_import_environment_variables(track_vars_array);
    phrust_rs_register_variables((void *) track_vars_array);
}

static int sapi_phrust_startup(sapi_module_struct *sapi_module)
{
    /* Registers phrust_handle_request() so worker scripts can call it. */
    return php_module_startup(sapi_module, &phrust_module_entry);
}

static sapi_module_struct phrust_sapi_module = {
    "phrust",                        /* name */
    "phrust",                        /* pretty name */
    sapi_phrust_startup,             /* startup */
    php_module_shutdown_wrapper,     /* shutdown */
    NULL,                            /* activate */
    NULL,                            /* deactivate */
    sapi_phrust_ub_write,            /* unbuffered write */
    sapi_phrust_flush,               /* flush */
    NULL,                            /* get_stat */
    NULL,                            /* getenv */
    php_error,                       /* sapi_error */
    NULL,                            /* header_handler */
    sapi_phrust_send_headers,        /* send_headers */
    NULL,                            /* send_header */
    sapi_phrust_read_post,           /* read_post */
    sapi_phrust_read_cookies,        /* read_cookies */
    sapi_phrust_register_variables,  /* register_server_variables */
    sapi_phrust_log_message,         /* log_message */
    NULL,                            /* get_request_time */
    NULL,                            /* terminate_process */
    STANDARD_SAPI_MODULE_PROPERTIES
};

/* Defaults chosen for a long-lived server: no output buffering so ub_write
 * streams, no time limit because the master owns timeouts, plain-text errors
 * because they travel over the wire to the log. */
static const char PHRUST_INI_DEFAULTS[] =
    "display_errors=1\n"
    "html_errors=0\n"
    "output_buffering=0\n"
    "implicit_flush=1\n"
    "max_execution_time=0\n"
    "register_argc_argv=0\n"
    /* Critical for worker mode. With JIT auto-globals (the default), the
     * $_SERVER/$_GET/$_POST callbacks fire at *compile* time, so a script
     * compiled during request 1 and reused for request 2 would keep request
     * 1's superglobals forever. Turning JIT off makes
     * zend_activate_auto_globals() rebuild them eagerly on every request,
     * which is what php_hash_environment() is called for. */
    "auto_globals_jit=0\n";

int phrust_php_init(const char *ini_overrides)
{
    size_t defaults_len = strlen(PHRUST_INI_DEFAULTS);
    size_t overrides_len = ini_overrides ? strlen(ini_overrides) : 0;
    char *entries = malloc(defaults_len + overrides_len + 1);

    if (entries == NULL) {
        return -1;
    }
    memcpy(entries, PHRUST_INI_DEFAULTS, defaults_len);
    if (overrides_len > 0) {
        memcpy(entries + defaults_len, ini_overrides, overrides_len);
    }
    entries[defaults_len + overrides_len] = '\0';

    sapi_startup(&phrust_sapi_module);
    phrust_sapi_module.ini_entries = entries;

    if (phrust_sapi_module.startup(&phrust_sapi_module) == FAILURE) {
        return -1;
    }
    return 0;
}

void phrust_php_shutdown(void)
{
    php_module_shutdown();
    sapi_shutdown();
}

const char *phrust_php_version(void)
{
    return PHP_VERSION;
}

int phrust_request_startup(void)
{
    if (php_request_startup() == FAILURE) {
        return -1;
    }

    /* php_request_startup() does not reset the status code, and a child that
     * serves more than one request keeps whatever the last one set. Two things
     * break if this is left alone, and the second is not obvious:
     *
     *   - a 302 from the previous request is still in place for this one, so a
     *     response that never sets a status inherits someone else's redirect;
     *   - PHP only turns an uncaught fatal into a 500 when the code is exactly
     *     200 (main.c: `if (!SG(headers_sent) && http_response_code == 200)`),
     *     so a stale code silently suppresses the 500 and the client gets the
     *     error output under the wrong status.
     *
     * The warm path resets this in phrust_sapi_activate() for the same reason.
     */
    SG(sapi_headers).http_response_code = 200;
    return 0;
}

void phrust_request_shutdown(void)
{
    php_request_shutdown(NULL);
}

void phrust_sapi_activate(void)
{
    sapi_activate();

    /* sapi_activate() reinitialises the header list but leaves the status code
     * alone, because a normal SAPI starts a fresh request each time. A reused
     * child does not, so a 302 set by the previous request would still be in
     * place for this one - and any response that does not set a status
     * explicitly would silently inherit it. */
    SG(sapi_headers).http_response_code = 200;
}

/* ------------------------------------------------------------------------ */
/* .user.ini                                                                  */
/*                                                                            */
/* php-fpm reads .user.ini from the document root down to the script's own    */
/* directory, with a closer file overriding one above it. Magento ships one   */
/* setting memory_limit and max_execution_time, so an application's own       */
/* limits silently did not apply under phrust.                                */
/*                                                                            */
/* PHP's own parser and activator are used rather than a reimplementation:    */
/* php_parse_user_ini_file() decides what the file means and                  */
/* php_ini_activate_config() decides which directives may be changed at this  */
/* stage. Writing either by hand would be a second opinion about PHP's own    */
/* semantics, and the wrong one eventually.                                   */
/* ------------------------------------------------------------------------ */

/* The directives the last request's .user.ini applied, so they can be put back
 * before the next one.
 *
 * Nothing else puts them back. zend_ini_deactivate() is what normally does it,
 * and it runs only inside php_request_shutdown(), which a reused child never
 * calls — so a directive applied for one directory stayed applied for every
 * later request that child served. A single hit on a directory carrying
 * auto_prepend_file would prepend that script to the whole site until the
 * child retired.
 *
 * Restoring by name rather than calling zend_ini_deactivate() is the point:
 * that reverts *every* modified entry, including an ini_set() a worker script
 * made once at boot, which it is entitled to keep. zend_restore_ini_entry()
 * looks the name up in EG(modified_ini_directives), so anything phrust did not
 * apply is left alone, and a name that is not modified is a harmless no-op. */
static char **ri_user_ini_names = NULL;
static size_t ri_user_ini_count = 0;

static void phrust_restore_user_ini(void)
{
    for (size_t i = 0; i < ri_user_ini_count; i++) {
        zend_string *name =
            zend_string_init(ri_user_ini_names[i], strlen(ri_user_ini_names[i]), 0);
        zend_restore_ini_entry(name, ZEND_INI_STAGE_DEACTIVATE);
        zend_string_release(name);
        free(ri_user_ini_names[i]);
    }
    free(ri_user_ini_names);
    ri_user_ini_names = NULL;
    ri_user_ini_count = 0;
}

/* Records the names in one parsed .user.ini. A directive named by both a file
 * and one closer to the script is recorded twice; restoring it twice is
 * harmless, because the first restore returns it to the value it had before
 * either file was applied and removes it from the modified set. */
static void phrust_remember_user_ini(HashTable *parsed)
{
    zend_string *key;
    ZEND_HASH_FOREACH_STR_KEY(parsed, key) {
        if (key == NULL) {
            continue;
        }
        char **grown =
            realloc(ri_user_ini_names, (ri_user_ini_count + 1) * sizeof(char *));
        if (grown == NULL) {
            return;
        }
        ri_user_ini_names = grown;
        char *copy = strdup(ZSTR_VAL(key));
        if (copy == NULL) {
            return;
        }
        ri_user_ini_names[ri_user_ini_count++] = copy;
    } ZEND_HASH_FOREACH_END();
}

void phrust_activate_user_ini(const char *docroot, const char *script_path)
{
    /* First, and before any early return: a request that reaches a directory
     * with no .user.ini at all must still not inherit the last one's. */
    phrust_restore_user_ini();

    if (docroot == NULL || script_path == NULL) {
        return;
    }
    /* Empty means the operator turned it off, which PHP spells this way. */
    if (PG(user_ini_filename) == NULL || PG(user_ini_filename)[0] == '\0') {
        return;
    }

    size_t root_len = strlen(docroot);
    while (root_len > 1 && docroot[root_len - 1] == '/') {
        root_len--;
    }
    /* A script outside the document root is not covered by its .user.ini.
     * Compared on a path boundary, so that a document root of /srv/app does
     * not also match a script under /srv/apple — routing should never hand us
     * one, and a prefix test that can be wrong about which tree a script is in
     * should not be what stands between them. */
    if (strncmp(script_path, docroot, root_len) != 0
        || (script_path[root_len] != '/' && script_path[root_len] != '\0')) {
        return;
    }

    const char *slash = strrchr(script_path, '/');
    if (slash == NULL) {
        return;
    }
    size_t dir_len = (size_t) (slash - script_path);
    if (dir_len < root_len) {
        return;
    }

    char path[PHRUST_USER_INI_PATH_MAX];
    if (dir_len >= sizeof(path)) {
        return;
    }

    /* Document root first, then each directory below it, so a closer file
     * overrides one above and a setting it does not mention is inherited. */
    size_t at = root_len;
    for (;;) {
        memcpy(path, script_path, at);
        path[at] = '\0';

        HashTable parsed;
        zend_hash_init(&parsed, 8, NULL, config_zval_dtor, 1);
        if (php_parse_user_ini_file(path, PG(user_ini_filename), &parsed) == SUCCESS) {
            php_ini_activate_config(&parsed, PHP_INI_PERDIR, PHP_INI_STAGE_HTACCESS);
            phrust_remember_user_ini(&parsed);
        }
        zend_hash_destroy(&parsed);

        if (at >= dir_len) {
            break;
        }
        const char *next = memchr(script_path + at + 1, '/', dir_len - at - 1);
        at = next ? (size_t) (next - script_path) : dir_len;
    }
}

void phrust_sapi_deactivate(void)
{
    sapi_deactivate();
}

void phrust_refresh_superglobals(void)
{
    int i;

    /* php_hash_environment() zeroes PG(http_globals) without releasing what is
     * already in it. A normal SAPI gets away with that because the request
     * shutdown that follows frees the whole arena; a reused child never runs
     * one, so the previous request's $_SERVER, $_GET, $_POST, $_COOKIE, $_ENV
     * and $_FILES arrays are leaked - measured at 6.9 kB per request, which is
     * unbounded over a child's lifetime.
     *
     * Releasing them here is safe: each is also referenced from the global
     * symbol table, so this drops phrust's reference and the array itself
     * survives until the auto-global callbacks replace it. */
    for (i = 0; i < 6; i++) {
        if (Z_TYPE(PG(http_globals)[i]) != IS_UNDEF) {
            zval_ptr_dtor(&PG(http_globals)[i]);
            ZVAL_UNDEF(&PG(http_globals)[i]);
        }
    }

    php_hash_environment();
}

int phrust_activate_request(void)
{
    /* volatile: the value is written inside a setjmp scope and read after a
     * longjmp may have jumped back into it. */
    volatile int ok = 1;

    /* Both of these run engine code that can bail out. sapi_activate() sets up
     * the request-body stream, and php_hash_environment() builds $_SERVER,
     * $_GET and $_POST — all of which allocate, so a request that exhausts
     * memory_limit here reaches zend_error_noreturn(). Unguarded, that longjmp
     * unwinds straight through the Rust frames that called this, running none
     * of their destructors; one of them holds a borrow that would then never be
     * released, turning the next request into an abort. Catching it at the C
     * boundary keeps the unwind on this side of the language edge.
     *
     * zend_try and not zend_first_try: in worker mode this is reached from
     * inside the VM, where EG(bailout) already holds an address that has to be
     * restored rather than discarded. */
    zend_try {
        phrust_sapi_activate();
        phrust_refresh_superglobals();
    } zend_catch {
        ok = 0;
    } zend_end_try();

    return ok;
}

/* Errors that mean the script genuinely failed, as opposed to finishing early.
 * Both unwind through zend_bailout, so the error state is what separates them. */
#define PHRUST_FATAL_ERRORS \
    (E_ERROR | E_PARSE | E_CORE_ERROR | E_COMPILE_ERROR | E_USER_ERROR | E_RECOVERABLE_ERROR)

int phrust_execute_file(const char *filename)
{
    zend_file_handle file_handle;
    int rc = 0;

    /* Cleared so the check after a bailout sees only this request's errors. */
    PG(last_error_type) = 0;

    zend_stream_init_filename(&file_handle, filename);

    zend_first_try {
        /* php_execute_script returns bool in PHP 8.x, and it catches the
         * bailout itself: both a fatal error and a plain exit() come back as
         * false rather than unwinding to the zend_catch below. So the error
         * state, not the control flow, is what separates them.
         *
         * Only a fatal is a failure. Symfony's Runtime — and a great deal of
         * ordinary PHP — calls exit() at the end of a perfectly good response,
         * and treating that as an error turns every 302 into a 500. */
        if (!php_execute_script(&file_handle)) {
            rc = (PG(last_error_type) & PHRUST_FATAL_ERRORS) ? -2 : -3;
        }
    } zend_catch {
        /* Kept even though php_execute_script currently swallows the bailout:
         * anything else added here later must still be protected, because a
         * longjmp through Rust frames is undefined behaviour. */
        rc = (PG(last_error_type) & PHRUST_FATAL_ERRORS) ? -2 : -3;
    } zend_end_try();

    zend_destroy_file_handle(&file_handle);
    return rc;
}

/* Closes any active session.
 *
 * A reused child never runs PHP's request shutdown, so ext/session's
 * RSHUTDOWN - which is what normally writes the session back and clears
 * PS(session_status) - never fires. Without this, the next request on the same
 * child finds a session already active, ignores its own session id, and is
 * served the PREVIOUS request's session. That is a cross-user data leak, so
 * phrust closes the session itself rather than trusting the application to. */
static void phrust_close_session(void)
{
    zval function_name, retval;

    /* ext/session may not be loaded at all. */
    if (zend_hash_str_find_ptr(EG(function_table), "session_write_close",
                               sizeof("session_write_close") - 1) == NULL) {
        return;
    }

    ZVAL_STRING(&function_name, "session_write_close");
    if (call_user_function(NULL, NULL, &function_name, &retval, 0, NULL) == SUCCESS) {
        zval_ptr_dtor(&retval);
    }
    zval_ptr_dtor(&function_name);

    /* session_write_close() ends the session but leaves PS(id) set, because
     * clearing it is ext/session's RSHUTDOWN job and RSHUTDOWN never runs on a
     * reused child. A stale PS(id) makes the next session_start() resume the
     * PREVIOUS request's session and ignore the incoming cookie entirely.
     * This is the same release ext/session performs in
     * php_rshutdown_session_globals(). */
    if (PS(id) != NULL) {
        zend_string_release(PS(id));
        PS(id) = NULL;
    }
}

void phrust_finish_request_output(void)
{
    zend_first_try {
        phrust_close_session();
        /* End output buffers and flush, which is what makes send_headers fire
         * for responses that never wrote a byte. */
        php_output_end_all();
        php_output_flush_all();
        if (!SG(headers_sent)) {
            sapi_send_headers();
        }
    } zend_catch {
    } zend_end_try();
}
