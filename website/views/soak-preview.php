<?php $soak = soakReport() ?>
<section class="soak-preview" id="soak">
  <div>
    <div class="eyebrow">Phrust RC1 · Eight-hour soak test</div>
    <h2><?= number_format(array_sum(array_column($soak, 'requests'))) ?> requests.<br><em>Zero failures.</em></h2>
    <p>Two servers ran under continuous cache pressure. One recycled workers every 5,000 requests. The other kept four PHP workers alive for <?= number_format($soak['steady']['requests']) ?> requests. Both finished within 1 MiB of their first-minute anonymous PSS.</p>
    <?= plainLink('/benchmarks/soak', 'Read the report and download the data') ?>
  </div>
  <?php require ROOT.'/views/soak-chart.php' ?>
</section>
