/* Private bindings shared by the experiment's ZTS workers. */
#include <php.h>
#include <main/php_network.h>
#include <stdint.h>
#include <unistd.h>

typedef struct { const char *ptr; size_t len; } bytes;
typedef struct { bytes name, value; } header_pair;
typedef struct {
    bytes method, path, query, peer, body;
    const header_pair *headers;
    size_t count;
} snapshot;

extern int64_t lab_dequeue(int64_t micros, snapshot *out);
extern void lab_copied(void);
extern int lab_notifications(void);
extern size_t lab_slots(void);
extern bool lab_complete(int64_t id, int64_t status, const char *ptr, size_t len);

ZEND_BEGIN_ARG_INFO_EX(notify_args, 0, 0, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_INFO_EX(poll_args, 0, 0, 1)
    ZEND_ARG_TYPE_INFO(0, microseconds, IS_LONG, 0)
ZEND_END_ARG_INFO()
ZEND_BEGIN_ARG_INFO_EX(reply_args, 0, 0, 3)
    ZEND_ARG_TYPE_INFO(0, id, IS_LONG, 0)
    ZEND_ARG_TYPE_INFO(0, code, IS_LONG, 0)
    ZEND_ARG_TYPE_INFO(0, json, IS_STRING, 0)
ZEND_END_ARG_INFO()

/* Stale IDs and double sends are rejected by Rust. Only the scheduler,
 * outside a Fiber, can take jobs or complete them. */
static bool on_scheduler(void) {
    return EG(current_fiber_context) == EG(main_fiber_context);
}

PHP_FUNCTION(phrust_amphp_concurrency) {
    ZEND_PARSE_PARAMETERS_NONE();
    RETURN_LONG((zend_long) lab_slots());
}

PHP_FUNCTION(rc2_notifications) {
    ZEND_PARSE_PARAMETERS_NONE();
    int fd = on_scheduler() ? lab_notifications() : -1;
    if (fd < 0) {
        zend_throw_error(NULL, "Cannot subscribe to the request queue");
        RETURN_THROWS();
    }
    php_stream *stream = php_stream_sock_open_from_socket(fd, NULL);
    if (!stream) {
        close(fd);
        zend_throw_error(NULL, "Cannot open the queue notification stream");
        RETURN_THROWS();
    }
    php_stream_to_zval(stream, return_value);
}

PHP_FUNCTION(rc2_poll) {
    zend_long wait;
    ZEND_PARSE_PARAMETERS_START(1,1)
        Z_PARAM_LONG(wait)
    ZEND_PARSE_PARAMETERS_END();
    if (!on_scheduler() || wait < -1 || wait > 1000000) {
        zend_throw_error(NULL, "Invalid scheduler poll");
        RETURN_THROWS();
    }
    snapshot s;
    int64_t id = lab_dequeue(wait, &s);
    if (id == -3) RETURN_TRUE; /* Rejected by the bridge. Keep draining. */
    if (id == -1) RETURN_FALSE;
    if (id == 0) RETURN_NULL();
    if (id < 0) {
        zend_throw_error(NULL, "No available request slot");
        RETURN_THROWS();
    }
    /* Every string is copied into PHP memory before a Fiber can suspend. */
    array_init_size(return_value, 7);
    add_assoc_long(return_value, "id", id);
    add_assoc_stringl(return_value, "method", s.method.ptr, s.method.len);
    add_assoc_stringl(return_value, "path", s.path.ptr, s.path.len);
    add_assoc_stringl(return_value, "query", s.query.ptr, s.query.len);
    add_assoc_stringl(return_value, "peer", s.peer.ptr, s.peer.len);
    add_assoc_stringl(return_value, "body", s.body.ptr, s.body.len);
    zval headers;
    array_init_size(&headers, s.count);
    for (size_t i = 0; i < s.count; ++i) {
        const header_pair h = s.headers[i];
        zval pair;
        array_init_size(&pair, 2);
        add_next_index_stringl(&pair, h.name.ptr, h.name.len);
        add_next_index_stringl(&pair, h.value.ptr, h.value.len);
        add_next_index_zval(&headers, &pair);
    }
    add_assoc_zval(return_value, "headers", &headers);
    lab_copied();
}

PHP_FUNCTION(rc2_reply) {
    zend_long id, code;
    zend_string *body;
    ZEND_PARSE_PARAMETERS_START(3,3)
        Z_PARAM_LONG(id)
        Z_PARAM_LONG(code)
        Z_PARAM_STR(body)
    ZEND_PARSE_PARAMETERS_END();
    if (!on_scheduler() || code < 200 || code > 599 || ZSTR_LEN(body) > 65536 ||
        !lab_complete(id, code, ZSTR_VAL(body), ZSTR_LEN(body))) {
        zend_throw_error(NULL, "Invalid or already completed reply");
        RETURN_THROWS();
    }
    RETURN_TRUE;
}

static const zend_function_entry lab_functions[] = {
    PHP_FE(phrust_amphp_concurrency, notify_args)
    PHP_FE(rc2_notifications, notify_args)
    PHP_FE(rc2_poll, poll_args)
    PHP_FE(rc2_reply, reply_args)
    PHP_FE_END
};

extern void phrust_install_extra_functions(const zend_function_entry *functions);

void lab_register(void) {
    phrust_install_extra_functions(lab_functions);
}
