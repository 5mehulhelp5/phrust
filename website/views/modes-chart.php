<?php
$study = modeReport();
$chosen = $_GET['app'] ?? null;
$application = is_string($chosen) && isset(MODE_ROUTES[$chosen]) ? $chosen : 'magento';
$dataset = $study['apps'][$application];
$chosen = $_GET['route'] ?? null;
$task = is_string($chosen) && isset($dataset['routes'][$chosen]) ? $chosen : array_key_first($dataset['routes']);
$endpoint = $dataset['routes'][$task];
$series = $endpoint['results'];
$baseline = $series['request-cycle']['median_rps'];
$best = max(array_column($series, 'median_rps'));
?>
<section class="mode-lab" id="compare-rates" aria-label="Compare requests per second">
  <div class="mode-switch">
    <nav aria-label="Application">
      <?php foreach (MODE_ROUTES as $name=>$routes): ?>
        <a href="?app=<?= $name ?>&amp;route=<?= isset($routes[$task]) ? $task : array_key_first($routes) ?>#compare-rates"
           <?= $name === $application ? 'aria-current="true"' : '' ?>><?= ucfirst($name) ?></a>
      <?php endforeach ?>
    </nav>
    <nav aria-label="Workload">
      <?php foreach (MODE_ROUTES[$application] as $slug=>$label): ?>
        <a href="?app=<?= $application ?>&amp;route=<?= $slug ?>#compare-rates"
           <?= $slug === $task ? 'aria-current="true"' : '' ?>><?= h($label) ?></a>
      <?php endforeach ?>
    </nav>
  </div>
  <div class="mode-plot">
    <div class="mode-title">
      <h2><?= ucfirst($application) ?> · <?= h($endpoint['label']) ?></h2>
      <span><?= $application === 'magento' ? 'Full-page cache off' : 'AMPHP experimental' ?></span>
    </div>
    <p>4 workers · <?= $dataset['connections'] ?> connections · Median of 3 runs</p>
    <div class="mode-row mode-scale">
      <span>Mode</span><span>Requests per second</span><span>Req/s</span><span>vs cycle</span>
    </div>
    <?php foreach ($series as $key=>$result):
        $rate = $result['median_rps'];
        $width = round(100 * $rate / $best, 3);
    ?>
      <div class="mode-row <?= $rate === $best ? 'mode-high' : '' ?>" data-mode="<?= h($key) ?>">
        <span><?= h($result['label']) ?></span>
        <div class="mode-track" aria-hidden="true"><div style="width:<?= $width ?>%"></div></div>
        <strong><?= modeRate($rate) ?></strong>
        <span><?= number_format($rate / $baseline, 2) ?>×</span>
      </div>
    <?php endforeach ?>
    <p class="mode-note">
      <?php if ($application === 'magento'): ?>
        Both worker modes use emCube. AMPHP can’t serve this session-backed HTML storefront in RC2.
      <?php elseif ($task === 'lookup'): ?>
        Each request waits 20 ms for HTTP, then reads a MariaDB row. At 20 slots per worker, up to 80 requests can be in flight.
      <?php else: ?>
        Each request returns JSON without an upstream call. Extra slots can only help when a handler yields.
      <?php endif ?>
      <a href="#<?= $application ?>">See all <?= ucfirst($application) ?> results <?= icon('down',15) ?></a>
    </p>
  </div>
  <details class="mode-samples">
    <summary>Individual runs <span>req/s</span></summary>
    <table>
      <thead><tr><th scope="col">Mode</th><th scope="col">Run 1</th><th scope="col">Run 2</th><th scope="col">Run 3</th></tr></thead>
      <tbody>
      <?php foreach ($series as $result): ?>
        <tr><th scope="row"><?= h($result['label']) ?></th>
          <?php foreach ($result['runs'] as $run): ?><td><?= modeRate($run['rps']) ?></td><?php endforeach ?>
        </tr>
      <?php endforeach ?>
      </tbody>
    </table>
  </details>
</section>
