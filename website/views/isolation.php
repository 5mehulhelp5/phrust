<figure class="isolation">
  <figcaption>
    <strong>Two workers handling requests</strong>
    <label><input id="crash" type="checkbox" aria-controls="worker-diagram"> Simulate a native crash in worker 1</label>
  </figcaption>
  <div id="worker-diagram" aria-live="polite">
    <?php foreach (['separate'=>'Phrust process workers', 'shared'=>'FrankenPHP or Phrust in-process'] as $model=>$label): ?>
      <div class="model <?= $model ?>">
        <h2><?= h($label) ?></h2>
        <div class="processes">
          <?php foreach ($model === 'separate' ? [[1],[2]] : [[1,2]] as $workers): ?>
            <div class="process">
              <span><?= count($workers) === 1 ? 'Process '.$workers[0] : 'One shared process' ?></span>
              <div>
                <?php foreach ($workers as $number): ?>
                  <div class="worker">
                    Worker <?= $number ?>
                    <span class="running">Serving</span>
                    <span class="stopped"><?= $number === 1 ? 'Crashed' : 'Stopped' ?></span>
                  </div>
                <?php endforeach ?>
              </div>
            </div>
          <?php endforeach ?>
        </div>
      </div>
    <?php endforeach ?>
  </div>
</figure>
