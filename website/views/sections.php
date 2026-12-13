<?php foreach ($guide['sections'] as $id=>$blocks): ?>
  <section id="<?= h($id) ?>">
    <h2><a href="#<?= h($id) ?>"><?= h(array_shift($blocks)) ?></a></h2>
    <?php foreach ($blocks as $block): ?>
      <?php if (is_string($block)): ?>
        <p><?= prose($block) ?></p>
      <?php elseif ($block[0] === 'Table'): ?>
        <?php $rows = $block[1]; $headings = array_shift($rows); ?>
        <table class="comparison-table">
          <thead><tr>
            <?php foreach ($headings as $heading): ?><th scope="col"><?= h($heading) ?></th><?php endforeach ?>
          </tr></thead>
          <tbody>
            <?php foreach ($rows as $row): ?>
              <tr>
                <th scope="row"><?= prose(array_shift($row)) ?></th>
                <?php foreach ($row as $i=>$cell): ?>
                  <td><span class="column-label" aria-hidden="true"><?= h($headings[$i+1]) ?></span><?= prose($cell) ?></td>
                <?php endforeach ?>
              </tr>
            <?php endforeach ?>
          </tbody>
        </table>
      <?php else: ?>
        <?= snippet(...$block) ?>
      <?php endif ?>
    <?php endforeach ?>
    <?php if ($path === '/compare' && $id === 'performance'): ?>
      <?= plainLink('/benchmarks','Compare throughput, latency, memory and CPU') ?>
    <?php endif ?>
  </section>
<?php endforeach ?>
<div class="further">
  <div class="group-title">Further reading</div>
  <?php foreach ($guide['links'] as $url=>$label): ?>
    <?= plainLink($url,$label,str_starts_with($url, '/') ? 'arrow' : 'up') ?>
  <?php endforeach ?>
</div>
