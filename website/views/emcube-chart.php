<?php
$run = emcubeReport()['soak'];
$metrics = [
    'anon'=>['Anonymous PSS', 'MiB'], 'pss'=>['Total PSS', 'MiB'],
    'p50'=>['p50', 'ms'], 'p95'=>['p95', 'ms'], 'p99'=>['p99', 'ms'],
    'rps'=>['Request rate', 'req/s'], 'recycles'=>['Recycles', ''], 'fds'=>['Open files', ''],
];
$field = $_GET['measure'] ?? null;
$field = is_string($field) && isset($metrics[$field]) ? $field : 'anon';
[$label, $unit] = $metrics[$field];
$hours = in_array($_GET['hours'] ?? '', ['1','6'], true) ? (int)$_GET['hours'] : 24;
$minutes = $hours * 60;
$start = $run['sample_count'] - $minutes;
$lines = array_map(fn($values) => array_slice($values, $start), emcubeTraces()[$field]);
$low = min(array_map('min', $lines));
$high = max(array_map('max', $lines));
// Use four even, round grid intervals shared by both traces.
$scale = 10 ** floor(log10(max(1, ($high - $low) / 4)));
$step = ceil(max(1, $high - $low) / (4 * $scale)) * $scale;
$bottom = floor($low / $step) * $step;
while ($bottom + 4 * $step < $high) {
    $step += $scale;
    $bottom = floor($low / $step) * $step;
}
$top = $bottom + 4 * $step;
$places = in_array($field, ['anon','pss','rps'], true) ? 2 : 0;
$wholeServer = in_array($field, ['anon','pss','recycles','fds'], true);
?>
<dl class="run-stats">
  <?php foreach (['Requests'=>$run['requests'], 'Guest cart writes'=>$run['pages']['add'], 'Worker recycles'=>$run['counters']['zts_recycle']+$run['counters']['pool_recycle'], 'Readiness failures'=>$run['samples_not_ready']] as $name=>$value): ?>
    <div><dt><?= h($name) ?></dt><dd><?= number_format($value) ?></dd></div>
  <?php endforeach ?>
</dl>
<figure id="trace" class="soak-chart" data-top="<?= $top ?>" data-suffix="<?= h($unit) ?>" data-places="<?= $places ?>">
  <figcaption>
    <strong><?= h($label) ?> <?php if ($unit): ?><span>· <?= h($unit) ?></span><?php endif ?></strong>
    <div class="switch" aria-label="Time range">
      <?php foreach ([1=>'Last hour', 6=>'Last 6h', 24=>'Full day'] as $size=>$name): ?>
        <a href="?measure=<?= $field ?>&amp;hours=<?= $size ?>#trace" <?= $size === $hours ? 'aria-current="true"' : '' ?>><?= $name ?></a>
      <?php endforeach ?>
    </div>
  </figcaption>
  <div class="metric-tabs" aria-label="Measurements">
    <?php foreach ($metrics as $key=>[$name]): ?>
      <a href="?measure=<?= $key ?>&amp;hours=<?= $hours ?>#trace" <?= $key === $field ? 'aria-current="true"' : '' ?>><?= $name ?></a>
    <?php endforeach ?>
  </div>
  <div class="soak-plot">
    <?php for ($i=0; $i<=4; $i++): ?>
      <span class="soak-y" style="top:<?= 25*$i ?>%"><?= $top - $step*$i ?></span>
    <?php endfor ?>
    <svg viewBox="<?= $start ?> 0 <?= $minutes ?> <?= $top-$bottom ?>" preserveAspectRatio="none" role="img" aria-label="<?= h($label) ?> for both worker modes over the last <?= $hours ?> hours of the test">
      <?php foreach ($lines as $mode=>$values):
          $pairs = [];
          foreach ($values as $index=>$value) {
              $pairs[] = ($start + $index + 1).','.round($top - $value, $places);
          }
      ?>
        <polyline class="<?= $mode ?>" points="<?= implode(' ', $pairs) ?>" vector-effect="non-scaling-stroke" />
      <?php endforeach ?>
    </svg>
    <div class="soak-marker"></div>
    <?php for ($i=0; $i<=6; $i++): $t = $start + $i*$minutes/6; ?>
      <span class="soak-x" style="left:<?= 100*$i/6 ?>%"><?= $hours === 1 ? sprintf('%02d:%02d', intdiv((int)$t,60), $t%60) : ($t/60).'h' ?></span>
    <?php endfor ?>
  </div>
  <div class="soak-legend">
    <?php foreach (['zts'=>'In-process', 'pool'=>$wholeServer ? 'Processes + APIs' : 'Processes'] as $mode=>$name): ?>
      <span class="<?= $mode ?>"><?= $name ?> <b><?= number_format($lines[$mode][$minutes-1], $places) ?><?= $unit === '' ? '' : ' '.h($unit) ?></b></span>
    <?php endforeach ?>
    <output for="soak-time">24:00 · Quiet</output>
  </div>
  <input id="soak-time" type="range" min="<?= $start+1 ?>" max="<?= $run['sample_count'] ?>" step="1" value="<?= $run['sample_count'] ?>" aria-label="Inspect the minute ending at this elapsed time" hidden>
  <small><?= $wholeServer ? 'Each line covers a whole server, including its workers.' : 'Storefront traffic only. API requests are excluded.' ?> One sample per minute. <span hidden>Move the slider to inspect elapsed time and load.</span></small>
</figure>
<div class="soak-files">
  <?= plainLink('#chromium', 'Separate Chromium test on the patched build', 'down') ?>
  <div class="downloads">
    <a class="button" href="/benchmarks/emcube.csv" download><?= icon('download',16) ?> CSV</a>
    <a class="button" href="/benchmarks/emcube.json"><?= icon('code',16) ?> JSON</a>
  </div>
</div>
