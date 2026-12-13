<section id="worker-code" aria-labelledby="worker-code-title">
  <div class="section-top">
    <h2 id="worker-code-title">One PHP handler, two servers</h2>
    <a class="inline-link" href="<?= h($guide['example']) ?>" download><?= icon('download',17) ?> Examples and test (ZIP)</a>
  </div>
  <div class="worker-code-grid">
    <?php foreach ($guide['workers'] as $name=>$example): ?>
      <div>
        <?= snippet($name.' · index.php', $example['code'], strtolower($name).'_handle_request') ?>
        <p><?= prose($example['description']) ?></p>
      </div>
    <?php endforeach ?>
  </div>
  <div class="visit-test">
    <strong>Visit counts on one warm worker</strong>
    <span>Visitor A <b>1</b> → Visitor B <b>1</b> → Visitor A <b>2</b></span>
    <?= plainLink('#test', 'Run the test') ?>
  </div>
</section>
