<div class="wrap docs-layout">
  <aside class="guide-index" aria-label="Documentation">
    <details open>
      <summary>Browse guides <?= icon('down',17) ?></summary>
      <nav aria-label="Guides">
        <?php foreach (GUIDE_GROUPS as $group=>$urls): ?>
          <div class="group-title"><?= h($group) ?></div>
          <?php foreach ($urls as $url): ?>
            <a href="<?= $url ?>" <?= $path===$url ? 'aria-current="page"' : '' ?>><?= h($guides[$url]['title'] ?? 'Benchmarks') ?><?php if (isset($guides[$url]['label'])): ?> <span class="experiment-label"><?= h($guides[$url]['label']) ?></span><?php endif ?></a>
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
    <?php if (isset($guide['label'])): ?>
      <div class="experiment-label"><?= h($guide['label']) ?> · <?= h(VERSION) ?></div>
    <?php endif ?>
    <p class="lead"><?= h($guide['lead']) ?></p>
    <?php if ($path === '/docs/amphp') require ROOT.'/views/amp-timeline.php' ?>
    <?php if (in_array($path, ['/docs/configuration', '/docs/amphp'], true)): ?>
      <details class="section-index">
        <summary>Jump to a section</summary>
        <?php foreach ($guide['sections'] as $id=>$blocks): ?>
          <a href="#<?= $id ?>"><?= h($blocks[0]) ?></a>
        <?php endforeach ?>
      </details>
    <?php endif ?>
    <?php if ($path === '/agents'): ?>
      <div class="resources">
        <?php foreach (['/llms.txt'=>'Guide index','/llms-full.txt'=>'Full context','/benchmarks.json'=>'Benchmark data','/benchmarks/soak.json'=>'Soak results',
            '/openapi.json'=>'OpenAPI','/mcp/server-card'=>'MCP server card','/.well-known/ai-catalog.json'=>'Agent catalog',
            '/.well-known/agent-skills/index.json'=>'Skills index', SKILL_PATH=>'Phrust skill','/.well-known/search?q=workers'=>'Search example'] as $url=>$name): ?>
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
      <?php if ($path === '/docs/amphp'): ?>
        <a class="repo-link" href="#worker">View the PHP example <?= icon('down',14) ?></a>
      <?php else: ?>
        <a class="repo-link" href="<?= REPO ?>/blob/HEAD/website/data/<?= $path === '/docs/configuration' ? 'configuration' : 'guides' ?>.php">View source <?= icon('up',14) ?></a>
      <?php endif ?>
    </nav>
  </aside>
</div>
