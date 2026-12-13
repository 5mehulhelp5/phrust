<article class="wrap feature-page <?= $path === '/about' ? 'about-page' : 'compare-page' ?>">
  <div class="guide-tools">
    <div class="eyebrow"><?= $path === '/about' ? 'About me' : 'Runtime comparison' ?></div>
    <a class="md-link" href="<?= h($alternate) ?>"><?= icon('code',16) ?> Markdown</a>
  </div>
  <?php if ($path === '/about'): ?>
    <header class="author">
      <div>
        <h1>Jakub Winkler</h1>
        <p class="lead"><?= h($guide['lead']) ?></p>
        <div class="actions">
          <?php foreach ($guide['profiles'] as $url=>$label): ?>
            <a class="button" href="<?= h($url) ?>"><?= h($label) ?> <?= icon('up',17) ?></a>
          <?php endforeach ?>
        </div>
      </div>
      <div class="portrait">
        <img src="/assets/jakub-winkler.jpg" width="460" height="460" alt="Jakub Winkler">
        <img src="/assets/crab.svg" width="68" height="48" alt="">
      </div>
    </header>
  <?php else: ?>
    <h1><?= h($guide['title']) ?></h1>
    <p class="lead"><?= h($guide['lead']) ?></p>
    <?php require ROOT.'/views/worker-code.php' ?>
    <?php require ROOT.'/views/isolation.php' ?>
  <?php endif ?>
  <div class="feature-body">
    <nav aria-label="On this page">
      <div class="group-title">On this page</div>
      <?php if (isset($guide['workers'])): ?><a href="#worker-code">PHP worker code</a><?php endif ?>
      <?php foreach ($guide['sections'] as $id=>$blocks): ?>
        <a href="#<?= h($id) ?>"><?= h($blocks[0]) ?></a>
      <?php endforeach ?>
      <?php if (isset($guide['gallery'])): ?><a href="#gallery">Gallery</a><?php endif ?>
    </nav>
    <div class="guide"><?php require ROOT.'/views/sections.php' ?></div>
  </div>
  <?php if (isset($guide['gallery'])): ?>
    <section id="gallery">
      <h2>Gallery</h2>
      <div class="gallery-grid">
        <?php foreach ($guide['gallery'] as $url=>$caption): ?>
          <a href="<?= h($url) ?>">
            <img src="<?= h($url) ?>" loading="lazy" alt="" width="1270" height="760">
            <?= h($caption) ?> <?= icon('up',16) ?>
          </a>
        <?php endforeach ?>
      </div>
    </section>
  <?php endif ?>
</article>
