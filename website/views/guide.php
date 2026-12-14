<div class="wrap docs-layout">
  <aside class="guide-index" aria-label="Documentation">
    <details open>
      <summary>Browse guides <?= icon('down',17) ?></summary>
      <nav aria-label="Guides">
        <?php foreach (GUIDE_GROUPS as $group=>$urls): ?>
          <div class="group-title"><?= h($group) ?></div>
          <?php foreach ($urls as $url): ?>
            <a href="<?= $url ?>" <?= $path===$url ? 'aria-current="page"' : '' ?>><?= h($guides[$url]['title'] ?? 'Benchmarks') ?></a>
          <?php endforeach ?>
        <?php endforeach ?>
      </nav>
    </details>
  </aside>
  <article class="guide">
    <div class="guide-tools">
      <div class="eyebrow"><?= $path==='/testing' ? 'Verification' : ($path==='/agents' ? 'AI resources' : 'Documentation') ?></div>
      <a class="md-link" href="<?= h($alternate) ?>"><?= icon('code',16) ?> Markdown</a>
    </div>
    <h1><?= h($guide['title']) ?></h1>
    <p class="lead"><?= h($guide['lead']) ?></p>
    <?php if ($path === '/docs/configuration'): ?>
      <details class="section-index">
        <summary>Jump to a section</summary>
        <?php foreach ($guide['sections'] as $id=>$blocks): ?>
          <a href="#<?= $id ?>"><?= h($blocks[0]) ?></a>
        <?php endforeach ?>
      </details>
    <?php endif ?>
    <?php if ($path === '/agents'): ?>
      <div class="resources">
        <?php foreach (['/llms.txt'=>'Guide index','/llms-full.txt'=>'Full context','/benchmarks.json'=>'Benchmark data','/benchmarks/soak.json'=>'Soak results'] as $url=>$name): ?>
          <div><a href="<?= $url ?>"><strong><?= $name ?></strong><code><?= $url ?></code></a><button type="button" class="copy" aria-label="Copy <?= $name ?> URL" title="Copy URL" data-url="<?= $url ?>"><?= icon('copy',17) . icon('check',17) ?></button></div>
        <?php endforeach ?>
      </div>
    <?php endif ?>
    <?php require ROOT.'/views/sections.php' ?>
  </article>
  <aside class="outline" aria-label="Article navigation">
    <nav aria-label="On this page">
      <div class="group-title">On this page</div>
      <?php foreach ($guide['sections'] as $id=>$blocks): ?>
        <a href="#<?= $id ?>"><?= h($blocks[0]) ?></a>
      <?php endforeach ?>
      <a class="repo-link" href="<?= REPO ?>/blob/HEAD/website/data/<?= $path === '/docs/configuration' ? 'configuration' : 'guides' ?>.php">View source <?= icon('up',14) ?></a>
    </nav>
  </aside>
</div>
