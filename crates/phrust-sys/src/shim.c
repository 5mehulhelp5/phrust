#include "shim.h"

#include <main/php.h>
#include <main/SAPI.h>
#include <main/php_main.h>
#include <main/php_variables.h>
#include <main/php_ini.h>
#include <main/php_output.h>
#include <Zend/zend_API.h>
#include <Zend/zend_stream.h>
#include <Zend/zend_signal.h>
#include <Zend/zend_exceptions.h>
#if PHP_VERSION_ID < 80500 && defined(ZEND_MAX_EXECUTION_TIMERS)
#include <Zend/zend_max_execution_timer.h>
#endif
#include <ext/session/php_session.h>
#include <ext/standard/php_fopen_wrappers.h>

/* Long enough for any real document root; a longer one is not served. */
#define PHRUST_USER_INI_PATH_MAX 4096

#include <string.h>
#include <stdlib.h>
#include "watch.h"
#include "native.h"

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

/* Set once before module startup and before attaching any ZTS worker. */
static bool phrust_native_requests;

extern int phrust_rs_worker_next_request(bool native);
extern int phrust_rs_worker_finish(int failed);

ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_phrust_handle_request, 0, 1, _IS_BOOL, 0)
    ZEND_ARG_TYPE_INFO(0, handler, IS_CALLABLE, 0)
ZEND_END_ARG_INFO()

/* Stop the countdown while waiting for work, retaining the configured
 * limit. An expiration that already fired still belongs to this request. */
static void phrust_pause_execution_timer(void)
{
    if (EG(timeout_seconds) > 0) {
        if (zend_atomic_bool_load_ex(&EG(timed_out))) {
            zend_timeout();
        }
        zend_unset_timeout();
    }
}

