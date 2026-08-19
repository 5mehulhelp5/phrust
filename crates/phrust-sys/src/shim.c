#include "shim.h"

#include <main/php.h>
#include <main/SAPI.h>
#include <main/php_main.h>
#include <main/php_variables.h>
#include <main/php_ini.h>
#include <Zend/zend_API.h>
#include <Zend/zend_stream.h>

#include <string.h>
#include <stdlib.h>

/* Implemented in Rust (crates/phrust-sys/src/lib.rs). */
extern size_t phrust_rs_ub_write(const char *str, size_t len);
extern void phrust_rs_log_message(const char *message, int syslog_type_int);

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
    (void) sapi_headers;
    /* Task 9 replaces this with real header capture. */
    return SAPI_HEADER_SENT_SUCCESSFULLY;
}

static char *sapi_phrust_read_cookies(void)
{
    return NULL;
}

static void sapi_phrust_register_variables(zval *track_vars_array)
{
    php_import_environment_variables(track_vars_array);
}

static int sapi_phrust_startup(sapi_module_struct *sapi_module)
{
    return php_module_startup(sapi_module, NULL);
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
    NULL,                            /* read_post */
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
    "register_argc_argv=0\n";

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
    /* Task 8 fills SG(request_info) properly. The skeleton needs only enough
     * for the engine to accept the request.
     *
     * SG(options) is deliberately left alone. PHP 8.5 defines only
     * SAPI_OPTION_NO_CHDIR, and php-fpm does chdir into the script's
     * directory, so matching that behaviour keeps the differential tests
     * (Task 18) honest. Header suppression is unnecessary because
     * sapi_phrust_send_headers is currently a no-op. */
    SG(request_info).request_method = "GET";
    SG(request_info).query_string = NULL;
    SG(request_info).request_uri = NULL;
    SG(request_info).content_type = NULL;
    SG(request_info).content_length = 0;
    SG(sapi_headers).http_response_code = 200;

    if (php_request_startup() == FAILURE) {
        return -1;
    }
    return 0;
}

int phrust_execute_file(const char *filename)
{
    zend_file_handle file_handle;
    int rc = 0;

    zend_stream_init_filename(&file_handle, filename);

    zend_first_try {
        /* php_execute_script returns bool in PHP 8.x, not zend_result. */
        if (!php_execute_script(&file_handle)) {
            rc = -1;
        }
    } zend_catch {
        /* A PHP fatal error or exit() longjmps here. */
        rc = -2;
    } zend_end_try();

    zend_destroy_file_handle(&file_handle);
    return rc;
}

void phrust_request_shutdown(void)
{
    php_request_shutdown(NULL);
}
