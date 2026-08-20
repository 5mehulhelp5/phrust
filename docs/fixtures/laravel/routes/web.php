<?php

/**
 * Test fixture for phrust. Identity kept in the session, exactly where a real
 * Laravel application keeps it — which is what makes a leak between requests
 * visible.
 *
 * Login is a GET so the fixture does not have to carry a CSRF token: the
 * property under test is session isolation, not CSRF.
 */

use Illuminate\Http\Request;
use Illuminate\Support\Facades\Route;

Route::get('/whoami', function (Request $request) {
    return response(
        sprintf(
            "user=%s session=%s pid=%d\n",
            $request->session()->get('user', 'anonymous'),
            $request->session()->getId(),
            getmypid(),
        ),
        200,
        ['Content-Type' => 'text/plain; charset=utf-8'],
    );
});

Route::get('/login/{name}', function (Request $request, string $name) {
    // Regenerating on login is Laravel's session-fixation defence; a worker
    // that shares session state would break it here first.
    $request->session()->regenerate();
    $request->session()->put('user', $name);

    return response("logged-in={$name}\n", 200, ['Content-Type' => 'text/plain']);
});

Route::get('/logout', function (Request $request) {
    $request->session()->invalidate();

    return response("logged-out\n", 200, ['Content-Type' => 'text/plain']);
});
