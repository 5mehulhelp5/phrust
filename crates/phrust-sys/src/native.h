/* Included by shim.c. Rust owns the input bytes. Only the current handler
 * can read them and every returned value is a PHP-owned copy. A retained
 * object never points into the next request, even on a reused ZTS thread. */
static zend_class_entry *phrust_request_ce;
static _Thread_local zend_object *phrust_active_request;
static _Thread_local bool phrust_dispatching;
static _Thread_local const char *ri_remote_addr;
static _Thread_local const char *ri_root;
static _Thread_local const char *ri_script;
static _Thread_local const char *ri_script_name;
static _Thread_local const char *ri_path_info;
static _Thread_local const unsigned char *ri_body;
static _Thread_local size_t ri_body_len;
static _Thread_local const char *ri_strings;
static _Thread_local const phrust_server_var *ri_vars;
static _Thread_local size_t ri_count;

ZEND_BEGIN_ARG_INFO_EX(arginfo_native_ctor, 0, 0, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_native_string, 0, 0, IS_STRING, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_native_header, 0, 1, IS_STRING, 1)
    ZEND_ARG_TYPE_INFO(0, name, IS_STRING, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_WITH_RETURN_TYPE_INFO_EX(arginfo_native_headers, 0, 0, IS_ARRAY, 0)
ZEND_END_ARG_INFO()

PHP_METHOD(Phrust_Request, __construct)
{
    zend_throw_error(NULL, "Only Phrust can create a request");
}

PHP_METHOD(Phrust_Request, __clone)
{
    zend_throw_error(NULL, "A Phrust request cannot be cloned");
}

#define REQUIRE_ACTIVE_REQUEST() do { \
    if (Z_OBJ_P(ZEND_THIS) != phrust_active_request) { \
        zend_throw_error(NULL, "This Phrust request is no longer active"); \
        RETURN_THROWS(); \
    } \
} while (0)

PHP_METHOD(Phrust_Request, method)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    RETURN_STRING(SG(request_info).request_method);
}

PHP_METHOD(Phrust_Request, path)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    RETURN_STRING(SG(request_info).request_uri);
}

PHP_METHOD(Phrust_Request, queryString)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    RETURN_STRING(SG(request_info).query_string);
}

PHP_METHOD(Phrust_Request, remoteAddress)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    RETURN_STRING(ri_remote_addr);
}

PHP_METHOD(Phrust_Request, body)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    if (!ri_body_len) RETURN_EMPTY_STRING();
    RETURN_STRINGL((const char *)ri_body, ri_body_len);
}

PHP_METHOD(Phrust_Request, header)
{
    zend_string *name;
    ZEND_PARSE_PARAMETERS_START(1, 1)
        Z_PARAM_STR(name)
    ZEND_PARSE_PARAMETERS_END();
    REQUIRE_ACTIVE_REQUEST();
    for (size_t i = 0; i < ri_count; i++) {
        const phrust_server_var *v = &ri_vars[i];
        size_t len = v->value - v->name - 1;
        if (len == ZSTR_LEN(name) &&
            zend_binary_strcasecmp(ri_strings + v->name, len, ZSTR_VAL(name), len) == 0) {
            RETURN_STRINGL(ri_strings + v->value, v->value_len);
        }
    }
    RETURN_NULL();
}

PHP_METHOD(Phrust_Request, headers)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    array_init_size(return_value, ri_count);
    for (size_t i = 0; i < ri_count; i++) {
        const phrust_server_var *v = &ri_vars[i];
        zval pair;
        array_init_size(&pair, 2);
        add_next_index_stringl(&pair, ri_strings + v->name, v->value - v->name - 1);
        add_next_index_stringl(&pair, ri_strings + v->value, v->value_len);
        add_next_index_zval(return_value, &pair);
    }
}

/* Materialize the HTTP subset of CGI only when an adapter needs it. Return
 * a PHP-owned array and leave the worker's superglobals untouched. */
