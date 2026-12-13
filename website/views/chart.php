<div class="chart" aria-live="polite">
<?php foreach ($path === '/' ? ['rps'] : array_keys(METRICS) as $unit): ?>
<div data-unit="<?= $unit ?>" <?= $metric===$unit ? '' : 'hidden' ?>>
<?php foreach ($report['routes'] as $key=>$route):
    $max = max(array_column(array_column($route['servers'], 'median'), $unit));
?>
  <div data-chart="<?= $key ?>" <?= $framework===$key ? '' : 'hidden' ?>>
    <?php foreach ($route['servers'] as $name=>$run):
        $value = $run['median'][$unit];
        $width = round($value / $max * 100, 2);
    ?>
      <div class="series">
        <div class="series-header"><strong><?= $name ?></strong><span><?= number_format($value, METRICS[$unit][2]) ?> <small><?= METRICS[$unit][1] ?></small></span></div>
        <div class="track"><div class="bar" style="width:<?= $width ?>%"></div></div>
        <?php if ($path === '/'): ?>
          <div class="resource-figures"><?= number_format($run['median']['pss_mib'], 1) ?> MiB PSS · <?= number_format($run['median']['cycles_per_request']) ?> cycles/req</div>
        <?php endif ?>
      </div>
    <?php endforeach ?>
  </div>
<?php endforeach ?>
</div>
<?php endforeach ?>
</div>
