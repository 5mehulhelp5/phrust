/* Included once by shim.c. Rust calls return -1 for an error, 0 for a miss,
 * 1 for success. Only C allocates Zend strings or invokes the PHP engine. */
typedef struct { const char *ptr; size_t len; } phrust_bytes;
#define VIEW(s) ((phrust_bytes){ ZSTR_VAL(s), ZSTR_LEN(s) })
enum { CACHE = 0, SESSION = 1, FRAMEWORK_SESSION = 2 };

extern bool phrust_store_configured(void);
extern int phrust_store_read(int scope, phrust_bytes key, phrust_bytes *out);
extern int phrust_store_write(int scope, phrust_bytes key, phrust_bytes value, int64_t ttl);
extern int phrust_store_add(phrust_bytes key, phrust_bytes value, int64_t ttl);
extern int phrust_store_delete(int scope, phrust_bytes key);
extern int phrust_store_validate(phrust_bytes key);
extern int phrust_store_increment(phrust_bytes key, int64_t delta, int64_t ttl, int64_t *value);
extern int phrust_store_clear(void);
extern int phrust_store_touch(phrust_bytes key, int64_t ttl);
extern int phrust_store_gc(void);
extern void phrust_store_release(void);
extern void phrust_store_close(int scope);

static _Thread_local bool phrust_session_failed;
static _Thread_local bool phrust_framework_open;
static _Thread_local bool phrust_value_pending;

static bool phrust_store_finish(void)
{
    /* A bailout in userland or zend_string_init can skip the normal close. */
    if (phrust_framework_open) {
        phrust_store_close(FRAMEWORK_SESSION);
        phrust_framework_open = false;
    }
    if (phrust_value_pending) {
        phrust_store_release();
        phrust_value_pending = false;
    }
    bool ok = !phrust_session_failed;
    phrust_session_failed = false;
    return ok;
}

static int phrust_store_string(int scope, zend_string *key, zend_string **val)
{
    phrust_bytes out = {0};
    int result = phrust_store_read(scope, VIEW(key), &out);
    if (result > 0) {
        phrust_value_pending = true;
        *val = zend_string_init(out.ptr, out.len, false);
        phrust_store_release();
        phrust_value_pending = false;
    }
    return result;
}

/* ext/session owns serialization, cookie handling and ID generation.
 * A non-null module handle tells it to call write and close. */
static PS_OPEN_FUNC(phrust)
{
    PS_SET_MOD_DATA(&phrust_session_failed);
    return SUCCESS;
}

static PS_CLOSE_FUNC(phrust)
{
    phrust_store_close(SESSION);
    PS_SET_MOD_DATA(NULL);
    return SUCCESS;
}

static bool phrust_valid_id(zend_string *key)
{
    return !memchr(ZSTR_VAL(key), 0, ZSTR_LEN(key)) && php_session_valid_key(ZSTR_VAL(key)) == SUCCESS;
}

static PS_READ_FUNC(phrust)
{
    if (!phrust_valid_id(key)) return FAILURE;
    int result = phrust_store_string(SESSION, key, val);
    if (result < 0) {
        phrust_session_failed = true;
        return FAILURE;
    }
    if (!result) *val = ZSTR_EMPTY_ALLOC();
    return SUCCESS;
}

static PS_WRITE_FUNC(phrust)
{
    if (!phrust_valid_id(key) || phrust_store_write(SESSION, VIEW(key), VIEW(val), maxlifetime) < 0) {
        phrust_session_failed = true;
        return FAILURE;
    }
    return SUCCESS;
}

static PS_DESTROY_FUNC(phrust)
{
    if (!phrust_valid_id(key) || phrust_store_delete(SESSION, VIEW(key)) < 0) {
        phrust_session_failed = true;
        return FAILURE;
    }
    return SUCCESS;
}

static PS_GC_FUNC(phrust)
{
    *nrdels = phrust_store_gc();
    return *nrdels;
}

static PS_CREATE_SID_FUNC(phrust)
{
    return php_session_create_id(mod_data);
}

static PS_VALIDATE_SID_FUNC(phrust)
{
    if (!phrust_valid_id(key)) return FAILURE;
    int result = phrust_store_validate(VIEW(key));
    if (result < 0) phrust_session_failed = true;
    return result == 1 ? SUCCESS : FAILURE;
}

static PS_UPDATE_TIMESTAMP_FUNC(phrust)
{
    /* Refresh the deadline and recreate the entry if it expired while open. */
    return ps_write_phrust(mod_data, key, val, maxlifetime);
}

static const ps_module phrust_session_module = { PS_MOD_UPDATE_TIMESTAMP(phrust) };

ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_get, 0, 1, IS_STRING, 1)
    ZEND_ARG_TYPE_INFO(0, key, IS_STRING, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_set, 0, 2, _IS_BOOL, 0)
    ZEND_ARG_TYPE_INFO(0, key, IS_STRING, 0)
    ZEND_ARG_TYPE_INFO(0, value, IS_STRING, 0)
    ZEND_ARG_TYPE_INFO_WITH_DEFAULT_VALUE(0, ttl, IS_LONG, 0, "0")
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_delete, 0, 1, _IS_BOOL, 0)
    ZEND_ARG_TYPE_INFO(0, key, IS_STRING, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_clear, 0, 0, _IS_BOOL, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_increment, 0, 1, IS_LONG, 0)
    ZEND_ARG_TYPE_INFO(0, key, IS_STRING, 0)
    ZEND_ARG_TYPE_INFO_WITH_DEFAULT_VALUE(0, delta, IS_LONG, 0, "1")
    ZEND_ARG_TYPE_INFO_WITH_DEFAULT_VALUE(0, ttl, IS_LONG, 0, "0")