PHP_METHOD(Phrust_Request, serverParams)
{
    ZEND_PARSE_PARAMETERS_NONE();
    REQUIRE_ACTIVE_REQUEST();
    const char *path = SG(request_info).request_uri;
    const char *query = SG(request_info).query_string;
    const char *host = NULL;
    array_init_size(return_value, 16 + ri_count);
    add_assoc_string(return_value, "REQUEST_METHOD", SG(request_info).request_method);
    add_assoc_string(return_value, "QUERY_STRING", query);
    if (*query) {
        add_assoc_str(return_value, "REQUEST_URI", strpprintf(0, "%s?%s", path, query));
    } else {
        add_assoc_string(return_value, "REQUEST_URI", path);
    }
    add_assoc_string(return_value, "DOCUMENT_ROOT", ri_root);
    add_assoc_string(return_value, "SCRIPT_FILENAME", ri_script);
    add_assoc_string(return_value, "SCRIPT_NAME", ri_script_name);
    if (*ri_path_info) {
        add_assoc_string(return_value, "PATH_INFO", ri_path_info);
        add_assoc_str(return_value, "PHP_SELF", strpprintf(0, "%s%s", ri_script_name, ri_path_info));
    } else {
        add_assoc_string(return_value, "PHP_SELF", ri_script_name);
    }
    add_assoc_string(return_value, "REMOTE_ADDR", ri_remote_addr);
    add_assoc_string(return_value, "SERVER_SOFTWARE", "phrust/" PHRUST_VERSION);
    add_assoc_string(return_value, "GATEWAY_INTERFACE", "CGI/1.1");
    add_assoc_string(return_value, "SERVER_PROTOCOL", "HTTP/1.1");
    for (size_t i = 0; i < ri_count; i++) {
        const phrust_server_var *v = &ri_vars[i];
        const char *name = ri_strings + v->name;
        const char *value = ri_strings + v->value;
        size_t len = v->value - v->name - 1;
        if (!host && len == 4 && !zend_binary_strcasecmp(name, len, "host", 4)) {
            host = value;
        }
        bool content = (len == 12 && !zend_binary_strcasecmp(name, len, "content-type", 12))
                    || (len == 14 && !zend_binary_strcasecmp(name, len, "content-length", 14));
        size_t prefix = content ? 0 : sizeof("HTTP_") - 1;
        zend_string *key = zend_string_alloc(prefix + len, 0);
        char *out = ZSTR_VAL(key);
        memcpy(out, "HTTP_", prefix);
        for (size_t j = 0; j < len; j++) {
            char c = name[j];
            out[prefix + j] = c == '-' || c == '.' ? '_' :
                              (c >= 'a' && c <= 'z' ? c - 'a' + 'A' : c);
        }
        out[prefix + len] = '\0';
        zval field;
        ZVAL_STRINGL_FAST(&field, value, v->value_len);
        zend_hash_update(Z_ARRVAL_P(return_value), key, &field);
        zend_string_release(key);
    }
    if (!host) host = "localhost";
    const char *colon = strrchr(host, ':');
    if (colon && colon[1] && strspn(colon + 1, "0123456789") == strlen(colon + 1)) {
        add_assoc_stringl(return_value, "SERVER_NAME", host, colon - host);
        add_assoc_string(return_value, "SERVER_PORT", colon + 1);
    } else {
        add_assoc_string(return_value, "SERVER_NAME", host);
        add_assoc_string(return_value, "SERVER_PORT", "80");
    }
}
#undef REQUIRE_ACTIVE_REQUEST

static const zend_function_entry phrust_request_methods[] = {
    PHP_ME(Phrust_Request, __construct, arginfo_native_ctor, ZEND_ACC_PRIVATE)
    PHP_ME(Phrust_Request, __clone, arginfo_native_ctor, ZEND_ACC_PRIVATE)
    PHP_ME(Phrust_Request, method, arginfo_native_string, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, path, arginfo_native_string, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, queryString, arginfo_native_string, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, remoteAddress, arginfo_native_string, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, body, arginfo_native_string, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, header, arginfo_native_header, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, headers, arginfo_native_headers, ZEND_ACC_PUBLIC)
    PHP_ME(Phrust_Request, serverParams, arginfo_native_headers, ZEND_ACC_PUBLIC)
    PHP_FE_END
};

static void phrust_register_request(void)
{
    zend_class_entry ce;
    INIT_NS_CLASS_ENTRY(ce, "Phrust", "Request", phrust_request_methods);
    phrust_request_ce = zend_register_internal_class(&ce);
    phrust_request_ce->ce_flags |= ZEND_ACC_FINAL | ZEND_ACC_NOT_SERIALIZABLE | ZEND_ACC_NO_DYNAMIC_PROPERTIES;
}
