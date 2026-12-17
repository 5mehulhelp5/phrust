<?php
declare(strict_types=1);

const AUTHOR_GITHUB = 'https://github.com/jakwinkler';
const REPO = AUTHOR_GITHUB.'/phrust';
const ORIGIN = 'https://phrust.dev';
const VERSION = '1.0.0';
const INSTALL_VERSION = '1.0.0-rc1';
const ROOT = __DIR__ . '/..';

function h(string $value): string
{
    return htmlspecialchars($value, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
}

function icon(string $name, int $size = 19): string
{
    static $icons = [
        'arrow' => 'M4 12h16m-7-7 7 7-7 7',
        'up' => 'M5 19 19 5M6 5h13v13',
        'bars' => 'M4 20v-6m7 6V4m7 16V9',
        'chart' => 'M3 3v18h18M8 16v-5m5 5V6m5 10V9',
        'copy' => 'M9 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM15 5V4a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2',
        'check' => 'm4 12 5 5L20 6',
        'moon' => 'M20.7 14A9 9 0 0 1 10 3.3 9 9 0 1 0 20.7 14Z',
        'sun' => 'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4',
        'menu' => 'M3 6h18M3 12h18M3 18h18',
        'close' => 'M5 5l14 14m0-14L5 19',
        'search' => 'M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0ZM16 16l5 5',
        'book' => 'M12 6C8 3 5 3 2 4v15c3-1 6-1 10 1 4-2 7-2 10-1V4c-3-1-6-1-10 2Zm0 0v14',
        'terminal' => 'm4 5 7 7-7 7m9 0h8',
        'down' => 'm6 9 6 6 6-6',
        'chip' => 'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3m-6 14v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3',
        'memory' => 'M2 5h20v12H2zM6 9v4m4-4v4m4-4v4m4-4v4M5 17v3m5-3v3m4-3v3m5-3v3',
        'timer' => 'M20 14a8 8 0 1 1-16 0 8 8 0 0 1 16 0ZM10 2h4M12 2v4m6 2 2-2m-8 8 3-4',
        'code' => 'm7 7-5 5 5 5m10 0 5-5-5-5M14 3l-4 18',
        'download' => 'M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5',
        'layers' => 'm12 3 10 5-10 5L2 8zM2 12l10 5 10-5M2 16l10 5 10-5',
        'bolt' => 'M14 2 3 14h7l-1 8 12-13h-8z',
        'flask' => 'M9 3h6m-5 0v7L4 19q-1 2 2 2h12q3 0 2-2l-6-9V3M8 14h8',
    ];
    return '<svg class="icon i-' . $name . '" width="' . $size . '" height="' . $size
        . '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="' . $icons[$name] . '"/></svg>';
}

function logo(): string
{
    return '<a class="brand" href="/" aria-label="Phrust home"><img width="42" height="30" src="/assets/crab.svg" alt="">phrust</a>';
}

function copyButton(): string
{
    return '<button class="copy" type="button" aria-label="Copy to clipboard" title="Copy to clipboard">'
        . icon('copy', 17) . icon('check', 17) . '</button>';
}

function snippet(string $lang, string $text, string $highlight = ''): string
{
    $lines = [];
    foreach (explode("\n", $text) as $line) {
        $markup = h($line);
        if ($highlight !== '') {
            $term = h($highlight);
            $markup = str_replace($term, '<mark>'.$term.'</mark>', $markup);
        }
        if ($lang === 'Shell' && $line !== '' && !str_starts_with($line, '#') && !str_starts_with($line, ' ')) {
            $markup = '<span class="command">' . $markup . '</span>';
        } elseif (str_starts_with($line, '#')) {
            $markup = '<span class="comment">' . $markup . '</span>';
        }
        $lines[] = $markup;
    }
    return '<div class="snippet"><div class="codebar">' . icon('terminal', 16) . h($lang) . copyButton()
        . '</div><pre tabindex="0"><code>' . implode("\n", $lines) . '</code></pre></div>';
}

function plainLink(string $url, string $text, string $symbol = 'arrow'): string
{
    return '<a class="inline-link" href="' . h($url) . '">' . h($text) . icon($symbol, 16) . '</a>';
}
