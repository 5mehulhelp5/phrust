<div class="switch frameworks" aria-label="Benchmark framework">
  <?php foreach ($report['routes'] as $key=>$route): ?>
    <a data-framework="<?= $key ?>" href="<?= h($path.'?framework='.$key.($path==='/' ? '&setup='.$setup : '&metric='.$metric)) ?>" <?= $key===$framework ? 'aria-current="true"' : '' ?>><img src="/assets/<?= $key ?>.svg" width="17" height="17" alt=""><?= ucfirst($key) ?></a>
  <?php endforeach ?>
</div>