static void phrust_worker_call(INTERNAL_FUNCTION_PARAMETERS, bool native)
{
    zend_fcall_info fci;
    zend_fcall_info_cache fcc;
    zval retval;

    ZEND_PARSE_PARAMETERS_START(1, 1)
        Z_PARAM_FUNC(fci, fcc)
    ZEND_PARSE_PARAMETERS_END();

    if (native && phrust_native_requests && !fcc.function_handler->common.num_args
            && !(fcc.function_handler->common.fn_flags & ZEND_ACC_VARIADIC)) {
        zend_throw_error(NULL, "Native request format requires a callback accepting Phrust\\Request. "
            "Update the worker or set pool.request_format to cgi");
        RETURN_THROWS();
    }

    phrust_pause_execution_timer();
    int next = phrust_rs_worker_next_request(native);
    if (next == -2) {
        /* Failed SAPI activation. Rust has returned and this VM must exit. */
        zend_bailout();
    }
    if (EG(timeout_seconds) > 0) {
        zend_set_timeout(EG(timeout_seconds), false);
    }
    if (next < 0) {
        /* Called outside worker mode. Returning false here would end the
         * script's loop before its first iteration and hand the client a blank
         * 200 with nothing logged, which is how a misconfigured mode used to
         * present. An application that must be resident — a Magento worker,
         * say — needs to fail loudly instead. */
        zend_throw_error(
            NULL,
            "%s() requires worker mode; this process is not "
            "running a worker script. Start phrust with --mode worker --worker "
            "<script>, or check $_SERVER['PHRUST_WORKER'].",
            native ? "phrust_handle_native_request" : "phrust_handle_request"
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

    /* A nested guard preserves the worker script's own bailout target.
     * Returning from the loop after an engine fatal is unsafe, so finish the
     * buffered response and retire this interpreter after Rust has returned. */
    volatile int failed = 0;
    zend_try {
        zval request;
        if (native) {
            object_init_ex(&request, phrust_request_ce);
            phrust_active_request = Z_OBJ(request);
            fci.param_count = 1;
            fci.params = &request;
        }
        zend_result result = zend_call_function(&fci, &fcc);
        if (native) {
            phrust_active_request = NULL;
            zval_ptr_dtor(&request);
        }
        if (result == SUCCESS) {
            zval_ptr_dtor(&retval);
        } else {
            failed = 1;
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
            failed = 1;
            zend_exception_error(EG(exception), E_ERROR);
        }
    } zend_catch {
        phrust_active_request = NULL;
        failed = 1;
    } zend_end_try();

    JMP_BUF *outer = EG(bailout);
    int retire = phrust_rs_worker_finish(failed);
    if (EG(bailout) != outer) {
        /* Never resume the VM with a lost or stale target. */
        _Exit(1);
    }
    if (retire < 0) RETURN_FALSE; /* soft heap threshold */
    if (retire) {
        zend_bailout();
    }
    RETURN_TRUE;
}

/* Re-entry could replace the live input buffers under a PHP callback.
 * A bailout retires the interpreter. Startup resets this thread's guard. */
static void phrust_dispatch(INTERNAL_FUNCTION_PARAMETERS, bool native)
{
    if (phrust_dispatching) {
        zend_throw_error(NULL, "Cannot nest Phrust request handlers");
        RETURN_THROWS();
    }
    phrust_dispatching = true;
    phrust_worker_call(INTERNAL_FUNCTION_PARAM_PASSTHRU, native);
    phrust_dispatching = false;
}

PHP_FUNCTION(phrust_handle_request)
{
    phrust_dispatch(INTERNAL_FUNCTION_PARAM_PASSTHRU, phrust_native_requests);
}

PHP_FUNCTION(phrust_handle_native_request)
{
    phrust_dispatch(INTERNAL_FUNCTION_PARAM_PASSTHRU, true);
}

#include "store.h"

/* Optional functions are owned by the embedded module for its entire life.
 * Registering them during request execution leaves them without a module
 * when OPcache compiles function_exists() for the worker. */
static _Thread_local const zend_function_entry *phrust_extra_functions;

void phrust_install_extra_functions(const zend_function_entry *functions)
{
    phrust_extra_functions = functions;
}

static PHP_MINIT_FUNCTION(phrust)
{
    if (phrust_extra_functions &&
        zend_register_functions(NULL, phrust_extra_functions, NULL, MODULE_PERSISTENT) == FAILURE) {
        return FAILURE;
    }
    REGISTER_STRING_CONSTANT("PHRUST_REQUEST_FORMAT", phrust_native_requests ? "native" : "cgi", CONST_PERSISTENT);
    phrust_register_request();
    return php_session_register_module(&phrust_session_module);
}

static const zend_function_entry phrust_functions[] = {
    PHP_FE(phrust_handle_request, arginfo_phrust_handle_request)
    PHP_FE(phrust_handle_native_request, arginfo_phrust_handle_request)
    PHP_FE(phrust_cache_get, arginfo_store_get)
    PHP_FE(phrust_cache_set, arginfo_store_set)
    PHP_FE(phrust_cache_add, arginfo_store_set)
    PHP_FE(phrust_cache_delete, arginfo_store_delete)
    PHP_FE(phrust_cache_increment, arginfo_store_increment)
    PHP_FE(phrust_cache_touch, arginfo_store_touch)
    PHP_FE(phrust_cache_clear, arginfo_store_clear)
    PHP_FE(phrust_session_read, arginfo_store_get)
    PHP_FE(phrust_session_write, arginfo_store_set)
    PHP_FE(phrust_session_destroy, arginfo_store_delete)
    PHP_FE(phrust_session_close, arginfo_store_clear)
    PHP_FE_END
};

static zend_module_entry phrust_module_entry = {
    STANDARD_MODULE_HEADER,
    "phrust",
    phrust_functions,
    PHP_MINIT(phrust), NULL, NULL, NULL, NULL,
    PHRUST_VERSION,
    STANDARD_MODULE_PROPERTIES
};

/* Implemented in Rust (crates/phrust-sys/src/lib.rs). */
extern size_t phrust_rs_ub_write(const char *str, size_t len);
extern void phrust_rs_log_message(const char *message, int syslog_type_int);
extern void phrust_rs_header(const char *line, size_t len);
extern void phrust_rs_status(int status);
extern size_t phrust_rs_read_post(char *buffer, size_t count_bytes);

/* ------------------------------------------------------------------------ */
/* Request info storage                                                      */
/*                                                                           */
/* SG(request_info) borrows strings from Rust's thread-local request buffers. */
/* PHP manages its own fields such as content_type_dup and auth_user.        */
/* ------------------------------------------------------------------------ */

/* SAPI_API sapi_activate() only creates the request-body stream when
 * SG(server_context) is non-NULL - it uses it as "is there really a request
 * here?". Other SAPIs point it at their per-request context; phrust keeps its
 * request state on the Rust side, so a stable sentinel address is enough. */
static int phrust_server_context = 0;

static _Thread_local char *ri_cookies;
static int phrust_pre_request_init(void);

void phrust_set_request_info(char *method, char *request_uri, char *query_string,
                             char *content_type, size_t content_length, char *cookies,
                             const char *root, const char *script, const char *strings,
                             const phrust_server_var *vars, size_t count,
                             const char *remote_addr, const unsigned char *body,
                             const char *script_name, const char *path_info)
{
    SG(request_info).request_method = method;
    SG(request_info).request_uri = request_uri;
    SG(request_info).query_string = query_string;
    SG(request_info).content_type = content_type;
    SG(request_info).cookie_data = ri_cookies = cookies;
    ri_root = root;
    ri_script = script;
    ri_script_name = script_name;
    ri_path_info = path_info;
    ri_strings = strings;
    ri_vars = vars;
    ri_count = count;
    ri_remote_addr = remote_addr;
    ri_body = body;
    ri_body_len = content_length;
    SG(request_info).content_length = (zend_long) content_length;
    SG(request_info).path_translated = request_uri;
    SG(request_info).proto_num = 1001;
    SG(server_context) = &phrust_server_context;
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
    if (ri_remote_addr) {
        /* Native input carries raw HTTP fields, not CGI keys. Keep PHP's
         * per-request superglobal lifecycle but skip the environment import. */
        add_assoc_string(track_vars_array, "PHRUST_WORKER", "1");
        return;
    }
    php_import_environment_variables(track_vars_array);
    /* The complete batch is installed before activation. A PHP bailout
     * during allocation never crosses a Rust callback or a live borrow. */
    if (!ri_count) {
        return;
    }
    HashTable *table = Z_ARRVAL_P(track_vars_array);
    zend_hash_extend(table, zend_hash_num_elements(table) + ri_count, 0);
    for (size_t i = 0; i < ri_count; i++) {
        const phrust_server_var *var = &ri_vars[i];
        const char *name = ri_strings + var->name;
        const char *value = ri_strings + var->value;
        size_t name_len = var->value - var->name - 1;

        /* Ordinary CGI names can go straight to PHP's interned-key path.
         * Leave name normalization, nested arrays and numeric keys to PHP. */
        if (name[0] >= 'A' && name[0] <= 'Z' && !strpbrk(name, " .[")
                && strcmp(name, "GLOBALS") != 0) {
            zval entry;
            ZVAL_STRINGL_FAST(&entry, value, var->value_len);
            php_register_known_variable(name, name_len, &entry, track_vars_array);
        } else {
            php_register_variable_safe(name, value, var->value_len, track_vars_array);
        }
    }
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

/* The child watchdog owns the wall-clock limit, including blocked I/O. */
static const char PHRUST_INI_DEFAULTS[] =
    "display_errors=0\n"
    "log_errors=1\n"
    "html_errors=0\n"
    "output_buffering=0\n"
    "implicit_flush=1\n"
    "max_execution_time=0\n"
    "register_argc_argv=0\n"
    /* Build all superglobals together. Warm requests also handle an
     * explicit override that enables PHP's lazy initialization. */
    "auto_globals_jit=0\n";

#include "ini_check.h"

int phrust_php_init(const char *ini_overrides, const char *ini_file, bool native_requests)
{
    phrust_native_requests = native_requests;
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

#ifdef ZTS
    if (!php_tsrm_startup()) {
        free(entries);
        return -1;
    }
    zend_signal_startup();
#endif
    /* Select the primary file through the SAPI. PHP still processes
     * PHP_INI_SCAN_DIR, then the overrides. No process environment changes. */
    if (ini_file) {
        phrust_sapi_module.php_ini_path_override = strdup(ini_file);
        if (!phrust_sapi_module.php_ini_path_override) {
            free(entries);
            return -1;
        }
    }
    sapi_startup(&phrust_sapi_module);
    phrust_sapi_module.ini_entries = entries;
    phrust_sapi_module.pre_request_init = phrust_pre_request_init;

    if (phrust_sapi_module.startup(&phrust_sapi_module) == FAILURE) {
        return -1;
    }
    if (ini_file && !php_ini_opened_path) {
        fprintf(stderr, "phrust: PHP could not load php.ini_file '%s'\n", ini_file);
        return -1;
    }
    if (!phrust_check_ini(entries)) {
        return -1;
    }
    const char *handler = zend_ini_string(ZEND_STRL("session.save_handler"), false);
    if (handler && strcasecmp(handler, "phrust") == 0 && !phrust_store_configured()) {
        fprintf(stderr, "phrust: session.save_handler=phrust requires [store]\n");
        return -1;
    }
#ifdef ZTS
    previous_interrupt = zend_interrupt_function;
    zend_interrupt_function = phrust_interrupt;
#endif
    return 0;
}

int phrust_php_prepare_fork(void)
{
    volatile int ok = 1;
    zend_try {
        phrust_pause_execution_timer();
    } zend_catch {
        ok = 0;
    } zend_end_try();
    return ok;
}

int phrust_php_after_fork(void)
{
    volatile int ok = 1;
    /* A child inherits the timer ID, but the kernel timer belongs to the
     * parent. Preboot forks inside an active VM, so preserve its bailout
     * target and contain errors before returning to Rust. */
    zend_try {
#if PHP_VERSION_ID >= 80500
        php_child_init();
#elif defined(ZEND_MAX_EXECUTION_TIMERS)
        zend_max_execution_timer_init();
#endif
    } zend_catch {
        ok = 0;
    } zend_end_try();
    return ok;
}

void phrust_php_shutdown(void)
{
#ifdef ZTS
    if (zend_interrupt_function == phrust_interrupt) zend_interrupt_function = previous_interrupt;
#endif
    php_module_shutdown();
    sapi_shutdown();
    free(phrust_sapi_module.php_ini_path_override);
    free((void *) phrust_sapi_module.ini_entries);
#ifdef ZTS
    tsrm_shutdown();
#endif
}

size_t phrust_php_heap(void)
{
    return zend_memory_usage(false);
}

int phrust_php_zts(void)
{
#ifdef ZTS
    return 1;
#else
    return 0;
#endif
}

void phrust_thread_start(void)
{
#ifdef ZTS
    (void) ts_resource(0);
    phrust_watch_attach();
#ifdef ZEND_SIGNALS
    /* PHP normally installs signal handlers at request startup. The
     * process-wide SIGTERM and SIGINT handlers belong to Tokio here. */
    SIGG(reset) = 0;
#endif
#endif
}

const char *phrust_php_version(void)
{
    return PHP_VERSION;
}

int phrust_request_startup(void)
{
    phrust_dispatching = false;
    phrust_active_request = NULL;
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

/* Errors that mean the script genuinely failed, as opposed to finishing early.
 * Both unwind through zend_bailout, so the error state is what separates them. */
#define PHRUST_FATAL_ERRORS \
    (E_ERROR | E_PARSE | E_CORE_ERROR | E_COMPILE_ERROR | E_USER_ERROR | E_RECOVERABLE_ERROR)

/* Only warm activations save per-directory overrides. The snapshot lives
 * in the current PHP request arena, which is shared by all worker calls. */
static _Thread_local HashTable *ri_user_ini;

static void phrust_forget_user_ini(void)
{
    if (ri_user_ini) {
        zend_array_destroy(ri_user_ini);
        ri_user_ini = NULL;
    }
}

int phrust_request_shutdown(void)
{
    /* Full shutdown restores the original PHP settings itself. */
    phrust_forget_user_ini();
    /* Shutdown functions and destructors can fail after script execution.
     * PHP releases the last error strings but retains its numeric type. */
    php_request_shutdown(NULL);
    return phrust_store_finish() && (PG(last_error_type) & PHRUST_FATAL_ERRORS) == 0;
}

static void phrust_sapi_activate(void)
{
    /* Mirror error_clear_last() before input parsing can report new errors.
     * error_get_last() uses the message to detect a recorded error. */
    PG(last_error_type) = 0;
    PG(last_error_lineno) = 0;
    if (PG(last_error_message)) {
        zend_string_release(PG(last_error_message));
        PG(last_error_message) = NULL;
    }
    if (PG(last_error_file)) {
        zend_string_release(PG(last_error_file));
        PG(last_error_file) = NULL;
    }
#if PHP_VERSION_ID >= 80500
    if (!Z_ISUNDEF(EG(last_fatal_error_backtrace))) {
        zval_ptr_dtor(&EG(last_fatal_error_backtrace));
        ZVAL_UNDEF(&EG(last_fatal_error_backtrace));
    }
#endif
    /* A HEAD response can set PHP_OUTPUT_DISABLED when PHP suppresses its
     * body. sapi_activate() resets the method but keeps the output flags.
     * Restore the per-request flags without rebuilding the warm output stack. */
    php_output_set_status(PG(implicit_flush) ? PHP_OUTPUT_IMPLICITFLUSH : 0);
    /* ext/filter owns copies of the input arrays for filter_input().
     * Its input_filter_init overwrites them on every sapi_activate().
     * Only warm requests skip the module shutdown which releases them. */
    zend_module_entry *filter = zend_hash_str_find_ptr(
        &module_registry, "filter", sizeof("filter") - 1);
    if (filter && filter->request_shutdown_func) {
        filter->request_shutdown_func(filter->type, filter->module_number);
    }
    sapi_activate();

    /* sapi_activate() reinitialises the header list but leaves the status code
     * alone, because a normal SAPI starts a fresh request each time. A reused
     * child does not, so a 302 set by the previous request would still be in
     * place for this one - and any response that does not set a status
     * explicitly would silently inherit it. */
    SG(sapi_headers).http_response_code = 200;
}

#if defined(ZTS) && PHP_VERSION_ID >= 80400 && PHP_VERSION_ID < 80700
/* PHP 8.4-8.6 walks registered threads' persistent resources at engine
 * shutdown. Releasing these at worker retirement closes e.g. persistent
 * PDO connections before a new application boots on the same thread.
 * See php-src #13381 and #24428. */
static void phrust_release_persistent_resources(void)
{
    HashTable *resources = &EG(persistent_list);
    dtor_func_t destroy = resources->pDestructor;
    volatile int complete = 0;
    while (!complete) {
        zend_first_try {
            zend_hash_graceful_reverse_destroy(resources);
            complete = 1;
        } zend_catch {
            /* Zend unlinks each resource before invoking its destructor.
             * Continue with the remaining entries if one bails out. */
        } zend_end_try();
    }
    /* Leave a valid empty table for the remaining thread destructors. */
    zend_hash_init(resources, 8, NULL, destroy, 1);
}
#endif

void phrust_thread_reset(void)
{
#ifdef ZTS
    phrust_disarm_deadline();
#if PHP_VERSION_ID >= 80400 && PHP_VERSION_ID < 80700
    phrust_release_persistent_resources();
#else
    /* Keep detach semantics on versions without verified resource cleanup. */
    phrust_watch_detach();
    ts_free_thread();
    phrust_thread_start();
#endif
    ri_cookies = NULL;
    ri_root = ri_script = ri_strings = NULL;
    ri_vars = NULL;
    ri_count = 0;
#endif
}

void phrust_thread_stop(void)
{
#ifdef ZTS
    phrust_watch_detach();
    ts_free_thread();
#endif
}

/* .user.ini uses PHP's parser and activation rules. A warm request skips
 * zend_ini_deactivate(), so undo its per-directory settings explicitly. */
static void phrust_restore_user_ini(void)
{
    if (!ri_user_ini) {
        return;
    }
    zend_string *name;
    zval *previous;
    ZEND_HASH_FOREACH_STR_KEY_VAL(ri_user_ini, name, previous) {
        /* Zend's restore goes all the way back to PHP startup. Reapply a
         * pre-existing worker override through its normal INI callback. */
        zend_result restored = Z_TYPE_P(previous) == IS_NULL
            ? zend_restore_ini_entry(name, ZEND_INI_STAGE_DEACTIVATE)
            : zend_alter_ini_entry(name, Z_STR_P(previous), PHP_INI_PERDIR, PHP_INI_STAGE_HTACCESS);
        if (restored == FAILURE) {
            zend_error_noreturn(E_ERROR, "Phrust could not restore PHP directive %s", ZSTR_VAL(name));
        }
    } ZEND_HASH_FOREACH_END();
    phrust_forget_user_ini();
}

/* Save a directive once, before the first file in this directory chain
 * overrides it. A null marker means PHP still held its startup value. */
static void phrust_remember_user_ini(HashTable *parsed)
{
    zend_string *key;
    ZEND_HASH_FOREACH_STR_KEY(parsed, key) {
        if (!key || (ri_user_ini && zend_hash_exists(ri_user_ini, key))) {
            continue;
        }
        zend_ini_entry *entry = zend_hash_find_ptr(EG(ini_directives), key);
        if (!entry || !(entry->modifiable & PHP_INI_PERDIR)) {
            continue;
        }
        if (!ri_user_ini) {
            ri_user_ini = zend_new_array(zend_hash_num_elements(parsed));
        }
        zval previous;
        if (entry->modified && entry->value) {
            ZVAL_STR_COPY(&previous, entry->value);
        } else {
            ZVAL_NULL(&previous);
        }
        zend_hash_add_new(ri_user_ini, entry->name, &previous);
    } ZEND_HASH_FOREACH_END();
}

static void phrust_activate_user_ini(const char *docroot, const char *script_path)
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
            /* During full request startup PHP owns the entire INI cycle. */
            if (PG(modules_activated)) {
                phrust_remember_user_ini(&parsed);
            }
            php_ini_activate_config(&parsed, PHP_INI_PERDIR, PHP_INI_STAGE_HTACCESS);
        }
        zend_hash_destroy(&parsed);

        if (at >= dir_len) {
            break;
        }
        const char *next = memchr(script_path + at + 1, '/', dir_len - at - 1);
        at = next ? (size_t) (next - script_path) : dir_len;
    }
}

/* Runs inside sapi_activate(), before reading POST or populating any
 * superglobal, both for full request startup and warm SAPI cycles. */
static int phrust_pre_request_init(void)
{
    phrust_activate_user_ini(ri_root, ri_script);
    return SUCCESS;
}

/* sapi_deactivate() forgets the request body. Normally PHP's resource
 * shutdown closes it and its enclosed memory stream or temporary file.
 * Warm requests skip that shutdown. Close only this request's input and
 * its backing stream, leaving application-owned php://temp streams alone. */
static void phrust_release_request_body(void)
{
    php_stream *body = SG(request_info).request_body;
    if (!body) {
        return;
    }

    /* A retained php://input wrapper borrows the body without increasing
     * its refcount. Invalidate those wrappers before freeing the body.
     * Closing filters can change the resource table, so restart the scan. */
    const int stream_type = php_file_le_stream();
    for (;;) {
        zend_resource *input = NULL;
        bool registered = false;
        zval *item;
        ZEND_HASH_FOREACH_VAL(&EG(regular_list), item) {
            zend_resource *res = Z_RES_P(item);
            if (res->type != stream_type || !res->ptr) {
                continue;
            }
            php_stream *stream = res->ptr;
            if (stream == body && stream->ops == &php_stream_temp_ops) {
                registered = true;
            } else if (stream->wrapper == &php_stream_php_wrapper &&
                       strcmp(stream->ops->label, "Input") == 0) {
                input = res;
                break;
            }
        } ZEND_HASH_FOREACH_END();
        if (input) {
            zend_list_close(input);
            continue;
        }
        SG(request_info).request_body = NULL;
        if (registered) {
            php_stream_close(body);
        }
        return;
    }
}

/* Mirror ext/session's per-request state transitions, without unregistering
 * a save handler installed by the worker bootstrap. Also runs for the boot
 * request, and for explicit write_close(), read_and_close and abort(). */
static void phrust_reset_session(void)
{
    if (PS(session_status) == php_session_active) {
        php_session_flush(!phrust_expired());
    }
    if (PS(mod_data) || PS(mod_user_implemented)) {
        PS(mod)->s_close(&PS(mod_data));
    }
    if (!Z_ISUNDEF(PS(http_session_vars))) {
        zval_ptr_dtor(&PS(http_session_vars));
        ZVAL_UNDEF(&PS(http_session_vars));
    }
    zend_hash_str_del(&EG(symbol_table), ZEND_STRL("_SESSION"));
    if (PS(id)) {
        zend_string_release(PS(id));
        PS(id) = NULL;
    }
    if (PS(session_vars)) {
        zend_string_release(PS(session_vars));
        PS(session_vars) = NULL;
    }
#if PHP_VERSION_ID >= 80300
    if (PS(session_started_filename)) {
        zend_string_release(PS(session_started_filename));
        PS(session_started_filename) = NULL;
        PS(session_started_lineno) = 0;
    }
#endif
    PS(send_cookie) = false;
    PS(define_sid) = true;
    PS(mod_user_is_open) = false;
    PS(in_save_handler) = false;
    PS(set_handler) = false;
}

int phrust_sapi_deactivate(void)
{
    volatile int ok = 1;
    zend_try {
        /* Boot and code between calls to phrust_handle_request can also
         * create session state outside a normal response. */
        if (PS(id) || !Z_ISUNDEF(PS(http_session_vars)) ||
            PS(session_status) == php_session_active || PS(mod_data) || PS(mod_user_implemented)) {
            phrust_reset_session();
        } else {
            zend_hash_str_del(&EG(symbol_table), ZEND_STRL("_SESSION"));
        }
        /* An application destructor may have re-entered ext/session. */
        if (EG(exception) || PS(session_status) == php_session_active) {
            ok = 0;
        }
        phrust_release_request_body();
        sapi_deactivate();
    } zend_catch {
        ok = 0;
    } zend_end_try();
    return ok;
}

static void phrust_refresh_superglobals(void)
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
    /* With auto_globals_jit enabled these callbacks are armed until PHP
     * compiles a reference. A warm handler was already compiled at boot. */
    if (PG(auto_globals_jit)) {
        zend_is_auto_global_str(ZEND_STRL("_SERVER"));
        zend_is_auto_global_str(ZEND_STRL("_ENV"));
        zend_is_auto_global_str(ZEND_STRL("_REQUEST"));
    }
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
        if (PS(auto_start) && PS(session_status) == php_session_none) {
            ok = php_session_start() == SUCCESS;
        }
        /* Workers restart the timer in phrust_worker_call(). A forked
         * script gets a fresh timer after applying its .user.ini. With
         * a separate input timeout php_execute_script() does this itself. */
        if (!phrust_dispatching && PG(max_input_time) == -1) {
            zend_set_timeout(INI_INT("max_execution_time"), false);
        }
    } zend_catch {
        ok = 0;
    } zend_end_try();

    return ok && !(PG(last_error_type) & PHRUST_FATAL_ERRORS);
}

int phrust_execute_file(const char *filename)
{
    zend_file_handle file_handle;
    volatile int rc = 0;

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

int phrust_finish_request_output(void)
{
    volatile int ok = 1;
    /* Also called inside phrust_handle_request, under php_execute_script. */
    zend_try {
        /* End output buffers and flush, which is what makes send_headers fire
         * for responses that never wrote a byte. */
        php_output_end_all();
        php_output_flush_all();
        /* Commit after output handlers, while this request still owns the
         * response. Do not retain a session lock while waiting for work. */
        phrust_reset_session();
        if (EG(exception)) {
            /* Output handlers may throw without immediately bailing out. */
            ok = 0;
            zend_exception_error(EG(exception), E_ERROR);
        }
        if (!SG(headers_sent)) {
            sapi_send_headers();
        }
        /* A reused fork-per-request child waits in Rust between scripts. */
        if (!phrust_dispatching) {
            phrust_pause_execution_timer();
        }
    } zend_catch {
        ok = 0;
    } zend_end_try();
    if (phrust_disarm_deadline()) ok = 0;
    return phrust_store_finish() && ok && !(PG(last_error_type) & PHRUST_FATAL_ERRORS);
}
