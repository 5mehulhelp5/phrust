<?php
/**
 * The demo handler. Runs on every request, inside a forked child.
 *
 * It declares nothing at top level: see the note in boot.php. Everything it
 * shows is read from the live process — none of it is hardcoded.
 */

$demo = $GLOBALS['demo'] ?? null;
if ($demo === null) {
    http_response_code(500);
    exit("The demo boot script did not run. Start phrust with --boot fixtures/demo/boot.php\n");
}

$requestStarted = microtime(true);

session_start();
$_SESSION['visits'] = ($_SESSION['visits'] ?? 0) + 1;

// Read from the booted catalogue, as a real request would.
$picked = [];
foreach ([7, 4242, 19999, 31337] as $id) {
    if (isset($demo['catalog'][$id])) {
        $picked[] = $demo['catalog'][$id];
    }
}

$requests = demo_total_requests();
$memory = demo_worker_memory();
$e = fn ($value) => htmlspecialchars((string) $value, ENT_QUOTES, 'UTF-8');

header('Content-Type: text/html; charset=utf-8');
$elapsed = round((microtime(true) - $requestStarted) * 1000, 2);
?>
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>phrust — live</title>
<style>
  :root {
    --bg:#0d1117; --panel:#161b22; --line:#30363d; --ink:#e6edf3;
    --muted:#8b949e; --accent:#ff7043; --good:#3fb950;
    --mono: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
  }
  @media (prefers-color-scheme: light) {
    :root { --bg:#f6f8fa; --panel:#fff; --line:#d0d7de; --ink:#1f2328; --muted:#656d76; }
  }
  * { box-sizing: border-box; }
  body { margin:0; padding:2rem 1.25rem 4rem; background:var(--bg); color:var(--ink);
         font:15px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif; }
  .wrap { max-width:1000px; margin:0 auto; }
  h1 { font-size:1.7rem; margin:0 0 .2rem; letter-spacing:-.02em; }
  h1 span { color:var(--accent); }
  .sub { color:var(--muted); margin:0 0 2rem; }
  h2 { font-size:.78rem; text-transform:uppercase; letter-spacing:.09em;
       color:var(--muted); margin:2.2rem 0 .75rem; font-weight:600; }
  .grid { display:grid; gap:1rem; grid-template-columns:repeat(auto-fit,minmax(210px,1fr)); }
  .card { background:var(--panel); border:1px solid var(--line); border-radius:10px; padding:1rem 1.1rem; }
  .card .label { color:var(--muted); font-size:.72rem; text-transform:uppercase;
                 letter-spacing:.07em; margin-bottom:.35rem; }
  .card .value { font:600 1.5rem/1.2 var(--mono); word-break:break-all; }
  .card .note { color:var(--muted); font-size:.79rem; margin-top:.4rem; }
  .accent .value { color:var(--accent); }
  .good .value { color:var(--good); }
  table { width:100%; border-collapse:collapse; font-family:var(--mono); font-size:.82rem; }
  th, td { text-align:left; padding:.4rem .6rem; border-bottom:1px solid var(--line); }
  th { color:var(--muted); font-weight:500; width:40%; }
  .panel { background:var(--panel); border:1px solid var(--line); border-radius:10px; overflow-x:auto; }
  .panel tr:last-child th, .panel tr:last-child td { border-bottom:0; }
  .empty { color:var(--muted); font-style:italic; padding:.6rem; display:block; }
  form { display:flex; gap:.5rem; flex-wrap:wrap; align-items:center; margin:0 0 .7rem; }
  input { background:var(--bg); color:var(--ink); border:1px solid var(--line);
          border-radius:6px; padding:.45rem .6rem; font:inherit; }
  button { background:var(--accent); color:#fff; border:0; border-radius:6px;
           padding:.5rem .9rem; font:600 inherit; cursor:pointer; }
  .foot { color:var(--muted); font-size:.8rem; margin-top:2.5rem; }
</style>
</head>
<body>
<div class="wrap">

  <h1>ph<span>rust</span></h1>
  <p class="sub">PHP <?= $e(PHP_VERSION) ?> embedded in a Rust server — booted once, forked per worker.</p>

  <h2>The bootstrap ran once</h2>
  <div class="grid">
    <div class="card accent">
      <div class="label">Boot id</div>
      <div class="value"><?= $e($demo['boot_id']) ?></div>
      <div class="note">Reload: never changes. Generated during bootstrap.</div>
    </div>
    <div class="card">
      <div class="label">Bootstrap cost</div>
      <div class="value"><?= $e($demo['boot_ms']) ?> ms</div>
      <div class="note">Paid once at <?= $e($demo['booted_at']) ?>, in the zygote.</div>
    </div>
    <div class="card good">
      <div class="label">This request</div>
      <div class="value"><?= $e($elapsed) ?> ms</div>
      <div class="note">The bootstrap above was not repeated.</div>
    </div>
    <div class="card">
      <div class="label">Requests since boot</div>
      <div class="value"><?= $e($requests) ?></div>
      <div class="note">Across every child. Still one bootstrap.</div>
    </div>
  </div>

  <h2>Which process served you</h2>
  <div class="grid">
    <div class="card">
      <div class="label">Child pid</div>
      <div class="value"><?= $e(getmypid()) ?></div>
      <div class="note">Reload: changes as the kernel picks a child.</div>
    </div>
    <div class="card">
      <div class="label">Zygote pid</div>
      <div class="value"><?= $e($demo['zygote_pid']) ?></div>
      <div class="note">Booted the app, forks the children.</div>
    </div>
    <div class="card">
      <div class="label">Objects inherited</div>
      <div class="value"><?= $e(number_format(count($demo['catalog']))) ?></div>
      <div class="note">Copy-on-write from the zygote, not rebuilt.</div>
    </div>
    <div class="card">
      <div class="label">Your session visits</div>
      <div class="value"><?= $e($_SESSION['visits']) ?></div>
      <div class="note">Isolated from every other visitor.</div>
    </div>
  </div>

  <h2>Live memory — copy-on-write, read from /proc</h2>
  <div class="grid">
    <div class="card">
      <div class="label">Apparent (Σ RSS)</div>
      <div class="value"><?= $e($memory['rss_mb']) ?> MB</div>
      <div class="note">What RSS claims the tree costs.</div>
    </div>
    <div class="card good">
      <div class="label">Actual (Σ PSS)</div>
      <div class="value"><?= $e($memory['pss_mb']) ?> MB</div>
      <div class="note">What the machine really pays.</div>
    </div>
    <div class="card accent">
      <div class="label">Shared</div>
      <div class="value"><?= $e($memory['sharing']) ?>%</div>
      <div class="note">Pages inherited and never written to.</div>
    </div>
  </div>
  <div class="panel" style="margin-top:1rem">
    <table>
      <tr><th>process</th><th>RSS</th><th>PSS</th></tr>
      <?php foreach ($memory['workers'] as $worker): ?>
      <tr>
        <th><?= $e($worker['pid']) ?><?php
          if ($worker['pid'] === $demo['zygote_pid']) { echo ' &middot; zygote'; }
          if ($worker['pid'] === getmypid()) { echo ' &middot; served you'; }
        ?></th>
        <td><?= $e(round($worker['rss'] / 1024, 1)) ?> MB</td>
        <td><?= $e(round($worker['pss'] / 1024, 1)) ?> MB</td>
      </tr>
      <?php endforeach; ?>
    </table>
  </div>

  <h2>Catalogue read from the inherited heap</h2>
  <div class="panel">
    <table>
      <tr><th>SKU</th><th>name</th><th>price</th></tr>
      <?php foreach ($picked as $product): ?>
      <tr>
        <th><?= $e($product->sku) ?></th>
        <td><?= $e($product->name) ?></td>
        <td><?= $e($product->price) ?></td>
      </tr>
      <?php endforeach; ?>
    </table>
  </div>

  <h2>Request variables</h2>
  <form method="get">
    <input type="text" name="q" placeholder="a query parameter" value="<?= $e($_GET['q'] ?? '') ?>">
    <input type="text" name="tags[]" placeholder="tags[] — array syntax">
    <button type="submit">Send GET</button>
  </form>
  <form method="post">
    <input type="text" name="name" placeholder="a POST field">
    <button type="submit">Send POST</button>
  </form>
  <form method="post" enctype="multipart/form-data">
    <input type="file" name="upload">
    <button type="submit">Upload a file</button>
  </form>

  <div class="grid" style="grid-template-columns:repeat(auto-fit,minmax(250px,1fr))">
    <div><h2 style="margin-top:1rem">$_GET</h2><div class="panel"><?= demo_bag($_GET) ?></div></div>
    <div><h2 style="margin-top:1rem">$_POST</h2><div class="panel"><?= demo_bag($_POST) ?></div></div>
    <div><h2 style="margin-top:1rem">$_COOKIE</h2><div class="panel"><?= demo_bag($_COOKIE) ?></div></div>
    <div><h2 style="margin-top:1rem">$_FILES</h2><div class="panel"><?= demo_bag(
        array_map(fn ($f) => $f['name'] . ' (' . $f['size'] . ' bytes)', $_FILES)) ?></div></div>
  </div>

  <h2>$_SERVER</h2>
  <div class="panel"><?= demo_bag(array_filter(
      $_SERVER,
      fn ($k) => in_array($k, ['REQUEST_METHOD','REQUEST_URI','QUERY_STRING','SCRIPT_NAME',
          'SERVER_PROTOCOL','SERVER_SOFTWARE','SERVER_NAME','SERVER_PORT','REMOTE_ADDR',
          'CONTENT_TYPE','GATEWAY_INTERFACE','HTTP_USER_AGENT'], true),
      ARRAY_FILTER_USE_KEY
  )) ?></div>

  <p class="foot">
    Reload a few times: the boot id stays fixed while the child pid changes.
    That is the whole idea. Served by phrust, PHP <?= $e(PHP_VERSION) ?>.
  </p>
</div>
</body>
</html>
