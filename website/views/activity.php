<?php
$activity = activityReport();
$ranges = ['shared'=>'Shared history', '3m'=>'3M', '6m'=>'6M', '1y'=>'1Y', '2y'=>'2Y'];
$views = ['both'=>'Compare'] + PROJECTS;
$options = [];
foreach (['view'=>[$views, 'both'], 'range'=>[$ranges, '2y'], 'measure'=>[ACTIVITY, 'commits']] as $key=>[$choices, $default]) {
    $value = $_GET[$key] ?? null;
    $options[$key] = is_string($value) && isset($choices[$value]) ? $value : $default;
}
$control = function(string $field, string $choice) use ($options): string {
    $url = '/activity?'.http_build_query([$field=>$choice] + $options);
    return 'href="'.h($url).'"'.($choice === $options[$field] ? ' aria-current="true"' : '');
};
$shown = $options['view'] === 'both' ? PROJECTS : array_intersect_key(PROJECTS, [$options['view']=>true]);
$measure = $options['measure'];
$series = activitySeries($activity, $options['range']);
$months = $series['months'];
$startDate = new DateTimeImmutable($series['start']);
$endDate = $series['end'];
$firstCommit = new DateTimeImmutable($activity['projects']['phrust']['first_commit']);
$peak = 0;
foreach ($months as $month) {
    foreach ($shown as $slug=>$name) {
        $peak = max($peak, $month[$slug][$measure] ?? 0);
    }
}
$step = max(1, ceil($peak / 4 / ($peak > 20 ? 5 : 1)) * ($peak > 20 ? 5 : 1));
$labelEvery = max(1, (int)ceil((count($months) - 1) / 8));
$markStart = isset($shown['phrust']) && $startDate->format('Y-m') < $firstCommit->format('Y-m');
?>
<article class="wrap activity-page">
  <header class="activity-header">
    <div>
      <div class="eyebrow">01 · Development history</div>
      <h1>GitHub <em>activity</em></h1>
    </div>
    <div class="snapshot">
      <span>Snapshot · <time datetime="<?= h($activity['as_of']) ?>"><?= $endDate->format('j M Y · H:i') ?> UTC</time></span>
      <div class="guide-links">
        <a class="md-link" href="/activity.md"><?= icon('code',16) ?> Markdown</a>
        <a class="md-link" href="/activity.json"><?= icon('download',16) ?> Daily JSON</a>
      </div>
    </div>
  </header>

  <div class="activity-controls">
    <nav class="switch" aria-label="Repositories">
      <?php foreach ($views as $key=>$name): ?>
        <a <?= $control('view', $key) ?>><?= $key === 'both' ? icon('layers',16) : '<i class="swatch '.$key.'"></i>' ?><?= h($name) ?></a>
      <?php endforeach ?>
    </nav>
    <nav class="switch" aria-label="History window">
      <?php foreach ($ranges as $key=>$name): ?>
        <a <?= $control('range', $key) ?>><?= h($name) ?></a>
      <?php endforeach ?>
    </nav>
  </div>
  <section class="history-panel" aria-label="Monthly GitHub activity">
    <nav class="activity-metrics" aria-label="Activity measure">
      <?php foreach (ACTIVITY as $key=>$label): ?>
        <a <?= $control('measure', $key) ?>>
          <span><?= h($label) ?></span>
          <strong>
            <?php foreach ($shown as $slug=>$name): ?>
              <span class="<?= $slug ?>"><i class="swatch"></i><span class="sr-activity"><?= $name ?> </span><?= number_format($series['totals'][$slug][$key]) ?></span>
            <?php endforeach ?>
          </strong>
        </a>
      <?php endforeach ?>
    </nav>

    <div class="history-content">
      <div class="activity-key">
        <h2><?= ACTIVITY[$measure] ?> by month</h2>
        <div><?= $startDate->format('j M Y') ?> – <?= $endDate->format('j M Y') ?></div>
      </div>
      <div class="history-plot">
        <?php for ($i=0; $i<=4; $i++): ?>
          <div class="history-grid" style="bottom:<?= $i * 25 ?>%"><span><?= $step * $i ?></span></div>
        <?php endfor ?>
        <div class="history-columns">
          <?php $index = 0; foreach ($months as $key=>$month):
              $date = new DateTimeImmutable($key.'-01');
              $values = [];
              $tick = ($index % $labelEvery === 0 || $index === count($months)-1);
              $short = $date->format($index % 12 === 0 ? 'M ’y' : 'M');
          ?>
            <div class="history-column <?= $tick ? 'tick' : '' ?> <?= $index % (2*$labelEvery) === 0 ? 'major' : '' ?> <?= !isset($month['phrust']) && $markStart ? 'before-phrust' : '' ?>">
              <?php if ($markStart && $key === $firstCommit->format('Y-m')): ?>
                <span class="history-marker" aria-hidden="true">Phrust begins</span>
              <?php endif ?>
              <?php foreach ($shown as $slug=>$name):
                $value = $month[$slug][$measure] ?? null;
                $values[] = $name.' '.($value ?? 'no history');
              ?>
                <i class="month-bar <?= $slug ?> <?= $value === 0 ? 'zero' : '' ?>" style="height:<?= round(($value ?? 0)*25/$step, 3) ?>%"></i>
              <?php endforeach ?>
              <span class="month-label"><?= $short ?></span>
              <span class="month-value" data-month="<?= $date->format('M Y') ?>"
                <?php foreach ($shown as $slug=>$name): ?> data-<?= $slug ?>="<?= $month[$slug][$measure] ?? '—' ?>"<?php endforeach ?>>
                <?= $date->format('F Y').' · '.implode(' · ', $values) ?>
              </span>
            </div>
          <?php ++$index; endforeach ?>
        </div>
        <?php if (!$peak): ?>
          <p class="history-empty">No <?= strtolower(ACTIVITY[$measure]) ?> in this period.</p>
        <?php endif ?>
        <input hidden type="range" min="0" max="<?= count($months)-1 ?>" value="<?= count($months)-1 ?>" aria-label="Inspect month" id="inspect-month">
      </div>
      <div class="history-detail">
        <output for="inspect-month"><?= $endDate->format('M Y') ?></output>
        <?php foreach ($shown as $slug=>$name): ?>
          <span class="<?= $slug ?>"><i class="swatch"></i><?= $name ?> <b data-readout="<?= $slug ?>"><?= $months[array_key_last($months)][$slug][$measure] ?? '—' ?></b></span>
        <?php endforeach ?>
      </div>
      <div class="history-notes">
        <?php if (isset($shown['phrust']) && $startDate < $firstCommit): ?>
          <span>Phrust began on <?= $firstCommit->format('j F Y') ?>. A dash means no prior history.</span>
        <?php endif ?>
        <span><?= $endDate->format('F Y') ?> is still in progress.</span>
      </div>
    </div>
    <details class="month-table">
      <summary>Monthly values <?= icon('down',15) ?></summary>
      <table>
        <thead><tr><th scope="col"><?= ACTIVITY[$measure] ?></th><?php foreach ($shown as $name): ?><th scope="col"><?= $name ?></th><?php endforeach ?></tr></thead>
        <tbody>
          <?php foreach (array_reverse($months) as $key=>$month): ?>
            <tr><th scope="row"><?= $key ?></th><?php foreach ($shown as $slug=>$name): ?>
              <td><?= $month[$slug][$measure] ?? '—' ?></td>
            <?php endforeach ?></tr>
          <?php endforeach ?>
        </tbody>
      </table>
    </details>
  </section>

  <section class="repository-section">
    <div class="eyebrow">02 · Repository snapshot</div>
    <div class="activity-key">
      <h2>On GitHub</h2>
      <span>As of <?= $endDate->format('j F Y') ?></span>
    </div>
    <div class="repositories">
      <?php foreach ($shown as $slug=>$name):
        $project = $activity['projects'][$slug];
        $url = 'https://github.com/'.$project['repo'];
        $languages = $project['languages'];
        $totalBytes = array_sum($languages);
        $release = $project['latest_release'];
      ?>
        <article class="repo-summary <?= $slug ?>">
          <h3><a href="<?= h($url) ?>"><i class="swatch"></i><?= h($project['repo']) ?> <?= icon('up',19) ?></a></h3>
          <div class="repo-stats">
            <?php foreach (['stars'=>['Stars','stargazers'], 'forks'=>['Forks','forks'], 'open_issues'=>['Issues','issues'], 'open_pulls'=>['Open PRs','pulls']] as $field=>[$label,$suffix]): ?>
              <a href="<?= h($url.'/'.$suffix) ?>"><b><?= number_format($project[$field]) ?></b><?= $label ?></a>
            <?php endforeach ?>
          </div>
          <div class="repo-languages" aria-label="Language share by bytes">
            <div aria-hidden="true">
              <?php foreach ($languages as $language=>$bytes): ?>
                <i title="<?= h($language).' '.round($bytes*100/$totalBytes,1) ?>%" style="flex:<?= (int)$bytes ?>"></i>
              <?php endforeach ?>
            </div>
            <?php foreach (array_slice($languages,0,3) as $language=>$bytes): ?>
              <span><?= h($language).' '.round($bytes*100/$totalBytes,1) ?>%</span>
            <?php endforeach ?>
            <span>Other <?= round(($totalBytes-array_sum(array_slice($languages,0,3)))*100/$totalBytes,1) ?>%</span>
          </div>
          <a class="repo-release" href="<?= h($url.'/releases') ?>">Latest GitHub release <b><?= $release ? h($release['tag']).' · '.h(substr($release['published'],0,10)) : 'None published' ?></b></a>
          <h4>Recent commits · <?= h($project['branch']) ?></h4>
          <?php foreach ($project['recent'] as $commit): ?>
            <a class="recent-commit" href="<?= h($url.'/commit/'.$commit['sha']) ?>">
              <code><?= h(substr($commit['sha'],0,7)) ?></code>
              <span><?= h($commit['title']) ?></span>
              <time datetime="<?= h($commit['date']) ?>"><?= (new DateTimeImmutable($commit['date']))->format('j M') ?></time>
            </a>
          <?php endforeach ?>
        </article>
      <?php endforeach ?>
    </div>
  </section>
  <section class="activity-method">
    <div class="eyebrow">03 · Method</div>
    <h2>How to read the data</h2>
    <?php foreach (array_slice($guide['sections']['method'],1) as $paragraph): ?>
      <p><?= h($paragraph) ?></p>
    <?php endforeach ?>
    <div class="guide-links">
      <?= plainLink('/compare','Compare PHP workers') ?>
      <?= plainLink('/benchmarks','Explore runtime benchmarks') ?>
    </div>
  </section>
</article>
