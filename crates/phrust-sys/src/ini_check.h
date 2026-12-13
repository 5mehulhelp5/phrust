/* PHP's startup code can log a parse error and keep a partial configuration.
 * Recheck syntax with the linked Zend parser before any worker starts. The
 * callback deliberately applies nothing, including extension directives. */
#include <dirent.h>
#include <Zend/zend_ini_scanner.h>
#include <sys/stat.h>
#include <errno.h>

extern PHPAPI char *php_ini_opened_path;
extern PHPAPI char *php_ini_scanned_path;

static void phrust_ignore_ini(zval *name, zval *value, zval *offset, int type, void *arg)
{
}

static int phrust_check_ini_file(const char *path)
{
    FILE *file = fopen(path, "r");
    if (!file) {
        fprintf(stderr, "phrust: cannot open PHP INI file %s: %s\n", path, strerror(errno));
        return 0;
    }
    zend_file_handle handle;
    zend_stream_init_fp(&handle, file, path);
    zend_result result = zend_parse_ini_file(&handle, true, ZEND_INI_SCANNER_NORMAL,
                                              phrust_ignore_ini, NULL);
    zend_destroy_file_handle(&handle);
    if (result != SUCCESS) {
        fprintf(stderr, "phrust: invalid PHP INI file %s\n", path);
        return 0;
    }
    return 1;
}

static int phrust_check_ini_dir(const char *path)
{
    /* PHP omits malformed files from php_ini_scanned_files(). Walk the
     * actual search directories, including the compiled default for an
     * empty component in PHP_INI_SCAN_DIR. A missing default is normal. */
    if (!*path) path = PHP_CONFIG_FILE_SCAN_DIR;
    if (!*path) return 1;
    DIR *dir = opendir(path);
    if (!dir) {
        if (errno == ENOENT) return 1;
        fprintf(stderr, "phrust: cannot scan PHP INI directory %s: %s\n", path, strerror(errno));
        return 0;
    }
    int ok = 1;
    struct dirent *entry;
    while ((entry = readdir(dir))) {
        const char *suffix = strrchr(entry->d_name, '.');
        if (!suffix || strcmp(suffix, ".ini") != 0) continue;
        char filename[MAXPATHLEN];
        int n = snprintf(filename, sizeof(filename), "%s/%s", path, entry->d_name);
        struct stat info;
        if (n < 0 || (size_t)n >= sizeof(filename) || stat(filename, &info) != 0) {
            fprintf(stderr, "phrust: cannot inspect PHP INI file %s/%s\n", path, entry->d_name);
            ok = 0;
            break;
        }
        if (S_ISREG(info.st_mode) && !phrust_check_ini_file(filename)) {
            ok = 0;
            break;
        }
    }
    closedir(dir);
    return ok;
}

static int phrust_check_ini(const char *entries)
{
    if (php_ini_opened_path && !phrust_check_ini_file(php_ini_opened_path)) return 0;
    if (php_ini_scanned_path && *php_ini_scanned_path) {
        char *paths = strdup(php_ini_scanned_path);
        if (!paths) return 0;
        char *remaining = paths;
        char *dir;
        while ((dir = strsep(&remaining, ":"))) {
            if (!phrust_check_ini_dir(dir)) {
                free(paths);
                return 0;
            }
        }
        free(paths);
    }
    if (zend_parse_ini_string(entries, true, ZEND_INI_SCANNER_NORMAL,
                              phrust_ignore_ini, NULL) != SUCCESS) {
        fprintf(stderr, "phrust: invalid inline PHP INI settings in [php] ini\n");
        return 0;
    }
    return 1;
}