ZEND_END_ARG_INFO()

static void phrust_get(INTERNAL_FUNCTION_PARAMETERS, int scope)
{
    zend_string *key, *value;
    ZEND_PARSE_PARAMETERS_START(1, 1)
        Z_PARAM_STR(key)
    ZEND_PARSE_PARAMETERS_END();
    if (scope == FRAMEWORK_SESSION) phrust_framework_open = true;
    int result = phrust_store_string(scope, key, &value);
    if (result < 0) {
        zend_throw_error(NULL, "Phrust store read failed");
        RETURN_THROWS();
    }
    if (!result) RETURN_NULL();
    RETURN_STR(value);
}

static void phrust_set(INTERNAL_FUNCTION_PARAMETERS, int scope, bool only_if_absent)
{
    zend_string *key, *value;
    zend_long ttl = 0;
    ZEND_PARSE_PARAMETERS_START(2, 3)
        Z_PARAM_STR(key)
        Z_PARAM_STR(value)
        Z_PARAM_OPTIONAL
        Z_PARAM_LONG(ttl)
    ZEND_PARSE_PARAMETERS_END();
    int result = only_if_absent
        ? phrust_store_add(VIEW(key), VIEW(value), ttl)
        : phrust_store_write(scope, VIEW(key), VIEW(value), ttl);
    if (scope == FRAMEWORK_SESSION) {
        phrust_store_close(scope);
        phrust_framework_open = false;
    }
    RETURN_BOOL(result > 0);
}

static void phrust_delete(INTERNAL_FUNCTION_PARAMETERS, int scope)
{
    zend_string *key;
    ZEND_PARSE_PARAMETERS_START(1, 1)
        Z_PARAM_STR(key)
    ZEND_PARSE_PARAMETERS_END();
    int result = phrust_store_delete(scope, VIEW(key));
    if (scope == FRAMEWORK_SESSION) {
        phrust_store_close(scope);
        phrust_framework_open = false;
    }
    RETURN_BOOL(scope == CACHE ? result > 0 : result >= 0);
}

PHP_FUNCTION(phrust_cache_get) { phrust_get(INTERNAL_FUNCTION_PARAM_PASSTHRU, CACHE); }
PHP_FUNCTION(phrust_cache_set) { phrust_set(INTERNAL_FUNCTION_PARAM_PASSTHRU, CACHE, false); }
PHP_FUNCTION(phrust_cache_add) { phrust_set(INTERNAL_FUNCTION_PARAM_PASSTHRU, CACHE, true); }
PHP_FUNCTION(phrust_cache_delete) { phrust_delete(INTERNAL_FUNCTION_PARAM_PASSTHRU, CACHE); }
PHP_FUNCTION(phrust_session_read) { phrust_get(INTERNAL_FUNCTION_PARAM_PASSTHRU, FRAMEWORK_SESSION); }
PHP_FUNCTION(phrust_session_write) { phrust_set(INTERNAL_FUNCTION_PARAM_PASSTHRU, FRAMEWORK_SESSION, false); }
PHP_FUNCTION(phrust_session_destroy) { phrust_delete(INTERNAL_FUNCTION_PARAM_PASSTHRU, FRAMEWORK_SESSION); }

PHP_FUNCTION(phrust_session_close)
{
    ZEND_PARSE_PARAMETERS_NONE();
    phrust_store_close(FRAMEWORK_SESSION);
    phrust_framework_open = false;
    RETURN_TRUE;
}

PHP_FUNCTION(phrust_cache_increment)
{
    zend_string *key;
    zend_long delta = 1, ttl = 0;
    int64_t value = 0;
    ZEND_PARSE_PARAMETERS_START(1, 3)
        Z_PARAM_STR(key)
        Z_PARAM_OPTIONAL
        Z_PARAM_LONG(delta)
        Z_PARAM_LONG(ttl)
    ZEND_PARSE_PARAMETERS_END();
    if (phrust_store_increment(VIEW(key), delta, ttl, &value) < 0) {
        zend_throw_error(NULL, "Phrust counter update failed");
        RETURN_THROWS();
    }
    RETURN_LONG(value);
}

ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_store_touch, 0, 2, _IS_BOOL, 0)
    ZEND_ARG_TYPE_INFO(0, key, IS_STRING, 0)
    ZEND_ARG_TYPE_INFO(0, ttl, IS_LONG, 0)
ZEND_END_ARG_INFO()

PHP_FUNCTION(phrust_cache_touch)
{
    zend_string *key;
    zend_long ttl;
    ZEND_PARSE_PARAMETERS_START(2, 2)
        Z_PARAM_STR(key)
        Z_PARAM_LONG(ttl)
    ZEND_PARSE_PARAMETERS_END();
    RETURN_BOOL(phrust_store_touch(VIEW(key), ttl) > 0);
}

PHP_FUNCTION(phrust_cache_clear)
{
    ZEND_PARSE_PARAMETERS_NONE();
    RETURN_BOOL(phrust_store_clear() > 0);
}
#undef VIEW
