<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <?php if (in_array(strtolower($_SERVER['HTTP_HOST'] ?? ''), ['phrust.dev', 'phrust.dev:443'], true)): ?>
  <script async src="https://www.googletagmanager.com/gtm.js?id=GTM-PMV7S4MV"></script>
  <script>
    window.dataLayer = window.dataLayer || [];
    function gtag(){dataLayer.push(arguments);}
    gtag('js', new Date());
  </script>
  <?php endif ?>
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title><?= h($title) ?></title>
  <meta name="description" content="<?= h($description) ?>">
  <?php foreach (SEARCH_AGENT as $key=>$value): ?>
    <meta name="agent:<?= h($key) ?>" content="<?= h($value) ?>">
  <?php endforeach ?>
  <link rel="ai-catalog" type="application/json" href="/.well-known/ai-catalog.json">
  <link rel="api-catalog" type="application/linkset+json" href="/.well-known/api-catalog">
  <link rel="sitemap" type="application/xml" href="/sitemap.xml">
  <meta name="theme-color" content="#fcfbf8">
  <meta property="og:title" content="<?= h($title) ?>">
  <meta property="og:description" content="<?= h($description) ?>">
  <meta property="og:type" content="website">
  <meta property="og:url" content="<?= h(ORIGIN.$path) ?>">
  <link rel="canonical" href="<?= h(ORIGIN.$path) ?>">
  <link rel="icon" href="/assets/crab.svg" type="image/svg+xml">
  <link rel="alternate" type="<?= $alternate === '/llms.txt' ? 'text/plain' : 'text/markdown' ?>" href="<?= h($alternate) ?>">
  <link rel="preload" href="/assets/fonts/geist.woff2" as="font" type="font/woff2" crossorigin>
  <script>try { document.documentElement.dataset.theme = localStorage.getItem('phrust-theme') || 'light' } catch {}</script>
  <link rel="stylesheet" href="/assets/site.css?v=<?= VERSION ?>-7">
  <?php if ($path === '/benchmarks/modes'): ?>
    <link rel="stylesheet" href="/assets/modes.css?v=1">
  <?php elseif ($view === 'activity'): ?>
    <link rel="stylesheet" href="/assets/activity.css?v=1">
    <script src="/assets/activity.js?v=1" defer></script>
  <?php endif ?>
  <script src="/assets/site.js?v=<?= VERSION ?>-4" defer></script>
  <script src="/assets/webmcp.js?v=1" defer></script>
</head>
<body>
<a href="#main" class="skip">Skip to content</a>
<header class="site-header">
  <div class="wrap topbar">
    <?= logo() ?>
    <nav id="navigation" aria-label="Main">
      <?php foreach (['/docs'=>'Docs', '/benchmarks'=>'Benchmarks', '/compare'=>'Compare', '/activity'=>'Activity', '/testing'=>'Testing', '/agents'=>'AI agents', '/about'=>'About'] as $href=>$label): ?>
        <a href="<?= $href ?>" <?= str_starts_with($path, $href) ? 'aria-current="page"' : '' ?>><?= $label ?></a>
      <?php endforeach ?>
    </nav>
    <div class="tools">
      <a class="search-open" href="/search" aria-label="Search documentation" title="Search documentation (Ctrl or Command + K)"><?= icon('search',20) ?></a>
      <button class="theme-toggle" aria-label="Switch color theme" title="Switch color theme"><?= icon('moon',20) . icon('sun',20) ?></button>
      <a class="github" href="<?= REPO ?>" aria-label="GitHub repository"><img src="/assets/github.svg" width="21" height="21" alt=""><span>GitHub</span><?= icon('up',15) ?></a>
      <button class="mobile-menu" aria-label="Menu" aria-expanded="false" aria-controls="navigation"><?= icon('menu',23) . icon('close',23) ?></button>
    </div>
  </div>
</header>
<main id="main">
<?php require ROOT . '/views/' . $view . '.php' ?>
</main>
<footer>
  <div class="wrap foot">
    <div><?= logo() ?><p>Built with PHP. Served by Phrust.</p></div>
    <div class="foot-links">
      <a href="/docs">Docs</a><a href="/compare">Phrust vs FrankenPHP</a><a href="/testing">Testing</a><a href="/about">About me</a><a href="/llms.txt">llms.txt</a>
      <a href="/license.txt">MIT license</a><a href="<?= REPO ?>">GitHub <?= icon('up',14) ?></a>
    </div>
  </div>
</footer>
<dialog id="search" aria-label="Search documentation">
  <form action="/search" class="search-field">
    <?= icon('search',22) ?><input autofocus name="q" placeholder="Search guides and benchmarks…" aria-label="Search documentation" autocomplete="off">
    <button type="button" class="dismiss" aria-label="Close"><?= icon('close',21) ?></button>
  </form>
  <div class="search-results" aria-live="polite"></div>
</dialog>
<div id="toast" role="status"></div>
</body>
</html>
