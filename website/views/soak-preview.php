<?php $soak = soakReport(); $store = emcubeReport()['soak'] ?>
<section class="store-preview">
  <div>
    <div class="eyebrow">24-hour soak · Magento</div>
    <h2>One day on emCube</h2>
    <p>Every readiness check passed. Both worker modes shut down cleanly.</p>
    <?= plainLink('/benchmarks/emcube', 'Explore the 24-hour report') ?>
  </div>
  <dl class="run-stats">
    <?php foreach (['Requests'=>$store['requests'], 'Guest cart writes'=>$store['pages']['add'], 'Readiness checks'=>$store['sample_count']] as $name=>$value): ?>
      <div><dt><?= h($name) ?></dt><dd><?= number_format($value) ?></dd></div>
    <?php endforeach ?>
  </dl>
</section>
<section class="soak-preview" id="soak">
  <div>
    <div class="eyebrow">Phrust RC1 · Eight-hour soak test</div>
    <h2><?= number_format(array_sum(array_column($soak, 'requests'))) ?> requests.<br><em>Zero failures.</em></h2>
    <p>Two servers ran under continuous cache pressure. One recycled workers every 5,000 requests. The other kept four PHP workers alive for <?= number_format($soak['steady']['requests']) ?> requests. Both finished within 1 MiB of their first-minute anonymous PSS.</p>
    <?= plainLink('/benchmarks/soak', 'Read the report and download the data') ?>
  </div>
  <?php require ROOT.'/views/soak-chart.php' ?>
</section>
