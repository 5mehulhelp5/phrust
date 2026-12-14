<?php $soak = soakReport() ?>
<figure class="soak-chart">
  <figcaption>
    <strong>Anonymous PSS <span>· MiB</span></strong>
    <output for="soak-time">08:00:00</output>
  </figcaption>
  <div class="soak-plot">
    <?php foreach (['12.0', '11.5', '11.0', '10.5', '10.0'] as $i=>$tick): ?>
      <span class="soak-y" style="top:<?= 25*$i ?>%"><?= $tick ?></span>
    <?php endforeach ?>
    <svg viewBox="0 0 28800 2048" preserveAspectRatio="none" role="img" aria-label="Sampled server memory over eight hours. Both runs ended within one MiB of their first-minute readings.">
      <?php foreach (soakPoints() as $mode=>$points): ?>
        <polyline class="<?= $mode ?>" points="<?= $points ?>" vector-effect="non-scaling-stroke" />
      <?php endforeach ?>
    </svg>
    <div class="soak-marker"></div>
    <?php for ($hour=0; $hour<=8; $hour++): ?>
      <span class="soak-x" style="left:<?= 12.5*$hour ?>%"><?= $hour ?>h</span>
    <?php endfor ?>
  </div>
  <div class="soak-legend">
    <?php foreach (['cycle'=>'Recycling', 'steady'=>'Continuous'] as $mode=>$label): ?>
      <span class="<?= $mode ?>"><?= $label ?> <b><?= number_format($soak[$mode]['last_anon_kib']/1024,2) ?> MiB</b></span>
    <?php endforeach ?>
  </div>
  <input id="soak-time" type="range" min="30" max="28800" step="30" value="28800" aria-label="Inspect the nearest memory samples by elapsed time" hidden>
  <small>Server memory sampled every 30 seconds. <span hidden>Move the slider to inspect the nearest readings.</span></small>
</figure>
