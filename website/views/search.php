<section class="wrap search-page">
  <h1>Search the docs</h1>
  <form class="search-field" action="/search">
    <?= icon('search',21) ?><input type="search" name="q" value="<?= h($query) ?>" placeholder="Search guides and benchmarks…" aria-label="Search documentation"><button type="submit">Search</button>
  </form>
  <div class="search-results">
    <?php if (!$matches): ?><p>No results. Try “workers” or “sessions”.</p><?php endif ?>
    <?php foreach ($matches as $entry): ?>
      <a href="<?= h($entry['url']) ?>"><strong><?= h($entry['title']) ?></strong><p><?= h($entry['summary']) ?></p></a>
    <?php endforeach ?>
  </div>
</section>
