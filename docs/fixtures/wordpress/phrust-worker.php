<?php

/**
 * WordPress under phrust worker mode.
 *
 * STATUS: untested, and the hardest of the frameworks phrust ships a recipe for.
 * Read this before using it.
 *
 * WordPress is not written to be booted once and reused. It keeps its state in
 * globals ($wpdb, $wp_query, $post, $wp_the_query), defines constants that
 * cannot be redefined, and its plugin API assumes hooks are registered exactly
 * once per process. Booting it per request — request-cycle mode — is the
 * configuration that certainly works, and for most WordPress sites the database
 * is the bottleneck anyway, not the bootstrap.
 *
 * What this script does is boot WordPress once and re-run only the part that is
 * genuinely per request: the main query and the template. Plugins that cache
 * per-request state in a global, or that assume `init` fires once per user
 * visit, will misbehave. Test yours.
 */

define('WP_USE_THEMES', true);

// Boots WordPress: constants, $wpdb, the plugin API, the active theme. This is
// the expensive part, and the part that must not happen twice in one process.
require __DIR__.'/wp-load.php';

$bootId = bin2hex(random_bytes(6));
$served = 0;

while (phrust_handle_request(static function () use ($bootId, &$served): void {
    // Everything WordPress derives from the URL has to be rebuilt, because the
    // previous request's answers are still sitting in globals.
    $GLOBALS['wp_the_query'] = new WP_Query();
    $GLOBALS['wp_query'] = $GLOBALS['wp_the_query'];
    $GLOBALS['wp']->init();
    wp_set_current_user(0);

    header('X-Phrust-Boot: '.$bootId);
    header('X-Phrust-Requests: '.(string) ++$served);

    // wp() runs the main query for this URL; the template loader renders it.
    wp();
    require ABSPATH.WPINC.'/template-loader.php';
})) {
}
