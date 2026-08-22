<?php
/**
 * Reports whether phrust told this script it is running as a worker.
 *
 * A resident application needs to refuse to boot in the wrong mode, and
 * `function_exists('phrust_handle_request')` cannot tell it — the function is
 * registered in every mode.
 */
while (phrust_handle_request(static function (): void {
    header('Content-Type: text/plain; charset=utf-8');
    printf("PHRUST_WORKER=%s\n", $_SERVER['PHRUST_WORKER'] ?? 'unset');
})) {
}
