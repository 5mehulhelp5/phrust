<section class="hero">
  <div class="wrap hero-inner">
    <div class="intro">
      <div class="eyebrow release"><span><?= VERSION ?></span> In development <i></i> MIT license</div>
      <h1>The PHP server<br>built in <em>Rust.</em></h1>
      <p>Phrust embeds PHP in a Rust HTTP server. Run your app unchanged, or boot it once and keep it warm between requests.</p>
      <div class="actions">
        <a class="button primary" href="/docs">Get started <?= icon('arrow',20) ?></a>
        <a class="button" href="/benchmarks"><?= icon('chart',19) ?> Benchmarks</a>
      </div>
    </div>
    <div class="hero-art">
      <img src="/assets/mascot.svg" width="174" height="124" fetchpriority="high" alt="Pixel art of an orange crab perched on two servers">
    </div>
  </div>
</section>
<section class="wrap dashboard" aria-label="Try Phrust">
  <div class="bench-preview">
    <div class="section-top">
      <h2>Benchmarks</h2>
      <?php require ROOT.'/views/frameworks.php' ?>
    </div>
    <div class="bench-meta">PHP <?= h($report['php']) ?> <i></i> <?= $report['workers'] ?> workers <i></i> <?= $report['connections'] ?> connections</div>
    <?php require ROOT.'/views/chart.php' ?>
    <div class="home-links">
      <?= plainLink('/benchmarks?framework='.$framework, 'Explore benchmarks') ?>
      <?= plainLink('#resources', 'Memory & CPU', 'down') ?>
      <?= plainLink('/benchmarks/soak', '8-hour soak') ?>
    </div>
  </div>
  <div class="quickstart">
    <div class="section-top">
      <h2>Quick start</h2>
      <div class="switch" aria-label="Installation method">
        <?php foreach (['install'=>'Install','cli'=>'CLI','docker'=>'Docker'] as $key=>$name): ?>
          <a data-setup="<?= $key ?>" href="/?setup=<?= $key ?>&amp;framework=<?= $framework ?>#start" <?= $setup===$key ? 'aria-current="true"' : '' ?>><?= $name ?></a>
        <?php endforeach ?>
      </div>
    </div>
    <div id="start">
      <div data-example="install" <?= $setup==='install' ? '' : 'hidden' ?>>
        <p>Linux x86-64 · glibc 2.35+ · PHP 8.5 included</p>
        <?= snippet('Shell', INSTALL) ?>
      </div>
      <div data-example="cli" <?= $setup==='cli' ? '' : 'hidden' ?>>
        <p>With Phrust installed, run in your PHP project.</p>
        <?= snippet('Shell', CLI_START) ?>
      </div>
      <div data-example="docker" <?= $setup==='docker' ? '' : 'hidden' ?>>
        <p>From the Phrust source checkout, try the demo.</p>
        <?= snippet('Shell', DOCKER_BUILD."\n".DOCKER_RUN) ?>
      </div>
    </div>
    <div class="home-links">
      <?= plainLink('/docs', 'Installation guide') ?>
      <?= plainLink('/docs/configuration', 'Configure phrust.toml') ?>
    </div>
  </div>
</section>
<?php require ROOT.'/views/usage.php' ?>
<div class="wrap"><?php require ROOT.'/views/soak-preview.php' ?></div>
<section class="modes">
  <div class="wrap">
    <div class="eyebrow">Execution modes</div>
    <h2>How should your app run?</h2>
    <div class="features">
      <article><?= icon('layers',28) ?><h3>Request cycle</h3><p>Start here. PHP runs its normal startup and shutdown for each request. A good fit for Magento, WordPress and existing apps.</p><?= plainLink('/docs/modes#request-cycle','Serve a PHP app') ?></article>
      <article><?= icon('bolt',28) ?><h3>Workers</h3><p>Boot Symfony or Laravel once per worker. Use separate processes or run thread-safe PHP in the same process as Rust.</p><?= plainLink('/docs/workers','Write a worker') ?></article>
      <article><?= icon('chip',28) ?><h3>Fork per request</h3><p>Preload your code in a parent process. Each request gets a fresh child and its own copy of the preloaded state.</p><?= plainLink('/docs/modes#fork','Try warm boot') ?></article>
    </div>
  </div>
</section>
<section class="wrap next-steps">
  <a href="/testing"><?= icon('flask',27) ?><div><h3>Test your setup</h3><p>Check readiness, isolation and memory under load.</p></div><?= icon('arrow',23) ?></a>
  <a href="/agents"><?= icon('terminal',27) ?><div><h3>Build with an AI agent</h3><p>Get Markdown guides, copyable prompts and raw results.</p></div><?= icon('arrow',23) ?></a>
</section>
